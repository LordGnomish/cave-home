// SPDX-License-Identifier: Apache-2.0
//! The address at which a device leaves what it has to say.
//!
//! A weather station cannot be asked: it sends what it measures to an address that
//! somebody has typed into it, a form every minute. It cannot sign in either, and
//! speaks no HTTPS. So the address itself is what nobody else knows: `/api/webhook/`,
//! as in Home Assistant (`components/webhook`), and behind it a word of at least 128
//! random bits that the home has made up.
//!
//! - **Without somebody who listens there is no such address.** The answer is then the
//!   one for every page that does not exist, and so it is for a wrong word.
//! - What is sent has the size and the time of a form ([`crate::form`]), and an address
//!   takes [`DELIVERIES_IN_A_MINUTE`].
//! - It is plain HTTP also in a home that wants HTTPS for its pages, and under any name.
//!   Whoever can listen in the network of the home learns the address with that, and can
//!   then say what the station can say, and nothing else.

use crate::answer::{self, Answer};
use crate::form::Form;
use crate::limits::DELIVERIES_IN_A_MINUTE;
use hyper::body::Incoming;
use hyper::{Method, Request, StatusCode};
use parking_lot::Mutex;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use subtle::ConstantTimeEq;
use tokio::time::Instant;

/// What stands in front of the word.
const PATH: &str = "/api/webhook/";

/// The digits of 128 bits in hexadecimal.
const SHORTEST_WORD: usize = 32;

const MINUTE: Duration = Duration::from_secs(60);

type Take = dyn Fn(&[(String, String)]) -> bool + Send + Sync;

/// The addresses of a home at which something can be delivered. Every clone is about the
/// same home. At first there are none.
#[derive(Clone, Default)]
pub struct Deliveries(Arc<Mutex<Vec<Arc<Slot>>>>);

/// One address. It is there until this is dropped.
#[must_use = "the address is there only as long as this"]
pub struct Delivery {
    all: Deliveries,
    slot: Arc<Slot>,
}

pub struct Slot {
    word: String,
    take: Box<Take>,
    /// When the minute has begun that is counted, and how much has come in it.
    counted: Mutex<Option<(Instant, u32)>>,
}

impl Deliveries {
    /// Give the fields of every form that comes to the address with `word` to `take`,
    /// which says whether it can do something with them.
    ///
    /// `None` if there is somebody at this address, or if `word` can be guessed: it has
    /// fewer than 32 characters, or others than small letters and digits.
    pub fn open(
        &self,
        word: &str,
        take: impl Fn(&[(String, String)]) -> bool + Send + Sync + 'static,
    ) -> Option<Delivery> {
        let is_fine = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
        if word.len() < SHORTEST_WORD || !word.bytes().all(is_fine) {
            return None;
        }
        let slot = Arc::new(Slot {
            word: word.to_owned(),
            take: Box::new(take),
            counted: Mutex::default(),
        });
        let mut all = self.0.lock();
        if all.iter().any(|slot| slot.word == word) {
            return None;
        }
        all.push(slot.clone());
        drop(all);
        Some(Delivery {
            all: self.clone(),
            slot,
        })
    }

    /// Who listens where `request` goes to.
    pub(crate) fn at<B>(&self, request: &Request<B>) -> Option<Arc<Slot>> {
        let word = request.uri().path().strip_prefix(PATH)?;
        if request.method() != Method::POST {
            return None;
        }
        let all = self.0.lock().clone();
        // How long this takes does not tell how much of the word was right.
        let is_it = |slot: &Arc<Slot>| slot.word.as_bytes().ct_eq(word.as_bytes()).into();
        all.into_iter().find(is_it)
    }
}

/// The address is nobody else's business, so it is not in here.
impl fmt::Debug for Deliveries {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Deliveries").finish_non_exhaustive()
    }
}

impl fmt::Debug for Delivery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Delivery").finish_non_exhaustive()
    }
}

impl Delivery {
    /// What somebody types into the device behind the name of the hub and its port.
    #[must_use]
    pub fn path(&self) -> String {
        format!("{PATH}{}", self.slot.word)
    }
}

impl Drop for Delivery {
    fn drop(&mut self) {
        let mut all = self.all.0.lock();
        all.retain(|slot| !Arc::ptr_eq(slot, &self.slot));
    }
}

impl Slot {
    /// The answer to `request`, which is for this address.
    pub async fn answer(&self, request: Request<Incoming>) -> Answer {
        // The rest of what is refused may still be on its way.
        let refused = |status| answer::last(answer::nothing(status));
        if !self.has_room(Instant::now()) {
            return refused(StatusCode::TOO_MANY_REQUESTS);
        }
        let Some(form) = Form::read(request).await else {
            return refused(StatusCode::BAD_REQUEST);
        };
        if (self.take)(form.fields()) {
            answer::bytes("text/plain; charset=utf-8", b"OK".to_vec())
        } else {
            answer::nothing(StatusCode::BAD_REQUEST)
        }
    }

    /// Whether one more can come `now`. Then it counts.
    fn has_room(&self, now: Instant) -> bool {
        let mut counted = self.counted.lock();
        let this_minute =
            counted.filter(|(begun, _)| now.saturating_duration_since(*begun) < MINUTE);
        let (begun, count) = this_minute.unwrap_or((now, 0));
        let has_room = count < DELIVERIES_IN_A_MINUTE;
        if has_room {
            *counted = Some((begun, count + 1));
        }
        drop(counted);
        has_room
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_minute_there_is_room_again() {
        let slot = Slot {
            word: String::new(),
            take: Box::new(|_| true),
            counted: Mutex::default(),
        };
        let begun = Instant::now();
        let after = |seconds| begun + Duration::from_secs(seconds);
        for _ in 0..DELIVERIES_IN_A_MINUTE {
            assert!(slot.has_room(begun));
        }
        assert!(!slot.has_room(begun));
        assert!(!slot.has_room(after(59)));
        assert!(slot.has_room(after(60)));
    }

    #[test]
    fn nothing_tells_the_address() -> Result<(), &'static str> {
        let word = "0123456789abcdef0123456789abcdef";
        let deliveries = Deliveries::default();
        let delivery = deliveries.open(word, |_| true).ok_or("not opened")?;
        assert_eq!(delivery.path(), format!("/api/webhook/{word}"));
        let told = format!("{deliveries:?} {delivery:?}");
        assert_eq!(told, "Deliveries { .. } Delivery { .. }");
        Ok(())
    }
}
