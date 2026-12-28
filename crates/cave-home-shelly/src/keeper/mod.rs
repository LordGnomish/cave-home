// SPDX-License-Identifier: Apache-2.0
//! Somebody who looks after one device, from the first question to the end of
//! the adapter.
//!
//! One task does everything for a device: it is a small computer that does one
//! thing after the other. What it says is in the home as soon as it is here,
//! also while the hub waits for an answer.

mod first;
mod later;

use crate::adapter::{DeviceStatus, Shared};
use crate::gen2::line::{Line, Said};
use crate::memory::Kept;
use crate::net::{NoAnswer, ask};
use crate::orders::{NotDone, Orders};
use crate::places::{Knock, News, Seat, Taken, heard};
use crate::shown::Shown;
use crate::{Address, LOG, Pace, Password, ShellyDevice, Trouble, gen1, gen2};
use cave_home_hub::Refused;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::future::pending;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep_until, timeout};

/// How many of its periods a device that sleeps may be silent before it is
/// taken for gone (`UPDATE_PERIOD_MULTIPLIER`, `components/shelly/const.py`).
const PERIODS: f64 = 2.2;

/// How many guests that do not get in are named in the log.
const REFUSED: usize = 64;

/// Everything the hub knows about the device.
#[derive(Clone, Serialize, Deserialize)]
pub enum Known {
    First(gen1::known::Known),
    Later(gen2::known::Known),
}

impl Known {
    pub fn mac(&self) -> &str {
        match self {
            Self::First(known) => &known.info.mac,
            Self::Later(known) => &known.info.mac,
        }
    }

    fn name(&self) -> String {
        match self {
            Self::First(known) => known.name(),
            Self::Later(known) => known.name().to_owned(),
        }
    }

    fn sleeps(&self) -> Option<Duration> {
        match self {
            Self::First(known) => known.sleeps(),
            Self::Later(known) => known.sleeps(),
        }
    }

    /// The same without what no entity is made of: the settings of a device
    /// have the names of networks in them, and a password.
    fn for_file(&self) -> Self {
        match self {
            Self::First(known) => Self::First(known.for_file()),
            Self::Later(known) => Self::Later(known.for_file()),
        }
    }
}

/// Why the hub does not talk to the device any more.
enum End {
    /// The home has stopped.
    Stopped(Refused),
    Trouble(Trouble),
    /// The device has found the hub by itself, and somebody looks after it.
    Visits,
    /// The same, and it is not in the home yet.
    Calls,
    /// Somebody else has it for a moment.
    Busy,
    /// It was found at its address, and this one has only called.
    Leave,
    /// It has gone to sleep.
    Asleep,
    /// Another device may be there now: ask again who it is.
    Again,
    /// It has called while the hub was talking to it: it had gone to sleep in
    /// between.
    Called(Box<Line>, Said),
}

impl From<Refused> for End {
    fn from(why: Refused) -> Self {
        Self::Stopped(why)
    }
}

impl From<NoAnswer> for End {
    fn from(why: NoAnswer) -> Self {
        Self::Trouble(match why {
            NoAnswer::Silence => Trouble::Silent,
            NoAnswer::Strange => Trouble::Strange,
            NoAnswer::Password => Trouble::WrongPassword,
        })
    }
}

/// Somebody who looks after one device.
pub struct Keeper {
    shared: Arc<Shared>,
    seat: Seat,
    /// Where the device is, `None` for one that has found the hub by itself.
    address: Option<Address>,
    password: Option<Password>,
    /// The device that has to be there.
    expected: Option<String>,
    coiot_port: u16,
    orders: Arc<Orders>,
    shown: Shown,
    known: Option<Known>,
    /// When it has said something, for a device that sleeps.
    heard: Instant,
    /// When to try again.
    try_at: Option<Instant>,
    pause: Duration,
    /// Whether it has been in the home since the hub has begun to talk to it.
    is_up: bool,
    /// What the log has said about it.
    told: Option<Trouble>,
    /// A call that is to be taken.
    call: Option<(Box<Line>, Said)>,
    /// The device that is at the address and has found the hub by itself.
    guest: Option<String>,
    /// Whoever had the device because it had called, until they have ended.
    leaving: Option<mpsc::Sender<News>>,
    /// The number of the device in the list of those the hub was told about.
    place: Option<usize>,
}

impl Keeper {
    pub fn of(shared: Arc<Shared>, device: ShellyDevice) -> Self {
        let place = {
            let mut statuses = shared.statuses.lock();
            let place = statuses.len();
            statuses.insert(
                place,
                DeviceStatus {
                    address: device.address.clone(),
                    name: None,
                    mac: None,
                    trouble: None,
                },
            );
            place
        };
        let mut keeper = Self::new(shared, false);
        keeper.address = Some(device.address);
        keeper.password = device.password;
        keeper.expected = device.mac.map(|mac| mac.to_ascii_uppercase());
        keeper.is_in_settings(keeper.expected.as_deref());
        keeper.coiot_port = device.coiot_port;
        keeper.try_at = Some(Instant::now());
        keeper.place = Some(place);
        keeper
    }

    /// Begin with what the hub knew of it before it was started again.
    pub fn with(mut self, kept: Kept) -> Self {
        let now = Instant::now();
        self.heard = now.checked_sub(kept.age()).unwrap_or(now);
        self.is_in_settings(Some(kept.known.mac()));
        self.known = Some(kept.known);
        self
    }

    /// The device `mac` is the one in the settings, if this one has an address
    /// from there.
    fn is_in_settings(&self, mac: Option<&str>) {
        let mac = mac.filter(|_| self.address.is_some());
        let mut in_settings = self.shared.in_settings.lock();
        in_settings.extend(mac.map(str::to_owned));
    }

    /// For a device that has found the hub before it was started again.
    pub fn of_known(shared: Arc<Shared>, kept: Kept) -> Self {
        let mut keeper = Self::new(shared, true);
        keeper.expected = Some(kept.known.mac().to_owned());
        keeper.with(kept)
    }

    /// For the device `mac`, which has called the hub.
    pub fn of_visitor(shared: Arc<Shared>, mac: String, line: Box<Line>, said: Said) -> Self {
        let mut keeper = Self::new(shared, true);
        keeper.expected = Some(mac);
        keeper.call = Some((line, said));
        keeper
    }

    fn new(shared: Arc<Shared>, is_visitor: bool) -> Self {
        let orders = Arc::<Orders>::default();
        Self {
            seat: shared.places.seat(is_visitor),
            address: None,
            password: None,
            expected: None,
            coiot_port: crate::config::COIOT_PORT,
            shown: Shown::new(shared.home.clone(), shared.language, orders.clone()),
            orders,
            known: None,
            heard: Instant::now(),
            try_at: None,
            pause: shared.pace.first_pause,
            is_up: false,
            told: None,
            call: None,
            guest: None,
            leaving: None,
            place: None,
            shared,
        }
    }

    fn pace(&self) -> Pace {
        self.shared.pace
    }

    /// Look after the device until `stopped` says something or is gone, or the
    /// home has stopped, or a visitor does not come any more.
    pub async fn run(mut self, mut stopped: watch::Receiver<()>) {
        tokio::select! {
            biased;
            _ = stopped.changed() => {}
            _ = self.go_on() => {}
        }
        self.orders.close(NotDone::NoAnswer);
        // It fails if the home has stopped, which shows nothing any more.
        let _ = self.shown.hide();
        self.shared.places.give_up(&self.seat);
    }

    async fn go_on(&mut self) -> Result<(), Refused> {
        self.recall()?;
        if self.address.is_none() && self.known.is_none() && self.call.is_none() {
            // The file has it, and its time is over.
            return Ok(());
        }
        loop {
            if let Some((line, said)) = self.call.take() {
                let end = self.later(*line, Some(said)).await;
                if matches!(end, End::Leave) {
                    self.leaves();
                    return Ok(());
                }
                self.ended(end, None)?;
                // One that has only called, and has not become known, is
                // nobody to wait for: it calls again, or is told by its
                // address.
                let is_nobody = self.known.is_none() || self.told.is_some();
                if self.address.is_none() && self.call.is_none() && is_nobody {
                    return Ok(());
                }
                continue;
            }
            let now = Instant::now();
            if self.is_late(now) {
                self.goes(Trouble::Silent)?;
                if self.address.is_none() {
                    return Ok(());
                }
                if let Some(Known::Later(known)) = &self.known {
                    // It calls when it has a new battery, and is this one then.
                    self.shared.places.wait_for(&known.info.mac, &self.seat);
                }
            }
            if self.try_at.is_some_and(|at| at <= now) {
                self.try_at = None;
                let end = self.visit().await;
                self.ended(end, Some(now))?;
                continue;
            }
            let wake = [self.try_at, self.deadline()].into_iter().flatten().min();
            tokio::select! {
                biased;
                Some(news) = self.seat.news.recv() => match news {
                    News::Called(line, said) => self.is_called(line, said),
                    News::Leave => {
                        self.leaves();
                        return Ok(());
                    }
                    News::Told(said) => self.is_told(&said)?,
                },
                knock = heard(&mut self.seat.knocks) => self.hears(&knock),
                () = until(wake) => {}
            }
        }
    }

    /// Something calls that says it is the device.
    fn is_called(&mut self, line: Box<Line>, said: Said) {
        if self.address.is_none() || self.sleeps().is_some() {
            self.call = Some((line, said));
        } else if !self.is_refused() {
            // Only what sleeps is let in by its call. Everything else is asked
            // at its address, and not before its time if the password is wrong.
            self.try_soon();
        }
    }

    /// Whether the device does not let the hub in. It is no better for each
    /// word it says.
    const fn is_refused(&self) -> bool {
        matches!(self.told, Some(Trouble::WrongPassword | Trouble::Locked))
    }

    /// The device has said how it is: it is awake.
    fn is_told(&mut self, said: &gen1::coap::Said) -> Result<(), Refused> {
        if let Some(known) = &self.known {
            if self.shared.places.take(known.mac(), &self.seat).is_err() {
                // Somebody else has found it.
                return Ok(());
            }
            self.has_told(said)?;
            self.is_fine();
        }
        self.try_at = self.address.is_some().then(Instant::now);
        Ok(())
    }

    fn try_soon(&mut self) {
        let soon = Instant::now() + self.pace().first_pause;
        self.try_at = Some(self.try_at.map_or(soon, |at| at.min(soon)));
    }

    /// Have in the home what is known from before, if its time is not over.
    fn recall(&mut self) -> Result<(), Refused> {
        let Some(known) = &self.known else {
            return Ok(());
        };
        let (mac, name) = (known.mac().to_owned(), known.name());
        if self.is_late(Instant::now()) {
            if let Some(memory) = &self.shared.memory {
                memory.forget(&mac);
            }
            if self.address.is_none() {
                // Nobody else says it, and a rule may go by it.
                self.warns(Trouble::Silent);
            }
            let cleared = self.clear();
            self.known = None;
            return cleared;
        }
        if self.shared.places.take(&mac, &self.seat).is_err() {
            self.known = None;
            return Ok(());
        }
        self.says(None);
        self.shared.places.is_in(&self.seat, &name);
        self.show()
    }

    /// Have nothing of the device in the home that is available. One that has
    /// found the hub by itself leaves it: nobody waits for that one any more.
    fn clear(&mut self) -> Result<(), Refused> {
        let known = self.known.as_ref().filter(|_| self.address.is_none());
        match known.map(Known::mac) {
            Some(mac) if !self.shared.in_settings.lock().contains(mac) => {
                self.shown.leave(mac, &self.shared.remembered)
            }
            // They are added again when it is back: it can be in the home by
            // another address in the meantime.
            _ => self.shown.clear(),
        }
    }

    /// Let go of the device: it was found at its address.
    fn leaves(&self) {
        if let (Some(memory), Some(known)) = (&self.shared.memory, &self.known) {
            memory.forget(known.mac());
        }
        // What it has shown is hidden at the end.
    }

    /// Have the home show what is known.
    fn show(&mut self) -> Result<(), Refused> {
        let address = self.address.as_ref().map(ToString::to_string);
        let language = self.shown.language;
        let things = match &self.known {
            None => return Ok(()),
            Some(Known::First(known)) => {
                gen1::things::things(known, &address.unwrap_or_default(), language)
            }
            Some(Known::Later(known)) => gen2::things::things(known, address.as_deref(), language),
        };
        self.shown.show(things)
    }

    /// Whether the device sleeps and is in the home until its time is over.
    fn sleeps(&self) -> Option<Duration> {
        self.known.as_ref()?.sleeps()
    }

    /// When a device that sleeps has been silent for too long.
    fn deadline(&self) -> Option<Instant> {
        // One that is gone already cannot be late.
        let period = self.sleeps().filter(|_| self.told.is_none())?;
        Some(self.heard + period.mul_f64(PERIODS))
    }

    fn is_late(&self, now: Instant) -> bool {
        self.deadline().is_some_and(|deadline| deadline <= now)
    }

    /// A device of the first generation that nobody looks after is there. It
    /// may be this one.
    fn hears(&mut self, knock: &Knock) {
        let Some(address) = &self.address else {
            return;
        };
        if self.is_refused() {
            return;
        }
        let mac = self
            .known
            .as_ref()
            .map(Known::mac)
            .or(self.expected.as_deref());
        if mac.is_some_and(|mac| !mac.ends_with(&knock.mac)) {
            return;
        }
        // Only for a device that is known, and that has no password: whoever
        // says so is not sure to be this device.
        let was = address.host().parse::<IpAddr>().ok();
        let has_moved = mac.is_some() && was.is_some_and(|was| was != knock.from);
        if has_moved && self.password.is_none() {
            let new = address.moved_to(knock.from);
            tracing::info!(target: LOG, "the Shelly device at {address} is at {new} now");
            self.address = Some(new);
        }
        self.try_soon();
    }

    /// Ask the device what it is, and talk to it until something happens.
    async fn visit(&mut self) -> End {
        let Some(address) = self.address.clone() else {
            return End::Asleep;
        };
        // Every generation answers this, also without a password.
        let said = match ask(&address, "/shelly", None, self.pace().answer).await {
            Ok(said) => said,
            Err(why) => return why.into(),
        };
        if said["gen"]
            .as_u64()
            .is_some_and(|generation| generation > 1)
        {
            match Line::open(&address, self.pace().answer).await {
                Ok(line) => self.later(line, None).await,
                Err(why) => why.into(),
            }
        } else {
            self.first(&address, &said).await
        }
    }

    /// Whether this is the device that is meant, and nobody else looks after
    /// it. It is another one than before if somebody has exchanged it.
    fn meets(&mut self, mac: &str) -> Result<(), End> {
        if self
            .expected
            .as_deref()
            .is_some_and(|expected| expected != mac)
        {
            return Err(End::Trouble(Trouble::OtherDevice));
        }
        self.is_in_settings(Some(mac));
        if self.known.as_ref().is_some_and(|known| known.mac() != mac) {
            self.known = None;
            self.shown.clear()?;
        }
        if let Some(leaving) = self.leaving.take_if(|leaving| !leaving.is_closed()) {
            // It may have had too much to hear.
            let _ = leaving.try_send(News::Leave);
            self.leaving = Some(leaving);
            return Err(End::Busy);
        }
        let taken = self.shared.places.take(mac, &self.seat);
        self.guest = (taken == Err(Taken::Visits)).then(|| mac.to_owned());
        taken.map_err(|why| match why {
            Taken::Twice => End::Trouble(Trouble::Twice),
            Taken::Calls => End::Calls,
            Taken::Visits => End::Visits,
        })
    }

    /// Have the device `mac`, which was found at its address, although somebody
    /// has it that has called. They show nothing of it any more when this is
    /// done: both would be the same entities.
    async fn claims(&mut self, mac: &str) -> Result<(), End> {
        self.guest = None;
        let before = self.shared.places.claim(mac, &self.seat);
        let before = before.map_err(|_| End::Trouble(Trouble::Twice))?;
        let Some(before) = before else {
            return Ok(());
        };
        let _ = before.try_send(News::Leave);
        let is_gone = timeout(self.pace().answer, before.closed()).await.is_ok();
        if is_gone {
            Ok(())
        } else {
            self.leaving = Some(before);
            Err(End::Busy)
        }
    }

    /// The device has said something.
    fn has_spoken(&mut self) {
        self.heard = Instant::now();
        let known = self.known.as_ref().filter(|known| known.sleeps().is_some());
        if let (Some(memory), Some(known)) = (&self.shared.memory, known) {
            let address = self.address.as_ref().map(ToString::to_string);
            memory.keep(known.mac(), Kept::now(address, known.for_file()));
        }
    }

    /// The device is in the home.
    fn is_here(&mut self) {
        self.is_up = true;
        self.has_spoken();
        if let (None, Some(mac)) = (&self.address, &self.expected) {
            self.shared.refused.lock().remove(mac);
        }
        if let Some(known) = &self.known {
            self.shared.places.is_in(&self.seat, &known.name());
        }
        self.is_fine();
        self.orders.open();
    }

    /// Nothing is the matter with it any more.
    fn is_fine(&mut self) {
        if self.told.take().is_some() {
            if let Some(address) = &self.address {
                tracing::info!(target: LOG, "the Shelly device at {address} is there now");
            }
        }
        self.says(None);
    }

    /// The device is in the home, and somebody else looks after it.
    fn is_elsewhere(&mut self) {
        if let Some(known) = self.known.take() {
            self.guest = Some(known.mac().to_owned());
        }
        self.is_fine();
    }

    /// Whether the device that is meant, or that was here last, has found the
    /// hub by itself.
    fn is_visitor(&self) -> bool {
        self.visitor().is_some()
    }

    /// Its MAC address and its name then.
    fn visitor(&self) -> Option<(&str, String)> {
        let known = self.known.as_ref().map(Known::mac);
        let mac = known
            .or(self.expected.as_deref())
            .or(self.guest.as_deref())?;
        Some((mac, self.shared.places.visitor(mac)?))
    }

    fn says(&self, trouble: Option<Trouble>) {
        let mut statuses = self.shared.statuses.lock();
        let status = self.place.and_then(|place| statuses.get_mut(&place));
        if let Some(status) = status {
            status.trouble = trouble;
            if let Some(address) = &self.address {
                status.address = address.clone();
            }
            let known = self.known.as_ref().map(|known| (known.mac(), known.name()));
            if let Some((mac, name)) = known.or_else(|| self.visitor()) {
                status.name = Some(name);
                status.mac = Some(mac.to_owned());
            }
        }
    }

    /// The talk is over that began at `began`, or that the device has begun.
    fn ended(&mut self, end: End, began: Option<Instant>) -> Result<(), Refused> {
        let now = Instant::now();
        let pace = self.pace();
        let was_up = std::mem::take(&mut self.is_up);
        let trouble = match end {
            End::Stopped(why) => return Err(why),
            End::Called(line, said) => {
                self.call = Some((line, said));
                return Ok(());
            }
            End::Trouble(Trouble::Silent) if self.address.is_some() && self.is_visitor() => {
                // It sleeps, and it is in the home all the same.
                self.is_elsewhere();
                self.orders.close(NotDone::NoAnswer);
                self.try_at = Some(now + pace.longest_pause);
                return Ok(());
            }
            End::Trouble(trouble) => trouble,
            End::Again => {
                self.orders.close(NotDone::NoAnswer);
                self.try_at = Some(now);
                return Ok(());
            }
            End::Leave => return Ok(()),
            End::Busy | End::Calls => {
                self.try_at = self.address.as_ref().map(|_| now + pace.first_pause);
                return Ok(());
            }
            End::Visits => {
                self.is_elsewhere();
                self.try_at = Some(now + pace.longest_pause);
                return Ok(());
            }
            End::Asleep => {
                // It will call. If it cannot, it may be awake by chance.
                self.try_at = self.address.as_ref().map(|_| now + pace.longest_pause);
                return Ok(());
            }
        };
        let is_known = matches!(trouble, Trouble::Silent | Trouble::Strange);
        if self.sleeps().is_some() && is_known {
            self.orders.close(NotDone::NoAnswer);
            if let (Some(known), true) = (&self.known, self.told.is_some()) {
                // It has said a word and is not in the home: whoever finds it
                // has it.
                self.shared.places.wait_for(known.mac(), &self.seat);
            }
            self.try_at = self.address.as_ref().map(|_| now + pace.longest_pause);
            return Ok(());
        }
        let lasted = began.map(|began| now - began).unwrap_or_default();
        if is_known && was_up && lasted > pace.longest_pause {
            // It was there a moment ago, and may be there again in the next.
            self.orders.close(NotDone::NoAnswer);
            self.pause = pace.first_pause;
            self.try_at = Some(now);
            return Ok(());
        }
        let pause = if [Trouble::WrongPassword, Trouble::Locked].contains(&trouble) {
            pace.wrong_password
        } else {
            let pause = self.pause;
            self.pause = pace.next_pause(pause);
            pause
        };
        self.try_at = self.address.as_ref().map(|_| now + pause);
        self.goes(trouble)
    }

    /// The device is not in the home until it answers again.
    fn goes(&mut self, trouble: Trouble) -> Result<(), Refused> {
        self.orders.close(match trouble {
            Trouble::WrongPassword | Trouble::NoPassword => NotDone::Password,
            Trouble::Locked => NotDone::Busy,
            _ => NotDone::NoAnswer,
        });
        self.says(Some(trouble));
        // What somebody else has written stays.
        let is_own = self.address.is_none() || !self.is_visitor();
        if let (Some(memory), Some(known), true) = (&self.shared.memory, &self.known, is_own) {
            memory.forget(known.mac());
        }
        if self.told != Some(trouble) && self.is_to_be_named() {
            self.warns(trouble);
        }
        self.told = Some(trouble);
        let cleared = self.clear();
        self.shared.places.give_up(&self.seat);
        cleared
    }

    /// Say in the log what is the matter with the device.
    fn warns(&self, trouble: Trouble) {
        let name = self.known.as_ref().map(Known::name);
        // One that has only called has no other name.
        let name = name.or_else(|| {
            let mac = self.expected.as_ref().filter(|_| self.address.is_none());
            mac.cloned()
        });
        let place = self.address.as_ref().map(|at| format!(" at {at}"));
        let (name, place) = (
            name.map(|name| format!(" `{name}`")).unwrap_or_default(),
            place.unwrap_or_default(),
        );
        let message = trouble.message(crate::Language::English);
        tracing::warn!(target: LOG, "the Shelly device{name}{place} is not in your home: {message}");
    }
}

impl Keeper {
    /// Whether the log has to say what is the matter. A guest that does not get
    /// in calls again and again, and is named once.
    fn is_to_be_named(&self) -> bool {
        let (None, None, Some(mac)) = (&self.address, &self.known, &self.expected) else {
            return true;
        };
        let mut refused = self.shared.refused.lock();
        refused.len() < REFUSED && refused.insert(mac.clone())
    }
}

/// Wait until `moment`, for ever if there is none.
async fn until(moment: Option<Instant>) {
    match moment {
        Some(moment) => sleep_until(moment).await,
        None => pending().await,
    }
}

/// What is at `/shelly`, or nothing at all.
type Hello = Value;
