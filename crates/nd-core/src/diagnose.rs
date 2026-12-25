use std::{
    net::{IpAddr, Ipv4Addr},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    Error, dns, http,
    job::{Cancel, Worker},
    ping::{self, Attempt, Pace, Stats, tcp_attempt, tcp_present},
    sys::{self, Iface, IfaceKind, Route},
    types::*,
};

/// Offline is only what neither ping nor TCP can reach: many offices, hotels
/// and VPNs block ping.
pub fn online() -> bool {
    let pings = dns::PUBLIC_V4.map(|ip| Box::new(move || ping::once(ip).is_some()) as Attempt);
    ping::any(pings.into_iter().chain(dns::PUBLIC_V4.map(|ip| tcp_attempt(ip, 443))))
}

/// How long the quickest public server takes to open a connection, in ms.
fn tcp_round_trip() -> Option<f32> {
    ping::first(dns::PUBLIC_V4.map(|ip| move || ping::tcp(ip, 443, ping::TCP_TIMEOUT)))
}

/// Asking for the address of the router makes the system forget it first, and
/// what is sent meanwhile gets lost: our own pings, and the user's game. So it
/// is asked last, after everything we send at the start is out.
const BEFORE_ASKING_THE_WIRE: Duration = Duration::from_millis(2300);

/// A router that ignores ping still has a page, a DNS service, or at least an
/// address on the wire. `in_doubt` says whether the last one is still worth asking for.
pub fn router_present(route: Route, in_doubt: impl Fn() -> bool + Send + 'static) -> bool {
    let ip = IpAddr::V4(route.gateway);
    let found = Arc::new(AtomicBool::new(false));
    let noting = |attempt: Attempt| {
        let found = found.clone();
        Box::new(move || {
            let yes = attempt();
            found.fetch_or(yes, Relaxed);
            yes
        }) as Attempt
    };
    let wire = {
        let found = found.clone();
        Box::new(move || {
            thread::sleep(BEFORE_ASKING_THE_WIRE);
            !found.load(Relaxed) && in_doubt() && sys::router_on_wire(&route)
        }) as Attempt
    };
    let ping = noting(Box::new(move || ping::once(ip).is_some()));
    let pages = [80, 443, 53].map(|port| noting(tcp_present(ip, port)));
    ping::any([ping, wire].into_iter().chain(pages))
}

/// Answers at once when all is well, and is patient when it is not: every
/// question is asked in parallel, and only silence takes the full time.
pub fn quick(route: Option<Route>) -> QuickCheck {
    enum Said {
        Router(Option<f32>),
        Internet(Option<f32>),
        Tcp(Option<f32>),
        LoginPage(bool),
        RouterPresent(bool),
    }
    let (tx, rx) = mpsc::channel();
    let ask = |question: Box<dyn FnOnce() -> Said + Send>| {
        let tx = tx.clone();
        thread::spawn(move || {
            let _ = tx.send(question());
        });
    };
    if let Some(r) = route {
        ask(Box::new(move || Said::Router(ping::once(r.gateway.into()))));
    }
    for ip in dns::PUBLIC_V4 {
        ask(Box::new(move || Said::Internet(ping::once(ip))));
    }
    ask(Box::new(|| Said::Tcp(tcp_round_trip())));

    // Usually long enough for a good line. After that it is worth asking why.
    let started = Instant::now();
    let suspicious = Duration::from_millis(1200);
    let mut investigating = false;
    let mut router: Option<Option<f32>> = route.is_none().then_some(None);
    let (mut internet_ms, mut silent, mut tcp, mut login, mut present) = (None, 0, None, None, None);
    let mut enough = None;
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Said::Router(ms)) => router = Some(ms),
            Ok(Said::Internet(Some(ms))) => internet_ms = internet_ms.or(Some(ms)),
            Ok(Said::Internet(None)) => silent += 1,
            Ok(Said::Tcp(ms)) => tcp = Some(ms),
            Ok(Said::LoginPage(yes)) => login = Some(yes),
            Ok(Said::RouterPresent(yes)) => present = Some(yes),
            Err(_) => {}
        }
        if internet_ms.is_some() {
            // The router is closer; if it is not back by now, it ignores pings.
            let end = *enough.get_or_insert(Instant::now() + Duration::from_millis(300));
            if router.is_some() || Instant::now() > end {
                break;
            }
            continue;
        }
        if login == Some(true) {
            break;
        }
        let pings_done = silent == dns::PUBLIC_V4.len();
        if let Some(Some(ms)) = tcp {
            // Connections open, so the line is alive and a ping would be back by now.
            // A login page may be what opened them, so its answer is awaited too.
            let line = Duration::from_secs_f32(ms / 1000.0);
            let blocked = pings_done || started.elapsed() > suspicious.max(line * 6);
            let asked_long_enough = started.elapsed() > Duration::from_secs(3).max(line * 12);
            if blocked && (login.is_some() || asked_long_enough) {
                break;
            }
        }
        if let Some(route) = route
            && !investigating
            && started.elapsed() > suspicious
        {
            investigating = true;
            ask(Box::new(|| Said::LoginPage(http::behind_login_page())));
            ask(Box::new(move || Said::RouterPresent(router_present(route, || true))));
        }
        if pings_done
            && tcp == Some(None)
            && (route.is_none() || investigating && login.is_some() && present.is_some())
        {
            break;
        }
    }

    let router_ms = router.flatten();
    let online = internet_ms.is_some() || matches!(tcp, Some(Some(_)));
    let verdict = match internet_ms {
        _ if login == Some(true) => Verdict::LoginPage,
        Some(ms) if ms >= SLOW_MS => Verdict::HighLatency,
        Some(_) => Verdict::Good,
        None if online => Verdict::PingBlocked,
        None if route.is_none() => Verdict::NoNetwork,
        None if router_ms.is_some() || present == Some(true) => Verdict::NoInternet,
        None => Verdict::RouterSilent,
    };
    QuickCheck { at: now(), gateway: route.map(|r| r.gateway), router_ms, internet_ms, online, verdict }
}

const SLOW_MS: f32 = 100.0;

#[derive(Clone, Debug)]
struct Facts {
    connected: bool,
    online: bool,
    login_page: bool,
    dns_works: bool,
    /// Told apart from "does not answer ping".
    router_present: bool,
    router: Option<Stats>,
    /// One per public target, dead ones included.
    internet: Vec<Stats>,
}

/// One conclusion from all readings: the first broken link between this
/// computer and the internet, then the quality.
fn judge(f: &Facts) -> Verdict {
    // Such a network often blocks everything else, so this comes before "no internet".
    if f.connected && f.login_page {
        return Verdict::LoginPage;
    }
    if !f.online {
        return match (f.connected, f.router_present) {
            (false, _) => Verdict::NoNetwork,
            (true, true) => Verdict::NoInternet,
            (true, false) => Verdict::RouterSilent,
        };
    }
    if !f.dns_works {
        return Verdict::DnsDown;
    }
    // A server that is silent altogether says nothing about the line.
    let answering: Vec<_> = f.internet.iter().filter(|s| s.answered()).collect();
    if answering.is_empty() {
        return Verdict::PingBlocked;
    }
    let (sent, lost) = answering.iter().fold((0, 0), |(s, l), x| (s + x.sent, l + x.lost));
    let mut jitter: Vec<_> = answering.iter().map(|s| s.jitter_ms).collect();
    jitter.sort_by(f32::total_cmp);
    // One lost ping happens on any line.
    let unstable = (lost >= 2 && lost * 20 >= sent) || jitter[jitter.len() / 2] >= 30.0;
    if unstable {
        let shaky = |r: &Stats| r.answered() && (r.lost >= 2 || r.jitter_ms >= 20.0);
        return if f.router.as_ref().is_some_and(shaky) {
            Verdict::UnstableToRouter
        } else {
            Verdict::UnstableBeyondRouter
        };
    }
    let fastest = answering.iter().filter_map(|s| s.ms).fold(f32::INFINITY, f32::min);
    if fastest >= SLOW_MS { Verdict::HighLatency } else { Verdict::Good }
}

pub fn info(iface: Iface) -> InterfaceInfo {
    InterfaceInfo {
        name: iface.name,
        description: iface.description,
        mac: iface.mac.map(|m| m.to_string()),
        addresses: iface.addresses,
        gateways: iface.gateways,
        dns: iface.dns,
        dhcp: iface.dhcp,
    }
}

/// Work whose answer may turn out not to matter, so nobody has to wait for it.
fn later<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> mpsc::Receiver<T> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(work());
    });
    rx
}

/// Its answer, if it comes before `end` and before the user gives up.
fn answer<T>(rx: &mpsc::Receiver<T>, cancel: &Cancel, end: Instant) -> Option<T> {
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(v) => return Some(v),
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(mpsc::RecvTimeoutError::Timeout) if cancel.is_cancelled() || Instant::now() > end => {
                return None;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

/// Longer than any single question takes.
const LONGEST: Duration = Duration::from_secs(15);
const PINGS: u32 = 8;
const GAP: Duration = Duration::from_millis(250);

pub fn full(cx: &Worker<DiagnosisStep>, route: Option<Route>) -> Result<Diagnosis, Error> {
    let gateway = route.map(|r| r.gateway);
    let mut interfaces = sys::interfaces();
    // The one in use first.
    interfaces.sort_by_key(|i| route.is_none_or(|r| r.iface != i.index));
    let interfaces: Vec<_> = interfaces.into_iter().map(info).collect();
    cx.report(DiagnosisStep::IpConfig(interfaces.clone()));

    let mut targets = vec![
        (Target::Cloudflare, Some(dns::PUBLIC_V4[0])),
        (Target::Google, Some(dns::PUBLIC_V4[1])),
        (Target::Website, None),
    ];
    if let Some(g) = gateway {
        targets.insert(0, (Target::Router, Some(IpAddr::V4(g))));
    }

    let started = Instant::now();
    let pace = Arc::new(Pace::default());
    // Names cannot be looked up without a connection, so there is no point in waiting for them.
    let offline = AtomicBool::new(false);
    let give_up = || {
        // On a line that answers, servers that stay silent for this long are not just late.
        let late = pace.slowest().is_some_and(|s| started.elapsed() > dns::PATIENCE.max(s * 20));
        late || offline.load(Relaxed) || cx.cancel.is_cancelled()
    };
    let login = later(http::behind_login_page);
    let router = later({
        let pace = pace.clone();
        move || route.is_some_and(|r| router_present(r, move || pace.slowest().is_none()))
    });
    let tcp = later({
        let pace = pace.clone();
        move || {
            let ms = tcp_round_trip();
            // Pings say it better: a connection that had to ask twice looks slow.
            if let (Some(ms), None) = (ms, pace.slowest()) {
                pace.note(ms);
            }
            ms.is_some()
        }
    });
    let (readings, dns_works, online) = thread::scope(|s| {
        let dns_works = s.spawn(|| {
            let works = dns::works(&give_up);
            cx.report(DiagnosisStep::Dns { works });
            works
        });
        let threads: Vec<_> = targets
            .into_iter()
            .map(|(target, address)| {
                let (give_up, pace) = (&give_up, &pace);
                s.spawn(move || {
                    let address = address.or_else(|| dns::resolve("google.com", give_up));
                    let far = target != Target::Router;
                    let stats =
                        address.map_or(Stats::DEAD, |ip| ping::paced(ip, PINGS, GAP, &cx.cancel, pace, far));
                    let reading = Reading {
                        target,
                        address,
                        ms: stats.ms,
                        loss_pct: stats.loss_pct(),
                        jitter_ms: stats.jitter_ms,
                    };
                    cx.report(DiagnosisStep::Reading(reading));
                    (reading, stats)
                })
            })
            .collect();
        let mut readings: Vec<(Reading, Stats)> = Vec::new();
        let mut online = false;
        for (i, t) in threads.into_iter().enumerate() {
            // The website is last, and the only one that needs a name.
            if i + 1 == usize::from(gateway.is_some()) + 3 {
                let reached = readings.iter().any(|(r, _)| r.target != Target::Router && r.ms.is_some());
                online = reached || answer(&tcp, &cx.cancel, started + LONGEST).unwrap_or(false);
                offline.store(!online, Relaxed);
            }
            readings.extend(t.join().ok());
        }
        (readings, dns_works.join().unwrap_or(false), online)
    });
    // Usually there by now. A login page answers at once, or it could not show itself.
    let patience = match pace.slowest() {
        Some(s) if online => Duration::from_secs(3).max(s * 12).min(LONGEST),
        _ => LONGEST,
    };
    let login_page = answer(&login, &cx.cancel, started + patience).unwrap_or(false);
    // Being online settles it.
    let router_present = online || answer(&router, &cx.cancel, started + LONGEST).unwrap_or(false);
    cx.check()?;

    let of = |router: bool| {
        readings.iter().filter(move |(r, _)| (r.target == Target::Router) == router).map(|(_, s)| *s)
    };
    let internet: Vec<_> = of(false).collect();
    let verdict = judge(&Facts {
        connected: route.is_some(),
        online,
        login_page,
        dns_works,
        router_present,
        router: of(true).next(),
        internet,
    });
    Ok(Diagnosis {
        at: now(),
        gateway,
        readings: readings.into_iter().map(|(r, _)| r).collect(),
        dns_works,
        online,
        verdict,
        interfaces,
    })
}

/// Walks outwards and stops at the first broken link. `disabled` is a physical
/// adapter that is switched off, if there is one.
pub fn plan_repair(
    cx: &Worker<LinkCheck>,
    route: Option<Route>,
    disabled: impl FnOnce() -> Option<AdapterId>,
) -> Result<RepairPlan, Error> {
    let mut checks = Vec::new();
    let mut check = |link, state| {
        let c = LinkCheck { link, state };
        cx.report(c);
        checks.push(c);
        state == LinkState::Works
    };

    let result = 'walk: {
        let Some(route) = route else {
            let physical: Vec<_> = sys::interfaces()
                .into_iter()
                .filter(|i| matches!(i.kind, IfaceKind::Ethernet | IfaceKind::Wifi | IfaceKind::Other))
                .collect();
            let (state, action) = if physical.iter().any(Iface::only_self_assigned) {
                (LinkState::NoAddress, RepairAction::Tool(ToolId::RenewIp))
            } else if let Some(id) = disabled() {
                (LinkState::AdapterDisabled, RepairAction::EnableAdapter(id))
            } else {
                (LinkState::NotConnected, RepairAction::ConnectNetwork)
            };
            check(Link::Adapter, state);
            break 'walk (Verdict::NoNetwork, Some(action));
        };
        check(Link::Adapter, LinkState::Works);
        cx.check()?;

        if !check(
            Link::Router,
            if router_present(route, || true) { LinkState::Works } else { LinkState::Silent },
        ) {
            break 'walk (Verdict::RouterSilent, Some(RepairAction::Tool(ToolId::RestartAdapter)));
        }
        cx.check()?;

        let (login_page, online) = thread::scope(|s| {
            let login = s.spawn(http::behind_login_page);
            let online = online();
            (login.join().unwrap_or(false), online)
        });
        if login_page {
            check(Link::Internet, LinkState::LoginPage);
            break 'walk (Verdict::LoginPage, Some(RepairAction::OpenBrowser));
        }
        if !check(Link::Internet, if online { LinkState::Works } else { LinkState::NoInternet }) {
            break 'walk (Verdict::NoInternet, Some(RepairAction::OpenRouter));
        }
        cx.check()?;

        if !check(
            Link::Dns,
            if dns::works(&|| cx.cancel.is_cancelled()) { LinkState::Works } else { LinkState::NamesFail },
        ) {
            // Already on public servers: this network seems to block them, so go back to the router's.
            let public = sys::dns_servers().first().is_some_and(|s| is_public_resolver(*s));
            let tool = if public { ToolId::AutomaticDns } else { ToolId::PublicDns };
            break 'walk (Verdict::DnsDown, Some(RepairAction::Tool(tool)));
        }
        (Verdict::Good, None)
    };
    cx.check()?;

    for link in [Link::Adapter, Link::Router, Link::Internet, Link::Dns] {
        if !checks.iter().any(|c| c.link == link) {
            let c = LinkCheck { link, state: LinkState::Skipped };
            cx.report(c);
            checks.push(c);
        }
    }
    let (verdict, action) = result;
    Ok(RepairPlan { checks, verdict, action })
}

fn is_public_resolver(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => !(v4.is_private() || v4.is_loopback() || v4.is_link_local() || is_shared(v4)),
        IpAddr::V6(v6) => v6.segments()[0] & 0xe000 == 0x2000 && dns::PUBLIC_V6.contains(&ip),
    }
}

/// 100.64.0.0/10: the provider's side of a shared address, or Tailscale.
fn is_shared(v4: Ipv4Addr) -> bool {
    let [a, b, ..] = v4.octets();
    a == 100 && b & 0xc0 == 64
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: Stats = Stats { sent: 8, lost: 0, ms: Some(12.0), jitter_ms: 1.0 };

    fn facts() -> Facts {
        Facts {
            connected: true,
            online: true,
            login_page: false,
            dns_works: true,
            router_present: true,
            router: Some(GOOD),
            internet: vec![GOOD; 3],
        }
    }

    #[test]
    fn names_the_first_broken_link() {
        assert_eq!(judge(&facts()), Verdict::Good);
        let offline = Facts { online: false, dns_works: false, internet: vec![Stats::DEAD; 3], ..facts() };
        assert_eq!(judge(&offline), Verdict::NoInternet);
        assert_eq!(judge(&Facts { router_present: false, ..offline.clone() }), Verdict::RouterSilent);
        assert_eq!(judge(&Facts { connected: false, ..offline.clone() }), Verdict::NoNetwork);
        assert_eq!(judge(&Facts { login_page: true, ..offline }), Verdict::LoginPage);
        assert_eq!(judge(&Facts { dns_works: false, ..facts() }), Verdict::DnsDown);
    }

    #[test]
    fn blocked_ping_is_not_a_dead_connection() {
        let f = Facts { router: Some(Stats::DEAD), internet: vec![Stats::DEAD; 3], ..facts() };
        assert_eq!(judge(&f), Verdict::PingBlocked);
        // One silent server is not packet loss either.
        assert_eq!(judge(&Facts { internet: vec![GOOD, GOOD, Stats::DEAD], ..facts() }), Verdict::Good);
    }

    #[test]
    fn tells_which_side_of_the_router_is_unstable() {
        let lossy = Stats { lost: 2, ..GOOD };
        let once = Stats { lost: 1, ..GOOD };
        assert_eq!(judge(&Facts { internet: vec![once, GOOD, GOOD], ..facts() }), Verdict::Good);
        let far = Facts { internet: vec![lossy, once, GOOD], ..facts() };
        assert_eq!(judge(&far), Verdict::UnstableBeyondRouter);
        assert_eq!(judge(&Facts { router: Some(lossy), ..far.clone() }), Verdict::UnstableToRouter);
        // A router that ignores ping cannot be blamed for it.
        assert_eq!(judge(&Facts { router: Some(Stats::DEAD), ..far }), Verdict::UnstableBeyondRouter);
        let jumpy = Stats { jitter_ms: 45.0, ..GOOD };
        assert_eq!(judge(&Facts { internet: vec![jumpy; 3], ..facts() }), Verdict::UnstableBeyondRouter);
    }

    #[test]
    fn slow_but_steady() {
        let slow = Stats { ms: Some(180.0), ..GOOD };
        assert_eq!(judge(&Facts { internet: vec![slow; 3], ..facts() }), Verdict::HighLatency);
    }

    #[test]
    fn knows_when_public_dns_is_already_set() {
        for (ip, public) in [
            ("1.1.1.1", true),
            ("9.9.9.9", true),
            ("192.168.1.1", false),
            ("100.100.100.100", false),
            ("127.0.0.53", false),
        ] {
            assert_eq!(is_public_resolver(ip.parse().unwrap()), public, "{ip}");
        }
    }
}
