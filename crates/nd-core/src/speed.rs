//! The speed test. People run it when the connection is bad, so it has to give
//! an honest figure from 0.05 Mb/s to a gigabit: it starts with one stream and
//! small pieces, grows only as far as the line can take it, and keeps measuring
//! until the figure settles. Nothing but silence ends it early.

use std::{
    io::{self, Read},
    net::IpAddr,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use ureq::{Agent, SendBody};

use crate::{
    Error, dns,
    http::{self, mbps},
    job::Worker,
    ping,
    types::{Grade, SpeedPhase, SpeedProgress, SpeedResult, now},
};

/// Per download request. The server counts those from 10 MB up, and after one
/// test on a fast line it refuses them for an hour.
const REQUEST: u64 = 9_000_000;
/// The first upload. At 0.05 Mb/s it takes under three seconds.
const UPLOAD_MIN: u64 = 16_000;
const UPLOAD_MAX: u64 = 9_000_000;
/// One connection rarely fills a fast line, and several only get in each other's way on a slow one.
/// Above the first figure in Mb/s, the second is how many it takes. Six cover the
/// pauses between requests, which count when each is over in a tenth of a second.
const STREAMS: [(f32, usize); 2] = [(50.0, 6), (2.0, 3)];
/// TCP starts slowly; the first stretch understates the line.
const WARMUP: Duration = Duration::from_millis(1200);
/// Long enough for a fast line. Slower ones go on until the figure settles.
const SHORTEST: Duration = Duration::from_secs(6);
const LONGEST: Duration = Duration::from_secs(25);
/// Nothing at all for this long, and the line counts as dead rather than slow.
const SILENCE: Duration = Duration::from_secs(20);
/// Finding the server and shaking hands takes several round trips, each of them seconds on a bad line.
const FIRST_BYTE: Duration = Duration::from_secs(45);
const TICK: Duration = Duration::from_millis(100);
const IDLE_SAMPLES: u32 = 10;

/// Shared by the streams of one direction and the thread that watches them.
#[derive(Default)]
struct Meter {
    /// Received, or confirmed by the server.
    bytes: AtomicU64,
    /// When `bytes` last grew, in microseconds since `first`.
    grew_at: AtomicU64,
    first: OnceLock<Instant>,
    stop: AtomicBool,
    failure: Mutex<Option<Error>>,
}

impl Meter {
    fn begin(&self) -> Instant {
        *self.first.get_or_init(Instant::now)
    }

    fn add(&self, bytes: u64) {
        let at = self.begin().elapsed().as_micros() as u64;
        self.bytes.fetch_add(bytes, Relaxed);
        self.grew_at.fetch_max(at, Relaxed);
    }

    /// (bytes so far, microseconds since the first)
    fn read(&self) -> (u64, u64) {
        (self.bytes.load(Relaxed), self.grew_at.load(Relaxed))
    }

    fn fail(&self, error: Error) {
        *self.failure.lock().unwrap_or_else(PoisonError::into_inner) = Some(error);
    }

    fn failure(&self) -> Option<Error> {
        *self.failure.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stopped(&self) -> bool {
        self.stop.load(Relaxed)
    }
}

/// Repeats one request after another. A broken connection is normal on a bad
/// line and starts over; only a refusal by the server is final.
fn stream(meter: &Meter, mut request: impl FnMut() -> Result<(), Error>) {
    let mut failures = 0;
    while !meter.stopped() {
        let before = meter.read().0;
        match request() {
            Ok(()) => failures = 0,
            Err(_) if meter.stopped() => return,
            Err(e) => {
                failures = if meter.read().0 > before { 0 } else { failures + 1 };
                meter.fail(e);
                // Once something came through, a dropout of a few seconds is part of
                // a bad line. The one who watches ends it when the silence lasts.
                let hopeless = failures >= 4 && meter.read().0 == 0;
                if matches!(e, Error::TooManyRequests | Error::ServerError) || hopeless {
                    return;
                }
                thread::sleep(Duration::from_millis(500));
            }
        }
    }
}

fn download(agent: &Agent, server: &str, meter: &Meter, _index: usize) {
    let mut buffer = vec![0; 64 * 1024];
    stream(meter, || {
        let url = format!("{server}/__down?bytes={REQUEST}");
        let response = agent.get(url).call().map_err(|e| http::failure(&e))?;
        if response.status() != 200 {
            return Err(http::status_error(response.status().as_u16()));
        }
        let mut body = response.into_body().into_reader();
        while !meter.stopped() {
            match body.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => meter.add(n as u64),
                Err(_) => return Err(Error::ConnectionLost),
            }
        }
        Ok(())
    });
}

/// Zeros, until the test is over.
struct Payload<'a> {
    left: u64,
    meter: &'a Meter,
}

impl Read for Payload<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.meter.stopped() {
            return Err(io::Error::other("stopped"));
        }
        self.meter.begin();
        let n = self.left.min(buffer.len() as u64) as usize;
        buffer[..n].fill(0);
        self.left -= n as u64;
        Ok(n)
    }
}

/// Counts only what the server confirmed: the system takes megabytes off our
/// hands at once, whatever the line does.
fn upload(agent: &Agent, server: &str, meter: &Meter, index: usize) {
    // Different sizes, or the streams fall into step: they would all wait for
    // their confirmation at the same moment, with the line idle.
    let smallest = UPLOAD_MIN + UPLOAD_MIN * 3 / 4 * index as u64;
    let mut size = smallest;
    stream(meter, || {
        let started = Instant::now();
        let mut payload = Payload { left: size, meter };
        let response = agent
            .post(format!("{server}/__up"))
            .header("Content-Length", size.to_string())
            .header("Content-Type", "application/octet-stream")
            .send(SendBody::from_reader(&mut payload))
            .map_err(|e| http::failure(&e))?;
        if response.status() != 200 {
            return Err(http::status_error(response.status().as_u16()));
        }
        // Read to the end, so that the connection can be used again.
        let _ = response.into_body().read_to_vec();
        meter.add(size);
        // Aim for half a second each: long enough to fill the line, short
        // enough that what is unfinished at the end does not matter.
        let next = size as f64 * 0.5 / started.elapsed().as_secs_f64().max(0.01);
        size = (next as u64).clamp(size / 2, size * 4).clamp(smallest, UPLOAD_MAX);
        Ok(())
    });
}

/// The way round trips are measured through the whole test, so that the
/// numbers can be compared.
#[derive(Clone, Copy)]
enum RoundTrip {
    Ping(IpAddr),
    Tcp(IpAddr),
}

impl RoundTrip {
    /// Ping if it works, a TCP connection where ping is blocked.
    fn choose() -> Option<Self> {
        let ip = dns::PUBLIC_V4[0];
        let connects = {
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || tx.send(ping::tcp(ip, 443, ping::TCP_TIMEOUT)));
            rx
        };
        if ping::once(ip).is_some() {
            return Some(Self::Ping(ip));
        }
        connects.recv().ok().flatten().map(|_| Self::Tcp(ip))
    }

    fn measure(self) -> Option<f32> {
        match self {
            Self::Ping(ip) => ping::once(ip),
            Self::Tcp(ip) => ping::tcp(ip, 443, ping::TCP_TIMEOUT),
        }
    }
}

fn median(mut v: Vec<f32>) -> Option<f32> {
    v.sort_by(f32::total_cmp);
    v.get(v.len() / 2).copied()
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Direction {
    mbps: f32,
    ms: Option<f32>,
    /// The line died, or the user had enough, before the figure had settled.
    interrupted: bool,
}

fn run(
    cx: &Worker<SpeedProgress>,
    phase: SpeedPhase,
    server: &str,
    trip: Option<RoundTrip>,
) -> Result<Direction, Error> {
    let meter = Arc::new(Meter::default());
    let agent = http::patient_agent();
    let mut streams = Vec::new();
    // Not scoped: a stream stuck in a read must not hold up the result.
    let mut open = |count: usize| {
        while streams.len() < count {
            let (meter, agent, server) = (meter.clone(), agent.clone(), server.to_owned());
            let index = streams.len();
            let work = if phase == SpeedPhase::Upload { upload } else { download };
            streams.push(thread::spawn(move || work(&agent, &server, &meter, index)));
        }
        streams.iter().all(thread::JoinHandle::is_finished)
    };
    let (send_ms, all_ms) = mpsc::channel();
    if let Some(trip) = trip {
        let meter = meter.clone();
        thread::spawn(move || {
            // Side by side: a full line loses some, and each of those takes seconds
            // to be sure of. One after another, the first would cost all the rest.
            let waiting = Arc::new(());
            while !meter.stopped() {
                // Only once the line is full.
                let full = meter.first.get().is_some_and(|f| f.elapsed() > WARMUP);
                if full && Arc::strong_count(&waiting) <= 8 {
                    let (send_ms, waiting) = (send_ms.clone(), waiting.clone());
                    thread::spawn(move || {
                        let _ = trip.measure().map(|ms| send_ms.send(ms));
                        drop(waiting);
                    });
                }
                thread::sleep(Duration::from_millis(300));
            }
        });
    }

    let result = watch(cx, phase, &meter, &mut open);
    meter.stop.store(true, Relaxed);
    result.map(|(mbps, interrupted)| Direction { mbps, ms: median(all_ms.try_iter().collect()), interrupted })
}

/// Follows the meter until the figure has settled. `open` brings the number of
/// streams up to the given one and tells whether all of them have given up.
fn watch(
    cx: &Worker<SpeedProgress>,
    phase: SpeedPhase,
    meter: &Meter,
    open: &mut dyn FnMut(usize) -> bool,
) -> Result<(f32, bool), Error> {
    let started = Instant::now();
    // A piece that is uploaded has to be confirmed, which takes a round trip. A
    // second one uses the line meanwhile, or a slow line would look slower still.
    let first = if phase == SpeedPhase::Upload { 2 } else { 1 };
    let mut streams = first;
    let mut warmup = WARMUP;
    let mut shortest = SHORTEST;
    let mut warm: Option<(u64, u64)> = None;
    let mut settling = Settling::default();
    let mut smooth: Option<f32> = None;
    let mut shown = (0, 0);
    // An upload grows in whole pieces. Between two of them the figure stands
    // still, which does not mean that it has settled.
    let mut arrivals = 0;
    loop {
        let gave_up = open(streams);
        let cancelled = cx.sleep(TICK).is_err();
        let total = meter.read();
        let Some(elapsed) = meter.first.get().map(Instant::elapsed) else {
            if cancelled {
                return Err(Error::Cancelled);
            }
            if gave_up || started.elapsed() > FIRST_BYTE {
                return Err(meter.failure().unwrap_or(Error::NoAnswer));
            }
            let total_ms = shortest.as_millis() as u32;
            cx.report(SpeedProgress { phase, mbps: 0.0, bytes: 0, elapsed_ms: 0, total_ms });
            continue;
        };

        // Whatever has been measured is worth more than nothing.
        let figure = steady(warm, total);
        let silent = elapsed.saturating_sub(Duration::from_micros(total.1)) > SILENCE;
        if cancelled || gave_up || silent {
            let why = if cancelled { Error::Cancelled } else { meter.failure().unwrap_or(Error::NoAnswer) };
            return figure.map(|f| (f, true)).ok_or(why);
        }

        if warm.is_none() && elapsed >= warmup && total.0 > 0 {
            warm = Some(total);
        }
        let wanted = STREAMS.iter().find(|s| figure.is_some_and(|f| f > s.0)).map_or(first, |s| s.1);
        if wanted > streams && elapsed < SHORTEST {
            streams = wanted;
            // The new ones need their own run-up.
            warmup = warmup.max(elapsed + Duration::from_millis(800));
            shortest = shortest.max(elapsed + Duration::from_secs(5));
            warm = None;
        }

        if total.1 > shown.1 {
            let now = mbps(total.0 - shown.0, Duration::from_micros(total.1 - shown.1));
            smooth = Some(smooth.map_or(now, |s| s * 0.7 + now * 0.3));
            shown = total;
            arrivals += 1;
        }
        // A slow line gets the time it needs, and the bar should not claim otherwise.
        let end = if elapsed < shortest { shortest } else { (elapsed + Duration::from_secs(2)).min(LONGEST) };
        cx.report(SpeedProgress {
            phase,
            mbps: smooth.unwrap_or(0.0),
            bytes: total.0,
            elapsed_ms: elapsed.as_millis() as u32,
            total_ms: end.as_millis() as u32,
        });

        if let Some(f) = figure
            && (elapsed >= LONGEST || settling.done(elapsed, f) && arrivals >= 10 && elapsed >= shortest)
        {
            return Ok((f, false));
        }
    }
}

/// Mb/s from the end of the warm-up on, or from the start if nothing came since.
fn steady(warm: Option<(u64, u64)>, total: (u64, u64)) -> Option<f32> {
    let rate = |from: (u64, u64)| {
        let (bytes, micros) = (total.0.checked_sub(from.0)?, total.1.checked_sub(from.1)?);
        (bytes > 0 && micros > 0).then(|| mbps(bytes, Duration::from_micros(micros)))
    };
    warm.and_then(rate).or_else(|| rate((0, 0)))
}

/// Tells when the figure stopped moving: within 5% over three seconds.
#[derive(Default)]
struct Settling {
    second: u64,
    last: Vec<f32>,
}

impl Settling {
    fn done(&mut self, elapsed: Duration, figure: f32) -> bool {
        if elapsed.as_secs() > self.second {
            self.second = elapsed.as_secs();
            self.last.push(figure);
        }
        let recent = &self.last[self.last.len().saturating_sub(4)..];
        let (low, high) = recent.iter().fold((f32::MAX, 0f32), |(l, h), v| (l.min(*v), h.max(*v)));
        // A fast line moves so much in a second that its figure is good as it is.
        recent.len() == 4 && high - low <= high * 0.05 || figure > 20.0
    }
}

/// The usual scale for delay under load.
fn grade(extra_ms: f32) -> Grade {
    match extra_ms {
        x if x < 5.0 => Grade::APlus,
        x if x < 30.0 => Grade::A,
        x if x < 60.0 => Grade::B,
        x if x < 200.0 => Grade::C,
        x if x < 400.0 => Grade::D,
        _ => Grade::F,
    }
}

/// Runs something that takes seconds on a bad line, but lets go of it as soon
/// as the user wants to stop.
fn unless_cancelled<T: Send + 'static>(
    cx: &Worker<SpeedProgress>,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<Option<T>, Error> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || tx.send(work()));
    loop {
        cx.check()?;
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(v) => return Ok(Some(v)),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(None),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

pub fn test(cx: &Worker<SpeedProgress>) -> Result<SpeedResult, Error> {
    let trip = unless_cancelled(cx, RoundTrip::choose)?.flatten();
    if trip.is_none() && !unless_cancelled(cx, crate::diagnose::online)?.unwrap_or(false) {
        return Err(Error::Offline);
    }
    test_against(cx, http::SPEED_SERVER, trip).map_err(|e| match e {
        // "Slow" and "gone" are different answers.
        Error::NoAnswer | Error::ConnectionLost if !crate::diagnose::online() => Error::Offline,
        e => e,
    })
}

fn test_against(
    cx: &Worker<SpeedProgress>,
    server: &str,
    trip: Option<RoundTrip>,
) -> Result<SpeedResult, Error> {
    let started = Instant::now();
    let mut idle = Vec::new();
    for i in 0..trip.map_or(0, |_| IDLE_SAMPLES) {
        let total_ms = IDLE_SAMPLES * 100;
        cx.report(SpeedProgress {
            phase: SpeedPhase::Latency,
            mbps: 0.0,
            bytes: 0,
            elapsed_ms: i * 100,
            total_ms,
        });
        idle.extend(unless_cancelled(cx, move || trip.and_then(RoundTrip::measure))?.flatten());
        cx.sleep(TICK)?;
        // On a very slow line, or one that loses most of them, a few have to do.
        if started.elapsed() > Duration::from_secs(6) {
            break;
        }
    }
    let idle_ms = median(idle);

    let down = run(cx, SpeedPhase::Download, server, trip)?;
    // Stopping or losing the line now does not take the download figure away.
    let up = if cx.cancel.is_cancelled() { None } else { run(cx, SpeedPhase::Upload, server, trip).ok() };
    let upload_ms = up.and_then(|u| u.ms);
    let loaded = down.ms.into_iter().chain(upload_ms).reduce(f32::max);
    let bufferbloat_ms = loaded.zip(idle_ms).map(|(l, i)| (l - i).max(0.0));
    Ok(SpeedResult {
        at: now(),
        download_mbps: down.mbps,
        upload_mbps: up.map(|u| u.mbps),
        idle_ms,
        download_ms: down.ms,
        upload_ms,
        bufferbloat_ms,
        grade: bufferbloat_ms.map(grade),
        interrupted: down.interrupted || up.is_none_or(|u| u.interrupted),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        job::{block_on, spawn},
        slow_server::{Line, SlowServer},
    };

    #[test]
    fn rate_leaves_out_the_warm_up() {
        // 1 MB in the first 1.2 s, then 12.5 MB in one second: 100 Mb/s.
        assert_eq!(steady(Some((1_000_000, 1_200_000)), (13_500_000, 2_200_000)), Some(100.0));
        assert_eq!(steady(Some((1_000_000, 1_000_000)), (1_000_000, 1_000_000)), Some(8.0), "nothing since");
        assert_eq!(steady(None, (0, 0)), None);
    }

    #[test]
    fn grades() {
        for (ms, g) in
            [(0.0, Grade::APlus), (5.0, Grade::A), (38.0, Grade::B), (199.0, Grade::C), (900.0, Grade::F)]
        {
            assert_eq!(grade(ms), g);
        }
    }

    fn measure(line: Line) -> (Result<SpeedResult, Error>, Duration) {
        let server = SlowServer::start(line);
        let started = Instant::now();
        let url = server.url();
        let result = block_on(spawn("t", move |cx| test_against(cx, &url, None)));
        (result, started.elapsed())
    }

    fn close(measured: f32, real: f32, tolerance: f32) -> bool {
        (measured - real).abs() <= real * tolerance
    }

    #[test]
    fn a_dropout_in_the_middle_does_not_end_the_test() {
        let meter = Meter::default();
        let mut calls = 0;
        stream(&meter, || {
            calls += 1;
            match calls {
                1 => meter.add(1000),
                2..=6 => return Err(Error::NoAnswer),
                _ => meter.stop.store(true, Relaxed),
            }
            Ok(())
        });
        assert_eq!(calls, 7);
    }

    /// Prints the figures of the report.
    #[test]
    fn is_right_from_a_twentieth_of_a_megabit_to_a_hundred() {
        thread::scope(|s| {
            for mbps in [0.05, 0.1, 1.0, 100.0] {
                s.spawn(move || {
                    // The slower the line, the longer its round trips.
                    let delay = Duration::from_millis(if mbps < 1.0 { 600 } else { 20 });
                    let (r, took) = measure(Line { mbps, delay, ..Line::default() });
                    let r = r.unwrap();
                    let up = r.upload_mbps.unwrap();
                    println!(
                        "set {mbps} Mb/s: down {:.3}, up {up:.3}, in {:.0} s",
                        r.download_mbps,
                        took.as_secs_f32()
                    );
                    assert!(close(r.download_mbps, mbps, 0.12), "down {} for {mbps}", r.download_mbps);
                    assert!(close(up, mbps, 0.15), "up {up} for {mbps}");
                    assert!(!r.interrupted);
                });
            }
        });
    }

    #[test]
    fn survives_pauses_and_broken_connections() {
        let line = Line {
            mbps: 0.5,
            delay: Duration::from_millis(300),
            pause: Some((Duration::from_secs(3), Duration::from_secs(2))),
            drop_after: Some(120_000),
        };
        let (r, took) = measure(line);
        let r = r.unwrap();
        println!(
            "0.5 Mb/s, silent 2 s of every 5, cut every 120 kB: down {:.3}, up {:?}, in {took:.0?}",
            r.download_mbps, r.upload_mbps
        );
        // Three fifths of the time is what is left of it.
        assert!((0.15..=0.5).contains(&r.download_mbps), "{}", r.download_mbps);
        assert!(r.upload_mbps.is_some_and(|u| (0.05..=0.5).contains(&u)));
    }

    #[test]
    fn stopping_keeps_what_was_measured() {
        let server = SlowServer::start(Line { mbps: 5.0, ..Line::default() });
        let url = server.url();
        let job = spawn("t", move |cx| test_against(cx, &url, None));
        let (progress, stop) = (job.progress(), job.canceller());
        while let Ok(p) = progress.recv_blocking() {
            if p.elapsed_ms > 2_500 {
                stop.cancel();
                break;
            }
        }
        let r = block_on(job).unwrap();
        assert!(r.interrupted && r.upload_mbps.is_none());
        assert!(close(r.download_mbps, 5.0, 0.25), "{}", r.download_mbps);
    }

    #[test]
    fn a_line_that_dies_keeps_its_figure_too() {
        let meter = Meter::default();
        meter.add(1);
        thread::sleep(Duration::from_millis(100));
        meter.add(125_000);
        meter.fail(Error::ConnectionLost);
        let r = block_on(spawn("t", move |cx| watch(cx, SpeedPhase::Download, &meter, &mut |_| true)));
        let (mbps, interrupted) = r.unwrap();
        assert!(interrupted && close(mbps, 10.0, 0.2), "{mbps}");
    }

    #[test]
    fn a_refusal_and_a_dead_server_are_errors() {
        let refused = Meter::default();
        refused.fail(Error::TooManyRequests);
        let r = block_on(spawn("t", move |cx| watch(cx, SpeedPhase::Download, &refused, &mut |_| true)));
        assert_eq!(r, Err(Error::TooManyRequests));

        // Nobody listens on this port any more.
        let url = SlowServer::start(Line::default()).url();
        let r = block_on(spawn("t", move |cx| test_against(cx, &url, None)));
        assert!(matches!(r, Err(Error::NoAnswer | Error::ConnectionLost)), "{r:?}");
    }
}
