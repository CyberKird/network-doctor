use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
    thread,
    time::{Duration, Instant},
};

use async_channel::{Receiver, Sender};
use futures_channel::oneshot;

use crate::Error;

/// Work running on its own thread. Await it for the result; dropping it does
/// not stop the work, `cancel` does.
#[must_use = "await the job, or keep it to be able to cancel it"]
pub struct Job<T, P = ()> {
    result: oneshot::Receiver<Result<T, Error>>,
    progress: Receiver<P>,
    cancel: Cancel,
}

impl<T, P> Job<T, P> {
    /// Closes by itself when the work ends, so `while let Ok(p) = rx.recv().await` finishes.
    pub fn progress(&self) -> Receiver<P> {
        self.progress.clone()
    }

    /// Stops the work soon. The job then ends with `Error::Cancelled`.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Outlives the job, so a Stop button can hold it while a task awaits the job.
    pub fn canceller(&self) -> Cancel {
        self.cancel.clone()
    }
}

// The progress stream is only ever handed out as a clone, never polled in place.
impl<T, P> Unpin for Job<T, P> {}

impl<T, P> Future for Job<T, P> {
    type Output = Result<T, Error>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        // A dropped sender means the worker panicked.
        Pin::new(&mut self.result).poll(cx).map(|r| r.unwrap_or(Err(Error::Internal)))
    }
}

#[derive(Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// What a worker gets: somewhere to report, and the question whether to go on.
pub(crate) struct Worker<P> {
    progress: Sender<P>,
    pub cancel: Cancel,
}

impl<P> Worker<P> {
    pub fn report(&self, p: P) {
        // Nobody listening is fine.
        let _ = self.progress.try_send(p);
    }

    pub fn check(&self) -> Result<(), Error> {
        if self.cancel.is_cancelled() { Err(Error::Cancelled) } else { Ok(()) }
    }

    pub fn sleep(&self, time: Duration) -> Result<(), Error> {
        let end = Instant::now() + time;
        loop {
            self.check()?;
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            thread::sleep(left.min(Duration::from_millis(50)));
        }
    }
}

pub(crate) fn spawn<T, P>(
    name: &str,
    work: impl FnOnce(&Worker<P>) -> Result<T, Error> + Send + 'static,
) -> Job<T, P>
where
    T: Send + 'static,
    P: Send + 'static,
{
    let (done, result) = oneshot::channel();
    let (tx, progress) = async_channel::unbounded();
    let cancel = Cancel::default();
    let cx = Worker { progress: tx, cancel: cancel.clone() };
    let started = thread::Builder::new().name(format!("nd-{name}")).spawn(move || {
        let result = work(&cx);
        drop(cx);
        let _ = done.send(result);
    });
    // Without a thread the sender is dropped, and the job ends as Internal.
    drop(started);
    Job { result, progress, cancel }
}

#[cfg(test)]
pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    struct Unpark(thread::Thread);
    impl std::task::Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Arc::new(Unpark(thread::current())).into();
    let mut future = std::pin::pin!(future);
    loop {
        match future.as_mut().poll(&mut Context::from_waker(&waker)) {
            Poll::Ready(v) => return v,
            Poll::Pending => thread::park(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_progress_then_the_result() {
        let job = spawn("t", |cx| {
            cx.report(1);
            cx.report(2);
            Ok("done")
        });
        let rx = job.progress();
        assert_eq!(block_on(job), Ok("done"));
        assert_eq!((rx.recv_blocking(), rx.recv_blocking()), (Ok(1), Ok(2)));
        assert!(rx.recv_blocking().is_err());
    }

    #[test]
    fn stops_when_cancelled_and_survives_a_panic() {
        let job: Job<()> = spawn("t", |cx| cx.sleep(Duration::from_secs(60)));
        job.cancel();
        assert_eq!(block_on(job), Err(Error::Cancelled));
        let job: Job<()> = spawn("t", |_| std::panic::resume_unwind(Box::new("boom")));
        assert_eq!(block_on(job), Err(Error::Internal));
    }
}
