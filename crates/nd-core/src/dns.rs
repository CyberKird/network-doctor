//! DNS measured on the wire. The system answers known names from its cache for
//! minutes after DNS has died, so its word alone proves nothing.

use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket},
    sync::{
        atomic::{AtomicU16, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    Error,
    job::Worker,
    sys,
    types::{DnsProvider, DnsRow},
};

pub const PUBLIC_V4: [IpAddr; 2] = [ip4(1, 1, 1, 1), ip4(8, 8, 8, 8)];
pub const PUBLIC_V6: [IpAddr; 2] = [
    IpAddr::V6(Ipv6Addr::new(0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111)),
    IpAddr::V6(Ipv6Addr::new(0x2001, 0x4860, 0x4860, 0, 0, 0, 0, 0x8888)),
];

const PROVIDERS: [(DnsProvider, IpAddr); 4] = [
    (DnsProvider::Cloudflare, ip4(1, 1, 1, 1)),
    (DnsProvider::Google, ip4(8, 8, 8, 8)),
    (DnsProvider::Quad9, ip4(9, 9, 9, 9)),
    (DnsProvider::OpenDns, ip4(208, 67, 222, 222)),
];

/// Popular names, so the resolver has them ready: the case people live in.
const NAMES: [&str; 5] = ["google.com", "wikipedia.org", "amazon.com", "github.com", "netflix.com"];

const fn ip4(a: u8, b: u8, c: u8, d: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(a, b, c, d))
}

fn question(id: u16, name: &str) -> Vec<u8> {
    let mut q = Vec::with_capacity(18 + name.len());
    q.extend(id.to_be_bytes());
    // Recursion desired, one question.
    q.extend([0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]);
    for label in name.split('.') {
        q.push(label.len() as u8);
        q.extend(label.as_bytes());
    }
    // End of name, type A, class IN.
    q.extend([0, 0, 1, 0, 1]);
    q
}

/// "No such name" is an answer too; "I cannot" (SERVFAIL, REFUSED) is not.
fn is_answer(id: u16, packet: &[u8]) -> bool {
    packet.len() >= 12
        && packet[..2] == id.to_be_bytes()
        && packet[2] & 0x80 != 0
        && matches!(packet[3] & 0x0f, 0 | 3)
}

const REPEAT: Duration = Duration::from_secs(2);
/// Overloaded lines answer after four seconds and more.
pub const PATIENCE: Duration = Duration::from_secs(6);
/// A lookup by the system can take several questions.
const LOOKUP: Duration = Duration::from_secs(12);

/// Asks one server directly. The answer time in ms, or None if it gave none.
pub fn ask(server: IpAddr, name: &str, timeout: Duration) -> Option<f32> {
    static NEXT: AtomicU16 = AtomicU16::new(1);
    let id = NEXT.fetch_add(0x9e37, Ordering::Relaxed) ^ std::process::id() as u16;
    let any: SocketAddr = match server {
        IpAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
        IpAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
    };
    let socket = UdpSocket::bind(any).ok()?;
    socket.connect((server, 53)).ok()?;
    let question = question(id, name);
    let started = Instant::now();
    let mut packet = [0; 512];
    let mut sent = 0;
    while started.elapsed() < timeout {
        // Packets get lost, and nobody sends this one again for us.
        if started.elapsed() >= REPEAT * sent {
            socket.send(&question).ok()?;
            sent += 1;
        }
        let wait =
            (REPEAT * sent).min(timeout).saturating_sub(started.elapsed()).max(Duration::from_millis(1));
        socket.set_read_timeout(Some(wait)).ok()?;
        match socket.recv(&mut packet) {
            Ok(n) if is_answer(id, &packet[..n]) => return Some(started.elapsed().as_secs_f32() * 1000.0),
            // The server answered that it cannot.
            Ok(n) if n >= 12 && packet[..2] == id.to_be_bytes() => return None,
            Ok(_) => {}
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
            // "Port unreachable": nobody listens there.
            Err(_) => return None,
        }
    }
    None
}

/// Looks a name up the way every program does, cache included. Stops waiting
/// when `give_up` says so.
pub fn resolve(name: &str, give_up: &dyn Fn() -> bool) -> Option<IpAddr> {
    let target = (name.to_owned(), 0u16);
    // The system call cannot be interrupted, so it may outlive our patience.
    let first = move || target.to_socket_addrs().ok().and_then(|mut a| a.next()).map(|a| a.ip());
    first_of([Box::new(first) as Box<dyn FnOnce() -> _ + Send>], give_up)
}

/// The first result that is there, within the time a lookup may take.
fn first_of<T: Send + 'static>(
    attempts: impl IntoIterator<Item = Box<dyn FnOnce() -> Option<T> + Send>>,
    give_up: &dyn Fn() -> bool,
) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    for attempt in attempts {
        let tx = tx.clone();
        thread::spawn(move || {
            let _ = tx.send(attempt());
        });
    }
    drop(tx);
    let end = Instant::now() + LOOKUP;
    while Instant::now() < end && !give_up() {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Some(result)) => return Some(result),
            Ok(None) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
    None
}

/// Whether names resolve right now, past every cache: nobody ever asked for
/// these names, and their domains answer for any subdomain.
pub fn works(give_up: &dyn Fn() -> bool) -> bool {
    let fresh = format!("nd-{:x}", jiff::Timestamp::now().as_nanosecond());
    let lookup = |domain: &str| {
        let target = (format!("{fresh}.{domain}"), 0u16);
        Box::new(move || target.to_socket_addrs().ok()?.next().map(|_| ())) as Box<dyn FnOnce() -> _ + Send>
    };
    // For networks that block both domains: the servers in use, asked directly.
    // Not a popular name as it is: a router answers those from its cache after
    // its own source has died. "No such name" is all we want to hear.
    let unknown = format!("{fresh}.{}", NAMES[0]);
    let direct = move || ask(sys::dns_servers().into_iter().next()?, &unknown, PATIENCE).map(|_| ());
    first_of([lookup("github.io"), lookup("netlify.app"), Box::new(direct)], give_up).is_some()
}

/// Missing answers count as infinitely slow, so a server that mostly fails has no figure.
fn median(mut times: Vec<Option<f32>>) -> Option<f32> {
    times.sort_by(|a, b| a.unwrap_or(f32::INFINITY).total_cmp(&b.unwrap_or(f32::INFINITY)));
    times.get(times.len() / 2).copied().flatten()
}

/// The public resolvers and the server in use, each asked directly.
pub fn benchmark(cx: &Worker<DnsRow>) -> Result<Vec<DnsRow>, Error> {
    let in_use = sys::dns_servers();
    // IPv4 first: on most routers the IPv6 one is the same box under a longer name.
    let current = in_use.iter().find(|s| s.is_ipv4()).or(in_use.first()).copied();

    let mut servers = PROVIDERS.to_vec();
    servers
        .extend(current.filter(|c| !PROVIDERS.iter().any(|p| p.1 == *c)).map(|c| (DnsProvider::System, c)));

    let mut rows: Vec<DnsRow> = thread::scope(|s| {
        let threads: Vec<_> = servers
            .into_iter()
            .map(|(provider, server)| {
                s.spawn(move || {
                    let mut times = Vec::new();
                    for name in NAMES {
                        // Two silent answers in a row, and the rest will not matter.
                        if cx.cancel.is_cancelled() || times == [None, None] {
                            break;
                        }
                        times.push(ask(server, name, PATIENCE));
                    }
                    let row =
                        DnsRow { provider, server, ms: median(times), current: Some(server) == current };
                    cx.report(row);
                    row
                })
            })
            .collect();
        threads.into_iter().filter_map(|t| t.join().ok()).collect()
    });
    cx.check()?;
    rows.sort_by(|a, b| a.ms.unwrap_or(f32::INFINITY).total_cmp(&b.ms.unwrap_or(f32::INFINITY)));
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_a_well_formed_question() {
        let q = question(0x1234, "a.bc");
        assert_eq!(q, [0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1, b'a', 2, b'b', b'c', 0, 0, 1, 0, 1]);
    }

    #[test]
    fn tells_answers_from_refusals_and_strangers() {
        let packet = |id: u16, flags: [u8; 2]| {
            let mut p = id.to_be_bytes().to_vec();
            p.extend(flags);
            p.extend([0; 8]);
            p
        };
        assert!(is_answer(7, &packet(7, [0x81, 0x80])));
        assert!(is_answer(7, &packet(7, [0x81, 0x83])), "NXDOMAIN is an answer");
        assert!(!is_answer(7, &packet(7, [0x81, 0x82])), "SERVFAIL is not");
        assert!(!is_answer(7, &packet(8, [0x81, 0x80])));
        assert!(!is_answer(7, &packet(7, [0x01, 0x00])), "our own question echoed back");
        assert!(!is_answer(7, &[0, 7]));
    }

    #[test]
    fn a_server_that_mostly_fails_has_no_figure() {
        assert_eq!(median(vec![Some(3.0), None, None, None, None]), None);
        assert_eq!(median(vec![Some(30.0), Some(10.0), Some(20.0), None, Some(40.0)]), Some(30.0));
        assert_eq!(median(vec![]), None);
    }
}
