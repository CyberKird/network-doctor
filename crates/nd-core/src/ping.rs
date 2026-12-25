use std::{
    net::{IpAddr, SocketAddr, TcpStream},
    thread,
    time::{Duration, Instant},
};

use crate::{
    job::Cancel,
    sys::{self, Echo, PING_TIMEOUT},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    pub sent: u32,
    pub lost: u32,
    pub ms: Option<f32>,
    pub jitter_ms: f32,
}

impl Stats {
    pub const DEAD: Self = Self { sent: 1, lost: 1, ms: None, jitter_ms: 0.0 };

    pub fn answered(&self) -> bool {
        self.ms.is_some()
    }

    pub fn loss_pct(&self) -> f32 {
        100.0 * self.lost as f32 / self.sent.max(1) as f32
    }

    fn of(sent: u32, times: &[f32]) -> Self {
        if times.is_empty() {
            return Self { sent, lost: sent, ms: None, jitter_ms: 0.0 };
        }
        let steps = times.windows(2).map(|w| (w[1] - w[0]).abs());
        Self {
            sent,
            lost: sent - times.len() as u32,
            ms: Some(times.iter().sum::<f32>() / times.len() as f32),
            jitter_ms: steps.sum::<f32>() / (times.len() - 1).max(1) as f32,
        }
    }
}

/// Several pings in a row. `gap` spreads them out, so that one hiccup does not
/// swallow them all.
pub fn ping(ip: IpAddr, count: u32, gap: Duration, cancel: &Cancel) -> Stats {
    let mut times = Vec::with_capacity(count as usize);
    let mut sent = 0;
    for i in 0..count {
        if cancel.is_cancelled() {
            break;
        }
        if i > 0 {
            thread::sleep(gap);
        }
        sent += 1;
        if let Echo::Reply(ms) = sys::echo(ip, None, PING_TIMEOUT) {
            times.push(ms);
        }
    }
    Stats::of(sent.max(1), &times)
}

pub fn once(ip: IpAddr) -> Option<f32> {
    match sys::echo(ip, None, PING_TIMEOUT) {
        Echo::Reply(ms) => Some(ms),
        _ => None,
    }
}

/// How long a TCP connection takes to open: one round trip. Works where ping is blocked.
pub fn tcp(ip: IpAddr, port: u16, timeout: Duration) -> Option<f32> {
    let started = Instant::now();
    TcpStream::connect_timeout(&SocketAddr::new(ip, port), timeout).ok()?;
    Some(started.elapsed().as_secs_f32() * 1000.0)
}

/// Whether any of these answers. Returns with the first that does.
pub fn any_tcp(targets: &[(IpAddr, u16)], timeout: Duration) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    for &(ip, port) in targets {
        let tx = tx.clone();
        thread::spawn(move || {
            let _ = tx.send(tcp(ip, port, timeout).is_some());
        });
    }
    drop(tx);
    rx.into_iter().any(|open| open)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn averages_and_jitter() {
        let s = Stats::of(4, &[10.0, 14.0, 10.0, 14.0]);
        assert_eq!((s.ms, s.jitter_ms, s.loss_pct()), (Some(12.0), 4.0, 0.0));
        let s = Stats::of(4, &[20.0]);
        assert_eq!((s.ms, s.jitter_ms, s.loss_pct()), (Some(20.0), 0.0, 75.0));
        assert_eq!(Stats::of(3, &[]).loss_pct(), 100.0);
    }
}
