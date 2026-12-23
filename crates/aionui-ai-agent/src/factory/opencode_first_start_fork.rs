// fork(opencode): lets the first opencode of this process start alone — see docs/fork/opencode-overlay.md

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::sync::Mutex;

/// A start that hangs must not hold back every other conversation. Creating the
/// database takes well under a second.
const MAX_WAIT: Duration = Duration::from_secs(30);

static GATE: FirstStart = FirstStart::new();

/// Runs `start` (spawn up to the ACP `initialize` reply). opencode creates or
/// migrates its database (`~/.local/share/opencode`) while starting and does not
/// lock it: of several first starts at once, all but one can exit with "Standalone
/// server exited before reporting readiness" (observed with 2.6.7). So opencode
/// starts go one at a time until one has succeeded, and are unrestricted after
/// that. Other agents are never held.
pub(super) async fn first_start_alone<T, E>(
    is_opencode: bool,
    start: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    if is_opencode {
        GATE.run(start).await
    } else {
        start.await
    }
}

struct FirstStart {
    done: AtomicBool,
    turn: Mutex<()>,
}

impl FirstStart {
    const fn new() -> Self {
        Self {
            done: AtomicBool::new(false),
            turn: Mutex::const_new(()),
        }
    }

    async fn run<T, E>(&self, start: impl Future<Output = Result<T, E>>) -> Result<T, E> {
        if self.done.load(Ordering::Acquire) {
            return start.await;
        }
        let turn = tokio::time::timeout(MAX_WAIT, self.turn.lock()).await;
        if turn.is_err() {
            tracing::warn!("the first opencode start is taking long; starting another one next to it");
        }
        if self.done.load(Ordering::Acquire) {
            drop(turn);
            return start.await;
        }
        let result = start.await;
        if result.is_ok() {
            self.done.store(true, Ordering::Release);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use tokio::time::{Instant, sleep};

    /// Counts how many starts overlap.
    #[derive(Default)]
    struct Starts {
        running: AtomicUsize,
        most: AtomicUsize,
    }

    impl Starts {
        async fn start(&self, takes: Duration, result: Result<(), ()>) -> Result<(), ()> {
            let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.most.fetch_max(now, Ordering::SeqCst);
            sleep(takes).await;
            self.running.fetch_sub(1, Ordering::SeqCst);
            result
        }
    }

    const START: Duration = Duration::from_millis(400);

    #[tokio::test(start_paused = true)]
    async fn nothing_starts_next_to_the_first_one() {
        let (gate, first, rest) = (FirstStart::new(), Starts::default(), Starts::default());
        let t0 = Instant::now();
        let later = || async {
            gate.run(async {
                assert_eq!(
                    first.running.load(Ordering::SeqCst),
                    0,
                    "the first start is still running"
                );
                rest.start(START, Ok(())).await
            })
            .await
        };
        let (a, b, c, d) = tokio::join!(gate.run(first.start(START, Ok(()))), later(), later(), later());
        assert!(a.is_ok() && b.is_ok() && c.is_ok() && d.is_ok());
        // Once the first is up the others start together, not in a queue.
        assert_eq!(rest.most.load(Ordering::SeqCst), 3);
        assert_eq!(t0.elapsed().as_millis(), 800);
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_start_hands_the_turn_to_the_next() {
        let (gate, starts) = (FirstStart::new(), Starts::default());
        let (a, b, c) = tokio::join!(
            gate.run(starts.start(START, Err(()))),
            gate.run(starts.start(START, Err(()))),
            gate.run(starts.start(START, Ok(()))),
        );
        assert!(a.is_err() && b.is_err() && c.is_ok());
        assert_eq!(starts.most.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn an_abandoned_start_releases_the_turn() {
        let (gate, starts) = (Arc::new(FirstStart::new()), Arc::new(Starts::default()));
        let (g, s) = (gate.clone(), starts.clone());
        let first = tokio::spawn(async move { g.run(s.start(Duration::from_secs(3600), Ok(()))).await });
        sleep(START).await;
        first.abort();
        let _ = first.await;
        let t0 = Instant::now();
        assert!(gate.run(starts.start(START, Ok(()))).await.is_ok());
        assert_eq!(t0.elapsed(), START);
    }

    #[tokio::test(start_paused = true)]
    async fn a_hanging_start_does_not_block_the_others_for_good() {
        let (gate, starts) = (FirstStart::new(), Starts::default());
        let t0 = Instant::now();
        let second = async {
            sleep(Duration::from_millis(1)).await;
            let r = gate.run(starts.start(START, Ok(()))).await;
            (r, t0.elapsed())
        };
        let (_, (r, took)) = tokio::join!(gate.run(starts.start(Duration::from_secs(600), Err(()))), second);
        assert!(r.is_ok());
        assert!(took >= MAX_WAIT, "it does wait first: {took:?}");
        assert!(took < MAX_WAIT + Duration::from_secs(1), "{took:?}");
    }
}
