use std::{
    io::Read,
    sync::LazyLock,
    time::{Duration, Instant},
};

use ureq::{
    Agent,
    config::IpFamily,
    tls::{RootCerts, TlsConfig},
};

use crate::{Error, job::Cancel};

const USER_AGENT: &str = concat!("network-doctor/", env!("CARGO_PKG_VERSION"));

fn build(family: IpFamily, timeout: Duration) -> Agent {
    Agent::config_builder()
        .user_agent(USER_AGENT)
        .ip_family(family)
        // The system's certificates, so that company networks which inspect traffic work.
        .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build())
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_recv_response(Some(Duration::from_secs(10)))
        .timeout_global(Some(timeout))
        .build()
        .into()
}

pub fn agent(timeout: Duration) -> Agent {
    build(IpFamily::Any, timeout)
}

pub fn failure(error: &ureq::Error) -> Error {
    use ureq::Error::*;
    match error {
        Timeout(_) | HostNotFound | ConnectionFailed => Error::NoAnswer,
        Io(e) if e.kind() == std::io::ErrorKind::ConnectionReset => Error::ConnectionLost,
        Io(_) => Error::NoAnswer,
        _ => Error::ServerError,
    }
}

pub fn status_error(status: u16) -> Error {
    if status == 429 { Error::TooManyRequests } else { Error::ServerError }
}

/// A hotel or café login page answers every plain request itself, so one that
/// should come back empty comes back as a page or a redirect.
pub fn behind_login_page() -> bool {
    let agent: Agent = Agent::config_builder()
        .user_agent(USER_AGENT)
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .proxy(None)
        .timeout_global(Some(Duration::from_secs(3)))
        .build()
        .into();
    match agent.get("http://connectivitycheck.gstatic.com/generate_204").call() {
        Ok(r) => r.status().as_u16() != 204 && r.status().as_u16() < 400,
        Err(_) => false,
    }
}

pub const SPEED_HOST: &str = "https://speed.cloudflare.com";

pub struct Transfer {
    pub mbps: Option<f32>,
    pub bytes: u64,
}

/// Downloads `bytes` over IPv4 or IPv6 only, for the monitor. A line too slow to
/// finish in time still gets a figure.
pub fn probe(v6: bool, bytes: u64, cancel: &Cancel) -> Transfer {
    const LIMIT: Duration = Duration::from_secs(20);
    static V4: LazyLock<Agent> = LazyLock::new(|| build(IpFamily::Ipv4Only, Duration::from_secs(40)));
    static V6: LazyLock<Agent> = LazyLock::new(|| build(IpFamily::Ipv6Only, Duration::from_secs(40)));
    let mut out = Transfer { mbps: None, bytes: 0 };

    let agent = if v6 { &*V6 } else { &*V4 };
    let Ok(response) = agent.get(format!("{SPEED_HOST}/__down?bytes={bytes}")).call() else { return out };
    if response.status() != 200 {
        return out;
    }
    let mut reader = response.into_body().into_reader();
    let mut buffer = vec![0; 32 * 1024];
    let started = Instant::now();
    let finished = loop {
        match reader.read(&mut buffer) {
            Ok(0) => break true,
            Ok(n) => out.bytes += n as u64,
            Err(_) => break false,
        }
        if cancel.is_cancelled() {
            return out;
        }
        if started.elapsed() > LIMIT {
            break true;
        }
    };
    if finished && out.bytes > 0 {
        out.mbps = Some(mbps(out.bytes, started.elapsed()));
    }
    out
}

pub fn mbps(bytes: u64, time: Duration) -> f32 {
    (bytes as f64 * 8.0 / 1e6 / time.as_secs_f64().max(0.001)) as f32
}
