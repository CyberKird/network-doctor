use std::{
    ffi::c_void,
    mem::{size_of, zeroed},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::PathBuf,
    process::Command,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};

use windows_sys::{
    Win32::{
        Foundation::{ERROR_BUFFER_OVERFLOW, HANDLE, INVALID_HANDLE_VALUE, NO_ERROR},
        NetworkManagement::{
            IpHelper::*,
            Ndis::{IfOperStatusUp, NET_LUID_LH},
        },
        Networking::WinSock::{
            AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6, SOCKADDR_INET,
        },
        System::Threading::CREATE_NO_WINDOW,
    },
    core::PWSTR,
};

use super::{Echo, Iface, IfaceKind, Mac, Route, is_tunnel_mac, pick_route};

/// Programs of the system by full path, so nothing on PATH can stand in for them.
pub fn system_program(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    PathBuf::from(root).join("System32").join(name)
}

/// A console program without its window.
pub fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    use std::os::windows::process::CommandExt;
    let mut command = Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub fn from_wide(s: &[u16]) -> String {
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..end])
}

/// # Safety
/// `p` is null or points to a zero-terminated string.
pub unsafe fn from_pwstr(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe {
        let len = (0..).take_while(|&i| *p.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
    }
}

unsafe fn from_sockaddr(p: *const SOCKADDR) -> Option<IpAddr> {
    if p.is_null() {
        return None;
    }
    unsafe {
        match (*p).sa_family {
            AF_INET => {
                let v4 = p.cast::<SOCKADDR_IN>().read_unaligned();
                Some(Ipv4Addr::from(v4.sin_addr.S_un.S_addr.to_ne_bytes()).into())
            }
            AF_INET6 => {
                let v6 = p.cast::<SOCKADDR_IN6>().read_unaligned();
                Some(Ipv6Addr::from(v6.sin6_addr.u.Byte).into())
            }
            _ => None,
        }
    }
}

fn to_sockaddr(ip: IpAddr) -> SOCKADDR_INET {
    unsafe {
        let mut out: SOCKADDR_INET = zeroed();
        match ip {
            IpAddr::V4(v4) => {
                out.Ipv4.sin_family = AF_INET;
                out.Ipv4.sin_addr.S_un.S_addr = u32::from_ne_bytes(v4.octets());
            }
            IpAddr::V6(v6) => {
                out.Ipv6.sin6_family = AF_INET6;
                out.Ipv6.sin6_addr.u.Byte = v6.octets();
            }
        }
        out
    }
}

/// Every connected interface except loopback.
pub fn interfaces() -> Vec<Iface> {
    const FLAGS: u32 = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
    let mut size = 16 * 1024;
    // The list can grow between two calls, so ask a few times.
    for _ in 0..4 {
        // u64 because the structures inside need that alignment.
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        let first = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        match unsafe { GetAdaptersAddresses(u32::from(AF_UNSPEC), FLAGS, null(), first, &mut size) } {
            NO_ERROR => return unsafe { read_interfaces(first) },
            ERROR_BUFFER_OVERFLOW => {}
            _ => break,
        }
    }
    Vec::new()
}

unsafe fn read_interfaces(mut p: *const IP_ADAPTER_ADDRESSES_LH) -> Vec<Iface> {
    let mut out = Vec::new();
    unsafe {
        while let Some(a) = p.as_ref() {
            p = a.Next;
            if a.OperStatus != IfOperStatusUp || a.IfType == IF_TYPE_SOFTWARE_LOOPBACK {
                continue;
            }
            let mac = (a.PhysicalAddressLength == 6).then(|| {
                let m = a.PhysicalAddress;
                Mac([m[0], m[1], m[2], m[3], m[4], m[5]])
            });
            let mut iface = Iface {
                index: match a.Anonymous1.Anonymous.IfIndex {
                    0 => a.Ipv6IfIndex,
                    index => index,
                },
                id: std::ffi::CStr::from_ptr(a.AdapterName.cast()).to_string_lossy().into_owned(),
                name: from_pwstr(a.FriendlyName),
                description: from_pwstr(a.Description),
                mac,
                kind: kind_of(a.IfType, mac),
                addresses: Vec::new(),
                gateways: Vec::new(),
                dns: Vec::new(),
                dhcp: Some(a.Anonymous2.Flags & IP_ADAPTER_DHCP_ENABLED != 0),
                // All ones means the driver does not know.
                link_bps: Some(a.TransmitLinkSpeed).filter(|s| (1..u64::MAX).contains(s)),
            };
            let mut u = a.FirstUnicastAddress;
            while let Some(x) = u.as_ref() {
                u = x.Next;
                iface
                    .addresses
                    .extend(from_sockaddr(x.Address.lpSockaddr).map(|ip| (ip, x.OnLinkPrefixLength)));
            }
            let mut g = a.FirstGatewayAddress;
            while let Some(x) = g.as_ref() {
                g = x.Next;
                iface.gateways.extend(from_sockaddr(x.Address.lpSockaddr));
            }
            let mut d = a.FirstDnsServerAddress;
            while let Some(x) = d.as_ref() {
                d = x.Next;
                iface.dns.extend(from_sockaddr(x.Address.lpSockaddr).filter(|ip| !is_placeholder_dns(ip)));
            }
            out.push(iface);
        }
    }
    out
}

/// fec0:0:0:ffff::1 to ::3, listed by Windows when no IPv6 DNS server is set.
fn is_placeholder_dns(ip: &IpAddr) -> bool {
    matches!(ip, IpAddr::V6(v6) if v6.segments()[0] & 0xffc0 == 0xfec0)
}

pub fn kind_of(if_type: u32, mac: Option<Mac>) -> IfaceKind {
    match if_type {
        IF_TYPE_IEEE80211 => IfaceKind::Wifi,
        IF_TYPE_ETHERNET_CSMACD if !is_tunnel_mac(mac) => IfaceKind::Ethernet,
        IF_TYPE_ETHERNET_CSMACD | IF_TYPE_PPP | IF_TYPE_TUNNEL | IF_TYPE_PROP_VIRTUAL => IfaceKind::Tunnel,
        // Mobile broadband, among others.
        _ => IfaceKind::Other,
    }
}

pub fn default_route() -> Option<Route> {
    let interfaces = interfaces();
    let mut table: *mut MIB_IPFORWARD_TABLE2 = null_mut();
    unsafe {
        if GetIpForwardTable2(AF_INET, &mut table) != NO_ERROR {
            return None;
        }
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        let best = pick_route(rows.iter().filter_map(|row| {
            if row.DestinationPrefix.PrefixLength != 0 {
                return None;
            }
            let gateway = Ipv4Addr::from(row.NextHop.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes());
            // Not in the list: the route of an adapter that was unplugged.
            let iface = interfaces.iter().find(|i| i.index == row.InterfaceIndex)?;
            (!gateway.is_unspecified()).then(|| Route {
                iface: row.InterfaceIndex,
                gateway,
                metric: row.Metric.saturating_add(interface_metric(row.InterfaceLuid)),
                tunnel: iface.kind == IfaceKind::Tunnel,
            })
        }));
        FreeMibTable(table.cast());
        best
    }
}

fn interface_metric(luid: NET_LUID_LH) -> u32 {
    unsafe {
        let mut row: MIB_IPINTERFACE_ROW = zeroed();
        InitializeIpInterfaceEntry(&mut row);
        row.Family = AF_INET;
        row.InterfaceLuid = luid;
        if GetIpInterfaceEntry(&mut row) == NO_ERROR { row.Metric } else { 0 }
    }
}

/// Whether traffic to the internet really goes through a VPN, however it took over the routes.
pub fn vpn_active() -> bool {
    let index = unsafe {
        let to = to_sockaddr(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)));
        let (mut route, mut source): (MIB_IPFORWARD_ROW2, SOCKADDR_INET) = (zeroed(), zeroed());
        if GetBestRoute2(null(), 0, null(), &to, 0, &mut route, &mut source) != NO_ERROR {
            return false;
        }
        route.InterfaceIndex
    };
    interfaces().iter().any(|i| i.index == index && i.kind == IfaceKind::Tunnel)
}

/// Tells one 192.168.1.1 from another.
pub fn router_mac(route: &Route) -> Option<Mac> {
    unsafe {
        let mut row: MIB_IPNET_ROW2 = zeroed();
        row.Address = to_sockaddr(route.gateway.into());
        row.InterfaceIndex = route.iface;
        if GetIpNetEntry2(&mut row) != NO_ERROR || row.PhysicalAddressLength != 6 {
            row = zeroed();
            row.Address = to_sockaddr(route.gateway.into());
            row.InterfaceIndex = route.iface;
            if ResolveIpNetEntry2(&mut row, null()) != NO_ERROR || row.PhysicalAddressLength != 6 {
                return None;
            }
        }
        let m = row.PhysicalAddress;
        let mac = Mac([m[0], m[1], m[2], m[3], m[4], m[5]]);
        (mac.0 != [0; 6]).then_some(mac)
    }
}

/// Asks the network, not the table of known neighbours: that one still lists a
/// router that was unplugged a minute ago.
pub fn router_on_wire(route: &Route) -> bool {
    unsafe {
        let mut row: MIB_IPNET_ROW2 = zeroed();
        row.Address = to_sockaddr(route.gateway.into());
        row.InterfaceIndex = route.iface;
        ResolveIpNetEntry2(&mut row, null()) == NO_ERROR && row.PhysicalAddressLength > 0
    }
}

struct IcmpHandle(HANDLE);

impl Drop for IcmpHandle {
    fn drop(&mut self) {
        unsafe { IcmpCloseHandle(self.0) };
    }
}

/// One ping. Needs no administrator rights.
pub fn echo(to: IpAddr, hop_limit: Option<u8>, timeout: Duration) -> Echo {
    const DATA: [u8; 32] = *b"network-doctor network-doctor 32";
    let options = IP_OPTION_INFORMATION {
        Ttl: hop_limit.unwrap_or(128),
        Tos: 0,
        Flags: 0,
        OptionsSize: 0,
        OptionsData: null_mut(),
    };
    // Room for the reply, the echoed data and an ICMP error, aligned for the structures.
    let mut reply = [0u64; 32];
    let reply_size = size_of_val(&reply) as u32;
    let timeout = timeout.as_millis() as u32;
    let (data, data_size) = (DATA.as_ptr().cast::<c_void>(), DATA.len() as u16);

    let handle = match to {
        IpAddr::V4(_) => unsafe { IcmpCreateFile() },
        IpAddr::V6(_) => unsafe { Icmp6CreateFile() },
    };
    if handle == INVALID_HANDLE_VALUE {
        return Echo::Lost;
    }
    let handle = IcmpHandle(handle);

    let started = Instant::now();
    let (replies, status, rtt, from) = unsafe {
        match to {
            IpAddr::V4(v4) => {
                let n = IcmpSendEcho(
                    handle.0,
                    u32::from_ne_bytes(v4.octets()),
                    data,
                    data_size,
                    &options,
                    reply.as_mut_ptr().cast(),
                    reply_size,
                    timeout,
                );
                let r = reply.as_ptr().cast::<ICMP_ECHO_REPLY>().read();
                (n, r.Status, r.RoundTripTime, IpAddr::V4(Ipv4Addr::from(r.Address.to_ne_bytes())))
            }
            IpAddr::V6(_) => {
                let source = to_sockaddr(IpAddr::V6(Ipv6Addr::UNSPECIFIED)).Ipv6;
                let target = to_sockaddr(to).Ipv6;
                let n = Icmp6SendEcho2(
                    handle.0,
                    null_mut(),
                    None,
                    null(),
                    &source,
                    &target,
                    data,
                    data_size,
                    &options,
                    reply.as_mut_ptr().cast(),
                    reply_size,
                    timeout,
                );
                let r = reply.as_ptr().cast::<ICMPV6_ECHO_REPLY_LH>().read_unaligned();
                (n, r.Status, r.RoundTripTime, to)
            }
        }
    };
    let measured = started.elapsed().as_secs_f32() * 1000.0;
    match (replies, status) {
        (0, _) => Echo::Lost,
        // The system rounds down to whole milliseconds; our own clock adds the rest,
        // within the millisecond so that a busy computer cannot distort it.
        (_, IP_SUCCESS) => Echo::Reply(measured.clamp(rtt as f32, rtt as f32 + 1.0)),
        (_, IP_TTL_EXPIRED_TRANSIT) => Echo::Expired(from, measured),
        _ => Echo::Lost,
    }
}

/// Calls back on every change of an address, interface or route. Costs nothing in between.
pub struct NetworkWatch {
    handles: [HANDLE; 2],
    context: *mut Callback,
}

type Callback = Box<dyn Fn() + Send + Sync>;

// The handles are only closed, and the context only freed, in drop.
unsafe impl Send for NetworkWatch {}
unsafe impl Sync for NetworkWatch {}

unsafe extern "system" fn interface_changed(context: *const c_void, _: *const MIB_IPINTERFACE_ROW, _: i32) {
    unsafe { (*context.cast::<Callback>())() };
}

unsafe extern "system" fn route_changed(context: *const c_void, _: *const MIB_IPFORWARD_ROW2, _: i32) {
    unsafe { (*context.cast::<Callback>())() };
}

pub fn watch_network(changed: impl Fn() + Send + Sync + 'static) -> NetworkWatch {
    let context = Box::into_raw(Box::new(Box::new(changed) as Callback));
    let mut handles = [null_mut(); 2];
    unsafe {
        let c = context.cast_const().cast();
        NotifyIpInterfaceChange(AF_UNSPEC, Some(interface_changed), c, false, &mut handles[0]);
        NotifyRouteChange2(AF_UNSPEC, Some(route_changed), c, false, &mut handles[1]);
    }
    NetworkWatch { handles, context }
}

impl Drop for NetworkWatch {
    fn drop(&mut self) {
        unsafe {
            // Waits for a callback that is still running.
            for handle in self.handles.into_iter().filter(|h| !h.is_null()) {
                CancelMibChangeNotify2(handle);
            }
            drop(Box::from_raw(self.context));
        }
    }
}

/// Whether numbers are written 1,5 here.
pub fn decimal_comma() -> bool {
    use windows_sys::Win32::Globalization::{GetLocaleInfoEx, LOCALE_SDECIMAL};
    let mut sign = [0u16; 8];
    unsafe { GetLocaleInfoEx(null(), LOCALE_SDECIMAL, sign.as_mut_ptr(), sign.len() as i32) };
    sign[0] == u16::from(b',')
}

pub fn is_admin() -> bool {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elevation: TOKEN_ELEVATION = zeroed();
        let mut size = 0;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&raw mut elevation).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        );
        CloseHandle(token);
        ok != 0 && elevation.TokenIsElevated != 0
    }
}

/// The DNS servers in the order the system asks them.
pub fn dns_servers() -> Vec<IpAddr> {
    let route = default_route();
    let mut interfaces = interfaces();
    // A VPN brings its own servers, and those win while it is up.
    interfaces.sort_by_key(|i| {
        (i.kind != IfaceKind::Tunnel || i.gateways.is_empty(), route.is_none_or(|r| r.iface != i.index))
    });
    interfaces.into_iter().find(|i| !i.dns.is_empty()).map(|i| i.dns).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_interface_types() {
        let real = Some(Mac([0x60, 0xcf, 0x84, 1, 2, 3]));
        assert_eq!(kind_of(IF_TYPE_ETHERNET_CSMACD, real), IfaceKind::Ethernet);
        assert_eq!(kind_of(IF_TYPE_IEEE80211, real), IfaceKind::Wifi);
        // OpenVPN's TAP driver says it is Ethernet, Wintun says it is virtual.
        let tap = Some(Mac([0, 0xff, 1, 2, 3, 4]));
        assert_eq!(kind_of(IF_TYPE_ETHERNET_CSMACD, tap), IfaceKind::Tunnel);
        assert_eq!(kind_of(IF_TYPE_PROP_VIRTUAL, None), IfaceKind::Tunnel);
    }

    #[test]
    fn loopback_answers_and_the_clock_makes_sense() {
        for ip in ["127.0.0.1", "::1"] {
            match echo(ip.parse().unwrap(), None, Duration::from_secs(1)) {
                Echo::Reply(ms) => assert!((0.0..=2.0).contains(&ms), "{ip}: {ms}"),
                other => panic!("{ip}: {other:?}"),
            }
        }
    }

    #[test]
    fn an_address_nobody_has_is_lost() {
        assert_eq!(echo("192.0.2.1".parse().unwrap(), None, Duration::from_millis(300)), Echo::Lost);
    }

    /// Prints what this computer reports. Run with `--ignored --nocapture`.
    #[test]
    #[ignore = "reads the real network"]
    fn show_this_computer() {
        let t = Instant::now();
        let route = default_route();
        println!("route {route:?} in {:?}", t.elapsed());
        for i in interfaces() {
            println!("{i:#?}");
        }
        println!("vpn {} admin {} dns {:?}", vpn_active(), is_admin(), dns_servers());
        if let Some(route) = route {
            println!("mac known: {}", router_mac(&route).is_some());
        }
        for hop in 1..=4 {
            println!("hop {hop}: {:?}", echo("1.1.1.1".parse().unwrap(), Some(hop), Duration::from_secs(1)));
        }
        for ip in ["1.1.1.1", "2606:4700:4700::1111"] {
            println!("{ip}: {:?}", echo(ip.parse().unwrap(), None, Duration::from_secs(1)));
        }
    }
}
