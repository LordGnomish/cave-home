// SPDX-License-Identifier: Apache-2.0
//! Writes down what the helpers are worth, soon after it has changed.

use crate::memory::Memory;
use std::io;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::{Instant, sleep_until, timeout_at};

/// How long a change waits for the next one before it is written: a rule often
/// changes several things at once.
const SOON: Duration = Duration::from_secs(1);

/// The longest pause between two saves, and between two tries of one that has
/// failed.
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

/// Write what has changed, for as long as this runs.
pub async fn keep(memory: Arc<Memory>, changed: Arc<Notify>) {
    keep_with(&changed, || {
        let memory = memory.clone();
        async move {
            let saved = tokio::task::spawn_blocking(move || memory.save()).await;
            saved.map_err(io::Error::other).and_then(|saved| saved)
        }
    })
    .await;
}

/// Do `save` a second after something has `changed`.
///
/// While one change follows the other, a number that is counted all day say,
/// the pauses between two saves grow to a minute: an SD card is worn out by
/// what is written on it. The first change after a rest is saved after a second
/// again. A disk that is full or gone is tried again until it takes it; the log
/// says so once, and once when it is over.
async fn keep_with<F>(changed: &Notify, mut save: impl FnMut() -> F)
where
    F: Future<Output = io::Result<()>>,
{
    let mut pause = SOON;
    let mut has_failed = false;
    loop {
        // Is this the next of many changes, or the first after a rest?
        let mut next = Instant::now() + pause;
        if !has_failed && timeout_at(next, changed.notified()).await.is_err() {
            pause = SOON;
            changed.notified().await;
            next = Instant::now();
        }
        sleep_until(next.max(Instant::now() + SOON)).await;
        pause = LONGEST_PAUSE.min(pause * 2);
        match save().await {
            Ok(()) if has_failed => {
                has_failed = false;
                // A warning, so that whoever has read the line below reads this
                // one too.
                tracing::warn!(
                    target: "cave_home_helpers",
                    "what your switches, numbers and timers are set to is saved now"
                );
            }
            Err(error) if !has_failed => {
                has_failed = true;
                tracing::error!(
                    target: "cave_home_helpers",
                    "what your switches, numbers and timers are set to is not saved yet: {error} \
                     — make room on the disk, and make the folder writable for cave-home"
                );
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::keep_with;
    use parking_lot::Mutex;
    use std::io;
    use std::time::Duration;
    use tokio::sync::Notify;
    use tokio::time::{Instant, sleep, timeout};

    /// At which seconds it is saved if something changes `every` so many
    /// milliseconds, up to `end`, and twice more ten minutes later. The first
    /// `failures` saves fail.
    async fn saves(every: u64, end: u64, failures: usize) -> Vec<u64> {
        let (changed, saves) = (Notify::new(), Mutex::new(Vec::new()));
        let begun = Instant::now();
        let goes_on = async {
            while begun.elapsed() < Duration::from_secs(end) {
                changed.notify_one();
                sleep(Duration::from_millis(every)).await;
            }
            sleep(Duration::from_secs(600)).await;
            changed.notify_one();
            sleep(Duration::from_millis(1500)).await;
            changed.notify_one();
            sleep(Duration::from_secs(600)).await;
        };
        let keeps = keep_with(&changed, || {
            let mut saves = saves.lock();
            saves.push(begun.elapsed().as_secs());
            std::future::ready(if saves.len() > failures {
                Ok(())
            } else {
                Err(io::Error::other("full"))
            })
        });
        tokio::select! {
            () = goes_on => {}
            () = keeps => {}
        }
        saves.into_inner()
    }

    #[tokio::test(start_paused = true)]
    async fn a_change_after_a_rest_is_saved_after_a_second() {
        assert_eq!(saves(1000, 1, 0).await, [1, 602, 604]);
    }

    /// Something that changes ten times a second, for an hour.
    #[tokio::test(start_paused = true)]
    async fn many_changes_are_saved_once_a_minute() {
        let saves = saves(100, 3600, 0).await;
        assert_eq!(saves[..8], [1, 3, 7, 15, 31, 63, 123, 183]);
        assert!(saves.len() < 70, "{}", saves.len());
        let last = saves.last().copied().unwrap_or_default();
        assert!((4203..=4204).contains(&last), "{last}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_save_that_fails_is_tried_again() {
        let saves = saves(1000, 1, 3).await;
        assert_eq!(saves[..4], [1, 3, 7, 15]);
    }

    /// Nothing changes, and nothing is done.
    #[tokio::test(start_paused = true)]
    async fn without_a_change_nothing_is_saved() {
        let changed = Notify::new();
        let keeps = keep_with(&changed, || std::future::ready(Err(io::Error::other("no"))));
        assert!(timeout(Duration::from_secs(9999), keeps).await.is_err());
    }
}
