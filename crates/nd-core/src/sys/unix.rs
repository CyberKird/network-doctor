use std::{
    io::Read,
    net::IpAddr,
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use super::{Echo, Iface, IfaceKind, Mac, Route, pick_route, unix_parse as parse};
use crate::{
    Error,
    job::Worker,
    log,
    repair::{Op, public_servers},
    types::{BoostOutcome, Wifi, WifiUnavailable},
    wifi::{advise, sort},
};

const MACOS: bool = cfg!(target_os = "macos");
const COMMAND: Duration = Duration::from_secs(10);
/// A person has to find and answer the prompt.
const PATIENCE: Duration = Duration::from_secs(300);

struct Output {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// None when the program is missing or did not finish in time.
fn output(program: &str, args: &[&str], timeout: Duration) -> Option<Output> {
    let mut child = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // A group of its own, so that a timeout takes the whole tree down.
        .process_group(0)
        .spawn()
        .ok()?;
    fn collect(mut pipe: impl Read + Send + 'static) -> thread::JoinHandle<String> {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            String::from_utf8_lossy(&bytes).into_owned()
        })
    }
    let stdout = collect(child.stdout.take()?);
    let stderr = collect(child.stderr.take()?);
    let started = Instant::now();
    let mut pause = Duration::from_millis(2);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < timeout => thread::sleep(pause),
            _ => {
                unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
                let _ = child.wait();
                return None;
            }
        }
        pause = (pause * 2).min(Duration::from_millis(50));
    };
    Some(Output {
        code: status.code(),
        stdout: stdout.join().unwrap_or_default(),
        stderr: stderr.join().unwrap_or_default(),
    })
}

fn stdout(program: &str, args: &[&str]) -> String {
    output(program, args, COMMAND).map(|o| o.stdout).unwrap_or_default()
}

fn index_of(name: &str) -> u32 {
    std::ffi::CString::new(name).map_or(0, |n| unsafe { libc::if_nametoindex(n.as_ptr()) })
}

pub fn interfaces() -> Vec<Iface> {
    let new = |index, name: &str, mac, kind| Iface {
        index,
        id: name.into(),
        name: name.into(),
        description: String::new(),
        mac,
        kind,
        addresses: Vec::new(),
        gateways: Vec::new(),
        dns: Vec::new(),
        dhcp: None,
        link_bps: None,
    };
    let mut list: Vec<Iface> = Vec::new();
    if MACOS {
        for i in parse::mac_interfaces(&stdout("ifconfig", &[])) {
            if i.name.starts_with("lo") || !i.active || i.addresses.is_empty() {
                continue;
            }
            let kind = match &i.name {
                n if parse::is_tunnel_name(n) => IfaceKind::Tunnel,
                n if n.starts_with("en") => IfaceKind::Ethernet,
                _ => IfaceKind::Other,
            };
            list.push(Iface { addresses: i.addresses, ..new(index_of(&i.name), &i.name, i.mac, kind) });
        }
    } else {
        for (index, name, ip, prefix) in parse::linux_addresses(&stdout("ip", &["-o", "addr"])) {
            if name == "lo" {
                continue;
            }
            if list.iter().all(|i| i.index != index) {
                let file = |f: &str| {
                    std::fs::read_to_string(format!("/sys/class/net/{name}/{f}")).unwrap_or_default()
                };
                let has = |f: &str| std::path::Path::new(&format!("/sys/class/net/{name}/{f}")).exists();
                let kind = match () {
                    () if has("wireless") => IfaceKind::Wifi,
                    // ARPHRD_NONE, what tun and WireGuard devices report.
                    () if file("type").trim() == "65534" || parse::is_tunnel_name(&name) => IfaceKind::Tunnel,
                    () if has("device") => IfaceKind::Ethernet,
                    () => IfaceKind::Other,
                };
                list.push(new(index, &name, parse::parse_mac(file("address").trim()), kind));
            }
            if let Some(i) = list.iter_mut().find(|i| i.index == index) {
                i.addresses.push((ip, prefix));
            }
        }
    }
    if let Some(route) = default_route()
        && let Some(i) = list.iter_mut().find(|i| i.index == route.iface)
    {
        i.gateways.push(route.gateway.into());
        i.dns = dns_servers();
    }
    list
}

pub fn default_route() -> Option<Route> {
    let routes = if MACOS {
        parse::mac_routes(&stdout("netstat", &["-rn", "-f", "inet"]))
    } else {
        parse::linux_routes(&stdout("ip", &["-4", "route", "show", "default"]))
    };
    pick_route(routes.into_iter().map(|(name, gateway, metric)| Route {
        iface: index_of(&name),
        gateway,
        metric,
        tunnel: parse::is_tunnel_name(&name),
    }))
}

pub fn vpn_active() -> bool {
    let out = if MACOS {
        stdout("route", &["-n", "get", "1.1.1.1"])
    } else {
        stdout("ip", &["-4", "route", "get", "1.1.1.1"])
    };
    parse::route_device(&out).is_some_and(parse::is_tunnel_name)
}

pub fn router_mac(route: &Route) -> Option<Mac> {
    let gateway = route.gateway.to_string();
    let table = if MACOS {
        stdout("arp", &["-n", &gateway])
    } else {
        std::fs::read_to_string("/proc/net/arp").unwrap_or_default()
    };
    let line = table.lines().find(|l| l.split([' ', '(', ')']).any(|w| w == gateway))?;
    line.split_whitespace().find_map(parse::parse_mac).filter(|m| m.0 != [0; 6])
}

pub fn router_on_wire(route: &Route) -> bool {
    router_mac(route).is_some()
}

pub fn dns_servers() -> Vec<IpAddr> {
    if MACOS {
        return parse::name_servers(&stdout("scutil", &["--dns"]));
    }
    let read = |path| parse::name_servers(&std::fs::read_to_string(path).unwrap_or_default());
    let servers = read("/etc/resolv.conf");
    // systemd-resolved lists itself there; the servers it asks are in its own file.
    if servers.iter().all(IpAddr::is_loopback) {
        let real = read("/run/systemd/resolve/resolv.conf");
        if !real.is_empty() {
            return real;
        }
    }
    servers
}

/// One ping. The system's own tool has the rights that a raw socket needs.
pub fn echo(to: IpAddr, hop_limit: Option<u8>, timeout: Duration) -> Echo {
    let target = to.to_string();
    let hops = hop_limit.map(|h| h.to_string());
    let seconds = timeout.as_secs_f32().to_string();
    let millis = timeout.as_millis().to_string();
    let mut args = vec!["-n", "-c", "1"];
    let program = if MACOS && to.is_ipv6() { "ping6" } else { "ping" };
    match (MACOS, to.is_ipv6()) {
        (true, true) => args.extend(hops.iter().flat_map(|h| ["-h", h])),
        (true, false) => {
            args.extend(["-W", &millis]);
            args.extend(hops.iter().flat_map(|h| ["-m", h]));
        }
        (false, _) => {
            args.extend(["-W", &seconds]);
            args.extend(hops.iter().flat_map(|h| ["-t", h]));
        }
    }
    args.push(&target);
    let started = Instant::now();
    match output(program, &args, timeout + Duration::from_millis(500)).map(|o| parse::echo(&o.stdout)) {
        // The tool does not say how long that took.
        Some(Echo::Expired(ip, _)) => Echo::Expired(ip, started.elapsed().as_secs_f32() * 1000.0),
        other => other.unwrap_or(Echo::Lost),
    }
}

/// Stops calling back once dropped.
pub struct NetworkWatch(Arc<AtomicBool>);

impl Drop for NetworkWatch {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// The kernel announces changes on a socket; the thread sleeps in between.
pub fn watch_network(changed: impl Fn() + Send + Sync + 'static) -> NetworkWatch {
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let _ = thread::Builder::new().name("nd-network".into()).spawn(move || {
        let socket = unsafe { open_route_socket() };
        let mut buffer = [0u8; 8192];
        while socket >= 0 {
            let n = unsafe { libc::read(socket, buffer.as_mut_ptr().cast(), buffer.len()) };
            // A full queue is reported as an error, but the socket goes on working.
            let overflow = n < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOBUFS);
            if stopped.load(Ordering::Relaxed) || (n <= 0 && !overflow) {
                unsafe { libc::close(socket) };
                break;
            }
            changed();
        }
    });
    NetworkWatch(stop)
}

#[cfg(target_os = "linux")]
unsafe fn open_route_socket() -> i32 {
    const GROUPS: i32 =
        libc::RTMGRP_LINK | libc::RTMGRP_IPV4_IFADDR | libc::RTMGRP_IPV4_ROUTE | libc::RTMGRP_IPV6_IFADDR;
    unsafe {
        let socket = libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, libc::NETLINK_ROUTE);
        let mut address: libc::sockaddr_nl = std::mem::zeroed();
        address.nl_family = libc::AF_NETLINK as u16;
        address.nl_groups = GROUPS as u32;
        let size = size_of::<libc::sockaddr_nl>() as u32;
        if socket >= 0 && libc::bind(socket, (&raw const address).cast(), size) != 0 {
            libc::close(socket);
            return -1;
        }
        socket
    }
}

#[cfg(not(target_os = "linux"))]
unsafe fn open_route_socket() -> i32 {
    unsafe { libc::socket(libc::PF_ROUTE, libc::SOCK_RAW, 0) }
}

/// Spreadsheets here ask how to split the columns.
pub fn decimal_comma() -> bool {
    false
}

pub fn is_admin() -> bool {
    unsafe { libc::geteuid() == 0 }
}

pub fn elevated_entry() -> Option<i32> {
    None
}

const DONE: BoostOutcome = BoostOutcome { changed: 0, refused: 0 };

/// The repair as a script for sh.
fn script(op: &Op) -> Result<String, Error> {
    let name = |index: u32| interfaces().into_iter().find(|i| i.index == index).map(|i| i.id);
    let device = |adapter: &Option<String>| adapter.as_deref().map(parse::quote).ok_or(Error::NoConnection);
    if MACOS {
        let service = |device: &str| {
            parse::mac_service(&stdout("networksetup", &["-listnetworkserviceorder"]), device)
                .map(|s| parse::quote(&s))
                .ok_or(Error::NoConnection)
        };
        return Ok(match op {
            Op::FlushDns => "dscacheutil -flushcache; killall -HUP mDNSResponder".into(),
            Op::RenewIp { iface } => {
                format!(
                    "ipconfig set {} DHCP",
                    parse::quote(&iface.and_then(name).ok_or(Error::NoConnection)?)
                )
            }
            Op::Restart { adapter } => {
                let i = device(adapter)?;
                format!("ifconfig {i} down; ifconfig {i} up")
            }
            Op::RestartService => {
                let route = default_route().ok_or(Error::NoConnection)?;
                let i = parse::quote(&name(route.iface).ok_or(Error::NoConnection)?);
                format!("ifconfig {i} down; ifconfig {i} up")
            }
            Op::PublicDns { adapter, v6, .. } => {
                format!("networksetup -setdnsservers {} {}", service(adapter)?, public_servers(*v6).join(" "))
            }
            Op::AutomaticDns { adapter, .. } => {
                format!("networksetup -setdnsservers {} Empty", service(adapter)?)
            }
            _ => return Err(Error::Unsupported),
        });
    }
    // Whoever manages the lease has to renew it.
    let managed = |i: &str| {
        format!(
            "command -v nmcli >/dev/null 2>&1 && nmcli -g GENERAL.STATE device show {i} 2>/dev/null | grep -q '^100'"
        )
    };
    Ok(match op {
        Op::FlushDns => "resolvectl flush-caches".into(),
        Op::RenewIp { iface } => {
            let i = parse::quote(&iface.and_then(name).ok_or(Error::NoConnection)?);
            format!(
                "if {}; then nmcli device up {i}; \
                 elif command -v networkctl >/dev/null 2>&1 && networkctl renew {i}; then :; \
                 else dhclient -r {i}; dhclient {i}; fi",
                managed(&i)
            )
        }
        Op::Restart { adapter } => {
            let i = device(adapter)?;
            format!("ip link set dev {i} down; ip link set dev {i} up")
        }
        Op::RestartService => "systemctl restart NetworkManager || systemctl restart systemd-networkd".into(),
        Op::PublicDns { adapter, v6, .. } => {
            let i = parse::quote(adapter);
            format!(
                "resolvectl dns {i} {} || nmcli device modify {i} ipv4.dns \"{}\"",
                public_servers(*v6).join(" "),
                public_servers(false).join(",")
            )
        }
        // Both ways of setting it are temporary; bringing the device up again loads the saved profile.
        Op::AutomaticDns { adapter, .. } => {
            let i = parse::quote(adapter);
            format!(
                "if {}; then resolvectl revert {i} 2>/dev/null; nmcli device up {i}; \
                 else resolvectl revert {i} && {{ networkctl reconfigure {i} 2>/dev/null || :; }}; fi",
                managed(&i)
            )
        }
        _ => return Err(Error::Unsupported),
    })
}

fn finish(
    op: &Op,
    result: Option<Output>,
    declined: impl Fn(&Output) -> bool,
) -> Result<BoostOutcome, Error> {
    let Some(out) = result else { return Err(Error::TimedOut) };
    if out.code == Some(0) {
        return Ok(DONE);
    }
    if declined(&out) {
        return Err(Error::Declined);
    }
    log::line("repair", &format!("{op:?}: exit {:?} {}", out.code, out.stderr));
    Err(Error::Failed)
}

pub fn apply(op: &Op) -> Result<BoostOutcome, Error> {
    finish(op, output("sh", &["-c", &script(op)?], PATIENCE), |_| false)
}

pub fn run_elevated(op: &Op) -> Result<BoostOutcome, Error> {
    let script = script(op)?;
    if MACOS {
        let inner = script.replace('\\', "\\\\").replace('"', "\\\"");
        let ask = format!("do shell script \"{inner}\" with administrator privileges");
        return finish(op, output("osascript", &["-e", &ask], PATIENCE), |o| o.stderr.contains("(-128)"));
    }
    let prompt = output("pkexec", &["sh", "-c", &script], PATIENCE);
    finish(op, prompt, |o| o.code == Some(126) || (o.code == Some(127) && o.stderr.contains("ot authorized")))
}

pub fn wifi(cx: &Worker<()>, scan: bool) -> Result<Wifi, Error> {
    let found = if MACOS {
        parse::mac_wifi(&stdout("system_profiler", &["SPAirPortDataType", "-json"]))
    } else {
        let rescan = if scan { "yes" } else { "no" };
        output(
            "nmcli",
            &["-t", "-f", parse::NMCLI_WIFI, "device", "wifi", "list", "--rescan", rescan],
            COMMAND,
        )
        .filter(|o| o.code == Some(0))
        .map(|o| parse::nmcli_wifi(&o.stdout))
    };
    cx.check()?;
    let Some((link, mut networks)) = found else {
        let present = interfaces().iter().any(|i| i.kind == IfaceKind::Wifi);
        return Ok(Wifi::Unavailable(if present {
            WifiUnavailable::Unsupported
        } else {
            WifiUnavailable::NoAdapter
        }));
    };
    if let Some(link) = &link {
        for n in &mut networks {
            n.own = !link.ssid.is_empty() && n.ssid == link.ssid;
        }
    }
    sort(&mut networks);
    let advice = link.as_ref().and_then(|l| advise(l, &networks));
    Ok(Wifi::Available { link, networks, advice })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timeout_takes_the_whole_tree_down() {
        let started = Instant::now();
        assert!(output("sh", &["-c", "sleep 7.31; true"], Duration::from_millis(300)).is_none());
        assert!(started.elapsed() < Duration::from_secs(2));
        thread::sleep(Duration::from_millis(100));
        assert!(!stdout("ps", &["-eo", "args"]).contains("sleep 7.31"));
    }

    #[test]
    fn scripts_are_valid_sh() {
        for op in [
            Op::FlushDns,
            Op::Restart { adapter: Some("it's".into()) },
            Op::RestartService,
            Op::PublicDns { adapter: "eth0".into(), iface: 1, v6: true },
            Op::AutomaticDns { adapter: "eth0".into(), iface: 1 },
        ] {
            if let Ok(script) = script(&op) {
                let check = output("sh", &["-n", "-c", &script], COMMAND).unwrap();
                assert_eq!(check.code, Some(0), "{script}: {}", check.stderr);
            }
        }
    }
}
