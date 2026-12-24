// SPDX-License-Identifier: Apache-2.0
//! The connection to one address: made again and again, for as long as the home
//! runs.
//!
//! Valetudo says what changes in a stream that stays open. The stream comes
//! first and the look at everything after it, so nothing is missed in between.
//! What it has no event for (how much a brush has left, when it is to be
//! quiet) is asked for when its status changes, after an order that changes it,
//! and now and then.

use super::facts::{Ability, Can, Facts, Ids, Says, Told, is_id, one_line};
use super::http::{Address, Fault, Http, LONGEST_ANSWER, Limits, within};
use super::map::{LONGEST_MAP, Map};
use super::news::{News, Way, WayId};
use super::status::{Status, Statuses};
use super::wire;
use parking_lot::Mutex;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::{Notify, mpsc};
use tokio::time::{Instant, sleep};

/// How often an address is tried that nobody has written down, before it is
/// taken for a mistake.
const GUESSES: u32 = 10;

/// How often and how soon something is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    pub limits: Limits,
    /// The pause before a robot is tried again. Each one is twice as long as
    /// the one before, up to the longest.
    pub first_pause: Duration,
    pub longest_pause: Duration,
    /// How often it is asked for what it does not say by itself, while it
    /// drives and otherwise.
    pub ask_busy: Duration,
    pub ask_idle: Duration,
    /// How long a robot on the broker has to say everything about itself.
    pub settling: Duration,
    /// How long the home looks by itself which robot it is that has the name of
    /// several, before it tells a person.
    pub patience: Duration,
    /// The port of a robot that has only said its address.
    pub port: u16,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            first_pause: Duration::from_secs(1),
            longest_pause: Duration::from_secs(60),
            ask_busy: Duration::from_secs(60),
            ask_idle: Duration::from_secs(30 * 60),
            settling: Duration::from_millis(200),
            patience: Duration::from_secs(120),
            port: 80,
        }
    }
}

/// The pauses before something is tried again: each one is twice as long as the
/// one before, up to the longest.
struct Pauses {
    first: Duration,
    longest: Duration,
    next: Duration,
}

impl Pauses {
    const fn new(pace: Pace) -> Self {
        Self {
            first: pace.first_pause,
            longest: pace.longest_pause,
            next: pace.first_pause,
        }
    }

    fn take(&mut self) -> Duration {
        let pause = self.next;
        self.next = (pause * 2).min(self.longest);
        pause
    }

    const fn begin_anew(&mut self) {
        self.next = self.first;
    }

    /// It has worked for this long. What fails again at once has not worked.
    fn has_worked(&mut self, time: Duration) {
        if time > self.longest {
            self.begin_anew();
        }
    }
}

pub struct Link {
    pub id: usize,
    pub http: Arc<Http>,
    pub pace: Pace,
    pub news: mpsc::Sender<News>,
    /// Told when somebody has to ask the robot what it does not say by itself.
    pub question: Arc<Notify>,
    /// Told when it is worth trying again at once.
    pub wake: Arc<Notify>,
    /// Where somebody reads how things are, for an address that a person has
    /// written down.
    pub statuses: Option<Arc<Statuses>>,
    /// The topic of the robot that is said to be here. Another one is not
    /// taken.
    pub expected: Option<String>,
    facts: Mutex<Facts>,
    /// Whether the robot has answered since it was tried last.
    is_there: AtomicBool,
}

impl Link {
    pub fn new(
        id: usize,
        http: Http,
        pace: Pace,
        news: mpsc::Sender<News>,
        statuses: Option<Arc<Statuses>>,
        expected: Option<String>,
    ) -> Self {
        Self {
            id,
            http: Arc::new(http),
            pace,
            news,
            question: Arc::default(),
            wake: Arc::default(),
            statuses,
            expected,
            facts: Mutex::default(),
            is_there: AtomicBool::new(false),
        }
    }

    pub fn address(&self) -> &Address {
        &self.http.address
    }

    /// Stay connected, until the address turns out to be a mistake.
    pub async fn run(self) {
        let mut pauses = Pauses::new(self.pace);
        let mut failures = 0;
        loop {
            let began = Instant::now();
            let Err(fault) = self.connected().await;
            tracing::debug!(target: "cave_home_vacuum", "{}: {fault}", self.address());
            if self.is_there.swap(false, Ordering::SeqCst) {
                failures = 0;
                self.tell(None).await;
                pauses.has_worked(began.elapsed());
            } else {
                failures += 1;
                self.say(Status::of(&fault));
            }
            if self.statuses.is_none() && failures >= GUESSES {
                return;
            }
            tokio::select! {
                () = sleep(pauses.take()) => {}
                () = self.wake.notified() => pauses.begin_anew(),
            }
        }
    }

    fn say(&self, status: Status) {
        if let Some(statuses) = &self.statuses {
            statuses.say(self.address(), status);
        }
    }

    /// Tell the home everything that is known, or that nobody is there.
    async fn tell(&self, facts: Option<Facts>) {
        let way = Way::Address {
            http: self.http.clone(),
            question: self.question.clone(),
        };
        let news = News::Heard {
            id: WayId::Address(self.id),
            way,
            facts: facts.map(Box::new),
        };
        // Nobody hears it when everything ends.
        let _ = self.news.send(news).await;
    }

    async fn tell_all(&self) {
        let facts = self.facts.lock().clone();
        self.tell(Some(facts)).await;
    }

    /// Be connected until the connection ends.
    async fn connected(&self) -> Result<Infallible, Fault> {
        self.http.begin();
        let path = "robot/state/attributes/sse";
        let mut events = self.http.listen(path, LONGEST_ANSWER).await?;
        let mut facts = within(self.pace.limits.map, self.look()).await?;
        facts.told = self.ask(&facts.can, Told::default()).await;
        {
            let mut before = self.facts.lock();
            if before.ids == facts.ids {
                // Until it sends a new one.
                facts.map = before.map.take();
            }
            *before = facts;
        }
        self.is_there.store(true, Ordering::SeqCst);
        self.say(Status::Connected);
        self.tell_all().await;
        tokio::select! {
            fault = async {
                loop {
                    match events.next().await {
                        Ok(event) => self.hear(&event).await,
                        Err(fault) => return fault,
                    }
                }
            } => Err(fault),
            never = self.keep_asking() => match never {},
            never = self.look_for_its_topic() => match never {},
            never = self.follow_the_map() => match never {},
        }
    }

    /// Something has changed.
    async fn hear(&self, event: &[u8]) {
        let Ok(attributes) = serde_json::from_slice::<Vec<Value>>(event) else {
            tracing::debug!(target: "cave_home_vacuum", "an event is not understood");
            return;
        };
        let says = Says::from_attributes(attributes);
        let before = {
            let mut facts = self.facts.lock();
            if facts.says == says {
                return;
            }
            std::mem::replace(&mut facts.says, says.clone())
        };
        self.tell_all().await;
        // A bin that was emptied is one that was taken out.
        let is_other = before.status != says.status
            || before.attachments != says.attachments
            || before.dock_parts != says.dock_parts;
        if is_other {
            self.question.notify_one();
        }
    }

    async fn keep_asking(&self) -> Infallible {
        loop {
            let pause = if self.facts.lock().says.is_busy() {
                self.pace.ask_busy
            } else {
                self.pace.ask_idle
            };
            tokio::select! {
                () = sleep(pause) => {}
                () = self.question.notified() => {}
            }
            let (can, before) = {
                let facts = self.facts.lock();
                (facts.can.clone(), facts.told.clone())
            };
            let told = self.ask(&can, before.clone()).await;
            if told != before {
                self.facts.lock().told = told;
                self.tell_all().await;
            }
        }
    }

    /// Somebody says that there is a robot here while it is connected. It may
    /// talk to a broker since then, and says by which name.
    async fn look_for_its_topic(&self) -> Infallible {
        loop {
            self.wake.notified().await;
            let system = self.facts.lock().ids.system.clone().unwrap_or_default();
            let Some(topic) = self.topic(&system).await.ok().flatten() else {
                continue;
            };
            let is_new = {
                let mut facts = self.facts.lock();
                facts.ids.topic.replace(topic.clone()) != Some(topic)
            };
            if is_new {
                self.tell_all().await;
            }
        }
    }

    /// Where the robot with this id is on its broker.
    async fn topic(&self, system: &str) -> Result<Option<String>, Fault> {
        let broker: Option<wire::MqttInterface> =
            self.maybe("valetudo/config/interfaces/mqtt").await?;
        Ok(broker.and_then(|broker| broker.topic(system)))
    }

    async fn follow_the_map(&self) -> Infallible {
        let mut pauses = Pauses::new(self.pace);
        loop {
            let began = Instant::now();
            let Err(fault) = self.maps().await;
            tracing::debug!(target: "cave_home_vacuum", "the map of {}: {fault}", self.address());
            pauses.has_worked(began.elapsed());
            sleep(pauses.take()).await;
        }
    }

    /// The map as it is now, and as it changes, until something goes wrong.
    async fn maps(&self) -> Result<Infallible, Fault> {
        let path = "robot/state/map/sse";
        let mut events = self.http.listen(path, LONGEST_MAP).await?;
        match self.http.map(LONGEST_MAP).await {
            Ok(map) => self.take_map(&map).await,
            Err(fault) if fault.is_an_answer() => {
                tracing::debug!(target: "cave_home_vacuum", "no map: {fault}");
            }
            Err(fault) => return Err(fault),
        }
        loop {
            let map = events.next().await?;
            self.take_map(&map).await;
        }
    }

    async fn take_map(&self, text: &[u8]) {
        match Map::read(text) {
            Ok(map) => {
                {
                    let mut facts = self.facts.lock();
                    if facts.can.has(Ability::Rooms) {
                        facts.rooms.clone_from(&map.rooms);
                    }
                    facts.map = Some(Arc::new(map));
                }
                self.tell_all().await;
            }
            Err(error) => {
                tracing::debug!(target: "cave_home_vacuum", "a map is not understood: {error}");
            }
        }
    }

    /// What `path` says, `None` if the robot has no good answer to that.
    async fn maybe<T: DeserializeOwned>(&self, path: &str) -> Result<Option<T>, Fault> {
        match self.http.get(path).await {
            Ok(answer) => Ok(Some(answer)),
            Err(fault) if fault.is_an_answer() => {
                tracing::debug!(target: "cave_home_vacuum", "{path}: {fault}");
                Ok(None)
            }
            Err(fault) => Err(fault),
        }
    }

    /// Who it is, what it can do and how it is.
    async fn look(&self) -> Result<Facts, Fault> {
        let itself: wire::Valetudo = self.http.get("valetudo").await?;
        let system = itself.system_id;
        if !is_id(&system) {
            return Err(Fault::SomethingElse("it does not say who it is".to_owned()));
        }
        let topic = self.topic(&system).await?;
        // One that was here before is the same one, whatever it is called now.
        let is_known = self.facts.lock().ids.system.as_ref() == Some(&system);
        if !is_known && self.expected.is_some() && self.expected != topic {
            return Err(Fault::SomethingElse("it is another robot".to_owned()));
        }
        let mut facts = Facts {
            ids: Ids {
                system: Some(system),
                topic,
            },
            is_complete: true,
            ..Facts::default()
        };
        let robot: wire::Robot = self.http.get("robot").await?;
        let version: Option<wire::Version> = self.maybe("valetudo/version").await?;
        let named: Option<wire::Customizations> =
            self.maybe("valetudo/config/customizations").await?;
        facts.about.manufacturer = one_line(&robot.manufacturer);
        facts.about.model = one_line(&robot.model_name);
        facts.about.version = version.and_then(|version| one_line(&version.release));
        facts.about.name = named.and_then(|named| one_line(&named.friendly_name));
        facts.can.attachments = wire::words(robot.details.attachments).collect();
        facts.can.dock_parts = wire::words(robot.details.dock_parts).collect();
        let capabilities: Vec<String> = self.http.get("robot/capabilities").await?;
        for capability in &capabilities {
            self.look_at(capability, &mut facts).await?;
        }
        let attributes: Vec<Value> = self.http.get("robot/state/attributes").await?;
        facts.says = Says::from_attributes(attributes);
        Ok(facts)
    }

    /// Note what the robot can do because of `capability`.
    async fn look_at(&self, capability: &str, facts: &mut Facts) -> Result<(), Fault> {
        let below = |path: &str| format!("robot/capabilities/{capability}{path}");
        let ability = match capability {
            "BasicControlCapability" => Ability::Control,
            "LocateCapability" => Ability::Locate,
            "ZoneCleaningCapability" => Ability::Zones,
            "GoToLocationCapability" => Ability::GoTo,
            "DoNotDisturbCapability" => Ability::Quiet,
            "CarpetModeControlCapability" => Ability::Carpet,
            "AutoEmptyDockManualTriggerCapability" => Ability::EmptyDock,
            "MopDockCleanManualTriggerCapability" => Ability::WashMop,
            "MopDockDryManualTriggerCapability" => Ability::DryMop,
            "FanSpeedControlCapability"
            | "WaterUsageControlCapability"
            | "OperationModeControlCapability" => {
                let presets: Option<Vec<String>> = self.maybe(&below("/presets")).await?;
                facts.is_complete &= presets.is_some();
                let presets = wire::words(presets.unwrap_or_default()).collect();
                match capability {
                    "FanSpeedControlCapability" => facts.can.fan = presets,
                    "WaterUsageControlCapability" => facts.can.water = presets,
                    _ => facts.can.mode = presets,
                }
                return Ok(());
            }
            "MapSegmentationCapability" => {
                let about: Option<wire::AboutRooms> = self.maybe(&below("/properties")).await?;
                if let Some(about) = about {
                    facts.can.rounds = about.rounds.map(|rounds| rounds.max.max(1));
                    if about.in_order {
                        facts.can.abilities.insert(Ability::InOrder);
                    }
                }
                let rooms: Option<Vec<wire::Segment>> = self.maybe(&below("")).await?;
                facts.rooms = wire::rooms(rooms.unwrap_or_default());
                Ability::Rooms
            }
            "ConsumableMonitoringCapability" => {
                let about: Option<wire::AboutConsumables> =
                    self.maybe(&below("/properties")).await?;
                facts.is_complete &= about.is_some();
                facts.can.parts = about
                    .map(wire::AboutConsumables::into_parts)
                    .unwrap_or_default();
                return Ok(());
            }
            "CurrentStatisticsCapability" => {
                let about: Option<wire::AboutStatistics> =
                    self.maybe(&below("/properties")).await?;
                facts.is_complete &= about.is_some();
                for kind in about.map(|about| about.statistics).unwrap_or_default() {
                    match kind.as_str() {
                        "area" => facts.can.abilities.insert(Ability::Area),
                        "time" => facts.can.abilities.insert(Ability::Time),
                        _ => false,
                    };
                }
                return Ok(());
            }
            // Nothing that the home shows.
            _ => return Ok(()),
        };
        facts.can.abilities.insert(ability);
        Ok(())
    }

    /// Ask for what it does not say by itself. What it does not answer stays
    /// as it was `before`.
    async fn ask(&self, can: &Can, before: Told) -> Told {
        let mut told = before;
        let below = |capability: &str| format!("robot/capabilities/{capability}");
        if !can.parts.is_empty() {
            let parts = self.told(&below("ConsumableMonitoringCapability")).await;
            if let Some(parts) = parts {
                told.parts = wire::parts_left(parts, can);
            }
        }
        if can.has(Ability::Area) || can.has(Ability::Time) {
            let statistics = self.told(&below("CurrentStatisticsCapability")).await;
            told.take_statistics(statistics.unwrap_or_default());
        }
        if can.has(Ability::Quiet) {
            let quiet: Option<wire::DndConfiguration> =
                self.told(&below("DoNotDisturbCapability")).await;
            let quiet = quiet.and_then(wire::DndConfiguration::into_quiet);
            told.quiet = quiet.or(told.quiet);
        }
        if can.has(Ability::Carpet) {
            let carpet: Option<wire::Toggle> =
                self.told(&below("CarpetModeControlCapability")).await;
            told.carpet = carpet.map(|carpet| carpet.enabled).or(told.carpet);
        }
        let events: Option<Vec<Value>> = self.told("events").await;
        let is_bin_full = events.map(|events| wire::is_bin_full(&events));
        told.is_bin_full = is_bin_full.or(told.is_bin_full);
        told
    }

    /// What `path` says, if it does.
    async fn told<T: DeserializeOwned>(&self, path: &str) -> Option<T> {
        let answer = self.http.get(path).await;
        answer
            .inspect_err(|fault| {
                tracing::debug!(target: "cave_home_vacuum", "{path}: {fault}");
            })
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A robot that is switched off for a week is asked about once a minute.
    #[test]
    fn pauses_grow_and_do_not_grow_for_ever() {
        let mut pauses = Pauses::new(Pace::default());
        let mut take = |count| -> Vec<u64> {
            let pauses = std::iter::repeat_with(|| pauses.take().as_secs());
            pauses.take(count).collect()
        };
        assert_eq!(take(9), [1, 2, 4, 8, 16, 32, 60, 60, 60]);
        // One that lets go again and again is not tried without a pause.
        pauses.has_worked(Duration::from_secs(59));
        assert_eq!(pauses.take(), Duration::from_secs(60));
        pauses.has_worked(Duration::from_secs(61));
        assert_eq!(pauses.take(), Duration::from_secs(1));
        assert_eq!(pauses.take(), Duration::from_secs(2));
    }
}
