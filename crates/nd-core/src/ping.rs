use std::{
    io::ErrorKind,
    net::{IpAddr, SocketAddr, TcpStream},
    sync::{
        atomic::{AtomicU32, Ordering::Relaxed},
        mpsc,
    },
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

/// The longest round trip to the internet seen so far, in microseconds. It says
/// how long a missing answer is worth waiting for: a second and a half on a
/// good line, the full time on one where answers take seconds.
#[derive(Default)]
pub struct Pace(AtomicU32);

impl Pace {
    const SHORTEST: Duration = Duration::from_millis(1500);

    pub fn note(&self, ms: f32) {
        self.0.fetch_max((ms * 1000.0).max(1.0) as u32, Relaxed);
    }

    /// None while nothing has answered.
    pub fn slowest(&self) -> Option<Duration> {
        Some(self.0.load(Relaxed)).filter(|us| *us > 0).map(|us| Duration::from_micros(us.into()))
    }

    fn patience(slowest: Option<Duration>) -> Duration {
        slowest.map_or(PING_TIMEOUT, |s| (s * 6).clamp(Self::SHORTEST, PING_TIMEOUT))
    }
}

/// Like `ping`, but a lost answer does not hold up the rest for longer than the
/// line gives reason to. `far` means that the answers tell the pace of the line;
/// those of the router do not, it can be fast while the internet crawls.
pub fn paced(ip: IpAddr, count: u32, gap: Duration, cancel: &Cancel, pace: &Pace, far: bool) -> Stats {
    paced_by(count, gap, cancel, pace, far, move || sys::echo(ip, None, PING_TIMEOUT))
}

fn paced_by(
    count: u32,
    gap: Duration,
    cancel: &Cancel,
    pace: &Pace,
    far: bool,
    echo: impl Fn() -> Echo + Clone + Send + 'static,
) -> Stats {
    let (tx, rx) = mpsc::channel();
    let started = Instant::now();
    for i in 0..count {
        let (tx, cancel, echo) = (tx.clone(), cancel.clone(), echo.clone());
        // Not scoped: one that still waits for its answer must not hold us up.
        let _ = thread::Builder::new().stack_size(128 * 1024).spawn(move || {
            thread::sleep((gap * i).saturating_sub(started.elapsed()));
            let answer = if cancel.is_cancelled() { Echo::Lost } else { echo() };
            let _ = tx.send((i as usize, answer));
        });
    }
    drop(tx);

    let own = Pace::default();
    let mut answers = vec![None; count as usize];
    while answers.contains(&None) && !cancel.is_cancelled() {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok((i, answer)) => {
                if let Echo::Reply(ms) = answer {
                    own.note(ms);
                    if far {
                        pace.note(ms);
                    }
                }
                answers[i] = Some(answer);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        let patience = Pace::patience(own.slowest().max(pace.slowest()));
        let settled =
            |(i, a): (usize, &Option<Echo>)| a.is_some() || started.elapsed() > gap * i as u32 + patience;
        if answers.iter().enumerate().all(settled) {
            break;
        }
    }
    let times: Vec<_> =
        answers.iter().filter_map(|a| if let Some(Echo::Reply(ms)) = a { Some(*ms) } else { None }).collect();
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

/// Whether a machine is there: refusing a connection is an answer too.
pub fn tcp_present(ip: IpAddr, port: u16) -> Attempt {
    Box::new(move || match TcpStream::connect_timeout(&SocketAddr::new(ip, port), TCP_TIMEOUT) {
        Ok(_) => true,
        Err(e) => e.kind() == ErrorKind::ConnectionRefused,
    })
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
    first(attempts.into_iter().map(|a| move || a().then_some(()))).is_some()
}

/// The same for questions with an answer.
pub fn first<T: Send + 'static>(
    attempts: impl IntoIterator<Item = impl FnOnce() -> Option<T> + Send + 'static>,
) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    for attempt in attempts {
        let tx = tx.clone();
        thread::spawn(move || {
            let _ = tx.send(attempt());
        });
    }
    drop(tx);
    rx.into_iter().flatten().next()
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

    /// Eight pings, 50 ms apart; `reply` gives the answer time of each in ms.
    fn line(pace: &Pace, far: bool, reply: fn(u32) -> Option<u64>) -> (Stats, Duration) {
        let next = std::sync::Arc::new(AtomicU32::new(0));
        let started = Instant::now();
        let stats = paced_by(8, Duration::from_millis(50), &Cancel::default(), pace, far, move || {
            let ms = reply(next.fetch_add(1, Relaxed));
            thread::sleep(ms.map_or(PING_TIMEOUT, Duration::from_millis));
            ms.map_or(Echo::Lost, |ms| Echo::Reply(ms as f32))
        });
        (stats, started.elapsed())
    }

    #[test]
    fn a_lost_ping_holds_up_a_good_line_only_briefly() {
        let (s, took) = line(&Pace::default(), true, |i| (i != 7).then_some(20));
        assert_eq!((s.sent, s.lost), (8, 1));
        assert!((1800..2600).contains(&took.as_millis()), "{took:?}");
    }

    #[test]
    fn late_answers_on_a_bad_line_still_count() {
        // The first ones say that this line takes its time.
        let (s, took) = line(&Pace::default(), true, |i| Some(if i < 4 { 900 } else { 4200 }));
        assert_eq!(s.lost, 0, "{took:?}");
    }

    #[test]
    fn silence_is_only_cut_short_when_others_answer() {
        let pace = Pace::default();
        let (s, took) = line(&pace, true, |_| None);
        assert_eq!(s.lost, 8);
        assert!(took >= PING_TIMEOUT, "{took:?}");
        // The router answers at once, which says nothing about the internet.
        assert_eq!(line(&pace, false, |_| Some(1)).0.lost, 0);
        assert_eq!(pace.slowest(), None);
        pace.note(30.0);
        let (s, took) = line(&pace, true, |_| None);
        assert!(s.lost == 8 && took < Duration::from_secs(3), "{took:?}");
    }
}
