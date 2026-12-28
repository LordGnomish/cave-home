// SPDX-License-Identifier: Apache-2.0
//! Somebody who looks after one controller, from the first question to the end
//! of the adapter. One task does everything for it, so it is asked one thing at
//! a time.

use super::LOG;
use super::adapter::Shared;
use super::config::{ControllerSettings, Pace};
use super::net::{DONE, NOT_PERMITTED, NoAnswer, ask, result};
use super::orders::{Answer, NotDone, Order, Orders, Waiting};
use super::said::{
    self, MOST_STATIONS, Now, OLDEST, Options, Program, ProgramKey, Sensor, Starter,
};
use super::shown::Entities;
use super::view::{Known, View};
use super::words::Trouble;
use cave_home_hub::Refused;
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;
use tokio::sync::watch;
use tokio::time::{Instant, sleep, sleep_until};

/// So many looks in a row without an answer, and the controller is away. One
/// answer that gets lost is none.
const LOST: u32 = 2;

/// So many looks after a command come soon: a valve takes a moment.
const SOON: u32 = 5;

/// So many times a station that runs is closed and opened with its new time.
const TRIES: u32 = 3;

/// How far, in seconds, two clocks can seem to move against each other before the
/// times in the home are new ones. An answer that takes a while is no change.
const STEADY: i64 = 5;

/// Why a look has not come to its end.
enum End {
    /// The home has stopped.
    Stopped(Refused),
    Trouble(Trouble),
}

impl From<Refused> for End {
    fn from(why: Refused) -> Self {
        Self::Stopped(why)
    }
}

pub struct Keeper {
    shared: Arc<Shared>,
    /// The place of the controller in the list of all of them.
    place: usize,
    settings: ControllerSettings,
    orders: Arc<Orders>,
    entities: Entities,
    known: Option<Box<Known>>,
    /// When to look next, and when at the settings as well.
    next: Instant,
    settings_at: Instant,
    /// How many more looks come soon.
    soon: u32,
    /// How many looks in a row have had no answer.
    lost: u32,
    /// Whether a command has had none since the last look.
    is_unsure: bool,
    pause: Duration,
    /// What the log has said about it.
    told: Option<Trouble>,
}

impl Keeper {
    pub fn new(shared: Arc<Shared>, place: usize, settings: ControllerSettings) -> Self {
        let orders = Arc::<Orders>::default();
        let now = Instant::now();
        Self {
            place,
            settings,
            entities: Entities::new(shared.home.clone(), orders.clone(), shared.ways.clone()),
            orders,
            known: None,
            next: now,
            settings_at: now,
            soon: 0,
            lost: 0,
            is_unsure: false,
            pause: shared.pace.first_pause,
            told: None,
            shared,
        }
    }

    fn pace(&self) -> Pace {
        self.shared.pace
    }

    /// Look after the controller until `stopped` says something or is gone, or
    /// the home has stopped. Whatever runs in the garden goes on: the controller
    /// knows when it ends.
    pub async fn run(mut self, mut stopped: watch::Receiver<()>) {
        tokio::select! {
            biased;
            _ = stopped.changed() => {}
            _ = self.go_on() => {}
        }
        self.orders.close(NotDone::NoAnswer);
        // It fails if the home has stopped, which shows nothing any more.
        let _ = self.entities.hide();
    }

    async fn go_on(&mut self) -> Result<(), Refused> {
        loop {
            // One that does not answer may be away. That is to be known before the
            // next one waits for it.
            let is_sure = !self.is_unsure && self.lost == 0;
            let next = if is_sure {
                self.orders.next()
            } else {
                // Nobody waits for a look who wants all water to end.
                self.orders.next_stop()
            };
            if let Some(Waiting { order, answer }) = next {
                let done = self.carry_out(order).await;
                // Whoever has asked may be gone.
                let _ = answer.send(done);
                continue;
            }
            tokio::select! {
                biased;
                () = self.orders.news() => {}
                () = sleep_until(self.next) => match self.look().await {
                    Ok(()) => self.is_there(),
                    // A stop that came meanwhile is said before the controller is
                    // given up. If it is heard, that was too early.
                    Err(End::Trouble(trouble)) => {
                        if !self.has_stopped().await {
                            self.has(trouble)?;
                        }
                    }
                    Err(End::Stopped(why)) => return Err(why),
                },
            }
        }
    }

    /// Whether somebody wanted everything to stop, and the controller has done it.
    async fn has_stopped(&mut self) -> bool {
        let Some(Waiting { order, answer }) = self.orders.next_stop() else {
            return false;
        };
        let done = self.carry_out(order).await;
        let _ = answer.send(done);
        done.is_ok()
    }

    async fn ask(&self, path: &str, fields: &str) -> Result<Value, NoAnswer> {
        let ControllerSettings {
            address, password, ..
        } = &self.settings;
        ask(address, password.as_ref(), path, fields, self.pace().answer).await
    }

    /// The same for a look, which needs an answer that `read` understands.
    async fn read<T>(
        &self,
        path: &str,
        read: impl FnOnce(&Value) -> Option<T> + Send,
    ) -> Result<T, End> {
        let said = self.ask(path, "").await.map_err(|why| self.trouble(why))?;
        read(&said).ok_or(End::Trouble(Trouble::Strange))
    }

    const fn trouble(&self, why: NoAnswer) -> End {
        End::Trouble(match why {
            NoAnswer::Away | NoAnswer::Silence => Trouble::Silent,
            NoAnswer::Strange => Trouble::Strange,
            NoAnswer::Password if self.settings.password.is_none() => Trouble::NoPassword,
            NoAnswer::Password => Trouble::WrongPassword,
        })
    }

    /// Ask how everything is, and have the home show it.
    async fn look(&mut self) -> Result<(), End> {
        self.is_unsure = false;
        let begin = Instant::now();
        let before = self.known.take();
        let looked = self.look_again(before, begin).await;
        let is_new = looked.is_ok();
        // What was known stays for the next try.
        let (known, end) = match looked {
            Ok(known) => (Some(known), Ok(())),
            Err((known, end)) => (known, Err(end)),
        };
        self.known = known;
        if is_new {
            // A rule that hears of the garden may want something at once.
            self.orders.open();
            self.shared.has_trouble(self.place, None);
            self.show()?;
        }
        end
    }

    async fn look_again(
        &mut self,
        before: Option<Box<Known>>,
        begin: Instant,
    ) -> Result<Box<Known>, (Option<Box<Known>>, End)> {
        let is_due = before.is_none() || self.settings_at <= begin;
        let settings = if is_due {
            match self.read_settings().await {
                Ok(settings) => Some(settings),
                Err(end) => return Err((before, end)),
            }
        } else {
            None
        };
        let (options, stations, mut programs) = match (settings, &before) {
            (Some(settings), _) => settings,
            (None, Some(before)) => (
                before.options.clone(),
                before.stations.clone(),
                before.programs.clone(),
            ),
            (None, None) => return Err((None, End::Trouble(Trouble::Strange))),
        };
        let count = stations.len();
        let now = match self.read("/jc", |said| Now::of(said, count)).await {
            Ok(now) => now,
            Err(end) => return Err((before, end)),
        };
        let started = now.starter();
        let is_news = started != before.as_ref().and_then(|before| before.now.starter());
        if !is_due && is_news && matches!(started, Some(Starter::Program(_))) {
            // It says a number, and the list may be another one by now.
            programs = match self.read("/jp", said::programs).await {
                Ok(programs) => programs,
                Err(end) => return Err((before, end)),
            };
        }
        let address = || self.settings.address.to_string();
        let id = now.mac.clone().unwrap_or_else(address);
        if let Some(gone) = before.as_ref().filter(|before| before.id != id) {
            // Another one is there now, with stations and programmes of its own.
            self.shared.places.lock().remove(&gone.id);
            if let Err(why) = self.entities.clear() {
                return Err((None, why.into()));
            }
            return Box::pin(self.look_again(None, begin)).await;
        }
        let holder = *self
            .shared
            .places
            .lock()
            .entry(id.clone())
            .or_insert(self.place);
        if holder != self.place {
            return Err((None, End::Trouble(Trouble::Twice)));
        }
        let has_run = before
            .as_ref()
            .is_none_or(|before| before.now.last != now.last);
        let turns_today = if options.sensors.contains(&Some(Sensor::Flow)) {
            if is_due || has_run {
                self.turns_today().await
            } else {
                before.as_ref().and_then(|before| before.turns_today)
            }
        } else {
            None
        };
        let behind = OffsetDateTime::now_utc()
            .unix_timestamp()
            .saturating_sub(now.clock);
        let behind = before
            .map(|before| before.behind)
            .filter(|before| before.abs_diff(behind) <= STEADY.unsigned_abs())
            .unwrap_or(behind);
        if is_due {
            self.settings_at = begin + self.pace().settings;
        }
        Ok(Box::new(Known {
            id,
            options,
            stations,
            programs,
            now,
            behind,
            turns_today,
        }))
    }

    async fn read_settings(&self) -> Result<(Options, Vec<said::Station>, Vec<Program>), End> {
        let options = self.read("/jo", Options::of).await?;
        if options.firmware < OLDEST {
            return Err(End::Trouble(Trouble::TooOld));
        }
        let stations = self.read("/jn", said::stations).await?;
        let programs = self.read("/jp", said::programs).await?;
        Ok((options, stations, programs))
    }

    /// What the meter has counted today. The log is an extra: without it, the
    /// garden is there all the same.
    async fn turns_today(&self) -> Option<f64> {
        let log = self.ask("/jl", "hist=0&type=fl").await.ok()?;
        said::turns_in(&log)
    }

    fn view<'v>(&'v self, known: &'v Known) -> View<'v> {
        View {
            known,
            settings: &self.settings,
            durations: &self.shared.durations,
            language: self.shared.language,
        }
    }

    fn show(&mut self) -> Result<(), Refused> {
        let Some(known) = &self.known else {
            return Ok(());
        };
        let view = self.view(known);
        let (things, name) = (view.things(), view.garden());
        let programs = known.programs.iter();
        let programs = programs.map(|program| known.id_of_program(program));
        let (start, there) = (known.programs_begin_with(), programs.collect());
        self.entities.forget(&start, &there)?;
        self.entities.show(things)?;
        self.shared.has_name(self.place, name);
        Ok(())
    }

    /// The controller has answered everything.
    fn is_there(&mut self) {
        self.lost = 0;
        self.pause = self.pace().first_pause;
        if self.told.take().is_some() {
            let address = &self.settings.address;
            tracing::info!(target: LOG, "your garden at {address} is there again");
        }
        let pause = if self.soon > 0 {
            self.soon -= 1;
            self.pace().soon
        } else {
            self.pace().look
        };
        self.next = Instant::now() + pause;
    }

    /// Something is the matter with it.
    fn has(&mut self, trouble: Trouble) -> Result<(), Refused> {
        self.lost = self.lost.saturating_add(1);
        self.soon = 0;
        let (is_away, pause) = match trouble {
            Trouble::Silent | Trouble::Strange => {
                let pause = self.pause;
                self.pause = (pause * 2).min(self.pace().longest_pause);
                (self.lost >= LOST, pause)
            }
            // Nothing gets better before somebody has done something.
            _ => (true, self.pace().wrong_password),
        };
        self.next = Instant::now() + pause;
        if !is_away {
            return Ok(());
        }
        self.orders.close(match trouble {
            Trouble::NoPassword | Trouble::WrongPassword => NotDone::Password,
            _ => NotDone::NoAnswer,
        });
        // Whatever it was, it may be something else when it is back.
        self.settings_at = Instant::now();
        self.shared.has_trouble(self.place, Some(trouble));
        if self.told != Some(trouble) {
            self.told = Some(trouble);
            let address = &self.settings.address;
            let message = trouble.message(super::Language::English);
            tracing::warn!(target: LOG, "your garden at {address}: {message}");
        }
        self.entities.hide()
    }

    /// Do what somebody wants. The home shows what comes of it with the next
    /// looks, which come soon.
    async fn carry_out(&mut self, order: Order) -> Answer {
        let done = match &order {
            Order::Open(station) => {
                let seconds = self.known.as_ref().map(|known| {
                    let id = known.id_of_station(*station);
                    u32::from(self.shared.durations.of(&id)) * 60
                });
                self.open(*station, seconds.ok_or(NotDone::NoAnswer)?).await
            }
            Order::Run(station, seconds) => self.run_from_now(*station, *seconds).await,
            Order::Close(station) => self.close(*station).await,
            Order::StopAll => self.stop("/cv", "rsn=1").await,
            Order::RainDelay(hours) => self.again("/cv", &format!("rd={hours}")).await,
            Order::Pause(seconds) => self.again("/pq", &format!("repl={seconds}")).await,
            Order::Enable(is_on) => self.again("/cv", &format!("en={}", u8::from(*is_on))).await,
            Order::EnableProgram(key, is_on) => self.enable(key, *is_on).await,
            Order::StartProgram(key) => self.start(key).await,
            Order::Duration(station, minutes) => {
                let id = self
                    .known
                    .as_ref()
                    .map(|known| known.id_of_station(*station));
                let id = id.ok_or(NotDone::NoAnswer)?;
                self.shared.durations.set(id, *minutes).await;
                // If the home has stopped, the next look finds out.
                let _ = self.show();
                return Ok(());
            }
        };
        self.soon = SOON;
        self.next = Instant::now();
        self.is_unsure = matches!(done, Err(NotDone::NoAnswer | NotDone::MayRun));
        done
    }

    /// Say something once. The number is what the controller says to it.
    async fn say(&self, path: &str, fields: &str) -> Result<i64, NoAnswer> {
        let said = self.ask(path, fields).await?;
        result(&said).ok_or(NoAnswer::Strange)
    }

    /// Say something that does no harm twice, and once more if there is no answer.
    async fn say_twice(&self, path: &str, fields: &str) -> Result<i64, NoAnswer> {
        match self.say(path, fields).await {
            Err(NoAnswer::Password) => Err(NoAnswer::Password),
            Err(_) => self.say(path, fields).await,
            said => said,
        }
    }

    async fn again(&self, path: &str, fields: &str) -> Answer {
        taken(self.say_twice(path, fields).await, NotDone::NoAnswer)
    }

    /// The same for what ends water. Without an answer, it may still run.
    async fn stop(&self, path: &str, fields: &str) -> Answer {
        let mut said = self.say_twice(path, fields).await;
        if said == Err(NoAnswer::Away) {
            // It may be there again in a moment.
            sleep(self.pace().soon).await;
            said = self.say(path, fields).await;
        }
        match said {
            Err(NoAnswer::Away) => Err(NotDone::MayRun),
            said => taken(said, NotDone::MayRun),
        }
    }

    /// Say something that lets water run. It is said once more only if nobody has
    /// heard it.
    async fn water(&self, path: &str, fields: &str) -> Answer {
        let mut said = self.say(path, fields).await;
        if said == Err(NoAnswer::Away) {
            // It may be there again in a moment.
            sleep(self.pace().soon).await;
            said = self.say(path, fields).await;
        }
        taken(said, NotDone::MayRun)
    }

    /// Close `station`. A controller refuses that for one that neither runs nor
    /// waits (documented from firmware 2.2.1(6) on), and then it is closed, which
    /// is all that anybody wants.
    ///
    /// Another station can hold it open. Then a stop is refused as well, or ends
    /// only its own run, and the other one is closed.
    async fn close(&self, station: usize) -> Answer {
        let done = self.say_close(station).await;
        // Each look tells whether the controller knows of such stations. Which ones
        // there are is read more rarely, and may have changed since.
        let can_be_held = self
            .known
            .as_ref()
            .is_some_and(|known| known.now.tells_held());
        let is_to_be_seen = is_refused(done) || (done.is_ok() && can_be_held);
        if !is_to_be_seen {
            return done;
        }
        let Some(now) = self.now().await else {
            return done.and(Err(NotDone::MayRun));
        };
        if now.is_open(station) && now.is_held(station) {
            return self.close_leaders(station, &now).await;
        }
        let is_closed = !now.is_open(station) && now.run(station).is_none();
        if is_closed { Ok(()) } else { done }
    }

    async fn say_close(&self, station: usize) -> Answer {
        self.stop("/cm", &format!("sid={station}&en=0")).await
    }

    /// Close every station that holds `station` open `now`. One that only waits for
    /// its turn keeps it.
    async fn close_leaders(&self, station: usize, now: &Now) -> Answer {
        let Ok(said) = self.ask_twice("/je").await else {
            return Err(NotDone::MayRun);
        };
        let mut leaders = said::leaders_of(&said, station);
        // The stations of one run open one after the other. As long as none shows that
        // it is the one, all are closed: less water, and not more.
        if leaders.iter().any(|leader| now.is_open(*leader)) {
            leaders.retain(|leader| now.is_open(*leader));
        }
        if leaders.is_empty() {
            return Err(NotDone::Together);
        }
        let mut all = Ok(());
        for leader in leaders {
            let done = self.say_close(leader).await;
            // One that does not run holds nothing open.
            if !is_refused(done) {
                all = all.and(done);
            }
        }
        all
    }

    /// How it is in the garden at this moment.
    async fn now(&self) -> Option<Now> {
        let said = self.ask_twice("/jc").await.ok()?;
        Now::of(&said, MOST_STATIONS)
    }

    /// Ask once more if there is no answer: a rule waits for this one, to go on.
    async fn ask_twice(&self, path: &str) -> Result<Value, NoAnswer> {
        match self.ask(path, "").await {
            Err(NoAnswer::Password) => Err(NoAnswer::Password),
            Err(_) => self.ask(path, "").await,
            said => said,
        }
    }

    /// Open `station`. The controller closes it after so many seconds.
    async fn say_open(&self, station: usize, seconds: u32) -> Answer {
        let fields = format!("sid={station}&en=1&t={seconds}");
        self.water("/cm", &fields).await
    }

    async fn open(&self, station: usize, seconds: u32) -> Answer {
        let done = self.say_open(station, seconds).await;
        if done != Err(NotDone::NotPermitted) {
            return done;
        }
        // It says that also of one that runs, or that has its turn soon. Whoever
        // wants it open has what they want then.
        let now = self.now().await;
        let is_on_its_way = now.is_some_and(|now| now.run(station).is_some());
        if is_on_its_way { Ok(()) } else { done }
    }

    /// The controller does not change the time of a station that runs, so it is
    /// closed first. If something goes wrong in between, it is closed.
    async fn run_from_now(&self, station: usize, seconds: u32) -> Answer {
        let known = self.known.as_ref();
        let mut runs = known.is_some_and(|known| known.now.run(station).is_some());
        // Others may wait for their turn after it. It keeps its place before them
        // if the controller can do that (2.2.1(4)).
        let is_first =
            known.is_some_and(|known| known.now.is_open(station) && known.options.is_from(221, 4));
        let place = if is_first { "&qo=1" } else { "" };
        let fields = format!("sid={station}&en=1&t={seconds}{place}");
        for _ in 0..TRIES {
            if runs {
                // Only its own run: others may hold it open, and go on.
                let done = self.say_close(station).await;
                if !is_refused(done) {
                    done?;
                }
            }
            match self.water("/cm", &fields).await {
                // Somebody else was faster, or it takes a moment to close.
                Err(NotDone::NotPermitted) => sleep(self.pace().soon).await,
                done => return done,
            }
            runs = true;
        }
        Err(NotDone::NotPermitted)
    }

    /// The place of a programme in the list at this moment. Somebody may have
    /// changed the list since the last look.
    async fn find(&self, key: &ProgramKey) -> Result<(usize, Program), NotDone> {
        let said = self.ask("/jp", "").await;
        let said = said.map_err(|why| not_taken(why, NotDone::NoAnswer))?;
        let programs = said::programs(&said).ok_or(NotDone::NotTaken)?;
        let mut programs = programs.into_iter().enumerate();
        let found = programs.find(|(_, program)| program.key == *key);
        found.ok_or(NotDone::NoProgram)
    }

    async fn enable(&mut self, key: &ProgramKey, is_on: bool) -> Answer {
        let (index, _) = self.find(key).await?;
        let fields = format!("pid={index}&en={}", u8::from(is_on));
        let done = self.again("/cp", &fields).await;
        self.settings_at = Instant::now();
        done
    }

    /// Start a programme now, by the weather and by its sensor if it is set up like that.
    async fn start(&self, key: &ProgramKey) -> Answer {
        let (index, program) = self.find(key).await?;
        let known = self.known.as_ref();
        let has_sensors = known.is_some_and(|known| known.options.is_from(221, 5));
        let sensor = if has_sensors && program.by_sensor {
            "&usa=1"
        } else {
            ""
        };
        let weather = u8::from(program.by_weather);
        let fields = format!("pid={index}&uwt={weather}{sensor}");
        self.water("/mp", &fields).await
    }
}

/// Whether the controller has heard it and does not do it.
const fn is_refused(done: Answer) -> bool {
    matches!(done, Err(NotDone::NotTaken | NotDone::NotPermitted))
}

/// What the answer `said` to a command means. Without one it is `silence`.
const fn taken(said: Result<i64, NoAnswer>, silence: NotDone) -> Answer {
    match said {
        Ok(DONE) => Ok(()),
        Ok(NOT_PERMITTED) => Err(NotDone::NotPermitted),
        Ok(_) => Err(NotDone::NotTaken),
        Err(why) => Err(not_taken(why, silence)),
    }
}

const fn not_taken(why: NoAnswer, silence: NotDone) -> NotDone {
    match why {
        NoAnswer::Away => NotDone::NoAnswer,
        // Half an answer is none.
        NoAnswer::Silence | NoAnswer::Strange => silence,
        NoAnswer::Password => NotDone::Password,
    }
}
