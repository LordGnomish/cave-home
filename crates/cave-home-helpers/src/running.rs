// SPDX-License-Identifier: Apache-2.0
//! The helpers in a running home.
//!
//! Everything that changes one of them does so in its turn
//! ([`EventBus::in_turn`](cave_home_hub::EventBus::in_turn)): one after the
//! other, with everything else that changes in the home. No lock of a helper is
//! held while the home is told something, because whoever hears of it may ask
//! the helper again.

use crate::acting::{caller, still_wanted};
use crate::config::{Config, Thing};
use crate::kinds::{Act, Data, Done, Due, Helper, KINDS, Kind, Service};
use crate::memory::Memory;
use crate::when::{Now, Zone};
use crate::{HelpersError, acting, saving, scene, script};
use cave_home_automation::SupportsResponse;
use cave_home_automation::service::ServiceResponse;
use cave_home_hub::service::{EntityService, ServiceHandle, Whom};
use cave_home_hub::{
    BoxFuture, Clock, Context, ControlError, Event, EventOrigin, Home, NewEntity, Refused,
};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::runtime::Handle;
use tokio::sync::Notify;
use tokio::task::AbortHandle;

/// How long nobody looks at the clock while something waits for the time it
/// shows. Somebody may have set it.
const LOOK: Duration = Duration::from_secs(60);

/// How much a clock may be off after a wait without anybody having set it.
const SLACK: time::Duration = time::Duration::seconds(2);

/// The helpers of a home, from their start to their stop.
///
/// They are to be stopped ([`stop`](Self::stop)) before the home is. If this
/// is only dropped they end as well, and what has changed in the last second
/// is not saved.
#[derive(Debug)]
#[must_use = "helpers that nobody holds have ended"]
pub struct Helpers {
    running: Arc<Running>,
    /// Writes down what they are worth.
    keeper: AbortHandle,
    /// They are offered for as long as these are there.
    services: Mutex<Vec<ServiceHandle>>,
}

/// What the services and the timers share.
pub struct Running {
    pub home: Home,
    zone: Zone,
    pub tasks: Handle,
    /// By the id they are written down with, `timer.bath` say.
    units: Mutex<BTreeMap<String, Arc<Unit>>>,
    memory: Arc<Memory>,
    changed: Arc<Notify>,
    numbers: AtomicU64,
    /// What happened while the home stood still, as long as no rule is there to
    /// hear of it: the types of the events, and their data.
    missed: Mutex<Option<Vec<(&'static str, Data)>>>,
}

/// A helper in the home.
pub struct Unit {
    /// What it is written down with, `timer.bath` say.
    id: String,
    /// Its id in the home, in nearly every case the same.
    pub entity_id: String,
    pub thing: Mutex<Thing>,
    pub helper: Mutex<Box<dyn Helper>>,
    alarm: Mutex<Option<Alarm>>,
}

/// Something that waits, until this is dropped.
pub struct Alarm {
    due: Due,
    number: u64,
    task: AbortHandle,
}

impl Drop for Alarm {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Unit {
    pub fn is_of(&self, domain: &str) -> bool {
        self.thing.lock().domain == domain
    }
}

impl std::fmt::Debug for Running {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Running")
            .field("units", &self.units.lock().keys())
            .finish_non_exhaustive()
    }
}

impl Helpers {
    /// Have what `config` says in `home`, each as an entity with its services,
    /// and worth what it was when the home stopped.
    ///
    /// Rules that use them are added after this, so that they do not take the
    /// start for a change, and then [`rules_are_there`](Self::rules_are_there)
    /// is called. The timers run in the Tokio runtime this is called in.
    ///
    /// # Errors
    /// The home has stopped, or what they were worth cannot be read: a file
    /// that is damaged is put aside and is no error.
    pub fn start(config: Config, home: &Home) -> Result<Self, HelpersError> {
        let tasks = Handle::try_current().map_err(|_| HelpersError::NoRuntime)?;
        let zone = Zone::named(home.clock().zone());
        let folder = home.file_path().parent().unwrap_or_else(|| Path::new("."));
        let memory = Arc::new(Memory::open(folder)?);
        let changed = Arc::new(Notify::new());
        let running = Arc::new(Running {
            home: home.clone(),
            zone,
            tasks: tasks.clone(),
            units: Mutex::default(),
            memory: memory.clone(),
            changed: changed.clone(),
            numbers: AtomicU64::new(0),
            missed: Mutex::new(Some(Vec::new())),
        });
        running.load(config)?;
        let mut services = Vec::new();
        for kind in &KINDS {
            // Scenes are turned on by the home itself, also those of devices.
            for service in kind
                .services
                .iter()
                .filter(|_| kind.domain != scene::DOMAIN)
            {
                services.push(running.offer(kind, service)?);
            }
        }
        services.push(running.offer_scenes()?);
        let keeper = tasks.spawn(saving::keep(memory, changed)).abort_handle();
        Ok(Self {
            running,
            keeper,
            services: Mutex::new(services),
        })
    }

    /// Tell the home what happened while it stood still: a timer that was over
    /// says so now, and the rule that waits for it turns off the fan.
    ///
    /// To be called once, when the rules have been added. Without this they do
    /// not hear of it.
    ///
    /// # Errors
    /// [`HelpersError::Stopped`]
    pub fn rules_are_there(&self) -> Result<(), HelpersError> {
        let running = &self.running;
        let told = running.in_turn(|| {
            let missed = running.missed.lock().take();
            for (event, data) in missed.into_iter().flatten() {
                running.fire(event, data, &Context::new());
            }
        });
        told.map_err(|_| HelpersError::Stopped)
    }

    /// Go on with `config`. What is in it as before goes on as if nothing had
    /// happened; what has other settings keeps what it is worth; what is not
    /// in it any more is removed.
    ///
    /// # Errors
    /// [`HelpersError::Stopped`]
    pub fn reload(&self, config: Config) -> Result<(), HelpersError> {
        self.running.load(config)
    }

    /// End everything that waits, and save what the helpers are worth. Their
    /// entities are not available then.
    ///
    /// # Errors
    /// [`HelpersError::NotSaved`]: they have ended, and what has changed last
    /// is lost. The home had stopped before them, or the disk did not take it.
    pub async fn stop(self) -> Result<(), HelpersError> {
        let running = self.running.clone();
        self.end();
        let mut is_running = false;
        running.home.bus().in_turn(&mut || is_running = true);
        let memory = running.memory.clone();
        // Without the home the folder may belong to somebody else already.
        let saved = if is_running {
            let saved = tokio::task::spawn_blocking(move || memory.save()).await;
            saved.map_err(io::Error::other).and_then(|saved| saved)
        } else if memory.has_more() {
            Err(io::Error::other("the home had stopped already"))
        } else {
            Ok(())
        };
        for unit in running.all() {
            // A home that has stopped says so, and that is as good.
            let _ = running.home.set_available(&unit.entity_id, false);
        }
        saved.map_err(|reason| HelpersError::NotSaved {
            path: running.memory.path().to_owned(),
            reason,
        })
    }

    /// Nothing asks the helpers any more, and none of them waits.
    fn end(&self) {
        self.keeper.abort();
        let services = std::mem::take(&mut *self.services.lock());
        drop(services);
        for service in acting::SERVICES {
            self.running.home.services().remove(scene::DOMAIN, service);
        }
        for unit in self.running.all() {
            self.running.end(&unit);
        }
    }
}

impl Drop for Helpers {
    fn drop(&mut self) {
        self.end();
    }
}

impl Running {
    pub fn now(&self) -> Now {
        Now::of(self.home.clock(), &self.zone)
    }

    /// All helpers there are at the moment.
    pub fn all(&self) -> Vec<Arc<Unit>> {
        self.units.lock().values().cloned().collect()
    }

    /// Do `step` in its turn, unless the home has stopped.
    pub fn in_turn<T>(&self, mut step: impl FnMut() -> T) -> Result<T, Refused> {
        let mut done = None;
        self.home.bus().in_turn(&mut || done = Some(step()));
        done.ok_or(Refused::Stopped)
    }

    /// Have what `config` says, and nothing else.
    fn load(self: &Arc<Self>, config: Config) -> Result<(), HelpersError> {
        let mut config = Some(config);
        self.in_turn(|| {
            if let Some(config) = config.take() {
                self.replace(config);
            }
        })
        .map_err(|_| HelpersError::Stopped)
    }

    fn replace(self: &Arc<Self>, config: Config) {
        let Config { things, not_read } = config;
        let ids: BTreeSet<String> = things.iter().map(Thing::id).collect();
        let stays = |id: &str| {
            let domain = id.split('.').next().unwrap_or_default();
            ids.contains(id) || not_read.contains(domain)
        };
        self.forget_made();
        self.forget_gone(stays);
        // A scene that a service has made is in no file.
        let is_made = |unit: &Arc<Unit>| unit.thing.lock().is_made;
        let mut gone = Vec::new();
        self.units.lock().retain(|id, unit| {
            let is_there = stays(id) || is_made(unit);
            if !is_there {
                gone.push(unit.clone());
            }
            is_there
        });
        for unit in gone {
            self.remove(&unit);
        }
        for thing in things {
            let id = thing.id();
            let unit = self.units.lock().get(&id).cloned();
            match unit {
                Some(unit) => self.change(&unit, thing),
                None => self.add(id, thing),
            }
        }
        if self.memory.only(stays, self.now().moment) {
            self.is_due();
        }
    }

    /// Remove what is in no file for more than a week from the home. It may be
    /// there from before the start, when nobody could remove it.
    fn forget_gone(&self, stays: impl Fn(&str) -> bool) {
        let now = self.now().moment;
        for entry in self.home.entities().list() {
            let id = format!("{}.{}", entry.platform, entry.unique_id);
            let is_ours = KINDS.iter().any(|kind| kind.domain == entry.platform);
            let is_there = stays(&id) || self.units.lock().contains_key(&id);
            if is_ours && !is_there && self.memory.is_forgotten(&id, now) {
                // The only error is that it is gone.
                let _ = self.home.remove_entity(&entry.entity_id);
            }
        }
    }

    /// `unit` waits for nothing any more, and nothing of it goes on.
    fn end(&self, unit: &Unit) {
        *unit.alarm.lock() = None;
        unit.helper.lock().end();
        if unit.is_of(script::DOMAIN) {
            self.home
                .services()
                .remove(script::DOMAIN, &unit.thing.lock().key);
        }
    }

    /// Remove `unit` from the home for good.
    pub fn remove(&self, unit: &Unit) {
        self.units.lock().remove(&unit.id);
        self.end(unit);
        if let Err(error) = self.home.remove_entity(&unit.entity_id) {
            tracing::warn!(
                target: "cave_home_helpers",
                "`{}` cannot be taken away: {error} — start your home again, and update it if \
                 that does not help",
                unit.entity_id
            );
        }
    }

    /// `unit` is `thing` from now on.
    fn change(self: &Arc<Self>, unit: &Arc<Unit>, thing: Thing) {
        if *unit.thing.lock() == thing {
            return;
        }
        if let Err(error) = self
            .home
            .add_entity(entity(&thing, thing.shown_name()), self.control(&thing))
        {
            tracing::error!(
                target: "cave_home_helpers",
                "`{}` cannot be changed: {error} — start your home again, and update it if that \
                 does not help",
                unit.id
            );
        }
        let done = unit.helper.lock().change(&thing.settings, &self.now());
        *unit.thing.lock() = thing;
        self.tell(unit, done, &Context::new());
    }

    /// Have `thing` as an entity of the home.
    pub fn add(self: &Arc<Self>, id: String, thing: Thing) {
        let entity_id = match self.entity_id(&thing) {
            Ok(entity_id) => entity_id,
            Err(error) => {
                tracing::error!(
                    target: "cave_home_helpers",
                    "`{id}` cannot be shown: {error} — start your home again, and update it if \
                     that does not help"
                );
                return;
            }
        };
        let wanted = format!("{}.{}", thing.domain, thing.object_id);
        if entity_id != wanted {
            tracing::warn!(
                target: "cave_home_helpers",
                "{wanted} is called `{entity_id}` in your home, because something else has that name"
            );
        }
        let now = self.now();
        let saved = self.memory.get(&id, now.moment);
        let mut helper = thing.settings.helper(&thing.key);
        let mut done = helper.begin(saved.as_ref(), &now);
        let unit = Arc::new(Unit {
            id: id.clone(),
            entity_id,
            thing: Mutex::new(thing),
            helper: Mutex::new(helper),
            alarm: Mutex::default(),
        });
        self.units.lock().insert(id, unit.clone());
        if unit.is_of(script::DOMAIN) {
            self.offer_script(&unit);
        }
        if let Some(missed) = &mut *self.missed.lock() {
            for (event, mut data) in std::mem::take(&mut done.events) {
                data.insert("entity_id".to_owned(), json!(unit.entity_id));
                missed.push((event, data));
            }
        }
        self.tell(&unit, done, &Context::new());
    }

    /// The id of `thing` in the home. A home makes the id of something new of
    /// its name; here it is the one that stands in the file.
    fn entity_id(self: &Arc<Self>, thing: &Thing) -> Result<String, Refused> {
        let id = format!("{}.{}", thing.domain, thing.object_id);
        let known = self.home.entities().get(&id);
        let is_known = known
            .is_some_and(|entry| entry.platform == thing.domain && entry.unique_id == thing.key);
        if !is_known {
            self.home
                .add_entity(entity(thing, thing.object_id.clone()), self.control(thing))?;
        }
        self.home
            .add_entity(entity(thing, thing.shown_name()), self.control(thing))
    }

    /// Tell the home what has become of `unit`. The turn is ours.
    pub fn tell(self: &Arc<Self>, unit: &Arc<Unit>, done: Done, context: &Context) {
        let (told, due) = {
            let helper = unit.helper.lock();
            let told = done.write.then(|| (helper.shown(), helper.kept()));
            (told, helper.due())
        };
        self.wait_for(unit, due);
        if let Some((shown, kept)) = told {
            let (state, mut attributes) = (shown.state, shown.attributes);
            if let Some(icon) = &unit.thing.lock().icon {
                attributes.insert("icon".to_owned(), json!(icon));
            }
            if !unit.thing.lock().is_made && self.memory.set(&unit.id, kept) {
                self.is_due();
            }
            if let Err(error) = self.home.report(&unit.entity_id, &state, attributes) {
                tracing::error!(
                    target: "cave_home_helpers",
                    "`{}` cannot be shown: {error} — start your home again, and update it if that \
                     does not help",
                    unit.entity_id
                );
            }
        }
        for (event, mut data) in done.events {
            data.insert("entity_id".to_owned(), json!(unit.entity_id));
            self.fire(event, data, context);
        }
    }

    fn fire(&self, event: &str, data: Data, context: &Context) {
        let mut event = Event::new(
            event.to_owned(),
            Value::Object(data),
            EventOrigin::Local,
            context.clone(),
        );
        event.time_fired = self.now().moment;
        self.home.bus().fire(event);
    }

    fn is_due(&self) {
        self.memory.is_due();
        self.changed.notify_one();
    }

    /// Have `unit` told the time when it is `due`.
    fn wait_for(self: &Arc<Self>, unit: &Arc<Unit>, due: Option<Due>) {
        let mut alarm = unit.alarm.lock();
        if alarm.as_ref().map(|alarm| alarm.due) == due {
            return;
        }
        *alarm = due.map(|due| {
            let number = self.numbers.fetch_add(1, Ordering::Relaxed);
            let (running, unit) = (Arc::downgrade(self), Arc::downgrade(unit));
            let wait = wait(self.home.clock().clone(), due);
            let task = self.tasks.spawn(async move {
                wait.await;
                ring(&running, &unit, number);
            });
            Alarm {
                due,
                number,
                task: task.abort_handle(),
            }
        });
    }

    /// Offer `service` in the home, which finds out whom a call is for.
    fn offer(
        self: &Arc<Self>,
        kind: &'static Kind,
        service: &'static Service,
    ) -> Result<ServiceHandle, HelpersError> {
        let own = Whom::Platform {
            platform: kind.domain,
            domain: kind.domain,
        };
        let offered = EntityService::new(kind.domain, service.name, own, service.read)
            .takes(service.takes)
            .answers(if service.answers {
                SupportsResponse::Only
            } else {
                SupportsResponse::None
            });
        let running = Arc::downgrade(self);
        let offered = self.home.add_service(offered, move |asked, data| {
            let running = running.clone();
            async move {
                let running = running.upgrade();
                let running = running.ok_or_else(|| gone(&Refused::Stopped))?;
                let unit = running.unit(kind.domain, &asked.entity.unique_id)?;
                running
                    .answer(&unit, service.name, &data, &asked.context)
                    .await
            }
        });
        // The names are none of the home, so this is the only error.
        offered.map_err(|_| HelpersError::Stopped)
    }

    /// The helper of `domain` that is told by `key`.
    pub fn unit(&self, domain: &str, key: &str) -> Result<Arc<Unit>, ControlError> {
        let unit = self.units.lock().get(&format!("{domain}.{key}")).cloned();
        unit.ok_or(ControlError::NotSupported)
    }

    /// Have `unit` do `service`, with what takes time.
    pub async fn answer(
        self: &Arc<Self>,
        unit: &Arc<Unit>,
        service: &str,
        data: &Data,
        context: &Context,
    ) -> Result<ServiceResponse, ControlError> {
        still_wanted().await;
        let served = self.in_turn(|| self.serve(unit, service, data, context));
        let (answer, act) = served
            .map_err(|refused| gone(&refused))?
            .map_err(ControlError::Unsuitable)?;
        // Not in the turn: devices are asked in there.
        let wait = act.and_then(|act| self.act(unit, act, context));
        still_wanted().await;
        if let Some(wait) = wait {
            let waited = wait.await;
            waited.map_err(|error| ControlError::Unsuitable(error.to_string()))?;
        }
        Ok(answer)
    }

    /// Have `unit` do `service` in its turn. Returns the answer, and what is to
    /// be done now that the home knows.
    pub fn serve(
        self: &Arc<Self>,
        unit: &Arc<Unit>,
        service: &str,
        data: &Data,
        context: &Context,
    ) -> Result<(ServiceResponse, Option<Act>), String> {
        let mut done = {
            let (mut helper, now) = (unit.helper.lock(), self.now());
            if unit.is_of(script::DOMAIN) {
                helper.serve_for(caller().as_ref(), service, &now)?
            } else {
                helper.serve(service, data, &now)?
            }
        };
        let (answer, act) = (done.answer.take(), done.act.take());
        self.tell(unit, done, context);
        Ok((answer, act))
    }
}

/// The error of a call that comes too late.
fn gone(refused: &Refused) -> ControlError {
    ControlError::Unreachable(refused.to_string())
}

fn entity(thing: &Thing, name: String) -> NewEntity {
    NewEntity {
        platform: thing.domain.to_owned(),
        unique_id: thing.key.clone(),
        domain: thing.domain.to_owned(),
        name,
        device: None,
    }
}

/// Wait until it is `due` by `clock`. The wait begins now, and not when
/// somebody has time to begin it.
fn wait(clock: Clock, due: Due) -> impl Future<Output = ()> + Send + 'static {
    let (Due::After(end) | Due::At(end)) = due;
    // As much of the wait as is done in one go, unless that moment has come.
    let next = move |clock: &Clock| {
        let now = clock.now();
        let left = Duration::try_from(end - now).ok()?;
        let left = match due {
            Due::After(_) => left,
            Due::At(_) => left.min(LOOK),
        };
        let sleep = |left| -> BoxFuture<'static, ()> { Box::pin(clock.sleep(left)) };
        (!left.is_zero()).then(|| (now + left, sleep(left)))
    };
    let mut wait = next(&clock);
    async move {
        while let Some((shows, sleep)) = wait {
            sleep.await;
            let off = clock.now() - shows;
            if matches!(due, Due::At(_)) && off.abs() > SLACK {
                // Somebody has set the clock, and it may be time for something
                // else.
                return;
            }
            wait = next(&clock);
        }
    }
}

/// The time has come that alarm `number` of `unit` has waited for.
fn ring(running: &Weak<Running>, unit: &Weak<Unit>, number: u64) {
    let (Some(running), Some(unit)) = (running.upgrade(), unit.upgrade()) else {
        return;
    };
    // In a home that has stopped there is nobody to tell.
    let _ = running.in_turn(|| {
        // Another one may have been set while this one waited for its turn.
        let is_set = |alarm: &mut Alarm| alarm.number == number;
        if unit.alarm.lock().take_if(is_set).is_none() {
            return;
        }
        let done = unit.helper.lock().ring(&running.now());
        running.tell(&unit, done, &Context::new());
    });
}
