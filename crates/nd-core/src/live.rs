//! Runs the read-only checks on this computer and prints what they say.
//! `cargo test -p nd-core live -- --ignored --nocapture --test-threads 1`

use std::time::Instant;

use crate::{
    diagnose, dns,
    job::{Job, block_on, spawn},
    speed, sys,
};

fn show<T: std::fmt::Debug + Send + 'static, P: std::fmt::Debug + Send + 'static>(
    name: &str,
    job: Job<T, P>,
) {
    let started = Instant::now();
    let progress = job.progress();
    let result = block_on(job);
    println!("== {name}: {:?}", started.elapsed());
    let mut steps = Vec::new();
    while let Ok(p) = progress.recv_blocking() {
        steps.push(p);
    }
    println!("{} steps, last {:?}\n{result:#?}", steps.len(), steps.last());
}

#[test]
#[ignore = "uses the real network"]
fn live_checks() {
    show::<_, ()>("quick", spawn("t", |_| Ok(diagnose::quick(sys::default_route()))));
    show(
        "diagnose",
        spawn("t", |cx| diagnose::full(cx, sys::default_route()).map(|d| (d.verdict, d.readings))),
    );
    show("dns", spawn("t", dns::benchmark));
    show("wifi", spawn("t", |cx| sys::wifi(cx, false)));
    show("repair", spawn("t", |cx| diagnose::plan_repair(cx, sys::default_route(), || None)));
}

#[test]
#[ignore = "uses the real network, about 100 MB"]
fn live_speed() {
    show("speed", spawn("t", speed::test));
    let cancel = crate::Cancel::default();
    for v6 in [false, true] {
        let t = Instant::now();
        let r = crate::http::probe(v6, 1_000_000, &cancel);
        println!("probe v6={v6}: {:?} Mb/s, {} bytes in {:?}", r.mbps, r.bytes, t.elapsed());
    }
}

/// CPU time this process has used, user and system together.
#[cfg(windows)]
fn cpu_time() -> std::time::Duration {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetCurrentProcess, GetProcessTimes},
    };
    unsafe {
        let mut t: [FILETIME; 4] = std::mem::zeroed();
        let [a, b, kernel, user] = &mut t;
        GetProcessTimes(GetCurrentProcess(), a, b, kernel, user);
        let ticks = |f: &FILETIME| u64::from(f.dwHighDateTime) << 32 | u64::from(f.dwLowDateTime);
        std::time::Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
    }
}

/// What the monitor costs in the tray. ND_MINUTES sets how long to look.
#[cfg(windows)]
#[test]
#[ignore = "takes minutes, uses the real network"]
fn live_monitor() {
    use std::time::Duration;

    let dir = crate::test_dir("live-monitor");
    let engine = crate::Engine::start(crate::StartOptions { data_dir: Some(dir.to_path_buf()) });
    let events = engine.events();
    engine.update_settings(|s| s.monitor.enabled = true);
    std::thread::sleep(Duration::from_secs(25));
    while let Ok(e) = events.try_recv() {
        if let crate::Event::Monitor(s) = e {
            println!(
                "{:?} measuring={} speed={:?} spent={} MB",
                s.state, s.measuring, s.speed, s.data_today_mb
            );
            println!("  {:?}", s.sample);
        }
    }
    let minutes: u64 = std::env::var("ND_MINUTES").ok().and_then(|m| m.parse().ok()).unwrap_or(5);
    let before = cpu_time();
    std::thread::sleep(Duration::from_secs(minutes * 60));
    let used = cpu_time() - before;
    println!(
        "CPU in {minutes} min: {used:?} = {:.4}% of one core",
        used.as_secs_f64() / (minutes as f64 * 0.6)
    );
    engine.update_settings(|s| s.monitor.enabled = false);
    std::thread::sleep(Duration::from_secs(5));
    let before = cpu_time();
    std::thread::sleep(Duration::from_secs(60));
    println!("CPU in a minute with the monitor off: {:?}", cpu_time() - before);
    println!("history: {:?}", block_on(engine.history(crate::Range::Day)).unwrap().latency.last());
    println!("report: {:?}", block_on(engine.report(1)));
    println!(
        "export: {:?}",
        block_on(engine.export_log())
            .map(|p| std::fs::read_to_string(&p).inspect(|_| drop(std::fs::remove_file(&p))))
    );
    engine.shutdown();
    for f in std::fs::read_dir(&*dir).unwrap().flatten() {
        println!("{:?} {} bytes", f.file_name(), f.metadata().unwrap().len());
    }
}

/// Whether pings get lost on the line or in this program.
#[test]
#[ignore = "uses the real network"]
fn live_pings() {
    use std::{thread, time::Duration};
    let router = sys::default_route().map(|r| r.gateway.into());
    let targets: Vec<std::net::IpAddr> = router.into_iter().chain(dns::PUBLIC_V4).collect();
    for together in [false, true] {
        let mut lost = vec![Vec::new(); targets.len()];
        for round in 0..150 {
            let one = |ip| (sys::echo(ip, None, Duration::from_secs(2)), Instant::now());
            let answers: Vec<_> = if together {
                thread::scope(|s| {
                    let t: Vec<_> = targets.iter().map(|ip| s.spawn(move || one(*ip))).collect();
                    t.into_iter().map(|t| t.join().unwrap()).collect()
                })
            } else {
                targets.iter().map(|ip| one(*ip)).collect()
            };
            for (i, a) in answers.iter().enumerate() {
                if !matches!(a.0, sys::Echo::Reply(_)) {
                    lost[i].push(round);
                }
            }
            thread::sleep(Duration::from_millis(30));
        }
        println!("together={together}: lost rounds, router first: {lost:?}");
    }
    // As the diagnosis does it.
    let (pace, cancel) = (crate::ping::Pace::default(), crate::Cancel::default());
    for _ in 0..15 {
        let lost: Vec<_> = thread::scope(|s| {
            let (pace, cancel) = (&pace, &cancel);
            let ping = |ip| crate::ping::paced(ip, 8, Duration::from_millis(250), cancel, pace, true).lost;
            let t: Vec<_> = targets.iter().map(|ip| s.spawn(move || ping(*ip))).collect();
            t.into_iter().map(|t| t.join().unwrap()).collect()
        });
        println!("eight each: lost {lost:?}");
    }
}
