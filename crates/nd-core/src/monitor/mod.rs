//! The background monitor: one thread, asleep between checks.

mod classify;
mod outages;
mod records;

use std::{
    collections::VecDeque,
    net::{IpAddr, Ipv4Addr},
    sync::{Condvar, Mutex, MutexGuard, PoisonError, atomic::Ordering::Relaxed},
    thread,
    time::{Duration, Instant},
};

use classify::{Facts, Limits, classify, is_problem, where_lost};
use outages::Note;
pub use outages::Tracker;
pub use records::{Records, import, net_watch_log};

use crate::{
    Cancel, diagnose, dns,
    engine::Core,
    http,
    ping::{Stats, any, echoes, ping, tcp_attempt},
    store::Home,
    sys::{self, Echo, Route},
    types::*,
};

const SMALL_PROBE: u64 = 1_000_000;
// Under 10 MB: the server meters larger requests and then refuses them for an hour.
const LARGE_PROBE: u64 = 9_000_000;
/// Between speed probes while someone looks at the monitor.
const WATCHED: Duration = Duration::from_secs(60);
/// A problem has to show twice before it counts: one lost ping in three is already 33%.
const RECHECK: Duration = Duration::from_secs(5);
/// After waking up, or a change of network, things need a moment.
const SETTLE: Duration = Duration::from_secs(3);
const AFTER_SLEEP: Duration = Duration::from_secs(20);
/// Hops are only needed to explain losses; now and then they are looked up while all is well.
const HOPS_EVERY: Duration = Duration::from_secs(1800);
const SAVE_EVERY: Duration = Duration::from_secs(600);
/// Not the same one each time, or the router's cache would answer for it.
const NAMES: [&str; 4] = ["github.com", "wikipedia.org", "stackoverflow.com", "cloudflare.com"];

#[derive(Default)]
struct Requests {
    /// Of the monitor that runs now. Each start gets its own, so that a request
    /// to stop cannot be missed when a new start follows at once.
    run: Cancel,
    check_now: bool,
    network_changed: bool,
    settings_changed: bool,
    watched: bool,
}

/// How the rest of the engine wakes the monitor.
#[derive(Default)]
pub struct Control {
    requests: Mutex<Requests>,
    wake: Condvar,
}

enum Woken {
    Timer,
    Now,
    NetworkChanged,
    SettingsChanged,
    Stop,
}

impl Control {
    fn lock(&self) -> MutexGuard<'_, Requests> {
        self.requests.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ask(&self, change: impl FnOnce(&mut Requests)) {
        change(&mut self.lock());
        self.wake.notify_all();
    }

    pub fn stop(&self) {
        self.ask(|r| r.run.cancel());
    }

    /// Stops what still runs. Returns what tells the new monitor to stop.
    pub fn start(&self) -> Cancel {
        let run = Cancel::default();
        self.ask(|r| {
            r.run.cancel();
            *r = Requests { run: run.clone(), watched: r.watched, ..Requests::default() };
        });
        run
    }

    pub fn check_now(&self) {
        self.ask(|r| r.check_now = true);
    }

    pub fn network_changed(&self) {
        self.ask(|r| r.network_changed = true);
    }

    pub fn settings_changed(&self) {
        self.ask(|r| r.settings_changed = true);
    }

    pub fn watch(&self, watched: bool) {
        self.ask(|r| {
            r.watched = watched;
            // Someone just opened the screen; the timer may be set for much later.
            r.settings_changed |= watched;
        });
    }

    fn wait(&self, time: Duration, run: &Cancel) -> Woken {
        let end = Instant::now() + time;
        let mut r = self.lock();
        loop {
            if run.is_cancelled() {
                return Woken::Stop;
            }
            if std::mem::take(&mut r.check_now) {
                return Woken::Now;
            }
            if std::mem::take(&mut r.network_changed) {
                return Woken::NetworkChanged;
            }
            if std::mem::take(&mut r.settings_changed) {
                return Woken::SettingsChanged;
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Woken::Timer;
            }
            r = self.wake.wait_timeout(r, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

struct Monitor<'a> {
    core: &'a Core,
    cancel: Cancel,
    state: MonitorState,
    /// When a problem first showed, while it waits to be confirmed.
    suspected: Option<Millis>,
    was_home: bool,
    gateway: Option<Ipv4Addr>,
    names: usize,
    hops: Vec<Hop>,
    hops_at: Option<Instant>,
    speed: Option<MeasuredSpeed>,
    probed_at: Option<Instant>,
    /// Recent speeds over IPv4 and IPv6, to know what is normal here.
    recent: [VecDeque<f32>; 2],
    /// Bytes spent on probes, and the day they belong to.
    spent: (Millis, u64),
    saved_at: Instant,
}

pub fn run(core: &Core, cancel: Cancel) {
    let mut m = Monitor::new(core, cancel);
    let mut check_now = false;
    let mut pings = 3;
    loop {
        let settings = core.settings().monitor;
        let started = Instant::now();
        let suspected = m.check(&settings, pings, check_now);
        // A suspicion gets a closer look, with enough pings that one more loss does not decide.
        pings = if suspected { 10 } else { 3 };
        let watched = settings.speed_minutes > 0 && core.control.lock().watched;
        let usual = Duration::from_secs(settings.ping_seconds.into());
        let pause = match (suspected, watched) {
            (true, _) => RECHECK,
            (_, true) => usual.min(WATCHED),
            _ => usual,
        };

        let mut left = pause.saturating_sub(started.elapsed()).max(Duration::from_secs(1));
        check_now = loop {
            let before = now();
            match core.control.wait(left, &m.cancel) {
                Woken::Stop => {
                    m.finish();
                    return;
                }
                Woken::Now => break true,
                Woken::NetworkChanged => left = SETTLE,
                Woken::SettingsChanged => break false,
                // Woke far too late: the computer slept, and its network is not back yet.
                Woken::Timer if now() - before > left.as_millis() as Millis + 60_000 => left = AFTER_SLEEP,
                Woken::Timer => break false,
            }
        };
    }
}

impl<'a> Monitor<'a> {
    fn new(core: &'a Core, cancel: Cancel) -> Self {
        let today = LocalTime::new(now());
        let mut recent = [VecDeque::new(), VecDeque::new()];
        let points = core.history().speed_since(now() - 24 * 3_600_000);
        let of_today =
            |p: &&SpeedPoint| p.source != SpeedSource::Test && LocalTime::new(p.at).day == today.day;
        let spent = points.iter().filter(of_today).count() as u64 * SMALL_PROBE;
        for p in core.history().load(Range::Week, now()).speed {
            let stack = match p.source {
                SpeedSource::MonitorV4 => 0,
                SpeedSource::MonitorV6 => 1,
                SpeedSource::Test => continue,
            };
            push(&mut recent[stack], p.download_mbps);
        }
        Self {
            core,
            cancel,
            state: MonitorState::Pending,
            suspected: None,
            was_home: false,
            gateway: None,
            names: 0,
            hops: Vec::new(),
            hops_at: None,
            speed: None,
            probed_at: None,
            recent,
            spent: (Millis::from(today.day), spent),
            saved_at: Instant::now(),
        }
    }

    /// Whether this is the home network. The first real router seen becomes it.
    fn at_home(&mut self, route: Option<&Route>) -> bool {
        let Some(route) = route else {
            // Nothing is connected. That is an outage if the last network was home.
            return self.was_home;
        };
        let mac = sys::router_mac(route).map(|m| m.to_string());
        let home = self.core.private().home.clone();
        let is_home = match home {
            None if route.tunnel => false,
            None => {
                let home = Home { gateway: route.gateway, mac, has_dns: false };
                self.core.change_private(|p| p.home = Some(home)).ok();
                true
            }
            Some(Home { mac: Some(known), .. }) if mac.is_some() => mac.as_deref() == Some(&known),
            Some(home) => {
                let same = home.gateway == route.gateway;
                // It did not say its address at first. From now on it can be told from others.
                if same && home.mac.is_none() && mac.is_some() {
                    self.core.change_private(|p| p.home = Some(Home { mac, ..home })).ok();
                }
                same
            }
        };
        self.was_home = is_home;
        is_home
    }

    /// One round. Returns whether a problem showed that still has to be confirmed.
    fn check(&mut self, settings: &MonitorSettings, pings: u32, check_now: bool) -> bool {
        let at = now();
        let route = sys::default_route();
        let home = self.at_home(route.as_ref());
        let gateway = route.map(|r| r.gateway);
        if gateway != self.gateway {
            self.gateway = gateway;
            self.hops.clear();
            self.hops_at = None;
        }
        let interfaces = sys::interfaces();
        let iface = interfaces.iter().find(|i| route.is_some_and(|r| r.iface == i.index));
        let has_v6 = iface.is_some_and(sys::Iface::has_public_v6);
        drop(interfaces);

        let gap = Duration::from_millis(120);
        let cancel = &self.cancel;
        let (router, v4, v6) = thread::scope(|s| {
            let router = gateway.map(|g| s.spawn(move || ping(g.into(), 2, gap, cancel)));
            let v6 = has_v6.then(|| s.spawn(move || ping(dns::PUBLIC_V6[0], pings, gap, cancel)));
            let v4 = ping(dns::PUBLIC_V4[0], pings, gap, cancel);
            let dead = Stats::DEAD;
            (router.map_or(dead, |t| t.join().unwrap_or(dead)), v4, v6.map(|t| t.join().unwrap_or(dead)))
        });

        // Only asked when the cheap signs are missing.
        let v4_tcp =
            !v4.answered() && gateway.is_some() && any(dns::PUBLIC_V4.map(|ip| tcp_attempt(ip, 443)));
        let router_reachable =
            router.answered() || v4_tcp || route.is_some_and(|r| diagnose::router_present(r, || true));

        let partly_lost = |s: &Stats| s.lost > 0 && !(v4_tcp && !s.answered());
        let losing = partly_lost(&v4) || v6.as_ref().is_some_and(|s| s.answered() && s.lost > 0);
        if gateway.is_some() && (losing || self.hops_at.is_none_or(|t| t.elapsed() > HOPS_EVERY)) {
            self.measure_hops();
        }
        let hop_losses: Vec<_> = self.hops.iter().map(|h| (h.number, h.loss_pct)).collect();
        let internet_loss =
            if losing { v4.loss_pct().max(v6.map_or(0.0, |s| s.loss_pct() % 100.0)) } else { 0.0 };
        // A router that never answers ping cannot be told from one that lost it.
        let router_loss = (router.answered() || !router_reachable).then(|| router.loss_pct());
        let segment = if home { where_lost(router_loss, &hop_losses, internet_loss) } else { None };

        let name = NAMES[self.names % NAMES.len()];
        self.names += 1;
        let ask = |server: IpAddr| dns::ask(server, name, dns::PATIENCE);
        let (dns_router_ms, dns_public_ms) = thread::scope(|s| {
            let public = s.spawn(|| gateway.and_then(|_| ask(dns::PUBLIC_V4[0])));
            (gateway.filter(|_| home).and_then(|g| ask(g.into())), public.join().ok().flatten())
        });
        let mut router_has_dns = self.core.private().home.as_ref().is_some_and(|h| h.has_dns);
        if home && dns_router_ms.is_some() && !router_has_dns {
            router_has_dns = true;
            self.core.change_private(|p| p.home.iter_mut().for_each(|h| h.has_dns = true)).ok();
        }

        let online = v4.answered() || v4_tcp || v6.as_ref().is_some_and(Stats::answered);
        let probed = if online { self.probe_speed(settings, check_now, has_v6) } else { None };
        // Whatever was cut short looks like an outage.
        if self.cancel.is_cancelled() {
            return false;
        }

        // An old figure says nothing about a stack that just died.
        let known = |ms: Option<f32>, alive: bool| if probed.is_some() || alive { ms } else { None };
        let last = self.speed;
        let state = classify(&Facts {
            home,
            router_loss: router.loss_pct(),
            router_reachable,
            v4_loss: v4.loss_pct(),
            v4_tcp,
            v6_loss: v6.map(|s| s.loss_pct()),
            v4_mbps: known(last.and_then(|s| s.v4), v4.answered() || v4_tcp),
            v6_mbps: known(last.and_then(|s| s.v6), v6.as_ref().is_some_and(Stats::answered)),
            dns_router: dns_router_ms,
            router_has_dns,
            dns_public: dns_public_ms,
            slow_mbps: self.limits(0).slow.min(self.limits(1).slow),
        });

        let measured = probed.as_ref().map(|p| p.1);
        let sample = Sample {
            at,
            state,
            home,
            gateway,
            vpn: sys::vpn_active(),
            v4: StackReading { loss_pct: v4.loss_pct(), ms: v4.ms, mbps: measured.and_then(|m| m.v4) },
            v6: v6.map(|s| StackReading {
                loss_pct: s.loss_pct(),
                ms: s.ms,
                mbps: measured.and_then(|m| m.v6),
            }),
            router_loss_pct: router.loss_pct(),
            router_ms: router.ms,
            dns_router_ms,
            dns_public_ms,
            hops: self.hops.clone(),
            segment,
            probe: probed.map_or(ProbeKind::Ping, |p| p.0),
        };
        self.record(sample, settings)
    }

    /// Writes the result down and decides whether it changes the state.
    fn record(&mut self, sample: Sample, settings: &MonitorSettings) -> bool {
        let (at, state) = (sample.at, sample.state);
        self.core.records().add(&sample);
        if state != MonitorState::Away {
            let alive6 = sample.v6.filter(|s| s.loss_pct < 100.0);
            let loss = sample.v4.loss_pct.max(alive6.map_or(0.0, |s| s.loss_pct));
            let ms = sample.v4.ms.or(alive6.and_then(|s| s.ms));
            self.core.history().add_latency(at, sample.router_ms, ms, Some(loss));
        }

        let unconfirmed = is_problem(state) && !is_problem(self.state) && self.suspected.is_none();
        if unconfirmed {
            self.suspected = Some(at);
        } else {
            let since = self.suspected.take().filter(|_| is_problem(state)).unwrap_or(at);
            let note = Note { at, since, state, segment: sample.segment, vpn: sample.vpn };
            let news = self.core.tracker().note(note, Millis::from(settings.ping_seconds) * 1000);
            if news || self.saved_at.elapsed() > SAVE_EVERY {
                self.core.tracker().save();
                self.saved_at = Instant::now();
            }
            let from = std::mem::replace(&mut self.state, state);
            if from != state {
                self.core.status(|s| (s.state, s.since) = (state, Some(since)));
                let matters = is_problem(from) || is_problem(state);
                if settings.notify && from != MonitorState::Pending && matters {
                    self.core.send(Event::MonitorAlert { from, to: state, segment: sample.segment });
                }
            }
        }

        let warning = match self.core.records().locked_out() {
            Some(waiting) => Some(MonitorWarning::LogLocked { waiting }),
            None => self.over_limit(settings).then_some(MonitorWarning::DataLimit),
        };
        self.core.publish(|s| {
            s.sample = Some(sample);
            s.speed = self.speed;
            s.measuring = false;
            s.data_today_mb = self.spent.1 as f32 / 1e6;
            s.warning = warning;
        });
        unconfirmed
    }

    /// Hops 2 and 3 on the way out, found by letting packets run out of hops there.
    fn measure_hops(&mut self) {
        self.hops_at = Some(Instant::now());
        let cancel = &self.cancel;
        let found = thread::scope(|s| {
            [2, 3]
                .map(|n| {
                    (
                        n,
                        s.spawn(move || {
                            echoes(dns::PUBLIC_V4[0], Some(n), 2, Duration::from_millis(200), cancel)
                        }),
                    )
                })
                .map(|(n, t)| (n, t.join().unwrap_or_default()))
        });
        for (number, answers) in found {
            let times: Vec<_> = answers
                .iter()
                .filter_map(|e| if let Echo::Expired(ip, ms) = e { Some((*ip, *ms)) } else { None })
                .collect();
            let address =
                times.iter().find_map(|(ip, _)| if let IpAddr::V4(v4) = ip { Some(*v4) } else { None });
            let known = self.hops.iter().position(|h| h.number == number);
            // One that never answered has nothing to say when it stays silent.
            let Some(address) = address.or(known.map(|i| self.hops[i].address)) else { continue };
            let hop = Hop {
                number,
                address,
                loss_pct: 100.0 - 50.0 * times.len() as f32,
                ms: times.iter().map(|t| t.1).reduce(f32::min),
            };
            match known {
                Some(i) => self.hops[i] = hop,
                None => self.hops.push(hop),
            }
        }
    }

    fn limits(&mut self, stack: usize) -> Limits {
        Limits::learn(self.recent[stack].make_contiguous())
    }

    fn over_limit(&self, settings: &MonitorSettings) -> bool {
        settings.speed_minutes > 0
            && settings.daily_limit_mb > 0
            && self.spent.1 >= u64::from(settings.daily_limit_mb) * 1_000_000
    }

    fn probe_speed(
        &mut self,
        settings: &MonitorSettings,
        check_now: bool,
        v6: bool,
    ) -> Option<(ProbeKind, MeasuredSpeed)> {
        let day = Millis::from(LocalTime::new(now()).day);
        if self.spent.0 != day {
            self.spent = (day, 0);
        }
        let due = |every: Duration| self.probed_at.is_none_or(|t| t.elapsed() >= every);
        let watched = self.core.control.lock().watched;
        let wanted = check_now
            || settings.speed_minutes > 0
                && (watched && due(WATCHED)
                    || due(Duration::from_secs(u64::from(settings.speed_minutes) * 60)));
        // Next to the user's own test both figures would be wrong.
        if !wanted || self.over_limit(settings) && !check_now || self.core.speed_test_running.load(Relaxed) {
            return None;
        }
        self.core.publish(|s| s.measuring = true);
        self.probed_at = Some(Instant::now());

        let mut kind = ProbeKind::Small;
        let mut result = [None, None];
        for stack in [0, 1].into_iter().take(if v6 { 2 } else { 1 }) {
            let mut probe = |bytes| {
                let t = http::probe(stack == 1, bytes, &self.cancel);
                self.spent.1 += t.bytes;
                t
            };
            let small = probe(SMALL_PROBE);
            let mut mbps = small.mbps;
            let confirm = Limits::learn(self.recent[stack].make_contiguous()).confirm;
            if mbps.is_some_and(|m| m < confirm) {
                kind = ProbeKind::Confirmed;
                // On a line this slow the small one ran long enough to be sure.
                if small.time < http::PROBE_LIMIT / 2 {
                    mbps = probe(LARGE_PROBE).mbps.or(mbps);
                }
            }
            if let Some(m) = mbps {
                push(&mut self.recent[stack], m);
                let source = if stack == 0 { SpeedSource::MonitorV4 } else { SpeedSource::MonitorV6 };
                self.core.history().add_speed(SpeedPoint {
                    at: now(),
                    source,
                    download_mbps: m,
                    upload_mbps: None,
                });
            }
            result[stack] = mbps;
        }
        let measured = MeasuredSpeed { at: now(), v4: result[0], v6: result[1] };
        self.speed = Some(measured);
        Some((kind, measured))
    }

    fn finish(&mut self) {
        self.core.records().flush();
        self.core.history().flush();
        self.core.tracker().stop();
    }
}

fn push(recent: &mut VecDeque<f32>, mbps: f32) {
    if recent.len() == 200 {
        recent.pop_front();
    }
    recent.push_back(mbps);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn wakes_for_a_request_and_keeps_none_of_it() {
        let c = Arc::new(Control::default());
        let run = c.start();
        let other = c.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            other.check_now();
        });
        let started = Instant::now();
        assert!(matches!(c.wait(Duration::from_secs(30), &run), Woken::Now));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(matches!(c.wait(Duration::from_millis(5), &run), Woken::Timer));
        c.stop();
        assert!(matches!(c.wait(Duration::from_secs(30), &run), Woken::Stop));
    }

    #[test]
    fn off_and_on_again_at_once_leaves_one_monitor() {
        let c = Control::default();
        let old = c.start();
        c.stop();
        let new = c.start();
        assert!(matches!(c.wait(Duration::from_secs(30), &old), Woken::Stop));
        assert!(matches!(c.wait(Duration::from_millis(5), &new), Woken::Timer));
    }
}
