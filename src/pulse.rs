//! The app's heartbeat. The main loop (`Clipper::tick`) sleeps between beats: a short sleep while
//! something moves (playback, a recording, an export), a long one when nothing does, so Clipper
//! costs next to nothing while it waits. Whatever can't wait for the next beat rings the bell: a
//! menu bar pick, a hotkey, a frame that's been decoded.

use std::future::{Future, poll_fn};
use std::pin::pin;
use std::sync::{Mutex, MutexGuard};
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Poll, Waker};
use std::time::Duration;

/// A beat while something moves.
pub const LIVELY: Duration = Duration::from_millis(33);
/// A beat while nothing does.
pub const CALM: Duration = Duration::from_millis(250);

static BELL: Bell = Bell::new();

/// Wakes the main loop now. From any thread.
pub fn ring() {
    BELL.ring();
}

/// Sleeps until `timer` ends or the bell rings.
pub async fn sleep(timer: impl Future<Output = ()>) {
    BELL.sleep(timer).await
}

struct Bell {
    rung: AtomicBool,
    sleeper: Mutex<Option<Waker>>,
}

impl Bell {
    const fn new() -> Self {
        Self { rung: AtomicBool::new(false), sleeper: Mutex::new(None) }
    }

    fn sleeper(&self) -> MutexGuard<'_, Option<Waker>> {
        self.sleeper.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn ring(&self) {
        if !self.rung.swap(true, Ordering::SeqCst) {
            if let Some(w) = self.sleeper().take() {
                w.wake();
            }
        }
    }

    async fn sleep(&self, timer: impl Future<Output = ()>) {
        let mut timer = pin!(timer);
        poll_fn(|cx| {
            // In this order, so a ring between the two is never missed.
            *self.sleeper() = Some(cx.waker().clone());
            if self.rung.swap(false, Ordering::SeqCst) {
                return Poll::Ready(());
            }
            timer.as_mut().poll(cx)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::task::{Context, Wake};

    struct Count(std::sync::atomic::AtomicU32);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn the_bell_ends_a_sleep_at_once() {
        let bell = Bell::new();
        let count = Arc::new(Count(0.into()));
        let waker = Waker::from(count.clone());
        let mut cx = Context::from_waker(&waker);
        // Asleep, then rung: woken once, and over.
        let mut nap = Box::pin(bell.sleep(std::future::pending()));
        assert!(nap.as_mut().poll(&mut cx).is_pending());
        bell.ring();
        bell.ring();
        assert_eq!(count.0.load(Ordering::SeqCst), 1);
        assert!(nap.as_mut().poll(&mut cx).is_ready());
        // Rung while nobody slept: the next sleep is over right away, the one after isn't.
        bell.ring();
        assert!(Box::pin(bell.sleep(std::future::pending())).as_mut().poll(&mut cx).is_ready());
        assert!(Box::pin(bell.sleep(std::future::pending())).as_mut().poll(&mut cx).is_pending());
        // The timer ends a sleep too.
        assert!(Box::pin(bell.sleep(std::future::ready(()))).as_mut().poll(&mut cx).is_ready());
    }
}
