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
