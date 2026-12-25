//! Reading the tools of macOS and Linux. They run with LC_ALL=C.
#![cfg_attr(any(test, target_os = "macos", target_os = "linux"), allow(dead_code))]

use std::net::{IpAddr, Ipv4Addr};

use super::{Echo, Mac};
use crate::types::{Band, WifiLink, WifiNetwork};

/// (device, gateway, metric)
pub type RawRoute = (String, Ipv4Addr, u32);

/// VPN devices are only told apart by name here.
pub fn is_tunnel_name(name: &str) -> bool {
    ["utun", "tun", "tap", "ppp", "ipsec", "wg", "tailscale", "gpd", "cscotun", "nordlynx", "proton"]
        .iter()
        .any(|p| name.starts_with(p))
}

/// `ip -4 route show default`
pub fn linux_routes(out: &str) -> Vec<RawRoute> {
    out.lines()
        .filter_map(|line| {
            let words: Vec<_> = line.split_whitespace().collect();
            // The kernel keeps routes of an unplugged interface and marks them.
            if words.first() != Some(&"default") || words.contains(&"linkdown") {
                return None;
            }
            let after = |key| words.iter().position(|w| *w == key).and_then(|i| words.get(i + 1));
            Some((
                (*after("dev")?).to_owned(),
                after("via")?.parse().ok()?,
                after("metric").and_then(|m| m.parse().ok()).unwrap_or(0),
            ))
        })
        .collect()
}

/// `netstat -rn -f inet`: the primary default route comes first.
pub fn mac_routes(out: &str) -> Vec<RawRoute> {
    out.lines()
        .enumerate()
        .filter_map(|(i, line)| {
            let mut words = line.split_whitespace();
            if words.next() != Some("default") {
                return None;
            }
            let gateway = words.next()?.parse().ok()?;
            Some((words.nth(1)?.to_owned(), gateway, i as u32))
        })
        .collect()
}

/// The device in `ip route get` (`dev eth0`) or `route -n get` (`interface: en0`).
pub fn route_device(out: &str) -> Option<&str> {
    let mut words = out.split_whitespace();
    words.find(|w| *w == "dev" || *w == "interface:")?;
    words.next()
}

/// `ip -o addr`: (index, name, address, prefix)
pub fn linux_addresses(out: &str) -> Vec<(u32, String, IpAddr, u8)> {
    out.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let index = words.next()?.trim_end_matches(':').parse().ok()?;
            let name = words.next()?.split('@').next()?.to_owned();
            if !matches!(words.next()?, "inet" | "inet6") {
                return None;
            }
            let (ip, prefix) = words.next()?.split_once('/')?;
            Some((index, name, ip.parse().ok()?, prefix.parse().ok()?))
        })
        .collect()
}

#[derive(Debug, Default, PartialEq)]
pub struct MacIface {
    pub name: String,
    pub mac: Option<Mac>,
    pub active: bool,
    pub addresses: Vec<(IpAddr, u8)>,
}

/// `ifconfig` on macOS
pub fn mac_interfaces(out: &str) -> Vec<MacIface> {
    let mut list: Vec<MacIface> = Vec::new();
    for line in out.lines() {
        if !line.starts_with(char::is_whitespace) {
            let Some((name, flags)) = line.split_once(':') else { continue };
            // Interfaces without a "status:" line, such as tunnels, count as active while up.
            let active = flags.contains("<UP") || flags.contains(",UP");
            list.push(MacIface { name: name.to_owned(), active, ..MacIface::default() });
            continue;
        }
        let Some(current) = list.last_mut() else { continue };
        let words: Vec<_> = line.split_whitespace().collect();
        let after = |key| words.iter().position(|w| *w == key).and_then(|i| words.get(i + 1));
        match words[..] {
            ["ether", mac, ..] => current.mac = parse_mac(mac),
            ["status:", status, ..] => current.active = status == "active",
            ["inet", ip, ..] => {
                let mask =
                    after("netmask").and_then(|m| u32::from_str_radix(m.trim_start_matches("0x"), 16).ok());
                if let Ok(ip) = ip.parse() {
                    current.addresses.push((ip, mask.map_or(32, |m| m.count_ones() as u8)));
                }
            }
            ["inet6", ip, ..] => {
                let prefix = after("prefixlen").and_then(|p| p.parse().ok()).unwrap_or(64);
                if let Ok(ip) = ip.split('%').next().unwrap_or(ip).parse() {
                    current.addresses.push((ip, prefix));
                }
            }
            _ => {}
        }
    }
    list
}

/// macOS drops leading zeros: "8:0:27:1:2:3".
pub fn parse_mac(s: &str) -> Option<Mac> {
    let mut out = [0; 6];
    let mut parts = s.split([':', '-']);
    for byte in &mut out {
        *byte = u8::from_str_radix(parts.next()?, 16).ok()?;
    }
    parts.next().is_none().then_some(Mac(out))
}

/// `nameserver 1.1.1.1` in resolv.conf, `nameserver[0] : 1.1.1.1` from scutil.
pub fn name_servers(out: &str) -> Vec<IpAddr> {
    let mut list = Vec::new();
    for line in out.lines().filter(|l| l.trim_start().starts_with("nameserver")) {
        let last = line.split_whitespace().last().and_then(|w| w.split('%').next()?.parse().ok());
        if let Some(ip) = last.filter(|ip| !list.contains(ip)) {
            list.push(ip);
        }
    }
    list
}

/// One `ping`. The time is behind the only "=" that ends in ms on a reply line.
pub fn echo(out: &str) -> Echo {
    for line in out.lines() {
        if let Some(ms) = reply_time(line) {
            return Echo::Reply(ms);
        }
        if line.contains("Time to live exceeded") || line.contains("Hop limit exceeded") {
            // "From 10.0.0.1 icmp_seq=1 ..." or "92 bytes from 10.0.0.1: ..."
            let from = line.split_whitespace().skip_while(|w| !w.eq_ignore_ascii_case("from")).nth(1);
            if let Some(ip) = from.and_then(|w| w.trim_end_matches(':').parse().ok()) {
                return Echo::Expired(ip, 0.0);
            }
        }
    }
    Echo::Lost
}

fn reply_time(line: &str) -> Option<f32> {
    if !line.contains("ttl=") && !line.contains("hlim=") {
        return None;
    }
    let (_, rest) = line.rsplit_once("time=").or_else(|| line.rsplit_once("time<"))?;
    rest.split_whitespace().next()?.trim_end_matches("ms").parse().ok()
}

/// networksetup takes the service name ("Wi-Fi"), a route only knows the device ("en0").
pub fn mac_service(out: &str, device: &str) -> Option<String> {
    let mut service = None;
    for line in out.lines() {
        if let Some(name) = line
            .strip_prefix('(')
            .and_then(|l| l.split_once(") "))
            .filter(|(n, _)| *n == "*" || n.bytes().all(|b| b.is_ascii_digit()))
        {
            service = Some(name.1.trim().to_owned());
        } else if line.split_once("Device: ").is_some_and(|(_, d)| d.trim_end_matches(')').trim() == device) {
            return service;
        }
    }
    None
}

/// Fields of `nmcli -t`, where a colon inside a value is written "\:".
fn nmcli_fields(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        let field = fields.last_mut().expect("starts with one");
        match c {
            '\\' => field.extend(chars.next()),
            ':' => fields.push(String::new()),
            _ => field.push(c),
        }
    }
    fields
}

pub const NMCLI_WIFI: &str = "ACTIVE,SSID,BSSID,FREQ,RATE,SIGNAL";

/// `nmcli -t -f ACTIVE,SSID,BSSID,FREQ,RATE,SIGNAL device wifi list`
pub fn nmcli_wifi(out: &str) -> (Option<WifiLink>, Vec<WifiNetwork>) {
    let mut link = None;
    let mut networks = Vec::new();
    for line in out.lines() {
        let fields = nmcli_fields(line);
        let [active, ssid, bssid, freq, rate, signal] = &fields[..] else { continue };
        let number = |s: &str| s.split_whitespace().next().and_then(|n| n.parse::<f32>().ok());
        let Some((band, channel)) = number(freq).and_then(|f| crate::wifi::channel_of(f as u32)) else {
            continue;
        };
        let signal_pct = number(signal).unwrap_or(0.0).clamp(0.0, 100.0) as u8;
        let bssid = bssid.to_lowercase();
        if active == "yes" {
            link = Some(WifiLink {
                ssid: ssid.clone(),
                bssid: bssid.clone(),
                signal_pct,
                band,
                channel,
                generation: None,
                down_mbps: number(rate),
                up_mbps: None,
            });
        }
        networks.push(WifiNetwork {
            ssid: ssid.clone(),
            bssid,
            signal_pct,
            rssi_dbm: None,
            band,
            channel,
            own: false,
        });
    }
    (link, networks)
}

/// `system_profiler SPAirPortDataType -json`
pub fn mac_wifi(json: &str) -> Option<(Option<WifiLink>, Vec<WifiNetwork>)> {
    let root: serde_json::Value = serde_json::from_str(json).ok()?;
    let interfaces = root["SPAirPortDataType"][0]["spairport_airport_interfaces"].as_array()?;
    let interface = interfaces.iter().find(|i| i["_name"].as_str().is_some_and(|n| n.starts_with("en")))?;

    let read = |n: &serde_json::Value| {
        // "36 (5GHz, 80MHz)"
        let place = n["spairport_network_channel"].as_str()?;
        let channel = place.split_whitespace().next()?.parse().ok()?;
        let band = match place {
            p if p.contains("6GHz") => Band::Ghz6,
            p if p.contains("5GHz") => Band::Ghz5,
            _ => Band::Ghz2,
        };
        // "-55 dBm / -90 dBm"
        let rssi: Option<i32> =
            n["spairport_signal_noise"].as_str().and_then(|s| s.split_whitespace().next()?.parse().ok());
        Some(WifiNetwork {
            ssid: n["_name"].as_str().filter(|s| *s != "<redacted>").unwrap_or_default().to_owned(),
            bssid: String::new(),
            signal_pct: rssi.map_or(0, |r| ((r + 100) * 2).clamp(0, 100) as u8),
            rssi_dbm: rssi,
            band,
            channel,
            own: false,
        })
    };
    let current = &interface["spairport_current_network_information"];
    let link = read(current).map(|n| WifiLink {
        ssid: n.ssid,
        bssid: n.bssid,
        signal_pct: n.signal_pct,
        band: n.band,
        channel: n.channel,
        generation: match current["spairport_network_phymode"].as_str() {
            Some("802.11n") => Some(4),
            Some("802.11ac") => Some(5),
            Some("802.11ax") => Some(6),
            Some("802.11be") => Some(7),
            _ => None,
        },
        down_mbps: current["spairport_network_rate"].as_f64().map(|r| r as f32),
        up_mbps: None,
    });
    let others = interface["spairport_airport_other_local_wireless_networks"].as_array();
    Some((link, others.into_iter().flatten().filter_map(read).collect()))
}

/// For POSIX sh.
pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_routes_without_unplugged_ones() {
        let out = "default via 10.8.0.1 dev tun0 proto static metric 50 \n\
                   default via 172.16.0.1 dev eth1 proto dhcp metric 90 linkdown\n\
                   default via 192.168.0.1 dev eth0 proto dhcp src 192.168.0.7 metric 100\n\
                   default dev ppp0 scope link\n\
                   default via 10.0.0.1 dev eth9\n";
        let routes = linux_routes(out);
        assert_eq!(
            routes.iter().map(|r| (r.0.as_str(), r.2)).collect::<Vec<_>>(),
            [("tun0", 50), ("eth0", 100), ("eth9", 0)]
        );
        assert!(
            is_tunnel_name("tun0")
                && is_tunnel_name("utun4")
                && !is_tunnel_name("eth0")
                && !is_tunnel_name("en0")
        );
    }

    #[test]
    fn mac_routes_past_a_vpn() {
        let out = "Routing tables\n\nInternet:\n\
                   Destination        Gateway            Flags               Netif Expire\n\
                   default            link#22            UCSg                utun4\n\
                   default            192.168.1.1        UGScIg              en0\n\
                   default            192.168.1.1        UGScIg              en5\n";
        let routes = mac_routes(out);
        assert_eq!(routes[0].0, "en0");
        assert_eq!(routes[0].1, Ipv4Addr::new(192, 168, 1, 1));
        assert!(routes[0].2 < routes[1].2);
    }

    #[test]
    fn devices_and_addresses() {
        assert_eq!(route_device("1.1.1.1 via 192.168.0.1 dev eno1 src 192.168.0.137 uid 1000"), Some("eno1"));
        assert_eq!(
            route_device("   route to: 1.1.1.1\n  gateway: 192.168.1.1\n  interface: en0\n"),
            Some("en0")
        );
        // From the Ubuntu 24.04 test machine.
        let out = "1: lo    inet 127.0.0.1/8 scope host lo\\       valid_lft forever\n\
                   2: eno1    inet 192.168.0.137/24 metric 100 brd 192.168.0.255 scope global dynamic eno1\\ \n\
                   2: eno1    inet6 fe80::eeb1:d7ff:fe31:30f/64 scope link \\       valid_lft forever\n\
                   4: veth1@if3    inet 10.0.0.1/16 scope global veth1\n";
        let list = linux_addresses(out);
        assert_eq!(list.len(), 4);
        assert_eq!(list[1], (2, "eno1".into(), "192.168.0.137".parse().unwrap(), 24));
        assert_eq!(list[3].1, "veth1");
    }

    #[test]
    fn mac_ifconfig() {
        let out = "lo0: flags=8049<UP,LOOPBACK,RUNNING,MULTICAST> mtu 16384\n\tinet 127.0.0.1 netmask 0xff000000\n\
                   en0: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500\n\
                   \tether a4:83:e7:1:2:3\n\tinet6 fe80::1c:2%en0 prefixlen 64 secured scopeid 0xb\n\
                   \tinet 192.168.1.20 netmask 0xffffff00 broadcast 192.168.1.255\n\tstatus: active\n\
                   en5: flags=8863<UP,BROADCAST> mtu 1500\n\tstatus: inactive\n";
        let list = mac_interfaces(out);
        assert_eq!(list.len(), 3);
        assert_eq!(list[1].mac, Some(Mac([0xa4, 0x83, 0xe7, 1, 2, 3])));
        assert_eq!(
            list[1].addresses,
            [("fe80::1c:2".parse().unwrap(), 64), ("192.168.1.20".parse().unwrap(), 24)]
        );
        assert!(list[1].active && !list[2].active);
    }

    #[test]
    fn dns_servers_from_both_systems() {
        let out = "# comment\nnameserver 127.0.0.53\n  nameserver[0] : 192.168.1.1\n  nameserver[1] : 192.168.1.1\nsearch lan\n";
        assert_eq!(
            name_servers(out),
            ["127.0.0.53".parse::<IpAddr>().unwrap(), "192.168.1.1".parse().unwrap()]
        );
    }

    #[test]
    fn ping_replies() {
        for (line, expected) in [
            ("64 bytes from 1.1.1.1: icmp_seq=1 ttl=57 time=18.1 ms", Echo::Reply(18.1)),
            ("16 bytes from 2606:4700:4700::1111, icmp_seq=0 hlim=57 time=17.204 ms", Echo::Reply(17.204)),
            (
                "From 178.202.253.252 icmp_seq=1 Time to live exceeded",
                Echo::Expired("178.202.253.252".parse().unwrap(), 0.0),
            ),
            (
                "92 bytes from 10.0.0.1: Time to live exceeded",
                Echo::Expired("10.0.0.1".parse().unwrap(), 0.0),
            ),
            ("From 192.168.0.137 icmp_seq=1 Destination Host Unreachable", Echo::Lost),
            ("1 packets transmitted, 0 received, 100% packet loss, time 0ms", Echo::Lost),
            ("rtt min/avg/max/mdev = 16.361/17.208/18.055/0.847 ms", Echo::Lost),
        ] {
            assert_eq!(echo(line), expected, "{line}");
        }
    }

    #[test]
    fn mac_network_services() {
        let out = "An asterisk (*) denotes that a network service is disabled.\n\
                   (1) USB 10/100/1000 LAN\n(Hardware Port: USB 10/100/1000 LAN, Device: en7)\n\n\
                   (*) Wi-Fi (acasă)\n(Hardware Port: Wi-Fi, Device: en0)\n";
        assert_eq!(mac_service(out, "en0").as_deref(), Some("Wi-Fi (acasă)"));
        assert_eq!(mac_service(out, "en7").as_deref(), Some("USB 10/100/1000 LAN"));
        assert_eq!(mac_service(out, "en1"), None);
    }

    #[test]
    fn wifi_from_network_manager() {
        let out = "yes:Home\\: 5G:AA\\:BB\\:CC\\:00\\:00\\:01:5180 MHz:540 Mbit/s:78\n\
                   no::AA\\:BB\\:CC\\:00\\:00\\:02:2437 MHz:130 Mbit/s:41\nno:broken\n";
        let (link, networks) = nmcli_wifi(out);
        let link = link.unwrap();
        assert_eq!((link.ssid.as_str(), link.channel, link.down_mbps), ("Home: 5G", 36, Some(540.0)));
        assert_eq!(networks.len(), 2);
        assert_eq!((networks[1].band, networks[1].channel, networks[1].ssid.as_str()), (Band::Ghz2, 6, ""));
        assert_eq!(networks[0].bssid, "aa:bb:cc:00:00:01");
    }

    #[test]
    fn wifi_from_system_profiler() {
        let json = r#"{"SPAirPortDataType":[{"spairport_airport_interfaces":[{"_name":"en0",
            "spairport_current_network_information":{"_name":"<redacted>","spairport_network_channel":"36 (5GHz, 80MHz)",
              "spairport_network_phymode":"802.11ax","spairport_network_rate":864,"spairport_signal_noise":"-55 dBm / -90 dBm"},
            "spairport_airport_other_local_wireless_networks":[{"_name":"Café","spairport_network_channel":"6 (2GHz, 20MHz)",
              "spairport_signal_noise":"-70 dBm / -92 dBm"}]}]}]}"#;
        let (link, networks) = mac_wifi(json).unwrap();
        let link = link.unwrap();
        assert_eq!((link.channel, link.signal_pct, link.generation), (36, 90, Some(6)));
        assert_eq!((networks[0].ssid.as_str(), networks[0].channel, networks[0].signal_pct), ("Café", 6, 60));
        assert!(mac_wifi("{}").is_none());
    }

    #[test]
    fn quotes_for_sh() {
        assert_eq!(quote("it's"), r"'it'\''s'");
    }
}
