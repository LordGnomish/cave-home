// SPDX-License-Identifier: Apache-2.0
//! Who looks after which device, and the messages that go to them.

use crate::gen1::coap;
use crate::gen2::line::{Line, Said};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::{broadcast, mpsc};

/// How many messages wait for somebody who is busy. The device repeats what is
/// lost.
const WAITING: usize = 8;

/// Something a device has said without being asked.
pub enum News {
    /// It has called the hub, and has said this first.
    Called(Box<Line>, Said),
    /// It is of the first generation and tells how it is.
    Told(coap::Said),
}

/// A device of the first generation that nobody looks after has said
/// something: it is awake, and it is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Knock {
    /// The end of its MAC address.
    pub mac: String,
    pub from: IpAddr,
}

/// Who looks after a device.
struct Owner {
    seat: usize,
    /// Whether the device has found the hub, and not the other way round.
    is_visitor: bool,
    news: mpsc::Sender<News>,
}

/// The place of somebody who looks after a device.
pub struct Seat {
    number: usize,
    is_visitor: bool,
    sender: mpsc::Sender<News>,
    pub news: mpsc::Receiver<News>,
    pub knocks: broadcast::Receiver<Knock>,
}

/// All of them.
pub struct Places {
    /// By the MAC address of the device.
    owners: Mutex<HashMap<String, Owner>>,
    seats: AtomicUsize,
    knocks: broadcast::Sender<Knock>,
}

impl Default for Places {
    fn default() -> Self {
        Self {
            owners: Mutex::default(),
            seats: AtomicUsize::new(0),
            knocks: broadcast::channel(16).0,
        }
    }
}

impl Places {
    pub fn seat(&self, is_visitor: bool) -> Seat {
        let (sender, news) = mpsc::channel(WAITING);
        Seat {
            number: self.seats.fetch_add(1, Ordering::Relaxed),
            is_visitor,
            sender,
            news,
            knocks: self.knocks.subscribe(),
        }
    }

    /// Have `seat` look after the device `mac` and no other one.
    ///
    /// # Errors
    /// Somebody else does already. Returns whether it is a device that has
    /// found the hub by itself.
    pub fn take(&self, mac: &str, seat: &Seat) -> Result<(), bool> {
        let mut owners = self.owners.lock();
        if let Some(owner) = owners.get(mac) {
            if owner.seat != seat.number {
                return Err(owner.is_visitor);
            }
            return Ok(());
        }
        owners.retain(|_, owner| owner.seat != seat.number);
        let owner = Owner {
            seat: seat.number,
            is_visitor: seat.is_visitor,
            news: seat.sender.clone(),
        };
        owners.insert(mac.to_owned(), owner);
        drop(owners);
        Ok(())
    }

    /// `seat` looks after no device any more.
    pub fn give_up(&self, seat: &Seat) {
        let mut owners = self.owners.lock();
        owners.retain(|_, owner| owner.seat != seat.number);
    }

    /// Whoever looks after the device `mac`.
    pub fn owner(&self, mac: &str) -> Option<mpsc::Sender<News>> {
        Some(self.owners.lock().get(mac)?.news.clone())
    }

    /// Pass on a message of a device of the first generation.
    pub fn told(&self, said: coap::Said, from: IpAddr) {
        let is_from = |mac: &str| mac.ends_with(&said.mac);
        let news = self
            .owners
            .lock()
            .iter()
            .find(|(mac, _)| is_from(mac))
            .map(|(_, owner)| owner.news.clone());
        if let Some(news) = news {
            // The device repeats it.
            let _ = news.try_send(News::Told(said));
        } else {
            // Nobody may be listening.
            let _ = self.knocks.send(Knock {
                mac: said.mac,
                from,
            });
        }
    }
}
