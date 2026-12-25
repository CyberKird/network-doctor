//! Latency and speed over time, in two small text files. Nothing is kept in
//! memory but the interval being filled.

use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

use crate::{
    log,
    store::write_atomic,
    types::{History, LatencyPoint, Millis, Range, SpeedPoint, SpeedSource},
};

const MINUTE: Millis = 60_000;
const HOUR: Millis = 60 * MINUTE;
const DAY: Millis = 24 * HOUR;

/// Latency is averaged over this much before it is written.
const BUCKET: Millis = 10 * MINUTE;
/// After this long, one value per hour is enough.
const FINE_FOR: Millis = 14 * DAY;
const KEEP_FOR: Millis = 400 * DAY;
/// Full, the files settle at around half of this.
const COMPACT_ABOVE: u64 = 700 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Mean {
    sum: f64,
    n: u32,
}

impl Mean {
    fn add(&mut self, value: Option<f32>, weight: u32) {
        if let Some(v) = value {
            self.sum += f64::from(v) * f64::from(weight);
            self.n += weight;
        }
    }

    fn get(self) -> Option<f32> {
        (self.n > 0).then(|| (self.sum / f64::from(self.n)) as f32)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Bucket {
    count: u32,
    router: Mean,
    internet: Mean,
    loss: Mean,
}

impl Bucket {
    fn add(&mut self, count: u32, router: Option<f32>, internet: Option<f32>, loss: Option<f32>) {
        self.count += count;
        self.router.add(router, count);
        self.internet.add(internet, count);
        self.loss.add(loss, count);
    }
}

fn number(v: Option<f32>) -> String {
    v.map(|v| format!("{}", (v * 10.0).round() / 10.0)).unwrap_or_default()
}

/// Finer than latency: 0.04 Mb/s is a line that works, 0 is one that does not.
fn speed_number(v: Option<f32>) -> String {
    v.map(|v| format!("{}", (v * 1000.0).round() / 1000.0)).unwrap_or_default()
}

/// `minute,count,router,internet,loss`
fn latency_line(at: Millis, b: &Bucket) -> String {
    let (r, i, l) = (number(b.router.get()), number(b.internet.get()), number(b.loss.get()));
    format!("{},{},{r},{i},{l}\n", at / MINUTE, b.count)
}

fn parse_latency(line: &str) -> Option<(Millis, u32, [Option<f32>; 3])> {
    let mut f = line.trim().split(',');
    let at = f.next()?.parse::<Millis>().ok()? * MINUTE;
    let count = f.next()?.parse().ok()?;
    let mut value = || Some(f.next()?.parse().ok());
    Some((at, count, [value()?, value()?, value()?]))
}

/// `milliseconds,source,download,upload`
fn speed_line(p: &SpeedPoint) -> String {
    let source = match p.source {
        SpeedSource::Test => 't',
        SpeedSource::MonitorV4 => '4',
        SpeedSource::MonitorV6 => '6',
    };
    format!("{},{source},{},{}\n", p.at, speed_number(Some(p.download_mbps)), speed_number(p.upload_mbps))
}

fn parse_speed(line: &str) -> Option<SpeedPoint> {
    let mut f = line.trim().split(',');
    Some(SpeedPoint {
        at: f.next()?.parse().ok()?,
        source: match f.next()? {
            "t" => SpeedSource::Test,
            "4" => SpeedSource::MonitorV4,
            "6" => SpeedSource::MonitorV6,
            _ => return None,
        },
        download_mbps: f.next()?.parse().ok()?,
        upload_mbps: f.next()?.parse().ok(),
    })
}

/// The monitor's probes averaged per `step`; every test the user ran stays.
fn thin(points: impl IntoIterator<Item = SpeedPoint>, step: Millis) -> Vec<SpeedPoint> {
    let mut out = Vec::new();
    let mut means: BTreeMap<(Millis, bool), Mean> = BTreeMap::new();
    for p in points {
        if p.source == SpeedSource::Test {
            out.push(p);
        } else {
            let v6 = p.source == SpeedSource::MonitorV6;
            means.entry((p.at.div_euclid(step) * step, v6)).or_default().add(Some(p.download_mbps), 1);
        }
    }
    out.extend(means.into_iter().filter_map(|((at, v6), mean)| {
        let source = if v6 { SpeedSource::MonitorV6 } else { SpeedSource::MonitorV4 };
        Some(SpeedPoint { at, source, download_mbps: mean.get()?, upload_mbps: None })
    }));
    out.sort_by_key(|p| p.at);
    out
}

/// When, then router, internet and loss.
pub type Latency = (Millis, Option<f32>, Option<f32>, Option<f32>);

pub struct Recorder {
    latency: PathBuf,
    speed: PathBuf,
    current: Option<(Millis, Bucket)>,
}

impl Recorder {
    pub fn new(dir: &Path) -> Self {
        Self { latency: dir.join("latency.csv"), speed: dir.join("speed.csv"), current: None }
    }

    pub fn add_latency(&mut self, at: Millis, router: Option<f32>, internet: Option<f32>, loss: Option<f32>) {
        let start = at.div_euclid(BUCKET) * BUCKET;
        if self.current.is_some_and(|(s, _)| s != start) {
            self.flush();
        }
        self.current.get_or_insert((start, Bucket::default())).1.add(1, router, internet, loss);
    }

    pub fn add_speed(&mut self, point: SpeedPoint) {
        append(&self.speed, &speed_line(&point));
    }

    /// An interval written in two parts is put together again when read.
    pub fn flush(&mut self) {
        if let Some((at, bucket)) = self.current.take() {
            append(&self.latency, &latency_line(at, &bucket));
        }
    }

    /// Adds many older values at once, in any order.
    pub fn import(&mut self, latency: &[Latency], speed: &[SpeedPoint]) {
        let mut buckets: BTreeMap<Millis, Bucket> = BTreeMap::new();
        for &(at, router, internet, loss) in latency {
            buckets.entry(at.div_euclid(BUCKET) * BUCKET).or_default().add(1, router, internet, loss);
        }
        append(&self.latency, &buckets.iter().map(|(at, b)| latency_line(*at, b)).collect::<String>());
        append(&self.speed, &speed.iter().map(speed_line).collect::<String>());
    }

    /// Cheap when there is nothing to do, so it can run at every start.
    pub fn compact(&mut self, now: Millis) {
        let large = |p: &Path| fs::metadata(p).is_ok_and(|m| m.len() > COMPACT_ABOVE);
        if large(&self.latency) {
            let mut buckets: BTreeMap<Millis, Bucket> = BTreeMap::new();
            for (at, count, [r, i, l]) in read(&self.latency).lines().filter_map(parse_latency) {
                if at >= now - KEEP_FOR {
                    let step = if at < now - FINE_FOR { HOUR } else { BUCKET };
                    buckets.entry(at.div_euclid(step) * step).or_default().add(count, r, i, l);
                }
            }
            replace(&self.latency, buckets.iter().map(|(at, b)| latency_line(*at, b)).collect());
        }
        if large(&self.speed) {
            let text = read(&self.speed);
            let points = text.lines().filter_map(parse_speed).filter(|p| p.at >= now - KEEP_FOR);
            let (old, new): (Vec<_>, Vec<_>) = points.partition(|p| p.at < now - FINE_FOR);
            let kept = thin(old, 6 * HOUR).into_iter().chain(new);
            replace(&self.speed, kept.map(|p| speed_line(&p)).collect());
        }
    }

    pub fn speed_since(&self, from: Millis) -> Vec<SpeedPoint> {
        read(&self.speed).lines().filter_map(parse_speed).filter(|p| p.at >= from).collect()
    }

    pub fn load(&self, range: Range, now: Millis) -> History {
        let (step, count) = match range {
            Range::Day => (BUCKET, 144),
            Range::Week => (HOUR, 168),
            Range::Month => (3 * HOUR, 240),
            Range::Year => (DAY, 365),
        };
        let start = now.div_euclid(step) * step - step * (count - 1);
        let mut buckets = vec![Bucket::default(); count as usize];
        let mut add = |at: Millis, count: u32, [r, i, l]: [Option<f32>; 3]| {
            let slot = usize::try_from((at - start).div_euclid(step)).ok();
            if let Some(b) = slot.and_then(|s| buckets.get_mut(s)) {
                b.add(count, r, i, l);
            }
        };
        for (at, count, values) in read(&self.latency).lines().filter_map(parse_latency) {
            add(at, count, values);
        }
        if let Some((at, b)) = self.current {
            add(at, b.count, [b.router.get(), b.internet.get(), b.loss.get()]);
        }
        let latency = if buckets.iter().all(|b| b.count == 0) {
            Vec::new()
        } else {
            (0..)
                .zip(&buckets)
                .map(|(i, b)| LatencyPoint {
                    at: start + step * i,
                    router_ms: b.router.get(),
                    internet_ms: b.internet.get(),
                    loss_pct: b.loss.get(),
                })
                .collect()
        };
        let text = read(&self.speed);
        let speed = text.lines().filter_map(parse_speed).filter(|p| p.at >= start);
        History { latency, speed: thin(speed, step) }
    }
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

pub fn append(path: &Path, text: &str) -> bool {
    if text.is_empty() {
        return true;
    }
    let write = || -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        OpenOptions::new().create(true).append(true).open(path)?.write_all(text.as_bytes())
    };
    write().inspect_err(|e| log::line("history", &format!("{}: {e}", path.display()))).is_ok()
}

fn replace(path: &Path, text: String) {
    if let Err(e) = write_atomic(path, text.as_bytes()) {
        log::line("history", &format!("{}: {e}", path.display()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir;

    /// A whole day, so that every step size starts here.
    const NOON: Millis = 20_000 * DAY;

    #[test]
    fn averages_an_interval_across_a_restart() {
        let dir = test_dir("history");
        let mut r = Recorder::new(&dir);
        r.add_latency(NOON, Some(1.0), Some(10.0), Some(0.0));
        r.add_latency(NOON + MINUTE, Some(3.0), Some(20.0), Some(100.0));
        r.flush();
        let mut r = Recorder::new(&dir);
        r.add_latency(NOON + 2 * MINUTE, Some(5.0), Some(15.0), Some(50.0));
        let h = r.load(Range::Day, NOON + 5 * MINUTE);
        assert_eq!(h.latency.len(), 144);
        let last = h.latency[143];
        assert_eq!(
            (last.at, last.router_ms, last.internet_ms, last.loss_pct),
            (NOON, Some(3.0), Some(15.0), Some(50.0))
        );
        assert_eq!(h.latency[142].router_ms, None, "a gap stays a gap");
    }

    #[test]
    fn a_crawling_line_is_not_written_down_as_a_dead_one() {
        let p = SpeedPoint {
            at: NOON,
            source: SpeedSource::Test,
            download_mbps: 0.047,
            upload_mbps: Some(0.021),
        };
        assert_eq!(parse_speed(&speed_line(&p)), Some(p));
    }

    #[test]
    fn is_empty_without_data_and_ignores_damaged_lines() {
        let dir = test_dir("history-empty");
        let r = Recorder::new(&dir);
        assert_eq!(r.load(Range::Year, NOON), History::default());
        fs::write(dir.join("latency.csv"), format!("rubbish\n1,2\n{},1,1,2,0\n28\n", NOON / MINUTE)).unwrap();
        assert_eq!(r.load(Range::Day, NOON).latency[143].internet_ms, Some(2.0));
    }

    #[test]
    fn long_ranges_stay_short_and_keep_the_users_own_tests() {
        let dir = test_dir("history-speed");
        let mut r = Recorder::new(&dir);
        let point = |at, source, download_mbps| SpeedPoint { at, source, download_mbps, upload_mbps: None };
        let mut points = Vec::new();
        for i in 0..1000 {
            points.push(point(NOON - i * 10 * MINUTE, SpeedSource::MonitorV4, 100.0));
            points.push(point(NOON - i * 10 * MINUTE, SpeedSource::MonitorV6, 200.0));
        }
        points.push(SpeedPoint { upload_mbps: Some(40.0), ..point(NOON - HOUR, SpeedSource::Test, 500.0) });
        r.import(&[], &points);
        let h = r.load(Range::Year, NOON);
        assert!(h.speed.len() < 20, "{}", h.speed.len());
        assert!(h.speed.iter().any(|p| p.source == SpeedSource::Test && p.upload_mbps == Some(40.0)));
        assert!(h.speed.is_sorted_by_key(|p| p.at));
    }

    #[test]
    fn a_year_of_monitoring_fits_in_a_small_file() {
        let dir = test_dir("history-compact");
        let mut r = Recorder::new(&dir);
        let year: Vec<_> =
            (0..500 * 144).map(|i| (NOON - i * BUCKET, Some(1.2), Some(17.4), Some(0.0))).collect();
        r.import(&year, &[]);
        assert!(fs::metadata(&r.latency).unwrap().len() > COMPACT_ABOVE);
        let before = r.load(Range::Month, NOON);
        r.compact(NOON);
        assert!(fs::metadata(&r.latency).unwrap().len() < COMPACT_ABOVE * 6 / 10);
        assert_eq!(r.load(Range::Month, NOON), before);
        assert!(r.load(Range::Year, NOON).latency.iter().all(|p| p.internet_ms == Some(17.4)));
    }
}
