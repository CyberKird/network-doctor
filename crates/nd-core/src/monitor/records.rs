//! Every check as a line of CSV, the raw evidence, and the import of the same
//! kind of file from the older Net Watch tracker.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use jiff::{Timestamp, tz::TimeZone};

use super::{
    classify::is_problem,
    outages::{Note, Tracker},
};
use crate::{
    Error,
    history::{Recorder, append},
    log,
    types::*,
};

const HEADER: &str = "time,network,state,v4_loss_pct,v4_ms,v6_loss_pct,v6_ms,v4_mbps,v6_mbps,router_loss_pct,router_ms,\
dns_router_ms,dns_public_ms,vpn,probe,hop2,hop2_loss_pct,hop2_ms,hop3,hop3_loss_pct,hop3_ms,segment\n";
/// About three months of checks every 30 seconds, and as much again in the older file.
const MAX_BYTES: u64 = 24 * 1024 * 1024;
/// While another program holds the file. More than a day of checks.
const MAX_WAITING: usize = 4000;
/// Writing every line at once would wake the disk every 30 seconds.
const BATCH: usize = 10;

pub struct Records {
    path: PathBuf,
    waiting: Vec<String>,
    locked: bool,
}

fn name(state: MonitorState) -> &'static str {
    use MonitorState::*;
    match state {
        Pending => "pending",
        Ok => "ok",
        Loss => "loss",
        Dslite => "dslite",
        Dns => "dns",
        Slow => "slow",
        Down => "down",
        Lan => "lan",
        V6only => "v6only",
        V4only => "v4only",
        Away => "away",
    }
}

fn line(s: &Sample) -> String {
    let time = Timestamp::from_millisecond(s.at)
        .unwrap_or_default()
        .to_zoned_datetime(TimeZone::system())
        .strftime("%Y-%m-%dT%H:%M:%S%:z")
        .to_string();
    let n = |v: Option<f32>| v.map(|v| format!("{}", (v * 10.0).round() / 10.0)).unwrap_or_default();
    // A crawling line must not show up as 0.
    let speed = |v: Option<f32>| v.map(|v| format!("{}", (v * 1000.0).round() / 1000.0)).unwrap_or_default();
    let mut f = vec![time];
    f.push(if s.home {
        "home".into()
    } else {
        s.gateway.map(|g| format!("other ({g})")).unwrap_or_default()
    });
    f.push(name(s.state).into());
    f.extend([n(Some(s.v4.loss_pct)), n(s.v4.ms)]);
    f.extend([n(s.v6.map(|v| v.loss_pct)), n(s.v6.and_then(|v| v.ms))]);
    // Empty when this check measured no speed. Repeating the last figure would not be honest evidence.
    f.extend([speed(s.v4.mbps), speed(s.v6.and_then(|v| v.mbps))]);
    f.extend([n(Some(s.router_loss_pct)), n(s.router_ms), n(s.dns_router_ms), n(s.dns_public_ms)]);
    f.push(if s.vpn { "yes" } else { "" }.into());
    f.push(
        match s.probe {
            ProbeKind::Ping => "ping",
            ProbeKind::Small => "small",
            ProbeKind::Confirmed => "confirmed",
        }
        .into(),
    );
    for number in [2, 3] {
        match s.hops.iter().find(|h| h.number == number) {
            Some(h) => f.extend([h.address.to_string(), n(Some(h.loss_pct)), n(h.ms)]),
            None => f.extend([const { String::new() }; 3]),
        }
    }
    f.push(
        match s.segment {
            None => "",
            Some(Segment::Lan) => "lan",
            Some(Segment::FirstHop) => "first hop",
            Some(Segment::Provider) => "provider",
            Some(Segment::BeyondProvider) => "beyond provider",
        }
        .into(),
    );
    f.join(",") + "\n"
}

impl Records {
    pub fn new(dir: &Path) -> Self {
        Self { path: dir.join("monitor.csv"), waiting: Vec::new(), locked: false }
    }

    pub fn add(&mut self, sample: &Sample) {
        self.waiting.push(line(sample));
        let excess = self.waiting.len().saturating_sub(MAX_WAITING);
        self.waiting.drain(..excess);
        if self.locked || is_problem(sample.state) || self.waiting.len() >= BATCH {
            self.flush();
        }
    }

    /// Lines that wait because another program, usually Excel, holds the file.
    pub fn locked_out(&self) -> Option<u32> {
        self.locked.then_some(self.waiting.len() as u32)
    }

    pub fn flush(&mut self) {
        if self.waiting.is_empty() {
            return;
        }
        let size = fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        if size > MAX_BYTES {
            let _ = fs::rename(&self.path, self.path.with_extension("old.csv"));
        }
        let mut text = String::new();
        if size == 0 || size > MAX_BYTES {
            text.push_str(HEADER);
        }
        text.extend(self.waiting.iter().map(String::as_str));
        self.locked = !append(&self.path, &text);
        if !self.locked {
            self.waiting.clear();
        }
    }

    /// A copy, so that the program that opens it cannot lock the live file.
    pub fn export(&mut self, target: &Path) -> Result<(), Error> {
        self.flush();
        let read = |p: &Path| fs::read_to_string(p).unwrap_or_default();
        let current = read(&self.path);
        if current.is_empty() {
            return Err(Error::NothingToDo);
        }
        let mut text = read(&self.path.with_extension("old.csv"));
        text.push_str(if text.is_empty() {
            &current
        } else {
            current.strip_prefix(HEADER).unwrap_or(&current)
        });
        let write = || -> io::Result<()> {
            if let Some(dir) = target.parent() {
                fs::create_dir_all(dir)?;
            }
            fs::write(target, for_spreadsheet(&text, crate::sys::decimal_comma()))
        };
        write().map_err(|e| {
            log::line("export", &e.to_string());
            Error::Disk
        })
    }
}

/// Where the comma is the decimal sign, Excel expects semicolons between the
/// columns, and would read 16.0 as a date.
fn for_spreadsheet(csv: &str, decimal_comma: bool) -> String {
    let mut out = String::with_capacity(csv.len() + 3);
    // Tells Excel that this is UTF-8.
    out.push('\u{feff}');
    for line in csv.lines() {
        if decimal_comma {
            let fields: Vec<_> = line
                .split(',')
                .map(|f| if f.parse::<f64>().is_ok() { f.replace('.', ",") } else { f.to_owned() })
                .collect();
            out.push_str(&fields.join(";"));
        } else {
            out.push_str(line);
        }
        out.push_str("\r\n");
    }
    out
}

pub fn net_watch_log() -> Option<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
    Some(PathBuf::from(home).join("net-watch-log.csv")).filter(|p| p.is_file())
}

struct OldRow {
    at: Millis,
    state: MonitorState,
    router_ms: Option<f32>,
    v4: (Option<f32>, Option<f32>),
    v6: (Option<f32>, Option<f32>),
    speed: [Option<f32>; 2],
    segment: Option<Segment>,
    vpn: bool,
}

/// Columns are found by name: the file has had two layouts.
fn read_net_watch(text: &str) -> Vec<OldRow> {
    let mut lines = text.lines();
    let header: Vec<_> = lines.next().unwrap_or_default().trim_start_matches('\u{feff}').split(',').collect();
    let column = |name: &str| header.iter().position(|h| *h == name);
    let [Some(time), Some(state)] = [column("timestamp"), column("stare")] else { return Vec::new() };
    let columns =
        ["ipv4_pierdere_%", "ipv4_ms", "ipv6_pierdere_%", "ipv6_ms", "ipv4_mbps", "ipv6_mbps", "router_ms"]
            .map(column);
    let (segment, vpn) = (column("unde_pica"), column("vpn"));
    let zone = TimeZone::system();

    lines
        .filter_map(|line| {
            let f: Vec<_> = line.split(',').collect();
            if f.len() != header.len() {
                return None;
            }
            // Local time without a zone.
            let local: jiff::civil::DateTime = f[time].parse().ok()?;
            let at = zone.to_ambiguous_timestamp(local).compatible().ok()?.as_millisecond();
            let [l4, m4, l6, m6, s4, s6, router_ms] = columns.map(|c| f[c?].parse::<f32>().ok());
            Some(OldRow {
                at,
                state: match f[state] {
                    "ok" => MonitorState::Ok,
                    "pierdere" => MonitorState::Loss,
                    "dslite" => MonitorState::Dslite,
                    "dns" => MonitorState::Dns,
                    "slow" => MonitorState::Slow,
                    "down" => MonitorState::Down,
                    "lan" => MonitorState::Lan,
                    "v6only" => MonitorState::V6only,
                    "v4only" => MonitorState::V4only,
                    "away" => MonitorState::Away,
                    "pending" => MonitorState::Pending,
                    _ => return None,
                },
                router_ms,
                v4: (l4, m4),
                v6: (l6, m6),
                speed: [s4, s6],
                segment: match segment.map(|c| f[c]) {
                    Some("LAN") => Some(Segment::Lan),
                    Some("cablu/CMTS") => Some(Segment::FirstHop),
                    Some(s) if s.starts_with("retea ") => Some(Segment::Provider),
                    Some(s) if s.starts_with("dincolo ") => Some(Segment::BeyondProvider),
                    _ => None,
                },
                vpn: vpn.is_some_and(|c| f[c] == "da"),
            })
        })
        .collect()
}

/// Reads the old log, never writes to it, and keeps a copy with our own data:
/// it is evidence, and the tool that wrote it will be gone.
pub fn import(
    source: &Path,
    dir: &Path,
    history: &mut Recorder,
    tracker: &mut Tracker,
) -> Result<Imported, Error> {
    let bytes = fs::read(source).map_err(|_| Error::NothingToImport)?;
    let rows = read_net_watch(&String::from_utf8_lossy(&bytes));
    if rows.is_empty() {
        return Err(Error::NothingToImport);
    }
    crate::store::write_atomic(&dir.join("net-watch.csv"), &bytes).map_err(|_| Error::Disk)?;

    let mut latency = Vec::new();
    let mut speed = Vec::new();
    let mut old = Tracker::open(dir.join("import.json"));
    let mut first_bad: Option<Millis> = None;
    for r in &rows {
        // One bad check on its own was often a single lost ping.
        let bad = is_problem(r.state);
        let since = *first_bad.get_or_insert(r.at);
        let confirmed = !bad || since != r.at;
        if !bad {
            first_bad = None;
        }
        if confirmed {
            old.note(Note { at: r.at, since, state: r.state, segment: r.segment, vpn: r.vpn }, 40_000);
        }
        if matches!(r.state, MonitorState::Away | MonitorState::Pending) {
            continue;
        }
        // A dead IPv6 stack on an otherwise good line is not packet loss.
        let loss = r.v4.0.into_iter().chain(r.v6.0.filter(|l| *l < 100.0)).reduce(f32::max);
        latency.push((r.at, r.router_ms, r.v4.1.or(r.v6.1), loss));
        for (mbps, source) in r.speed.into_iter().zip([SpeedSource::MonitorV4, SpeedSource::MonitorV6]) {
            speed.extend(mbps.map(|download_mbps| SpeedPoint {
                at: r.at,
                source,
                download_mbps,
                upload_mbps: None,
            }));
        }
    }
    old.close();
    history.import(&latency, &speed);
    let outages = tracker.merge(old) as u32;
    tracker.save();
    Ok(Imported { rows: rows.len() as u32, outages })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir;

    fn sample(state: MonitorState) -> Sample {
        Sample {
            at: 1_700_000_000_000,
            state,
            home: true,
            gateway: None,
            vpn: false,
            v4: StackReading { loss_pct: 33.333, ms: Some(16.04), mbps: Some(90.0) },
            v6: None,
            router_loss_pct: 0.0,
            router_ms: Some(1.0),
            dns_router_ms: None,
            dns_public_ms: Some(20.0),
            hops: vec![Hop { number: 3, address: [10, 0, 0, 1].into(), loss_pct: 50.0, ms: None }],
            segment: Some(Segment::Provider),
            probe: ProbeKind::Small,
        }
    }

    #[test]
    fn writes_one_field_per_column() {
        let l = line(&sample(MonitorState::Loss));
        assert_eq!(l.split(',').count(), HEADER.split(',').count());
        assert!(l.contains(",home,loss,33.3,16,,,90,,0,1,,20,,small,,,,10.0.0.1,50,,provider\n"), "{l}");
        let mut slow = sample(MonitorState::Slow);
        slow.v4.mbps = Some(0.0312);
        assert!(line(&slow).contains(",0.031,"), "{}", line(&slow));
    }

    #[test]
    fn writes_problems_at_once_and_the_rest_in_batches() {
        let dir = test_dir("records");
        let mut r = Records::new(&dir);
        r.add(&sample(MonitorState::Ok));
        assert!(!r.path.exists());
        r.add(&sample(MonitorState::Down));
        assert_eq!(fs::read_to_string(&r.path).unwrap().lines().count(), 3);
        for _ in 0..BATCH {
            r.add(&sample(MonitorState::Ok));
        }
        assert_eq!(fs::read_to_string(&r.path).unwrap().lines().count(), 3 + BATCH);
    }

    #[cfg(windows)]
    #[test]
    fn keeps_lines_while_another_program_holds_the_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = test_dir("records-locked");
        let mut r = Records::new(&dir);
        r.add(&sample(MonitorState::Down));
        let excel = fs::OpenOptions::new().read(true).share_mode(0).open(&r.path).unwrap();
        r.add(&sample(MonitorState::Down));
        r.add(&sample(MonitorState::Ok));
        assert_eq!(r.locked_out(), Some(2));
        drop(excel);
        r.add(&sample(MonitorState::Ok));
        assert_eq!(r.locked_out(), None);
        assert_eq!(fs::read_to_string(&r.path).unwrap().lines().count(), 5);
    }

    #[test]
    fn exports_for_the_spreadsheet_of_the_country() {
        let csv = "time,v4,network\n2026-01-01T00:00:00+01:00,16.5,other (10.0.0.1)\n";
        assert_eq!(
            for_spreadsheet(csv, true),
            "\u{feff}time;v4;network\r\n2026-01-01T00:00:00+01:00;16,5;other (10.0.0.1)\r\n"
        );
        assert_eq!(for_spreadsheet(csv, false), format!("\u{feff}{}", csv.replace('\n', "\r\n")));
    }

    const OLD: &str = "timestamp,retea,stare,ipv4_pierdere_%,ipv4_ms,ipv6_pierdere_%,ipv6_ms,ipv4_mbps,ipv6_mbps,router_ms,dns_router_ms,dns_public_ms,vpn,tip_test
2026-08-02T21:27:08,acasa,ok,0.0,16.0,0.0,17.0,32.4,39.5,1.0,61.4,94.8,,probe
2026-08-02T21:27:43,acasa,ok,0.0,16.3,0.0,17.7,,,1.0,76.6,99.0,,ping
ing
2026-08-02T21:28:18,acasa,down,100.0,,100.0,,,,1.0,,,,ping
2026-08-02T21:28:54,acasa,ok,0.0,17.7,0.0,18.0,,,1.0,61.8,103.3,,ping
2026-08-02T21:29:29,acasa,down,100.0,,100.0,,,,1.0,,,,ping
2026-08-02T21:30:04,acasa,down,100.0,,100.0,,,,1.0,,,,ping
2026-08-02T21:30:40,acasa,v4only,0.0,17.0,100.0,,,,1.0,52.6,87.4,,ping
2026-08-02T21:39:11,alta (172.20.10.1),away,0.0,107.7,0.0,726.7,,,,,1909.7,,ping
";

    #[test]
    fn imports_net_watch_and_leaves_its_file_alone() {
        let dir = test_dir("import");
        let source = dir.join("old.csv");
        fs::write(&source, OLD).unwrap();
        let mut history = Recorder::new(&dir);
        let mut tracker = Tracker::open(dir.join("outages.json"));
        let done = import(&source, &dir, &mut history, &mut tracker).unwrap();
        assert_eq!(done, Imported { rows: 8, outages: 1 }, "one lost check is not an outage");
        let outage = tracker.list()[0];
        assert_eq!(outage.end.unwrap() - outage.start, 71_000);

        let rows = read_net_watch(OLD);
        let h = history.load(Range::Day, rows[0].at + 3_600_000);
        assert_eq!(h.speed.len(), 2);
        assert!(
            h.latency.iter().filter_map(|p| p.internet_ms).all(|ms| (15.0..20.0).contains(&ms)),
            "away is left out"
        );
        assert_eq!(fs::read_to_string(&source).unwrap(), OLD);
        assert!(!dir.join("import.json").exists());
        assert_eq!(import(&dir.join("none"), &dir, &mut history, &mut tracker), Err(Error::NothingToImport));
    }

    #[test]
    fn reads_the_newer_layout_too() {
        let text = "timestamp,retea,stare,ipv4_pierdere_%,ipv4_ms,ipv6_pierdere_%,ipv6_ms,ipv4_mbps,ipv6_mbps,router_ms,dns_router_ms,dns_public_ms,vpn,tip_test,hop2_ip,hop2_pierdere_%,hop2_ms,hop3_ip,hop3_pierdere_%,hop3_ms,unde_pica\n\
            2026-08-02T18:00:00,acasa,pierdere,33.0,16.0,0.0,17.0,,,1.0,61.4,94.8,da,ping,1.2.3.4,33.0,9.0,1.2.3.5,0.0,9.0,cablu/CMTS\n";
        let rows = read_net_watch(text);
        assert_eq!(
            (rows[0].state, rows[0].segment, rows[0].vpn),
            (MonitorState::Loss, Some(Segment::FirstHop), true)
        );
    }
}
