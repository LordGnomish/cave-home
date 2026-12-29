// SPDX-License-Identifier: Apache-2.0
//! Who looks after which device, and the messages that go to them.

use crate::gen1::coap;
use crate::gen2::line::{Line, Said};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::future::pending;
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::sync::broadcast::error::RecvError;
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
    /// The device was found at its address. Whoever has it because it has
    /// called lets go of it.
    Leave,
}

/// Why a device is not to be had: somebody else has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    /// It was found at another address.
    Twice,
    /// It has called, and it is not clear yet whether it gets in.
    Calls,
    /// It has called and is in the home.
    Visits,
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
    /// Whether somebody only waits for the device, and lets everybody have it
    /// who finds it.
    is_waiting: bool,
    /// What it is called, if the home has it.
    name: Option<String>,
    news: mpsc::Sender<News>,
    is_to_leave: Arc<AtomicBool>,
}

impl Owner {
    /// Whether nobody else can have the device. Somebody who has ended without
    /// a word has none.
    fn has_it(&self) -> bool {
        !self.is_waiting && !self.news.is_closed()
    }
}

/// The place of somebody who looks after a device.
pub struct Seat {
    number: usize,
    is_visitor: bool,
    sender: mpsc::Sender<News>,
    is_to_leave: Arc<AtomicBool>,
    pub news: mpsc::Receiver<News>,
    pub knocks: broadcast::Receiver<Knock>,
}

impl Seat {
    /// Whether somebody has found the device at its address, and waits for
    /// this one to let go of it.
    pub fn is_to_leave(&self) -> bool {
        self.is_to_leave.load(Ordering::Relaxed)
    }
}

/// The next message of a device that nobody looks after. If more have come than
/// there is room for, the oldest are lost and the others are heard.
pub async fn heard(knocks: &mut broadcast::Receiver<Knock>) -> Knock {
    loop {
        match knocks.recv().await {
            Ok(knock) => return knock,
            Err(RecvError::Lagged(_)) => {}
            // Not as long as there are places.
            Err(RecvError::Closed) => pending().await,
        }
    }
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
            is_to_leave: Arc::default(),
            news,
            knocks: self.knocks.subscribe(),
        }
    }

    /// Have `seat` look after the device `mac` and no other one.
    ///
    /// # Errors
    /// Somebody else does already.
    pub fn take(&self, mac: &str, seat: &Seat) -> Result<(), Taken> {
        let mut owners = self.owners.lock();
        let taken = match owners.get_mut(mac) {
            Some(owner) if owner.seat == seat.number => {
                owner.is_waiting = false;
                Ok(())
            }
            Some(owner) if owner.has_it() => Err(match (owner.is_visitor, owner.name.is_some()) {
                (false, _) => Taken::Twice,
                (true, false) => Taken::Calls,
                (true, true) => Taken::Visits,
            }),
            _ => {
                Self::put(&mut owners, mac, seat);
                Ok(())
            }
        };
        drop(owners);
        taken
    }

    /// Have `seat` hear of the calls of the device `mac` until somebody finds
    /// it, if nobody has it.
    pub fn wait_for(&self, mac: &str, seat: &Seat) {
        if self.take(mac, seat).is_ok() {
            self.change(seat, |owner| owner.is_waiting = true);
        }
    }

    /// Have `seat` look after the device `mac`, also if somebody has it that
    /// has called. Returns the way to them, which is closed as soon as they
    /// have ended.
    ///
    /// # Errors
    /// Somebody has found it at another address.
    pub fn claim(&self, mac: &str, seat: &Seat) -> Result<Option<mpsc::Sender<News>>, Taken> {
        let mut owners = self.owners.lock();
        let before = owners
            .get(mac)
            .filter(|owner| owner.seat != seat.number && owner.has_it());
        if before.is_some_and(|owner| !owner.is_visitor) {
            return Err(Taken::Twice);
        }
        let before = before.map(|owner| {
            owner.is_to_leave.store(true, Ordering::Relaxed);
            owner.news.clone()
        });
        Self::put(&mut owners, mac, seat);
        drop(owners);
        Ok(before)
    }

    fn put(owners: &mut HashMap<String, Owner>, mac: &str, seat: &Seat) {
        owners.retain(|_, owner| owner.seat != seat.number);
        let owner = Owner {
            seat: seat.number,
            is_visitor: seat.is_visitor,
            is_waiting: false,
            name: None,
            news: seat.sender.clone(),
            is_to_leave: seat.is_to_leave.clone(),
        };
        owners.insert(mac.to_owned(), owner);
    }

    /// The home has the device that `seat` looks after, and it is called `name`.
    pub fn is_in(&self, seat: &Seat, name: &str) {
        self.change(seat, |owner| owner.name = Some(name.to_owned()));
    }

    fn change(&self, seat: &Seat, change: impl Fn(&mut Owner)) {
        self.owners
            .lock()
            .values_mut()
            .filter(|owner| owner.seat == seat.number)
            .for_each(change);
    }

    /// `seat` looks after no device any more.
    pub fn give_up(&self, seat: &Seat) {
        let mut owners = self.owners.lock();
        owners.retain(|_, owner| owner.seat != seat.number);
    }

    /// What the device `mac` is called, if it has found the hub by itself and is
    /// in the home.
    pub fn visitor(&self, mac: &str) -> Option<String> {
        self.owners
            .lock()
            .get(mac)
            .filter(|owner| owner.has_it() && owner.is_visitor)
            .and_then(|owner| owner.name.clone())
    }

    /// Whoever looks after the device `mac`.
    pub fn owner(&self, mac: &str) -> Option<mpsc::Sender<News>> {
        let news = self.owners.lock().get(mac)?.news.clone();
        (!news.is_closed()).then_some(news)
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
        if let Some(news) = news.filter(|news| !news.is_closed()) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[tokio::test]
    async fn a_house_full_of_messages_hides_none_that_comes_later() {
        let places = Places::default();
        let mut seat = places.seat(false);
        let said = |mac: String| coap::Said {
            mac,
            is_by_itself: true,
            text: serde_json::Value::Null,
        };
        let from = IpAddr::from(Ipv4Addr::LOCALHOST);
        for number in 0..60 {
            places.told(said(format!("{number:06}")), from);
        }
        let first = heard(&mut seat.knocks).await;
        assert_eq!(first.mac, "000044", "the latest are there");
        for _ in 45..60 {
            heard(&mut seat.knocks).await;
        }
        places.told(said("5E005311".to_owned()), from);
        assert_eq!(heard(&mut seat.knocks).await.mac, "5E005311");
    }

    #[tokio::test]
    async fn somebody_who_has_ended_has_nothing() {
        let places = Places::default();
        let (one, two) = (places.seat(true), places.seat(false));
        let mac = "00005E005311";
        assert_eq!(places.take(mac, &one), Ok(()));
        assert_eq!(places.take(mac, &two), Err(Taken::Calls));
        places.is_in(&one, "Bath");
        assert_eq!(places.take(mac, &two), Err(Taken::Visits));
        assert_eq!(places.visitor(mac).as_deref(), Some("Bath"));
        assert!(places.owner(mac).is_some());
        // Without giving it up.
        drop(one);
        assert!(places.visitor(mac).is_none() && places.owner(mac).is_none());
        assert_eq!(places.take(mac, &two), Ok(()));
    }

    #[tokio::test]
    async fn only_somebody_who_has_called_has_to_leave() {
        let places = Places::default();
        let (guest, one, two) = (places.seat(true), places.seat(false), places.seat(false));
        let mac = "00005E005311";
        assert_eq!(places.take(mac, &guest), Ok(()));
        assert!(matches!(places.claim(mac, &one), Ok(Some(_))));
        assert!(guest.is_to_leave());
        // It has it already, and nobody else gets it.
        assert!(matches!(places.claim(mac, &one), Ok(None)));
        assert!(matches!(places.claim(mac, &two), Err(Taken::Twice)));
        assert!(!one.is_to_leave());
        // Whoever only waits stays where they are.
        places.wait_for(mac, &one);
        assert!(matches!(places.claim(mac, &two), Ok(None)));
        assert!(!one.is_to_leave());
    }

    #[tokio::test]
    async fn whoever_waits_lets_others_have_it() {
        let places = Places::default();
        let (one, two) = (places.seat(false), places.seat(false));
        let mac = "00005E005311";
        places.wait_for(mac, &one);
        assert!(places.owner(mac).is_some());
        assert_eq!(places.take(mac, &two), Ok(()));
        places.wait_for(mac, &one);
        assert_eq!(places.take(mac, &one), Err(Taken::Twice));
    }
}
