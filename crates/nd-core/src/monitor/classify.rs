use crate::types::{MonitorState, Segment};

/// Calls and games fall apart from here on, whatever the speed test says: TCP
/// sends lost packets again and hides the hole.
const LOSS_LIMIT: f32 = 20.0;
/// Slower than this, a DNS server is as good as dead.
const DNS_LIMIT_MS: f32 = 2000.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Facts {
    pub home: bool,
    pub router_loss: f32,
    /// By ping, a TCP connection, or its address on the wire.
    pub router_reachable: bool,
    pub v4_loss: f32,
    /// IPv4 works although ping does not. Only checked when all pings are lost.
    pub v4_tcp: bool,
    /// None when the connection has no IPv6.
    pub v6_loss: Option<f32>,
    pub v4_mbps: Option<f32>,
    pub v6_mbps: Option<f32>,
    /// None when it did not answer.
    pub dns_router: Option<f32>,
    /// Many routers never answer DNS; those cannot be blamed for it.
    pub router_has_dns: bool,
    pub dns_public: Option<f32>,
    /// Below this the line counts as slow.
    pub slow_mbps: f32,
}

pub fn classify(f: &Facts) -> MonitorState {
    use MonitorState::*;
    if !f.home {
        return Away;
    }
    let dead4 = f.v4_loss >= 100.0 && !f.v4_tcp;
    let dead6 = f.v6_loss.is_none_or(|l| l >= 100.0) && f.v6_mbps.is_none();
    if dead4 && dead6 {
        return if f.router_reachable { Down } else { Lan };
    }

    // Only when traffic flows. Otherwise DNS is a victim of the outage, not its cause.
    // On an overloaded line every answer is late; the router is only to blame when it is much worse.
    if f.router_has_dns
        && let Some(public) = f.dns_public.filter(|ms| *ms <= DNS_LIMIT_MS)
        && f.dns_router.is_none_or(|ms| ms > DNS_LIMIT_MS.max(public * 3.0))
    {
        return Dns;
    }

    let slow = |mbps: Option<f32>| mbps.is_some_and(|m| m < f.slow_mbps);
    if dead4 {
        // "Only IPv6 works" is wrong when that crawls too: then the whole line is at fault.
        return if slow(f.v6_mbps) { Slow } else { V6only };
    }
    // All pings lost while traffic flows means ping is blocked, not that packets are lost.
    let partial = |loss: f32| (LOSS_LIMIT..100.0).contains(&loss);
    if partial(f.v4_loss) || f.v6_loss.is_some_and(partial) {
        return Loss;
    }
    match (slow(f.v4_mbps), f.v6_mbps) {
        (true, Some(v6)) if v6 >= f.slow_mbps => Dslite,
        (true, _) => Slow,
        _ if f.v6_loss.is_some() && dead6 => V4only,
        _ => Ok,
    }
}

pub fn is_problem(state: MonitorState) -> bool {
    !matches!(state, MonitorState::Pending | MonitorState::Ok | MonitorState::V4only | MonitorState::Away)
}

/// For naming an outage that went through several states.
pub fn badness(state: MonitorState) -> u8 {
    use MonitorState::*;
    match state {
        Lan => 7,
        Down => 6,
        V6only => 5,
        Loss => 4,
        Dslite => 3,
        Dns => 2,
        Slow => 1,
        Pending | Ok | V4only | Away => 0,
    }
}

/// The first segment where packets disappear. Routers on the way ignore pings
/// to themselves when they are busy, so a hop counts only when packets to the
/// internet get lost as well. `hops` holds (number, loss), the router excluded.
pub fn where_lost(router_loss: Option<f32>, hops: &[(u8, f32)], internet_loss: f32) -> Option<Segment> {
    if internet_loss <= 0.0 {
        return None;
    }
    if router_loss.is_some_and(|l| l > 0.0) {
        return Some(Segment::Lan);
    }
    Some(match hops.iter().find(|(_, loss)| *loss > 0.0) {
        Some((2, _)) => Segment::FirstHop,
        Some(_) => Segment::Provider,
        None => Segment::BeyondProvider,
    })
}

/// What counts as slow depends on the line: 6 Mb/s is a disaster on fibre and
/// normal on an old phone line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub slow: f32,
    /// A small probe below this gets checked with a large one. TCP has no time
    /// to speed up in a small one, so it understates fast lines.
    pub confirm: f32,
}

impl Limits {
    pub const DEFAULT: Self = Self { slow: 8.0, confirm: 20.0 };

    /// From the recent measurements of one stack, once there are a few.
    pub fn learn(recent: &[f32]) -> Self {
        if recent.len() < 5 {
            return Self::DEFAULT;
        }
        let mut sorted = recent.to_vec();
        sorted.sort_by(f32::total_cmp);
        // The good side of normal, so that a bad week does not become the norm.
        let typical = sorted[(sorted.len() * 3 / 4).min(sorted.len() - 1)];
        Self {
            slow: Self::DEFAULT.slow.min(typical * 0.25),
            confirm: Self::DEFAULT.confirm.min(typical * 0.5),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cases Net Watch was checked with: home, router loss, v4 loss, v6
    /// loss, v4 speed, v6 speed, router DNS, public DNS.
    #[allow(clippy::too_many_arguments)]
    fn facts(home: bool, gw: f32, v4: f32, v6: f32, s4: f32, s6: f32, dns_r: f32, dns_p: f32) -> Facts {
        let some = |v: f32| (v >= 0.0).then_some(v);
        Facts {
            home,
            router_loss: gw,
            router_reachable: gw < 100.0,
            v4_loss: v4,
            v4_tcp: false,
            v6_loss: Some(v6),
            v4_mbps: some(s4),
            v6_mbps: some(s6),
            dns_router: some(dns_r),
            router_has_dns: true,
            dns_public: some(dns_p),
            slow_mbps: 8.0,
        }
    }

    #[test]
    fn agrees_with_net_watch() {
        use MonitorState::*;
        const NO: f32 = -1.0;
        for (f, expected) in [
            (facts(false, 0.0, 0.0, 0.0, 400.0, 500.0, NO, 90.0), Away),
            (facts(false, 0.0, 66.7, 0.0, NO, NO, NO, 140.0), Away),
            (facts(true, 0.0, 100.0, 100.0, NO, NO, NO, NO), Down),
            (facts(true, 0.0, 0.0, 0.0, 400.0, 500.0, 80.0, 90.0), Ok),
            (facts(true, 0.0, 0.0, 0.0, 1.2, 480.0, 80.0, 90.0), Dslite),
            (facts(true, 0.0, 0.0, 0.0, 1.2, 0.9, 80.0, 90.0), Slow),
            (facts(true, 0.0, 0.0, 0.0, 400.0, 500.0, NO, 90.0), Dns),
            (facts(true, 0.0, 0.0, 0.0, 400.0, 500.0, NO, NO), Ok),
            (facts(true, 0.0, 100.0, 0.0, NO, 400.0, 80.0, 90.0), V6only),
            (facts(true, 0.0, 100.0, 66.7, 0.1, 0.1, 4101.1, 2175.6), Slow),
            (facts(true, 0.0, 0.0, 100.0, 400.0, NO, 80.0, 90.0), V4only),
            (facts(true, 0.0, 66.7, 33.3, 400.0, 400.0, 80.0, 140.0), Loss),
        ] {
            assert_eq!(classify(&f), expected, "{f:?}");
        }
    }

    #[test]
    fn a_router_that_ignores_ping_is_not_an_outage() {
        let f = facts(true, 100.0, 0.0, 0.0, 400.0, 500.0, 80.0, 90.0);
        assert_eq!(classify(&f), MonitorState::Ok);
        let offline = facts(true, 100.0, 100.0, 100.0, -1.0, -1.0, -1.0, -1.0);
        assert_eq!(classify(&offline), MonitorState::Lan);
        assert_eq!(classify(&Facts { router_reachable: true, ..offline }), MonitorState::Down);
    }

    #[test]
    fn blocked_ping_is_not_an_outage() {
        let f = facts(true, 0.0, 100.0, 100.0, 300.0, -1.0, 80.0, 90.0);
        assert_eq!(classify(&Facts { v4_tcp: true, v6_loss: None, ..f }), MonitorState::Ok);
        assert_eq!(
            classify(&Facts { v4_tcp: true, v6_loss: None, v4_mbps: Some(1.0), ..f }),
            MonitorState::Slow
        );
    }

    #[test]
    fn a_connection_without_ipv6_is_simply_fine() {
        let f = Facts { v6_loss: None, ..facts(true, 0.0, 0.0, 0.0, 400.0, -1.0, 80.0, 90.0) };
        assert_eq!(classify(&f), MonitorState::Ok);
        assert_eq!(classify(&Facts { v4_loss: 40.0, ..f }), MonitorState::Loss);
        assert_eq!(classify(&Facts { v4_mbps: None, ..f }), MonitorState::Ok, "no speed probe yet");
    }

    #[test]
    fn dead_ipv6_does_not_hide_loss_on_ipv4() {
        assert_eq!(classify(&facts(true, 0.0, 66.7, 100.0, 400.0, -1.0, 80.0, 90.0)), MonitorState::Loss);
    }

    #[test]
    fn a_router_without_dns_is_not_blamed_for_it() {
        let f = Facts { router_has_dns: false, ..facts(true, 0.0, 0.0, 0.0, 400.0, 500.0, -1.0, 90.0) };
        assert_eq!(classify(&f), MonitorState::Ok);
    }

    #[test]
    fn a_line_on_its_knees_is_slow_and_not_dead() {
        // Every answer takes seconds, but every answer comes.
        let f = facts(true, 0.0, 0.0, 0.0, 0.1, 0.1, 4101.1, 1900.0);
        assert_eq!(classify(&f), MonitorState::Slow);
    }

    #[test]
    fn finds_the_segment() {
        for (router, hops, internet, expected) in [
            (Some(0.0), vec![(2, 100.0), (3, 0.0)], 0.0, None),
            (Some(50.0), vec![(2, 0.0), (3, 0.0)], 100.0, Some(Segment::Lan)),
            (Some(0.0), vec![(2, 33.0), (3, 33.0)], 33.0, Some(Segment::FirstHop)),
            (Some(0.0), vec![(2, 0.0), (3, 66.0)], 66.0, Some(Segment::Provider)),
            // Hop 2 never answers, so hop 3 is still not the first one.
            (Some(0.0), vec![(3, 66.0)], 66.0, Some(Segment::Provider)),
            (Some(0.0), vec![(2, 0.0), (3, 0.0)], 100.0, Some(Segment::BeyondProvider)),
            (None, vec![], 100.0, Some(Segment::BeyondProvider)),
        ] {
            assert_eq!(where_lost(router, &hops, internet), expected, "{hops:?} {internet}");
        }
    }

    #[test]
    fn limits_adapt_to_slow_lines_only() {
        assert_eq!(Limits::learn(&[100.0; 4]), Limits::DEFAULT);
        assert_eq!(Limits::learn(&[250.0; 50]), Limits::DEFAULT);
        assert_eq!(Limits::learn(&[6.0; 20]), Limits { slow: 1.5, confirm: 3.0 });
        // Broken half of the time, still judged by its good half.
        let mixed: Vec<f32> = (0..40).map(|i| if i % 2 == 0 { 1.0 } else { 90.0 }).collect();
        assert_eq!(Limits::learn(&mixed), Limits::DEFAULT);
    }
}
