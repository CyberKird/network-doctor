use std::{
    io::{self, Read},
    net::IpAddr,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};

use ureq::{Agent, SendBody};

use crate::{
    Error, dns,
    http::{self, SPEED_HOST, mbps},
    job::Worker,
    ping,
    types::{Grade, SpeedPhase, SpeedProgress, SpeedResult, now},
};

/// Per download request. The server refuses anything much above this.
const REQUEST: u64 = 50_000_000;
const UPLOAD_MAX: u64 = 10_000_000;
const STREAMS: usize = 3;
/// Counted from the first byte, so connecting does not eat into it.
const WINDOW: Duration = Duration::from_secs(6);
/// TCP starts slowly; the first stretch understates the line.
const WARMUP: Duration = Duration::from_millis(1200);
const FIRST_BYTE: Duration = Duration::from_secs(10);
const TICK: Duration = Duration::from_millis(100);
const IDLE_SAMPLES: u32 = 10;

/// Shared by the streams of one direction and the thread that watches them.
#[derive(Default)]
struct Meter {
    /// As it moves, for the display. Uploads count here when they are handed to
    /// the system, which can be ahead of the line.
    moving: AtomicU64,
    /// Completed for certain: received, or confirmed by the server.
    certain: AtomicU64,
    /// When `certain` last grew, in microseconds since `first`.
    certain_at: AtomicU64,
    first: OnceLock<Instant>,
    stop: AtomicBool,
    failure: Mutex<Option<Error>>,
}

impl Meter {
    fn add_certain(&self, bytes: u64) {
        let first = self.first.get_or_init(Instant::now);
        self.certain.fetch_add(bytes, Relaxed);
        self.certain_at.fetch_max(first.elapsed().as_micros() as u64, Relaxed);
    }

    fn fail(&self, error: Error) {
        self.failure.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert(error);
    }

    fn failure(&self) -> Option<Error> {
        *self.failure.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stopped(&self) -> bool {
        self.stop.load(Relaxed)
    }
}

fn download(agent: &Agent, meter: &Meter) -> Result<(), Error> {
    let mut buffer = vec![0; 64 * 1024];
    while !meter.stopped() {
        let response = agent
            .get(format!("{SPEED_HOST}/__down?bytes={REQUEST}"))
            .call()
            .map_err(|e| http::failure(&e))?;
        if response.status() != 200 {
            return Err(http::status_error(response.status().as_u16()));
        }
        let mut body = response.into_body().into_reader();
        while !meter.stopped() {
            match body.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
                    meter.moving.fetch_add(n as u64, Relaxed);
                    meter.add_certain(n as u64);
                }
                Err(_) => return Err(Error::ConnectionLost),
            }
        }
    }
    Ok(())
}

/// Zeros, counted on the way out.
struct Payload<'a> {
    left: u64,
    meter: &'a Meter,
}

impl Read for Payload<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.meter.stopped() {
            return Err(io::Error::other("stopped"));
        }
        let n = self.left.min(buffer.len() as u64) as usize;
        buffer[..n].fill(0);
        self.left -= n as u64;
        self.meter.moving.fetch_add(n as u64, Relaxed);
        self.meter.first.get_or_init(Instant::now);
        Ok(n)
    }
}

fn upload(agent: &Agent, meter: &Meter) -> Result<(), Error> {
    let mut size: u64 = 100_000;
    while !meter.stopped() {
        let started = Instant::now();
        let mut payload = Payload { left: size, meter };
        let sent = agent
            .post(format!("{SPEED_HOST}/__up"))
            .header("Content-Length", size.to_string())
            .header("Content-Type", "application/octet-stream")
            .send(SendBody::from_reader(&mut payload));
        match sent {
            Ok(r) if r.status() == 200 => meter.add_certain(size),
            Ok(r) => return Err(http::status_error(r.status().as_u16())),
            Err(_) if meter.stopped() => return Ok(()),
            Err(e) => return Err(http::failure(&e)),
        }
        // Aim for half a second each: long enough to fill the line, short
        // enough that what is unfinished at the end does not matter.
        let next = size as f64 * 0.5 / started.elapsed().as_secs_f64().max(0.01);
        size = (next as u64).clamp(size / 2, size * 4).clamp(50_000, UPLOAD_MAX);
    }
    Ok(())
}

/// The way round trips are measured through the whole test, so that the
/// numbers can be compared.
#[derive(Clone, Copy)]
enum RoundTrip {
    Ping(IpAddr),
    Tcp(IpAddr),
}

impl RoundTrip {
    fn choose() -> Option<Self> {
        let ip = dns::PUBLIC_V4[0];
        ping::once(ip)
            .map(|_| Self::Ping(ip))
            .or_else(|| ping::tcp(ip, 443, Duration::from_secs(2)).map(|_| Self::Tcp(ip)))
    }

    fn measure(self) -> Option<f32> {
        match self {
            Self::Ping(ip) => ping::once(ip),
            Self::Tcp(ip) => ping::tcp(ip, 443, Duration::from_millis(1500)),
        }
    }
}

fn median(mut v: Vec<f32>) -> Option<f32> {
    v.sort_by(f32::total_cmp);
    v.get(v.len() / 2).copied()
}

struct Direction {
    mbps: f32,
    ms: Option<f32>,
}

fn run(cx: &Worker<SpeedProgress>, phase: SpeedPhase, trip: Option<RoundTrip>) -> Result<Direction, Error> {
    let meter = Arc::new(Meter::default());
    let agent = http::agent(Duration::from_secs(60));
    // Not scoped: a stream stuck in a read must not hold up the result.
    let streams: Vec<_> = (0..STREAMS)
        .map(|_| {
            let (meter, agent) = (meter.clone(), agent.clone());
            thread::spawn(move || {
                let work = if phase == SpeedPhase::Upload { upload } else { download };
                if let Err(e) = work(&agent, &meter) {
                    meter.fail(e);
                }
            })
        })
        .collect();
    let trips = {
        let meter = meter.clone();
        thread::spawn(move || {
            let mut times = Vec::new();
            while let Some(trip) = trip.filter(|_| !meter.stopped()) {
                // Only once the line is full.
                if meter.first.get().is_some_and(|f| f.elapsed() > WARMUP) {
                    times.extend(trip.measure());
                }
                thread::sleep(Duration::from_millis(150));
            }
            median(times)
        })
    };

    let result = watch(cx, phase, &meter, || streams.iter().all(|s| s.is_finished()));
    meter.stop.store(true, Relaxed);
    // At most one round trip away.
    let ms = if result.is_ok() { trips.join().ok().flatten() } else { None };
    result.map(|mbps| Direction { mbps, ms })
}

fn watch(
    cx: &Worker<SpeedProgress>,
    phase: SpeedPhase,
    meter: &Meter,
    all_dead: impl Fn() -> bool,
) -> Result<f32, Error> {
    let started = Instant::now();
    let total_ms = WINDOW.as_millis() as u32;
    // Certain bytes, and when, at the end of the warm-up.
    let mut warm: Option<(u64, u64)> = None;
    let mut shown = (Instant::now(), 0);
    let mut smooth = 0.0;
    loop {
        cx.sleep(TICK)?;
        let elapsed = meter.first.get().map(Instant::elapsed);
        if all_dead() {
            // Before the window closed, so there is no steady rate to report.
            return Err(match meter.failure() {
                Some(e) if elapsed.is_none() => e,
                _ => Error::ConnectionLost,
            });
        }
        let Some(elapsed) = elapsed else {
            if started.elapsed() > FIRST_BYTE {
                return Err(meter.failure().unwrap_or(Error::NoAnswer));
            }
            cx.report(SpeedProgress { phase, mbps: 0.0, bytes: 0, elapsed_ms: 0, total_ms });
            continue;
        };
        let certain = (meter.certain.load(Relaxed), meter.certain_at.load(Relaxed));
        if warm.is_none() && elapsed >= WARMUP && certain.0 > 0 {
            warm = Some(certain);
        }

        let moving = meter.moving.load(Relaxed);
        let now = mbps(moving - shown.1, shown.0.elapsed());
        shown = (Instant::now(), moving);
        smooth = if smooth == 0.0 { now } else { smooth * 0.7 + now * 0.3 };
        let elapsed_ms = (elapsed.as_millis() as u32).min(total_ms);
        cx.report(SpeedProgress { phase, mbps: smooth, bytes: moving, elapsed_ms, total_ms });

        if elapsed >= WINDOW {
            return steady(warm.unwrap_or((0, 0)), certain).ok_or(Error::ConnectionLost);
        }
    }
}

/// The rate between two moments, each given as (bytes so far, microseconds).
fn steady(from: (u64, u64), to: (u64, u64)) -> Option<f32> {
    let (bytes, micros) = (to.0.checked_sub(from.0)?, to.1.checked_sub(from.1)?);
    (bytes > 0 && micros > 0).then(|| mbps(bytes, Duration::from_micros(micros)))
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

pub fn test(cx: &Worker<SpeedProgress>) -> Result<SpeedResult, Error> {
    let trip = RoundTrip::choose();
    let mut idle = Vec::new();
    for i in 0..IDLE_SAMPLES {
        let elapsed_ms = i * 100;
        let total_ms = IDLE_SAMPLES * 100;
        cx.report(SpeedProgress { phase: SpeedPhase::Latency, mbps: 0.0, bytes: 0, elapsed_ms, total_ms });
        idle.extend(trip.and_then(RoundTrip::measure));
        cx.sleep(TICK)?;
    }
    let idle_ms = median(idle);

    let down = run(cx, SpeedPhase::Download, trip)?;
    let up = match run(cx, SpeedPhase::Upload, trip) {
        Err(Error::Cancelled) => return Err(Error::Cancelled),
        // The download figure stands on its own.
        up => up.ok(),
    };
    let upload_ms = up.as_ref().and_then(|u| u.ms);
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_leaves_out_the_warm_up() {
        // 1 MB in the first 1.2 s, then 12.5 MB in one second: 100 Mb/s.
        assert_eq!(steady((1_000_000, 1_200_000), (13_500_000, 2_200_000)), Some(100.0));
        assert_eq!(steady((1, 1), (1, 1)), None);
    }

    #[test]
    fn grades() {
        for (ms, g) in
            [(0.0, Grade::APlus), (5.0, Grade::A), (38.0, Grade::B), (199.0, Grade::C), (900.0, Grade::F)]
        {
            assert_eq!(grade(ms), g);
        }
    }

    fn watched(prepare: impl FnOnce(&Meter), dead: bool) -> Result<f32, Error> {
        let meter = Arc::new(Meter::default());
        prepare(&meter);
        crate::job::block_on(crate::job::spawn("t", move |cx| {
            watch(cx, SpeedPhase::Download, &meter, || dead)
        }))
    }

    #[test]
    fn a_dead_connection_is_an_error_and_not_a_speed() {
        let refused = |m: &Meter| m.fail(Error::TooManyRequests);
        assert_eq!(watched(refused, true), Err(Error::TooManyRequests));
        let dropped = |m: &Meter| {
            m.add_certain(1_000_000);
            m.fail(Error::NoAnswer);
        };
        assert_eq!(watched(dropped, true), Err(Error::ConnectionLost));
    }

    #[test]
    fn nothing_arriving_after_the_warm_up_is_an_error() {
        assert_eq!(watched(|m| m.add_certain(1_000), false), Err(Error::ConnectionLost));
    }
}
