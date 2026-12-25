//! A speed test server on this computer behind a made-up bad line. All
//! connections share the line, as they would a real one.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug)]
pub struct Line {
    pub mbps: f32,
    /// Before every answer: the round trip.
    pub delay: Duration,
    /// Works for the first time, then goes silent for the second, over and over.
    pub pause: Option<(Duration, Duration)>,
    /// Cuts a connection after this many bytes.
    pub drop_after: Option<u64>,
}

impl Default for Line {
    fn default() -> Self {
        Self { mbps: 50.0, delay: Duration::from_millis(20), pause: None, drop_after: None }
    }
}

struct Shared {
    line: Line,
    started: Instant,
    /// When the line is free again.
    free_at: Mutex<Instant>,
    stop: AtomicBool,
}

impl Shared {
    /// Waits until this many bytes have passed through.
    fn pass(&self, bytes: usize) {
        if let Some((works, silent)) = self.line.pause {
            let cycle = works + silent;
            let into = Duration::from_secs_f64(self.started.elapsed().as_secs_f64() % cycle.as_secs_f64());
            if into > works {
                thread::sleep(cycle - into);
            }
        }
        let time = Duration::from_secs_f64(bytes as f64 * 8.0 / 1e6 / f64::from(self.line.mbps));
        let until = {
            let mut free_at = self.free_at.lock().unwrap();
            // On a busy computer sleeps run late. A line does not, so that is made up for.
            *free_at = (*free_at).max(Instant::now() - Duration::from_millis(100)) + time;
            *free_at
        };
        thread::sleep(until.saturating_duration_since(Instant::now()));
    }

    /// Small enough that a slow line trickles instead of jumping.
    fn piece(&self) -> usize {
        ((self.line.mbps * 1e6 / 8.0 * 0.02) as usize).clamp(256, 64 * 1024)
    }
}

pub struct SlowServer {
    address: SocketAddr,
    shared: Arc<Shared>,
}

impl SlowServer {
    pub fn start(line: Line) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let shared = Arc::new(Shared {
            line,
            started: Instant::now(),
            free_at: Mutex::new(Instant::now()),
            stop: AtomicBool::new(false),
        });
        let server = shared.clone();
        thread::spawn(move || {
            for connection in listener.incoming().flatten() {
                if server.stop.load(Relaxed) {
                    return;
                }
                let shared = server.clone();
                thread::spawn(move || serve(&connection, &shared));
            }
        });
        Self { address, shared }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }
}

impl Drop for SlowServer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        // Wakes the listener, which then closes the port.
        let _ = TcpStream::connect(self.address);
        thread::sleep(Duration::from_millis(20));
    }
}

/// Requests on one connection, until something ends it.
fn serve(connection: &TcpStream, shared: &Shared) -> Option<()> {
    let _ = connection.set_nodelay(true);
    let mut reader = BufReader::with_capacity(1024, connection);
    let mut writer = connection;
    let mut left_to_live = shared.line.drop_after.unwrap_or(u64::MAX);
    let mut passed = |n: usize| {
        shared.pass(n);
        left_to_live = left_to_live.saturating_sub(n as u64);
        if left_to_live == 0 || shared.stop.load(Relaxed) {
            let _ = connection.shutdown(Shutdown::Both);
            return None;
        }
        Some(())
    };
    let piece = shared.piece();
    let mut buffer = vec![0; piece];
    loop {
        let mut request = String::new();
        reader.read_line(&mut request).ok().filter(|n| *n > 0)?;
        let (mut length, mut from) = (0u64, 0u64);
        loop {
            let mut header = String::new();
            reader.read_line(&mut header).ok().filter(|n| *n > 0)?;
            if header.trim().is_empty() {
                break;
            }
            let header = header.to_lowercase();
            if let Some(v) = header.strip_prefix("content-length:") {
                length = v.trim().parse().ok()?;
            }
            if let Some(v) = header.strip_prefix("range: bytes=") {
                from = v.trim().trim_end_matches('-').parse().ok()?;
            }
        }
        if request.starts_with("POST") {
            while length > 0 {
                let n = reader.read(&mut buffer[..piece.min(length as usize)]).ok().filter(|n| *n > 0)?;
                passed(n)?;
                length -= n as u64;
            }
            thread::sleep(shared.line.delay);
            writer.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").ok()?;
        } else {
            let mut bytes: u64 = request.split("bytes=").nth(1)?.split_whitespace().next()?.parse().ok()?;
            thread::sleep(shared.line.delay);
            bytes = bytes.checked_sub(from)?;
            let status = if from > 0 { "206 Partial Content" } else { "200 OK" };
            write!(writer, "HTTP/1.1 {status}\r\nContent-Length: {bytes}\r\n\r\n").ok()?;
            while bytes > 0 {
                let n = piece.min(bytes as usize);
                passed(n)?;
                writer.write_all(&buffer[..n]).ok()?;
                bytes -= n as u64;
            }
        }
    }
}
