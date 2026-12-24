// SPDX-License-Identifier: Apache-2.0
//! What the home wants of a lock, on its way there.
//!
//! It goes to the task that speaks with the lock, with the moment in which
//! somebody has asked for it. An order that is too old is not carried out: a
//! door that locks or opens minutes later does so when nobody expects it.

use super::LOG;
use super::codes::{Action, CONTINUOUS, Kind, NukiId};
use super::words::NotDone;
use crate::code::{CodeCredential, CodeVerdict, LockCode};
use cave_home_hub::command::{Code, Lock};
use cave_home_hub::{BoxFuture, Command, Control, ControlError};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

/// How many orders wait while a lock is busy. Whoever has another one waits
/// until there is room.
pub const WAITING: usize = 16;

/// What somebody can want of a lock or an Opener.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wish {
    Lock,
    Unlock,
    Open,
    LockNGo { unlatch: bool },
    Continuous(bool),
}

impl Wish {
    /// What a device of this kind, in this mode, is to do for it. `None` if it
    /// cannot.
    pub fn action(self, kind: Kind, mode: Option<u8>) -> Option<Action> {
        Some(match (kind, self) {
            (Kind::Lock, Self::Lock) => Action::Lock,
            (Kind::Lock, Self::Unlock) => Action::Unlock,
            (_, Self::Open) => Action::Unlatch,
            (Kind::Lock, Self::LockNGo { unlatch: false }) => Action::LockNGo,
            (Kind::Lock, Self::LockNGo { unlatch: true }) => Action::LockNGoUnlatch,
            // An Opener that opens for everybody would go on with that if it
            // were only told not to open for the next one.
            (Kind::Opener, Self::Lock) if mode == Some(CONTINUOUS) => Action::ContinuousOff,
            (Kind::Opener, Self::Lock) => Action::RingToOpenOff,
            (Kind::Opener, Self::Unlock) => Action::RingToOpen,
            (Kind::Opener, Self::Continuous(true)) => Action::Continuous,
            (Kind::Opener, Self::Continuous(false)) => Action::ContinuousOff,
            (Kind::Lock, Self::Continuous(_)) | (Kind::Opener, Self::LockNGo { .. }) => {
                return None;
            }
        })
    }

    /// Whether somebody can come in because of it.
    const fn lets_in(self) -> bool {
        !matches!(self, Self::Lock | Self::Continuous(false))
    }
}

pub type Answer = Result<(), NotDone>;

/// A wish on its way to a lock.
pub struct Order {
    pub id: NukiId,
    pub wish: Wish,
    /// When somebody has asked for it.
    given: Instant,
    /// Whoever wants it waits here.
    answer: oneshot::Sender<Answer>,
}

impl Order {
    /// Whether it may still be carried out at `now`, if it may for the time
    /// `fresh`. Nobody expects any more what nobody waits for.
    pub fn is_fresh(&self, now: Instant, fresh: Duration) -> bool {
        now.saturating_duration_since(self.given) < fresh && !self.answer.is_closed()
    }

    /// Until when it may be carried out.
    pub fn until(&self, fresh: Duration) -> Instant {
        self.given + fresh
    }

    pub fn answer(self, answer: Answer) {
        // Nobody may be waiting any more.
        let _ = self.answer.send(answer);
    }
}

/// The way from the home to a lock.
#[derive(Clone)]
pub struct Handle {
    pub id: NukiId,
    pub kind: Kind,
    pub orders: mpsc::Sender<Order>,
    pub guard: Arc<Guard>,
}

impl Handle {
    /// Ask for `wish`, and wait until the lock has answered.
    pub async fn ask(&self, wish: Wish, code: Option<&str>) -> Answer {
        if wish.action(self.kind, None).is_none() {
            return Err(NotDone::CannotDoThat);
        }
        let given = Instant::now();
        if wish.lets_in() {
            self.guard.check(code, given).inspect_err(|why| {
                if *why == NotDone::NotFromHere {
                    // Whoever asks hears only that it cannot be done.
                    tracing::warn!(target: LOG, "{why}");
                }
            })?;
        }
        let (answer, answered) = oneshot::channel();
        let order = Order {
            id: self.id,
            wish,
            given,
            answer,
        };
        let sent = self.orders.send(order).await;
        sent.map_err(|_| NotDone::Ended)?;
        answered.await.unwrap_or(Err(NotDone::Ended))
    }
}

impl Control for Handle {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let Command::Lock(lock, code) = command else {
                return Err(ControlError::NotSupported);
            };
            let wish = match lock {
                Lock::Lock => Wish::Lock,
                Lock::Unlock => Wish::Unlock,
                Lock::Open => Wish::Open,
            };
            let code = code.as_ref().map(Code::as_str);
            Ok(self.ask(wish, code).await?)
        })
    }
}

/// Who may unlock a door from the home.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Unlocking {
    /// Everybody who can use the home, and its rules.
    #[default]
    Free,
    /// Whoever knows the code that the household has chosen.
    WithCode(LockCode),
    /// Nobody. The door can still be locked.
    Never,
}

/// Looks after that. The code is compared as a keypad does it
/// ([`CodeCredential`]): after some wrong ones in a row nobody gets in for a
/// while, whatever the code.
pub enum Guard {
    Free,
    Code {
        watch: Mutex<Watch>,
        pause: Duration,
    },
    Never,
}

pub struct Watch {
    credential: CodeCredential,
    /// Since when no code is taken.
    closed: Option<Instant>,
}

impl Guard {
    pub fn new(unlocking: &Unlocking, pause: Duration) -> Self {
        match unlocking {
            Unlocking::Free => Self::Free,
            Unlocking::WithCode(code) => Self::Code {
                watch: Mutex::new(Watch {
                    credential: CodeCredential::enroll(code),
                    closed: None,
                }),
                pause,
            },
            Unlocking::Never => Self::Never,
        }
    }

    pub const fn needs_code(&self) -> bool {
        matches!(self, Self::Code { .. })
    }

    fn check(&self, code: Option<&str>, now: Instant) -> Answer {
        match self {
            Self::Free => Ok(()),
            Self::Code { watch, pause } => watch.lock().check(code, now, *pause),
            Self::Never => Err(NotDone::NotFromHere),
        }
    }
}

impl Watch {
    fn check(&mut self, code: Option<&str>, now: Instant, pause: Duration) -> Answer {
        if let Some(since) = self.closed {
            let left = (since + pause).saturating_duration_since(now);
            if !left.is_zero() {
                return Err(NotDone::TooManyCodes(left.as_secs().max(1)));
            }
            self.closed = None;
            self.credential.reset();
        }
        let code = code.ok_or(NotDone::NeedsCode)?;
        // One that is no code at all is none that somebody tries.
        let code = LockCode::parse(code).map_err(|_| NotDone::WrongCode)?;
        match self.credential.verify(&code) {
            CodeVerdict::Accepted => Ok(()),
            CodeVerdict::Rejected => Err(NotDone::WrongCode),
            CodeVerdict::LockedOut => {
                self.closed = Some(now);
                Err(NotDone::TooManyCodes(pause.as_secs().max(1)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const PAUSE: Duration = Duration::from_secs(300);

    #[test]
    fn a_household_without_a_code_needs_none() {
        let guard = Guard::new(&Unlocking::Free, PAUSE);
        assert!(!guard.needs_code());
        assert_eq!(guard.check(None, Instant::now()), Ok(()));
        let guard = Guard::new(&Unlocking::Never, PAUSE);
        assert!(!guard.needs_code());
        for code in [None, Some("4711")] {
            assert_eq!(guard.check(code, Instant::now()), Err(NotDone::NotFromHere));
        }
    }

    #[test]
    fn after_five_wrong_codes_the_right_one_has_to_wait() -> TestResult {
        let guard = Guard::new(&Unlocking::WithCode(LockCode::parse("4711")?), PAUSE);
        let now = Instant::now();
        assert_eq!(guard.check(None, now), Err(NotDone::NeedsCode));
        assert_eq!(guard.check(Some("4711"), now), Ok(()));
        for _ in 0..4 {
            assert_eq!(guard.check(Some("0815"), now), Err(NotDone::WrongCode));
        }
        // Neither of these is a try.
        assert_eq!(guard.check(Some("abc"), now), Err(NotDone::WrongCode));
        assert_eq!(guard.check(None, now), Err(NotDone::NeedsCode));
        let closed = |left| Err(NotDone::TooManyCodes(left));
        assert_eq!(guard.check(Some("0815"), now), closed(300));
        assert_eq!(guard.check(Some("4711"), now), closed(300));
        let later = now + PAUSE - Duration::from_secs(10);
        assert_eq!(guard.check(Some("4711"), later), closed(10));
        assert_eq!(
            guard.check(Some("0815"), now + PAUSE),
            Err(NotDone::WrongCode)
        );
        assert_eq!(guard.check(Some("4711"), now + PAUSE), Ok(()));
        Ok(())
    }

    #[test]
    fn each_kind_of_device_does_what_it_can() {
        let open = Some(CONTINUOUS);
        for (wish, kind, mode, action) in [
            (Wish::Lock, Kind::Lock, None, Some(Action::Lock)),
            (Wish::Unlock, Kind::Lock, None, Some(Action::Unlock)),
            (Wish::Open, Kind::Lock, None, Some(Action::Unlatch)),
            (
                Wish::Lock,
                Kind::Opener,
                Some(2),
                Some(Action::RingToOpenOff),
            ),
            (Wish::Lock, Kind::Opener, open, Some(Action::ContinuousOff)),
            (Wish::Unlock, Kind::Opener, None, Some(Action::RingToOpen)),
            (Wish::Open, Kind::Opener, None, Some(Action::Unlatch)),
            (
                Wish::Continuous(true),
                Kind::Opener,
                None,
                Some(Action::Continuous),
            ),
            (
                Wish::Continuous(false),
                Kind::Opener,
                open,
                Some(Action::ContinuousOff),
            ),
            (Wish::Continuous(true), Kind::Lock, None, None),
            (Wish::LockNGo { unlatch: true }, Kind::Opener, None, None),
        ] {
            assert_eq!(
                wish.action(kind, mode),
                action,
                "{wish:?} {kind:?} {mode:?}"
            );
        }
        for (wish, lets_in) in [
            (Wish::Lock, false),
            (Wish::Unlock, true),
            (Wish::Open, true),
            (Wish::LockNGo { unlatch: false }, true),
            (Wish::Continuous(true), true),
            (Wish::Continuous(false), false),
        ] {
            assert_eq!(wish.lets_in(), lets_in, "{wish:?}");
        }
    }
}
