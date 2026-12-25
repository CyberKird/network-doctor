//! What the operating system knows about the network, behind one interface.

use std::{
    net::{IpAddr, Ipv4Addr},
    time::Duration,
};

#[cfg(unix)]
mod unix;
#[cfg(any(unix, test))]
mod unix_parse;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
mod windows_adapters;
#[cfg(windows)]
mod windows_elevate;
#[cfg(windows)]
mod windows_wifi;

#[cfg(unix)]
pub use unix::*;
#[cfg(windows)]
pub use {windows::*, windows_adapters::*, windows_elevate::*, windows_wifi::*};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IfaceKind {
    Ethernet,
    Wifi,
    /// A VPN. Its gateway has no router page and it has no lease to renew.
    Tunnel,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Iface {
    pub index: u32,
    /// GUID on Windows, device name elsewhere.
    pub id: String,
    pub name: String,
    pub description: String,
    pub mac: Option<Mac>,
    pub kind: IfaceKind,
    pub addresses: Vec<(IpAddr, u8)>,
    pub gateways: Vec<IpAddr>,
    pub dns: Vec<IpAddr>,
    pub dhcp: Option<bool>,
    pub link_bps: Option<u64>,
}

impl Iface {
    /// Traffic over IPv6 can leave through this interface.
    pub fn has_public_v6(&self) -> bool {
        self.addresses.iter().any(|(a, _)| matches!(a, IpAddr::V6(v6) if v6.segments()[0] & 0xe000 == 0x2000))
    }

    /// The address a computer gives itself when no router answers.
    pub fn only_self_assigned(&self) -> bool {
        let mut v4 = self.addresses.iter().filter_map(|(a, _)| match a {
            IpAddr::V4(a) => Some(a),
            IpAddr::V6(_) => None,
        });
        v4.next().is_some_and(Ipv4Addr::is_link_local) && v4.all(Ipv4Addr::is_link_local)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Mac(pub [u8; 6]);

impl std::fmt::Display for Mac {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [a, b, c, d, e, g] = self.0;
        write!(f, "{a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{g:02x}")
    }
}

impl std::fmt::Debug for Mac {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

/// TAP drivers and some company VPNs pose as Ethernet, with an address of their own making.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn is_tunnel_mac(mac: Option<Mac>) -> bool {
    mac.is_none_or(|Mac(m)| {
        m == [0; 6]
            || m.starts_with(&[0x00, 0xff])
            || m.starts_with(&[0x00, 0x05, 0x9a]) // Cisco AnyConnect
            || m.starts_with(&[0x00, 0x09, 0x0f]) // Fortinet
            || m.starts_with(&[0x02, 0x50, 0x41]) // GlobalProtect
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Route {
    pub iface: u32,
    pub gateway: Ipv4Addr,
    /// Route and interface metric together.
    pub metric: u32,
    pub tunnel: bool,
}

/// The best route that leads to a real router. A VPN may own the cheapest one,
/// but it only counts when there is nothing else.
pub(crate) fn pick_route(routes: impl IntoIterator<Item = Route>) -> Option<Route> {
    routes.into_iter().min_by_key(|r| (r.tunnel, r.metric))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Echo {
    Reply(f32),
    /// A router on the way answered instead, because the hop limit ran out.
    Expired(IpAddr, f32),
    Lost,
}

/// Answers after four seconds happen on overloaded lines. They are slow, not lost.
pub const PING_TIMEOUT: Duration = Duration::from_secs(5);

#[cfg(test)]
mod tests {
    use super::*;

    fn route(iface: u32, metric: u32, tunnel: bool) -> Route {
        Route { iface, gateway: Ipv4Addr::new(192, 168, iface as u8, 1), metric, tunnel }
    }

    #[test]
    fn prefers_the_router_to_a_cheaper_vpn() {
        let pick = |routes: &[Route]| pick_route(routes.iter().copied()).map(|r| r.iface);
        assert_eq!(pick(&[route(1, 5, true), route(2, 50, false), route(3, 26, false)]), Some(3));
        assert_eq!(pick(&[route(1, 5, true)]), Some(1));
        assert_eq!(pick(&[]), None);
    }

    #[test]
    fn recognises_tunnels_by_their_address() {
        assert!(is_tunnel_mac(None));
        assert!(is_tunnel_mac(Some(Mac([0, 0xff, 0x1a, 0x2b, 0x3c, 0x4d]))));
        assert!(!is_tunnel_mac(Some(Mac([0x60, 0xcf, 0x84, 1, 2, 3]))));
        // A Hyper-V switch can carry the only real connection of the computer.
        assert!(!is_tunnel_mac(Some(Mac([0x00, 0x15, 0x5d, 1, 2, 3]))));
    }

    #[test]
    fn knows_public_and_self_assigned_addresses() {
        let iface = |addresses: &[&str]| Iface {
            index: 1,
            id: String::new(),
            name: String::new(),
            description: String::new(),
            mac: None,
            kind: IfaceKind::Ethernet,
            addresses: addresses.iter().map(|a| (a.parse().unwrap(), 64)).collect(),
            gateways: vec![],
            dns: vec![],
            dhcp: None,
            link_bps: None,
        };
        assert!(iface(&["192.168.0.2", "2a00:1450::1"]).has_public_v6());
        assert!(!iface(&["fd7a:115c::1", "fe80::1"]).has_public_v6());
        assert!(iface(&["169.254.3.4", "fe80::1"]).only_self_assigned());
        assert!(!iface(&["169.254.3.4", "10.0.0.2"]).only_self_assigned());
        assert!(!iface(&["fe80::1"]).only_self_assigned());
    }
}
