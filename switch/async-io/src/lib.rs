// SPDX-License-Identifier: MIT
//! What Bevy uses of async-io, on the Switch: [`Timer::after`], a future ready after a duration
//! (a thread sleeps and wakes it), and [`block_on`]. Nothing waits on files or sockets here.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

/// A future ready at a moment.
#[derive(Debug)]
pub struct Timer {
    at: Instant,
    /// The waker the sleeping thread wakes, once it is started.
    waker: Option<Arc<Mutex<Option<Waker>>>>,
}

impl Timer {
    /// Ready after `duration`.
    pub fn after(duration: Duration) -> Timer {
        Timer {
            at: Instant::now() + duration,
            waker: None,
        }
    }

    /// Ready at `at`.
    pub fn at(at: Instant) -> Timer {
        Timer { at, waker: None }
    }
}

impl Future for Timer {
    type Output = Instant;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Instant> {
        let now = Instant::now();
        if now >= self.at {
            return Poll::Ready(now);
        }
        match &self.waker {
            Some(w) => *w.lock().expect("timer") = Some(cx.waker().clone()),
            None => {
                let w = Arc::new(Mutex::new(Some(cx.waker().clone())));
                let (shared, at) = (w.clone(), self.at);
                std::thread::spawn(move || {
                    std::thread::sleep(at.saturating_duration_since(Instant::now()));
                    if let Some(w) = shared.lock().expect("timer").take() {
                        w.wake();
                    }
                });
                self.waker = Some(w);
            }
        }
        Poll::Pending
    }
}

/// Wakes the thread that waits in [`block_on`].
struct Unpark(std::thread::Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Runs `future` to completion on this thread.
pub fn block_on<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(v) = future.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::park();
    }
}
