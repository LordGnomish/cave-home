// SPDX-License-Identifier: Apache-2.0
//! Heat pumps by way of their maker: the API of Viessmann Climate Solutions.
//!
//! The addresses, the names and the form of the answers are those of `PyViCare`
//! (Apache-2.0), which Home Assistant uses.

mod api;
mod budget;
mod features;
mod sign_in;
mod tokens;

pub use sign_in::{SignIn, SignInError, SignedIn};

use super::entities::{About, one_line};
use super::orders::{NotDone, Order};
use super::point::What;
use super::pump::{Place, Pump, Write};
use super::{LOG, until};
use api::{Api, Trouble, client};
use budget::Who;
use cave_home_hub::Refused;
use features::Features;
use reqwest::Url;
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;
use thiserror::Error;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

/// How often it is asked which heat pumps there are and whether the maker
/// reaches them.
const WHO_IS_THERE: Duration = Duration::from_secs(15 * 60);
/// That many calls a day.
const CALLS_FOR_THAT: u32 = 96;

/// What was read last counts for this long when there is nothing newer.
const STALE: Duration = Duration::from_secs(15 * 60);

/// How often the file is looked at while nobody is signed in.
const SIGNED_IN_YET: Duration = Duration::from_secs(60);

/// An answer that takes longer than this does not keep others waiting.
const SLOW: Duration = Duration::from_secs(2);

/// How often a change is looked for before it is left to the usual round.
const LOOKS: u32 = 3;

/// The account with the maker.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MakerSettings {
    /// Whether somebody of the household has agreed: from then on the maker
    /// hears from the home when it asks how the heat pump is and what somebody
    /// sets, and answers over the internet.
    #[serde(default)]
    pub data_goes_to_the_maker: bool,
    /// The client that somebody has made on the page for developers of the
    /// maker.
    pub client_id: String,
    /// The address for the way back from the sign-in, letter by letter as it
    /// is set for the client.
    #[serde(default = "redirect")]
    pub redirect: String,
    /// Where the sign-in is kept, for its owner only: a name in the data folder of
    /// the home, or a whole path. Without it the name is `heat-pump-sign-in.json`.
    #[serde(default)]
    pub token_file: Option<PathBuf>,
    /// How many seconds to wait from one look to the next, or longer if the
    /// calls would not last for the day.
    #[serde(default = "every")]
    pub every_seconds: u32,
    /// How many calls the maker answers in ten minutes and in a day.
    #[serde(default = "in_ten_minutes")]
    pub calls_in_ten_minutes: u32,
    #[serde(default = "in_a_day")]
    pub calls_in_a_day: u32,
    #[serde(default)]
    pub servers: Servers,
}

fn redirect() -> String {
    "http://localhost:4200/".to_owned()
}

const fn every() -> u32 {
    90
}

const fn in_ten_minutes() -> u32 {
    120
}

const fn in_a_day() -> u32 {
    1450
}

/// Where the maker is.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Servers {
    pub authorize: String,
    pub token: String,
    pub api: String,
}

impl Default for Servers {
    fn default() -> Self {
        let sign_in = "https://iam.viessmann-climatesolutions.com/idp/v3";
        Self {
            authorize: format!("{sign_in}/authorize"),
            token: format!("{sign_in}/token"),
            api: "https://api.viessmann-climatesolutions.com/iot/v2".to_owned(),
        }
    }
}

/// Why the maker is not asked. The sentences are for the person at the hub.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NoMaker {
    #[error(
        "nobody has agreed yet that data of your heat pump goes to its maker — set \
         `data_goes_to_the_maker` if that is all right"
    )]
    NobodyAgreed,
    #[error("the `client_id` from the maker's page for developers is missing")]
    NoClient,
    #[error("`{0}` is no safe address")]
    Address(String),
    #[error("this computer has no safe way to the maker")]
    NoWay,
}

impl MakerSettings {
    /// The settings for this client, with nobody having agreed yet.
    #[must_use]
    pub fn new(client_id: impl Into<String>) -> Self {
        Self {
            data_goes_to_the_maker: false,
            client_id: client_id.into(),
            redirect: redirect(),
            token_file: None,
            every_seconds: every(),
            calls_in_ten_minutes: in_ten_minutes(),
            calls_in_a_day: in_a_day(),
            servers: Servers::default(),
        }
    }

    /// Whether the maker can be asked with these.
    ///
    /// # Errors
    /// Something is missing, or not safe.
    pub fn check(&self) -> Result<(), NoMaker> {
        if !self.data_goes_to_the_maker {
            return Err(NoMaker::NobodyAgreed);
        }
        if self.client_id.trim().is_empty() {
            return Err(NoMaker::NoClient);
        }
        let Servers {
            authorize,
            token,
            api,
        } = &self.servers;
        for address in [authorize, token, api] {
            let url = Url::parse(address).ok();
            // Without encryption only to this computer itself.
            let is_safe = url.is_some_and(|url| {
                let is_here = ["127.0.0.1", "[::1]", "localhost"];
                url.scheme() == "https"
                    || url.host_str().is_some_and(|host| is_here.contains(&host))
            });
            if !is_safe {
                return Err(NoMaker::Address(address.clone()));
            }
        }
        Ok(())
    }
}

/// How long to wait for what, with the maker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MakerPace {
    /// From one look to the next, whatever the settings say.
    pub every: Option<Duration>,
    /// Until a change is looked for. Each time after that it is twice as long.
    pub after_a_change: Duration,
    /// How often the file is looked at while nobody is signed in.
    pub signed_in_yet: Duration,
    /// How often it is asked which heat pumps there are.
    pub who_is_there: Duration,
    /// What was read last counts for this long.
    pub stale: Duration,
}

impl Default for MakerPace {
    fn default() -> Self {
        Self {
            every: None,
            after_a_change: Duration::from_secs(5),
            signed_in_yet: SIGNED_IN_YET,
            who_is_there: WHO_IS_THERE,
            stale: STALE,
        }
    }
}

/// A heat pump of the account.
struct Device {
    /// Its place in the API.
    path: String,
    pump: Pump,
    features: Features,
    /// Whether the maker reaches it, by its own list.
    is_online: bool,
    read: Option<Instant>,
    next: Instant,
    /// What was set, until it is in what the device says, and how often it was
    /// looked for.
    changed: Option<(Write, u32)>,
    /// What somebody wants of it, until it is known how it is: the last answer is
    /// too old to go by.
    waiting: Vec<Order>,
    /// When to look what has become of a command although the home saves its
    /// questions.
    look_at: Option<Instant>,
    /// When it was looked at for somebody last.
    looked: Option<Instant>,
    /// Whether the log says that the maker does not reach it.
    is_said_away: bool,
    /// Whether the maker has refused to say how it is, the last time.
    is_refused: bool,
}

impl Device {
    /// Whether what it has said last is older than `stale`.
    fn is_old(&self, stale: Duration, now: Instant) -> bool {
        self.read.is_none_or(|read| now >= read + stale)
    }
}

pub struct Account {
    api: Api,
    place: Place,
    every: Duration,
    pace: MakerPace,
    devices: Vec<Device>,
    /// The ids of the heat pumps at the bridge, which are not in this account.
    others: BTreeSet<String>,
    /// When to ask next which there are.
    next: Instant,
    /// Nothing is asked before this, after something has failed.
    from: Option<Instant>,
    /// Whether the home has no questions left and people have: what was said
    /// last counts then, or nobody could use those.
    is_saving: bool,
    pause: Duration,
    /// What the log says already.
    said: Option<Trouble>,
    /// Whether it says that there is no heat pump.
    is_said_empty: bool,
}

impl Account {
    pub fn new(
        settings: &MakerSettings,
        folder: &Path,
        place: Place,
        others: BTreeSet<String>,
    ) -> Result<Self, NoMaker> {
        settings.check()?;
        let http = client().map_err(|_| NoMaker::NoWay)?;
        Ok(Self {
            api: Api::new(http, settings, folder),
            every: Duration::from_secs(settings.every_seconds.max(1).into()),
            pace: place.pace.maker,
            pause: place.pace.first_pause,
            place,
            devices: Vec::new(),
            others,
            next: Instant::now(),
            from: None,
            is_saving: false,
            said: None,
            is_said_empty: false,
        })
    }

    /// Everything the maker and the home want of each other, until it is stopped
    /// or the home has ended.
    pub async fn run(mut self, mut orders: mpsc::Receiver<Order>, mut stop: watch::Receiver<()>) {
        loop {
            let next = self.next_moment();
            tokio::select! {
                biased;
                _ = stop.changed() => break,
                Some(order) = orders.recv() => {
                    self.take(order);
                }
                () = until(Some(next)) => {}
            }
            // First what somebody waits for.
            let written = tokio::select! {
                biased;
                _ = stop.changed() => break,
                written = self.write_all() => written,
            };
            let jobs = self.devices.iter();
            let write = jobs.filter_map(|device| device.pump.next_job()).min();
            // A question may take a while. It is dropped where it is when the
            // adapter is stopped, or when somebody wants something meanwhile.
            let looked = tokio::select! {
                biased;
                _ = stop.changed() => break,
                looked = self.look_around() => looked,
                order = something_else(&mut orders, write) => {
                    if let Some(order) = order {
                        self.take(order);
                    }
                    Ok(())
                }
            };
            if written.and(looked).is_err() {
                break;
            }
        }
        self.api.finish().await;
        for device in &mut self.devices {
            // The home may have stopped already.
            let _ = device.pump.is_away(&NotDone::Ended);
        }
    }

    fn take(&mut self, order: Order) {
        let mut devices = self.devices.iter_mut();
        let device = devices.find(|device| device.pump.about.key == order.device);
        let Some(device) = device else { return };
        let now = Instant::now();
        if device.pump.is_there() && device.is_old(self.pace.stale, now) {
            device.waiting.push(order);
        } else {
            device.pump.take(order, now);
        }
    }

    fn time(&self) -> i64 {
        self.place.home.clock().now().unix_timestamp()
    }

    fn next_moment(&self) -> Instant {
        let looks = self.devices.iter().filter(|device| device.is_online);
        let looks = looks.map(|device| device.next).chain([self.next]);
        let looks = looks.map(|look| self.from.map_or(look, |from| look.max(from)));
        let stale = self.devices.iter().filter(|device| device.pump.is_there());
        let stale = stale.filter(|_| !self.is_saving);
        let stale = stale.filter_map(|device| Some(device.read? + self.stale()));
        let writes = self.devices.iter().flat_map(|device| {
            let moments = [device.pump.next_moment(), device.look_at];
            moments.into_iter().flatten()
        });
        let all = looks.chain(stale).chain(writes);
        all.min().unwrap_or(self.next)
    }

    async fn write_all(&mut self) -> Result<(), Refused> {
        for place in 0..self.devices.len() {
            self.look_for_somebody(place).await?;
            self.write(place).await?;
        }
        Ok(())
    }

    /// Look how the heat pump at `place` is with one of the questions that are
    /// for people, if something is to be decided by an answer that is too old, or
    /// to see what a command has done.
    async fn look_for_somebody(&mut self, place: usize) -> Result<(), Refused> {
        let (now, stale) = (Instant::now(), self.pace.stale);
        let device = &mut self.devices[place];
        // The way back goes without it if there is no answer.
        let is_tried = device.looked.is_some_and(|then| now < then + stale);
        let is_back = !is_tried && device.is_old(stale, now) && device.pump.is_to_go_back();
        let is_due = device.look_at.is_some_and(|at| at <= now);
        if device.waiting.is_empty() && !is_due && !is_back {
            return Ok(());
        }
        device.look_at = None;
        device.looked = Some(now);
        let who = if device.waiting.is_empty() && !is_back {
            Who::Afterwards
        } else {
            Who::Somebody
        };
        let looked = self.look(place, who).await?;
        let device = &mut self.devices[place];
        for order in std::mem::take(&mut device.waiting) {
            match looked {
                Ok(()) => device.pump.take(order, Instant::now()),
                Err(trouble) => {
                    let _ = order.answer.send(Err(self.place.not_done(trouble)));
                }
            }
        }
        Ok(())
    }

    /// Ask what is due. It can be dropped while a question is on its way: that
    /// is asked again then.
    async fn look_around(&mut self) -> Result<(), Refused> {
        let now = Instant::now();
        if self.from.is_none_or(|from| now >= from) {
            if now >= self.next {
                let found = self.find_devices().await;
                self.next = Instant::now() + self.pace.who_is_there;
                if found.is_ok() && self.said == Some(Trouble::Refused) {
                    // That is over when it says how the heat pump is, and not before.
                    self.from = None;
                } else {
                    self.note(found)?;
                }
            }
            for place in 0..self.devices.len() {
                let device = &self.devices[place];
                let is_due = device.is_online && Instant::now() >= device.next;
                if is_due && self.from.is_none_or(|from| now >= from) {
                    let looked = self.look(place, Who::Home).await?;
                    if !self.is_refused_again(place, looked) {
                        self.note(looked)?;
                    }
                }
            }
        }
        let (now, stale) = (Instant::now(), self.stale());
        for device in &mut self.devices {
            let is_old = device.is_old(stale, now);
            let is_stale = is_old && !self.is_saving;
            if device.pump.is_there() && is_stale {
                device.pump.is_away(&NotDone::MakerAway)?;
            }
            // The time of the extra heat may be over.
            device.pump.show()?;
        }
        Ok(())
    }

    /// Whether the maker refuses once more to say how the heat pump at `place` is, and
    /// does not refuse that of another one. That is no news, and the other one does
    /// not wait for it.
    fn is_refused_again(&mut self, place: usize, looked: Result<(), Trouble>) -> bool {
        let is_refused = looked == Err(Trouble::Refused);
        let was_refused = std::mem::replace(&mut self.devices[place].is_refused, is_refused);
        let mut others = self.devices.iter().filter(|one| one.is_online);
        is_refused && was_refused && others.any(|one| !one.is_refused)
    }

    /// Ask which heat pumps there are.
    async fn find_devices(&mut self) -> Result<(), Trouble> {
        let now = self.time();
        let path = "/equipment/installations?includeGateways=true";
        let answer = self.api.get(path, Who::Home, now).await?;
        // An answer without a list says nothing about who is there.
        let list = answer["data"].as_array().ok_or(Trouble::Away)?;
        let found = devices(list);
        if !found.is_empty() {
            self.is_said_empty = false;
        } else if !std::mem::replace(&mut self.is_said_empty, true) {
            tracing::warn!(
                target: LOG,
                "your account with the maker has no heat pump — sign in with the one that you use \
                 in its app, with `sudo cave-home vicare sign-in`"
            );
        }
        for known in &mut self.devices {
            known.is_online = false;
        }
        for Found {
            path,
            about,
            is_online,
        } in found
        {
            let mut known = self.devices.iter_mut();
            if let Some(known) = known.find(|known| known.path == path) {
                known.is_online = is_online;
                continue;
            }
            self.devices.push(Device {
                path,
                pump: Pump::new(about, self.place.clone()),
                features: Features::default(),
                is_online,
                read: None,
                next: Instant::now(),
                changed: None,
                waiting: Vec::new(),
                look_at: None,
                looked: None,
                is_said_away: false,
                is_refused: false,
            });
        }
        for device in self.devices.iter_mut().filter(|device| !device.is_online) {
            // The home has stopped if this is an error. The next one says so.
            let _ = device.pump.is_away(&NotDone::Away);
        }
        Ok(())
    }

    /// How long an answer counts: longer than until the next looks in any case.
    fn stale(&self) -> Duration {
        self.pace.stale.max(self.between_looks() * 3)
    }

    fn between_looks(&self) -> Duration {
        let count = self
            .devices
            .iter()
            .filter(|device| device.is_online)
            .count();
        let at_least = self.api.budget.seconds_between(count, CALLS_FOR_THAT);
        let every = self.every.max(Duration::from_secs(at_least));
        self.pace.every.unwrap_or(every)
    }

    /// Ask for `who` how the heat pump at `place` is.
    async fn look(&mut self, place: usize, who: Who) -> Result<Result<(), Trouble>, Refused> {
        let (now, every) = (self.time(), self.between_looks());
        let device = &mut self.devices[place];
        let path = format!("/features/{}/features/", device.path);
        let answer = match self.api.get(&path, who, now).await {
            Ok(answer) => answer,
            Err(trouble) => {
                device.next = Instant::now() + every;
                if trouble != Trouble::DeviceAway {
                    return Ok(Err(trouble));
                }
                device.pump.is_away(&NotDone::Away)?;
                if !std::mem::replace(&mut device.is_said_away, true) {
                    tracing::warn!(
                        target: LOG,
                        "the maker does not reach {} — check that it is on and connected to the \
                         internet",
                        device.pump.about.name
                    );
                }
                return Ok(Ok(()));
            }
        };
        let Some(data) = answer["data"].as_array() else {
            device.next = Instant::now() + every;
            return Ok(Err(Trouble::Away));
        };
        device.features = Features::read(data);
        device.pump.about.serial = device.features.serial();
        device.is_said_away = false;
        device.read = Some(Instant::now());
        device.pump.all_is_said();
        device.pump.learn(device.features.readings())?;
        // What was set may take a moment to be in the answers.
        let is_done = device.changed.as_ref().is_none_or(|(write, looks)| {
            let says = device.pump.says(write.point);
            *looks >= LOOKS || says.is_some_and(|says| says.is_as_good_as(&write.value))
        });
        let mut wait = every;
        if is_done {
            device.changed = None;
        } else if let Some((_, looks)) = &mut device.changed {
            wait = every.min(self.pace.after_a_change * 2_u32.pow(*looks + 1));
            *looks += 1;
        }
        device.next = Instant::now() + wait;
        Ok(Ok(()))
    }

    /// Write what is due for the heat pump at `place`.
    async fn write(&mut self, place: usize) -> Result<(), Refused> {
        let now = self.time();
        let device = &mut self.devices[place];
        device.pump.mind_the_way_back();
        let Some(write) = device.pump.next_write(Instant::now()) else {
            return Ok(());
        };
        let calls = device.features.calls(&write);
        let answer = match calls {
            Err(why) => Err(why),
            Ok(calls) => {
                let mut answer = Ok(());
                for call in calls {
                    let path = format!(
                        "/features/{}/features/{}/commands/{}",
                        device.path, call.feature, call.command
                    );
                    let said = self.api.post(&path, &call.body, now).await;
                    answer = said
                        .map_err(|trouble| self.place.not_done(trouble))
                        .and_then(|answer| is_done(&answer));
                    if answer.is_err() {
                        break;
                    }
                }
                answer
            }
        };
        if answer.is_ok() {
            device.next = Instant::now() + self.pace.after_a_change;
            device.look_at = self.is_saving.then_some(device.next);
            // What a programme that was switched on makes of the rest is up to
            // the device.
            device.changed = (write.point.what != What::Program).then_some((write, 0));
        }
        device.pump.written(&answer);
        Ok(())
    }

    /// Say in the log what is wrong, once, and wait before the next question.
    fn note(&mut self, asked: Result<(), Trouble>) -> Result<(), Refused> {
        self.is_saving = matches!(asked, Err(Trouble::Saving(_)));
        let Err(trouble) = asked else {
            self.said = None;
            self.from = None;
            self.pause = self.place.pace.first_pause;
            return Ok(());
        };
        let wait = match trouble {
            Trouble::NotSignedIn => {
                for device in &mut self.devices {
                    device.pump.is_away(&NotDone::NotSignedIn)?;
                }
                // As soon as somebody is.
                self.next = Instant::now();
                self.pace.signed_in_yet
            }
            Trouble::NoMoreUntil(until) | Trouble::Saving(until) => {
                let left = until.saturating_sub(self.time()).max(1);
                Duration::from_secs(left.unsigned_abs())
            }
            Trouble::Away | Trouble::DeviceAway | Trouble::Refused | Trouble::NoTokens => {
                if trouble == Trouble::Refused && self.said != Some(trouble) {
                    // The account may be another one, with another heat pump.
                    self.next = Instant::now();
                }
                let pause = self.pause;
                self.pause = self.place.pace.next_pause(pause);
                pause
            }
        };
        self.from = Some(Instant::now() + wait);
        if self.devices.is_empty() {
            self.next = Instant::now();
        }
        let is_said = match (self.said, trouble) {
            // The time in it is another one each time.
            (Some(Trouble::NoMoreUntil(_)), Trouble::NoMoreUntil(_))
            | (Some(Trouble::Saving(_)), Trouble::Saving(_)) => true,
            (said, trouble) => said == Some(trouble),
        };
        if !is_said {
            self.said = Some(trouble);
            let what = match trouble {
                Trouble::NotSignedIn => {
                    "your home is not signed in with the maker of the heat pump — sign in with \
                     `cave-home vicare sign-in`"
                        .to_owned()
                }
                Trouble::Saving(until) => format!(
                    "your home does not look how the heat pump is until {}, and keeps the last \
                     questions to its maker for what you want; what you see is from before",
                    self.place.hour(until)
                ),
                Trouble::NoMoreUntil(until) => format!(
                    "your home has no questions left for the maker of the heat pump until {}; what \
                     you see is from before",
                    self.place.hour(until)
                ),
                Trouble::Refused => {
                    "the maker of the heat pump answers, and does not let your home see how it is \
                     — look at your account and your client on its page for developers; your home \
                     tries it again by itself"
                        .to_owned()
                }
                Trouble::Away | Trouble::DeviceAway | Trouble::NoTokens => {
                    "the maker of the heat pump does not answer — your home tries it again by \
                     itself"
                        .to_owned()
                }
            };
            tracing::warn!(target: LOG, "{what}");
            // Before the first answer there is no device, and the file knows it.
            let is_warmer = self.devices.iter().any(|one| one.pump.has_extra_heat())
                || self.place.records.is_any_but(&self.others);
            if trouble == Trouble::NotSignedIn && is_warmer {
                tracing::warn!(
                    target: LOG,
                    "extra heat is on, and your home cannot end it: the hot water stays as warm as \
                     it is until somebody signs in again, or sets it at the heat pump"
                );
            }
        }
        Ok(())
    }
}

/// The next order, or nothing when it is time for a `write`, for somebody who
/// is busy with a question. Most answers are there sooner than this looks, and
/// a question that is dropped is one of those the maker counts.
async fn something_else(
    orders: &mut mpsc::Receiver<Order>,
    write: Option<Instant>,
) -> Option<Order> {
    tokio::time::sleep(SLOW).await;
    tokio::select! {
        biased;
        () = until(write) => None,
        order = orders.recv() => order,
    }
}

impl Place {
    /// The hour of `time`, in seconds since 1970, by the clock on the wall.
    fn hour(&self, time: i64) -> String {
        let left = time.saturating_sub(self.home.clock().now().unix_timestamp());
        self.hour_in(Duration::from_secs(u64::try_from(left).unwrap_or(0)))
    }

    fn not_done(&self, trouble: Trouble) -> NotDone {
        match trouble {
            Trouble::NotSignedIn => NotDone::NotSignedIn,
            Trouble::NoMoreUntil(until) | Trouble::Saving(until) => {
                NotDone::NoMoreUntil(self.hour(until))
            }
            Trouble::Away | Trouble::NoTokens => NotDone::MakerAway,
            Trouble::DeviceAway => NotDone::Away,
            Trouble::Refused => NotDone::NotTaken,
        }
    }
}

/// Whether a command has been taken, by the answer to it.
fn is_done(answer: &Json) -> Result<(), NotDone> {
    if answer["data"]["success"] == json!(false) {
        Err(NotDone::NotTaken)
    } else {
        Ok(())
    }
}

/// A heat pump in the list of the maker.
struct Found {
    path: String,
    about: About,
    is_online: bool,
}

/// The heating devices in `installations`.
fn devices(installations: &[Json]) -> Vec<Found> {
    let list = |json: &Json, name: &str| json[name].as_array().cloned().unwrap_or_default();
    let mut found = Vec::new();
    for installation in installations {
        for gateway in list(installation, "gateways") {
            for device in list(&gateway, "devices") {
                if device["deviceType"] != "heating" {
                    continue;
                }
                let ids = [&installation["id"], &gateway["serial"], &device["id"]];
                let [Some(installation), Some(gateway), Some(id)] = ids.map(id) else {
                    continue;
                };
                let model = device["modelId"].as_str().unwrap_or("Heat pump");
                let model = one_line(&model.replace('_', " "));
                let is_offline = |json: &Json, name: &str| {
                    json[name]
                        .as_str()
                        .is_some_and(|says| says.eq_ignore_ascii_case("offline"))
                };
                found.push(Found {
                    path: format!("installations/{installation}/gateways/{gateway}/devices/{id}"),
                    about: About {
                        key: format!("{gateway}_{id}"),
                        name: model.clone(),
                        maker: Some("Viessmann".to_owned()),
                        model: Some(model),
                        serial: None,
                    },
                    is_online: !is_offline(&device, "status"),
                });
            }
        }
    }
    found
}

/// A number or a word that can stand in an address as it is.
fn id(json: &Json) -> Option<String> {
    let id = json.as_str().map_or_else(
        || json.as_u64().map(|id| id.to_string()),
        |id| Some(id.to_owned()),
    )?;
    let is_plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    (!id.is_empty() && id.len() <= 64 && id.chars().all(is_plain)).then_some(id)
}
