use std::{
    io::{self, Read},
    sync::{OnceLock, mpsc},
    thread,
    time::{Duration, Instant},
};

use ureq::{
    Agent, Body,
    config::{Config, ConfigBuilder, IpFamily},
    http::Response,
    tls::{RootCerts, TlsConfig},
    typestate::AgentScope,
};

use crate::{Error, job::Cancel};

const USER_AGENT: &str = concat!("network-doctor/", env!("CARGO_PKG_VERSION"));

/// Finding a server and shaking hands takes several round trips. On the lines
/// this app is made for each can take seconds, so there is no limit on the
/// whole: only on hearing nothing.
const CONNECT: Duration = Duration::from_secs(30);
const ANSWER: Duration = Duration::from_secs(60);
const SILENCE: Duration = Duration::from_secs(60);

fn patient(family: IpFamily) -> ConfigBuilder<AgentScope> {
    Agent::config_builder()
        .user_agent(USER_AGENT)
        .ip_family(family)
        // The system's certificates, so that company networks which inspect traffic work.
        .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build())
        .http_status_as_error(false)
        .timeout_connect(Some(CONNECT))
        .timeout_recv_response(Some(ANSWER))
}

fn agent(config: Config) -> Agent {
    config.into()
}

pub fn patient_agent() -> Agent {
    agent(patient(IpFamily::Any).build())
}

pub fn failure(error: &ureq::Error) -> Error {
    use ureq::Error::*;
    match error {
        Io(e) if e.kind() == io::ErrorKind::ConnectionRefused => Error::NoAnswer,
        Io(_) => Error::ConnectionLost,
        Timeout(_) | HostNotFound | ConnectionFailed => Error::NoAnswer,
        // The other side hung up in the middle of its answer.
        Protocol(_) => Error::ConnectionLost,
        _ => Error::ServerError,
    }
}

pub fn status_error(status: u16) -> Error {
    if status == 429 { Error::TooManyRequests } else { Error::ServerError }
}

/// The body in pieces. Reading happens on a thread of its own, because a read
/// from a dead connection never returns, and must not take us with it.
pub struct Pieces(mpsc::Receiver<io::Result<Vec<u8>>>);

impl Pieces {
    pub fn of(response: Response<Body>) -> Self {
        let (tx, rx) = mpsc::sync_channel(4);
        thread::spawn(move || {
            let mut body = response.into_body().into_reader();
            loop {
                let mut piece = vec![0; 32 * 1024];
                let result = body.read(&mut piece).map(|n| {
                    piece.truncate(n);
                    piece
                });
                let last = result.as_ref().map_or(true, Vec::is_empty);
                if tx.send(result).is_err() || last {
                    return;
                }
            }
        });
        Self(rx)
    }

    /// None at the end.
    pub fn next(&self, cancel: &Cancel, until: Option<Instant>) -> Result<Option<Vec<u8>>, Error> {
        let silent_at = Instant::now() + SILENCE;
        loop {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            match self.0.recv_timeout(Duration::from_millis(100)) {
                Ok(Ok(piece)) => return Ok(Some(piece).filter(|p| !p.is_empty())),
                Ok(Err(_)) | Err(mpsc::RecvTimeoutError::Disconnected) => return Err(Error::ConnectionLost),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            let now = Instant::now();
            if now > silent_at || until.is_some_and(|u| now > u) {
                return Err(Error::NoAnswer);
            }
        }
    }
}

/// A hotel or café login page answers every plain request itself, so one that
/// should come back empty comes back as a page or a redirect.
pub fn behind_login_page() -> bool {
    let quick = Agent::config_builder()
        .user_agent(USER_AGENT)
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .proxy(None)
        .timeout_global(Some(Duration::from_secs(8)))
        .build();
    match agent(quick).get("http://connectivitycheck.gstatic.com/generate_204").call() {
        Ok(r) => r.status().as_u16() != 204 && r.status().as_u16() < 400,
        Err(_) => false,
    }
}

pub const SPEED_SERVER: &str = "https://speed.cloudflare.com";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Transfer {
    pub mbps: Option<f32>,
    pub bytes: u64,
    pub time: Duration,
}

/// Long enough for a figure at any speed; a slow line is not made to finish.
pub const PROBE_LIMIT: Duration = Duration::from_secs(20);

/// Downloads up to `bytes` over IPv4 or IPv6 only, for the monitor.
pub fn probe(v6: bool, bytes: u64, cancel: &Cancel) -> Transfer {
    static AGENTS: [OnceLock<Agent>; 2] = [const { OnceLock::new() }; 2];
    let probing = AGENTS[usize::from(v6)].get_or_init(|| {
        // Pings just came back, so the line is up. The next check must not wait for minutes.
        let (connect, answer) = (Duration::from_secs(15), Duration::from_secs(20));
        let family = if v6 { IpFamily::Ipv6Only } else { IpFamily::Ipv4Only };
        let config = patient(family).timeout_connect(Some(connect)).timeout_recv_response(Some(answer));
        agent(config.build())
    });
    probe_from(probing, SPEED_SERVER, bytes, cancel)
}

fn probe_from(agent: &Agent, server: &str, bytes: u64, cancel: &Cancel) -> Transfer {
    let mut out = Transfer::default();
    let Ok(response) = agent.get(format!("{server}/__down?bytes={bytes}")).call() else { return out };
    if response.status() != 200 {
        return out;
    }
    let pieces = Pieces::of(response);
    let started = Instant::now();
    let end = started + PROBE_LIMIT;
    while let Ok(Some(piece)) = pieces.next(cancel, Some(end)) {
        out.bytes += piece.len() as u64;
        out.time = started.elapsed();
        if out.time > PROBE_LIMIT {
            break;
        }
    }
    // Cut short is fine, as long as it says something: a few seconds, or most of what was asked for.
    let enough = out.bytes >= bytes || out.time > Duration::from_secs(3);
    if enough && out.bytes > 0 && !cancel.is_cancelled() {
        out.mbps = Some(mbps(out.bytes, out.time));
    }
    out
}

pub fn mbps(bytes: u64, time: Duration) -> f32 {
    (bytes as f64 * 8.0 / 1e6 / time.as_secs_f64().max(0.001)) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slow_server::{Line, SlowServer};

    #[test]
    fn the_monitor_measures_a_crawling_line() {
        let server =
            SlowServer::start(Line { mbps: 0.1, delay: Duration::from_millis(800), ..Line::default() });
        let t = probe_from(&patient_agent(), &server.url(), 1_000_000, &Cancel::default());
        assert!(t.mbps.is_some_and(|m| (0.085..0.115).contains(&m)), "{t:?}");
        assert!(t.bytes < 300_000 && t.time < Duration::from_secs(22), "{t:?}");
    }

    #[test]
    fn a_cut_off_probe_says_nothing_unless_it_ran_for_a_while() {
        let line = Line { mbps: 20.0, drop_after: Some(100_000), ..Line::default() };
        let server = SlowServer::start(line);
        assert_eq!(probe_from(&patient_agent(), &server.url(), 1_000_000, &Cancel::default()).mbps, None);
        let line = Line { mbps: 0.2, drop_after: Some(100_000), ..Line::default() };
        let server = SlowServer::start(line);
        let t = probe_from(&patient_agent(), &server.url(), 1_000_000, &Cancel::default());
        assert!(t.mbps.is_some_and(|m| (0.17..0.23).contains(&m)), "{t:?}");
    }
}
