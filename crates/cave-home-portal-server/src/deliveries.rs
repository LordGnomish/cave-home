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
//! - What is sent has the size and the time of a form ([`crate::form`]). Of each device
//!   that sends, an address takes [`DELIVERIES_IN_A_MINUTE`], and it knows
//!   [`DELIVERING_DEVICES`].
//! - Whoever asks there, and sends nothing, gets the same answer as anybody. A device
//!   that is set up wrongly does that, so whoever listens is told.
//! - It is plain HTTP also in a home that wants HTTPS for its pages, and under any name.
//!   Whoever can listen in the network of the home learns the address with that, and can
//!   then say what the station can say, and nothing else.

use crate::answer::{self, Answer};
use crate::form::Form;
use crate::limits::{DELIVERIES_IN_A_MINUTE, DELIVERING_DEVICES, KNOWN_DEVICE};
use cave_home_sign_in::counted_as;
use hyper::body::Incoming;
use hyper::{Method, Request, StatusCode};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::fmt;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
use subtle::ConstantTimeEq;
use tokio::time::Instant;

/// What stands in front of the word.
const PATH: &str = "/api/webhook/";

/// The digits of 128 bits in hexadecimal.
const SHORTEST_WORD: usize = 32;

const MINUTE: Duration = Duration::from_secs(60);

type Take = dyn Fn(Delivered<'_>) -> bool + Send + Sync;

/// What has come to an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivered<'d> {
    /// The fields of a form.
    Form(&'d [(String, String)]),
    /// Something else: a question, or a form that nobody can read.
    Other,
}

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
    /// The devices that send, by their addresses.
    devices: Mutex<HashMap<IpAddr, Counted>>,
}

/// How much one device has sent.
#[derive(Clone, Copy)]
struct Counted {
    /// When the minute has begun that is counted.
    begun: Instant,
    count: u32,
    last: Instant,
}

impl Deliveries {
    /// Give everything that comes to the address with `word` to `take`, which says
    /// whether it can do something with that.
    ///
    /// `None` if there is somebody at this address, or if `word` can be guessed: it has
    /// fewer than 32 characters, or others than small letters and digits.
    pub fn open(
        &self,
        word: &str,
        take: impl Fn(Delivered<'_>) -> bool + Send + Sync + 'static,
    ) -> Option<Delivery> {
        let is_fine = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
        if word.len() < SHORTEST_WORD || !word.bytes().all(is_fine) {
            return None;
        }
        let slot = Arc::new(Slot {
            word: word.to_owned(),
            take: Box::new(take),
            devices: Mutex::default(),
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

    /// Who listens where `request` goes to. A question can have more behind the word: a
    /// station that asks writes there what it measures, also without a `?`.
    pub(crate) fn at<B>(&self, request: &Request<B>) -> Option<Arc<Slot>> {
        let word = request.uri().path().strip_prefix(PATH)?.as_bytes();
        let asks = request.method() != Method::POST;
        let all = self.0.lock().clone();
        // How long this takes does not tell how much of the word was right.
        let is_it = |slot: &Arc<Slot>| {
            let start = word.get(..slot.word.len()).filter(|_| asks);
            slot.word.as_bytes().ct_eq(start.unwrap_or(word)).into()
        };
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
    /// Whether `request` brings something. If not, whoever listens is told, and the
    /// answer is that for a page that does not exist.
    pub fn is_brought<B>(&self, request: &Request<B>) -> bool {
        let is_brought = request.method() == Method::POST;
        if !is_brought {
            (self.take)(Delivered::Other);
        }
        is_brought
    }

    /// The answer to `request`, which brings something from the device at `address`.
    pub async fn answer(&self, address: IpAddr, request: Request<Incoming>) -> Answer {
        // The rest of what is refused may still be on its way.
        let refused = |status| answer::last(answer::nothing(status));
        if !self.has_room(counted_as(address), Instant::now()) {
            return refused(StatusCode::TOO_MANY_REQUESTS);
        }
        let Some(form) = Form::read(request).await else {
            (self.take)(Delivered::Other);
            return refused(StatusCode::BAD_REQUEST);
        };
        if (self.take)(Delivered::Form(form.fields())) {
            answer::bytes("text/plain; charset=utf-8", b"OK".to_vec())
        } else {
            answer::nothing(StatusCode::BAD_REQUEST)
        }
    }

    /// Whether one more can come `now` from the device at `address`. Then it counts.
    fn has_room(&self, address: IpAddr, now: Instant) -> bool {
        let since = |then: Instant| now.saturating_duration_since(then);
        let mut devices = self.devices.lock();
        devices.retain(|_, device| since(device.last) < KNOWN_DEVICE);
        if !devices.contains_key(&address) && devices.len() >= DELIVERING_DEVICES {
            return false;
        }
        let device = devices.entry(address).or_insert(Counted {
            begun: now,
            count: 0,
            last: now,
        });
        if since(device.begun) >= MINUTE {
            (device.begun, device.count) = (now, 0);
        }
        let has_room = device.count < DELIVERIES_IN_A_MINUTE;
        if has_room {
            device.count += 1;
            device.last = now;
        }
        drop(devices);
        has_room
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn every_minute_there_is_room_again() {
        let slot = Slot {
            word: String::new(),
            take: Box::new(|_| true),
            devices: Mutex::default(),
        };
        let begun = Instant::now();
        let after = |seconds| begun + Duration::from_secs(seconds);
        let device = |number| IpAddr::V4(Ipv4Addr::new(192, 0, 2, number));
        for _ in 0..DELIVERIES_IN_A_MINUTE {
            assert!(slot.has_room(device(1), begun));
        }
        assert!(!slot.has_room(device(1), begun));
        assert!(!slot.has_room(device(1), after(59)));
        assert!(slot.has_room(device(1), after(60)));
        // All places are taken until one of them has been silent for so long.
        for number in (2..).take(DELIVERING_DEVICES - 1) {
            assert!(slot.has_room(device(number), after(120)));
        }
        let known = KNOWN_DEVICE.as_secs();
        assert!(!slot.has_room(device(100), after(60 + known - 1)));
        assert!(slot.has_room(device(1), after(60 + known - 1)));
        assert!(!slot.has_room(device(100), after(60 + known)));
        assert!(slot.has_room(device(100), after(120 + known)));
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
