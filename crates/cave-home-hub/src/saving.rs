// SPDX-License-Identifier: Apache-2.0
//! A save that fails is tried again until it is done.
//!
//! A disk is full for an hour, or the program has no file descriptor left for
//! a moment. What a person has changed by then is not to wait for somebody who
//! changes something else, nor for a stop: many a hub ends with a power cut.

use std::io;
use std::time::Duration;
use tokio::time::sleep;

/// The pause after the first attempt that has failed. Each further one is
/// twice as long as the one before, up to [`LONGEST_PAUSE`].
const FIRST_PAUSE: Duration = Duration::from_secs(1);

/// The longest pause between two attempts.
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

/// Do `save` until it has worked. The log says once that it does not, with the
/// first reason, and once that it has.
pub async fn until_saved<S, F>(mut save: S)
where
    S: FnMut() -> F,
    F: Future<Output = io::Result<()>>,
{
    let mut pause = FIRST_PAUSE;
    let mut has_failed = false;
    while let Err(error) = save().await {
        if !has_failed {
            tracing::error!(
                target: "cave_home_hub",
                "the names and rooms are not saved yet: {error}"
            );
        }
        has_failed = true;
        sleep(pause).await;
        pause = LONGEST_PAUSE.min(pause * 2);
    }
    if has_failed {
        // A warning, although it is none: whoever has read the line above is to
        // read this one too, and the log of the home begins at that level.
        tracing::warn!(target: "cave_home_hub", "the names and rooms are saved now");
    }
}

#[cfg(test)]
mod tests {
    use super::until_saved;
    use parking_lot::Mutex;
    use std::fmt;
    use std::io;
    use std::sync::Arc;
    use tokio::time::Instant;
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Metadata, Subscriber};

    /// The lines of the log.
    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<String>>>);

    impl Visit for Log {
        fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
            if field.name() == "message" {
                self.0.lock().push(format!("{value:?}"));
            }
        }
    }

    impl Subscriber for Log {
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }
        fn event(&self, event: &Event<'_>) {
            event.record(&mut self.clone());
        }
        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
    }

    /// Save something that fails `failures` times. Returns after how many
    /// seconds each attempt was made, and what was said.
    async fn save_with(failures: usize) -> (Vec<u64>, Vec<String>) {
        let log = Log::default();
        let _listening = tracing::subscriber::set_default(log.clone());
        let begun = Instant::now();
        let mut attempts = Vec::new();
        until_saved(|| {
            attempts.push(begun.elapsed().as_secs());
            let number = attempts.len();
            std::future::ready(if number > failures {
                Ok(())
            } else {
                Err(io::Error::other(format!("no {number}")))
            })
        })
        .await;
        let said = log.0.lock().clone();
        (attempts, said)
    }

    #[tokio::test(start_paused = true)]
    async fn a_save_that_works_is_done_once_and_nobody_hears_of_it() {
        assert_eq!(save_with(0).await, (vec![0], vec![]));
    }

    /// After 1, 2, 4 seconds and so on, and then once in a minute, for as long
    /// as it takes.
    #[tokio::test(start_paused = true)]
    async fn a_save_that_fails_is_tried_again_after_pauses_that_grow_to_a_minute() {
        let (attempts, _) = save_with(200).await;
        assert_eq!(attempts[..10], [0, 1, 3, 7, 15, 31, 63, 123, 183, 243]);
        assert_eq!(attempts.len(), 201);
        assert_eq!(attempts[200], 63 + 194 * 60);
    }

    #[tokio::test(start_paused = true)]
    async fn a_save_that_fails_is_said_once_and_so_is_its_end() {
        for failures in [1, 200] {
            let (_, said) = save_with(failures).await;
            let expected = [
                "the names and rooms are not saved yet: no 1",
                "the names and rooms are saved now",
            ];
            assert_eq!(said, expected, "after {failures}");
        }
    }
}
