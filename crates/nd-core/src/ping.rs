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

/// Several pings, sent `gap` apart whether or not the last one is back: on a
/// bad line an answer can take seconds, and still counts.
pub fn echoes(ip: IpAddr, hop_limit: Option<u8>, count: u32, gap: Duration, cancel: &Cancel) -> Vec<Echo> {
    thread::scope(|s| {
        let threads: Vec<_> = (0..count)
            .map(|i| {
                let send = move || {
                    thread::sleep(gap * i);
                    if cancel.is_cancelled() { Echo::Lost } else { sys::echo(ip, hop_limit, PING_TIMEOUT) }
                };
                thread::Builder::new().stack_size(128 * 1024).spawn_scoped(s, send)
            })
            .collect();
        let result = |t: std::io::Result<thread::ScopedJoinHandle<_>>| t.ok()?.join().ok();
        threads.into_iter().map(|t| result(t).unwrap_or(Echo::Lost)).collect()
    })
}

pub fn ping(ip: IpAddr, count: u32, gap: Duration, cancel: &Cancel) -> Stats {
    let answers = echoes(ip, None, count, gap, cancel);
    let times: Vec<_> =
        answers.iter().filter_map(|e| if let Echo::Reply(ms) = e { Some(*ms) } else { None }).collect();
    Stats::of(count, &times)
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

/// The system repeats a lost request after one, three and seven seconds.
pub const TCP_TIMEOUT: Duration = Duration::from_secs(8);

pub type Attempt = Box<dyn FnOnce() -> bool + Send>;

pub fn tcp_attempt(ip: IpAddr, port: u16) -> Attempt {
    Box::new(move || tcp(ip, port, TCP_TIMEOUT).is_some())
}

/// Tries everything at once and returns with the first success. Patience only
/// costs time when all of them fail.
pub fn any(attempts: impl IntoIterator<Item = Attempt>) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    for attempt in attempts {
        let tx = tx.clone();
        thread::spawn(move || {
            let _ = tx.send(attempt());
        });
    }
    drop(tx);
    rx.into_iter().any(|ok| ok)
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
