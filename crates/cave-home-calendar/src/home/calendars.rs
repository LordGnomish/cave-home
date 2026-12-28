// SPDX-License-Identifier: Apache-2.0
//! From the start to the stop: the calendars in the home, and what keeps them
//! up to date.

use super::address::{Address, mark};
use super::create::{CREATE_EVENT, New, create_event};
use super::fetch::{self, Answer, Failure, Marks};
use super::group;
use super::kept::{Kept, Shelf};
use super::service::{answer, get_events, said_later, unsuitable};
use super::{CalendarConfig, CalendarError, CalendarsConfig, OFTEN, Source};
use crate::feed::{Calendar, Event, MAX_BYTES, Problem, Read};
use cave_home_hub::service::ServiceHandle;
use cave_home_hub::{Attributes, CalendarEvent, Clock, ControlError, Home, NewEntity, OwnEntity};
use parking_lot::Mutex;
use reqwest::Client;
use serde_json::json;
use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io::{ErrorKind, Read as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, SystemTime};
use time::OffsetDateTime;
use time::macros::format_description;
use tokio::sync::Notify;
use tokio::task::{JoinHandle, spawn_blocking};

/// The platform of the calendars here, which is their domain as well.
pub const PLATFORM: &str = "calendar";

/// How long nobody looks at the clock, which somebody may have set, and at the
/// files.
const LOOK: Duration = Duration::from_secs(60);

/// How long the home waits before it asks for a calendar again that does not
/// say how often it wants to be read.
const USUAL: Duration = Duration::from_secs(60 * 60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// The pause after the first time without an answer. Each one is twice as long
/// as the one before, up to a day.
const FIRST_PAUSE: Duration = Duration::from_secs(5 * 60);

/// How much of what is wrong with a calendar is in the log.
const MOST_TOLD: usize = 10;

/// The most events that are looked at for a rule at once.
const MOST: usize = 1000;

/// The most events that are added to a calendar in a day. A rule that runs again and
/// again would write the whole file each time, until the disk is worn out.
const MOST_A_DAY: usize = 500;

/// The calendars of a home. A clone is the same one.
///
/// They are to be stopped before the home ([`stop`](Self::stop)). If they are
/// only dropped, they end as well and leave what they have shown as it is.
#[derive(Clone)]
pub struct Calendars(Arc<Inner>);

struct Inner {
    home: Home,
    known: Vec<Known>,
    /// Told when a calendar has been read.
    changed: Arc<Notify>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    services: Mutex<Vec<ServiceHandle>>,
    shelf: Shelf,
}

/// One calendar in the home.
struct Known {
    config: CalendarConfig,
    entity: OwnEntity,
    /// `None` until somebody has been able to read it, and always for a group.
    calendar: Mutex<Option<Arc<Calendar>>>,
    shown: Mutex<Option<View>>,
    /// How long the clock had been running when somebody added an event, for those of
    /// the last day.
    added: Mutex<Vec<Duration>>,
}

/// What the home shows of a calendar.
#[derive(Debug, Clone, PartialEq)]
struct View {
    is_on: bool,
    attributes: Attributes,
}

impl fmt::Debug for Calendars {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Calendars").finish_non_exhaustive()
    }
}

/// What was read before anything is shown.
#[derive(Default)]
struct Found {
    calendar: Option<Arc<Calendar>>,
    /// The mark of its text, if it is from the internet.
    content: String,
    /// When the file was changed that this is of.
    stamp: Option<Stamp>,
    marks: Marks,
    /// How long nobody needs to be asked.
    pause: Duration,
    /// How long the clock had been running then.
    looked: Duration,
}

impl Calendars {
    /// Bring the calendars in `config` into `home`, and keep them up to date.
    ///
    /// Files, and what was kept of the others, have been read when this returns.
    /// Servers are asked later. Calendars that an earlier start has added and
    /// `config` does not have any more are removed from the home.
    ///
    /// # Errors
    /// Something in `config` makes no sense, the home has stopped, or there is
    /// no Tokio runtime here. Nothing was added then.
    pub async fn start(config: CalendarsConfig, home: Home) -> Result<Self, CalendarError> {
        config.check()?;
        tokio::runtime::Handle::try_current().map_err(|_| CalendarError::NoRuntime)?;
        let folder = home.file_path().parent().map(Path::to_owned);
        let folder = folder.unwrap_or_default();
        let shelf = Shelf::below(&folder);
        let clock = home.clock().clone();
        let place = shelf.clone();
        let read = spawn_blocking(move || {
            let ids: Vec<&str> = config.calendars.iter().map(|one| &*one.id).collect();
            place.forget_others(&ids);
            let found = |mut one: CalendarConfig| {
                if let Source::File(path) = &mut one.source {
                    *path = folder.join(&*path);
                }
                let looked = clock.running();
                let found = first_look(&one, &place, &clock);
                let found = Found { looked, ..found };
                (one, found)
            };
            config.calendars.into_iter().map(found).collect::<Vec<_>>()
        });
        let read = read.await.map_err(|_| CalendarError::Stopped)?;
        let bus = home.bus().clone();
        let mut given = Some((read, home));
        let mut started = Err(CalendarError::Stopped);
        bus.in_turn(&mut || {
            if let Some((read, home)) = given.take() {
                started = Inner::begin(read, home, shelf.clone());
            }
        });
        let (inner, found) = started?;
        inner.look().await;
        let mut tasks = vec![tokio::spawn(keep(
            Arc::downgrade(&inner),
            inner.changed.clone(),
        ))];
        for (place, found) in found.into_iter().enumerate() {
            tasks.push(tokio::spawn(follow(Arc::downgrade(&inner), place, found)));
        }
        *inner.tasks.lock() = tasks;
        Ok(Self(inner))
    }

    /// Take everything out of `home` that an earlier start has left there: its
    /// calendars, and what was kept of them on the disk. This is for a home that
    /// has no calendars any more, while none are started.
    ///
    /// # Errors
    /// The home has stopped, or there is no Tokio runtime here.
    pub async fn forget(home: &Home) -> Result<(), CalendarError> {
        tokio::runtime::Handle::try_current().map_err(|_| CalendarError::NoRuntime)?;
        for entity in home.own_entities(PLATFORM) {
            entity.remove()?;
        }
        let folder = home.file_path().parent().map(Path::to_owned);
        let shelf = Shelf::below(&folder.unwrap_or_default());
        let forgotten = spawn_blocking(move || shelf.forget_others(&[])).await;
        forgotten.map_err(|_| CalendarError::Stopped)
    }

    /// Stop, and wait until nothing goes on any more. The calendars are not
    /// available from then on, and rules hear nothing of them. A second stop
    /// does nothing.
    pub async fn stop(&self) {
        let tasks = std::mem::take(&mut *self.0.tasks.lock());
        if tasks.is_empty() {
            return;
        }
        for task in tasks {
            task.abort();
            // It says that it was aborted, which is no news.
            let _ = task.await;
        }
        let kept = self.0.shelf.clone();
        let _ = spawn_blocking(move || kept.close()).await;
        let services = std::mem::take(&mut *self.0.services.lock());
        drop(services);
        self.0.home.set_calendars(None);
        for known in &self.0.known {
            *known.calendar.lock() = None;
            // In a home that has stopped there is nothing to be done.
            let _ = known.entity.set_available(false);
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        for task in self.tasks.get_mut() {
            task.abort();
        }
    }
}

/// What rules know of the calendars. It does not own them.
struct Rules(Weak<Inner>);

impl cave_home_hub::Calendars for Rules {
    fn events(
        &self,
        entity_id: &str,
        from: OffsetDateTime,
        to: OffsetDateTime,
    ) -> Option<Vec<CalendarEvent>> {
        let inner = self.0.upgrade()?;
        let mut known = inner.known.iter();
        let known = known.find(|known| known.is(entity_id))?;
        let events = inner
            .read(known)?
            .events(inner.home.clock(), from, to, MOST);
        let event = |event: &Event| CalendarEvent {
            start: event.start,
            end: event.end,
            said: said_later(event),
        };
        Some(events.iter().map(event).collect())
    }
}

impl Inner {
    /// Add everything that was read to `home`.
    fn begin(
        read: Vec<(CalendarConfig, Found)>,
        home: Home,
        shelf: Shelf,
    ) -> Result<(Arc<Self>, Vec<Found>), CalendarError> {
        for entity in home.own_entities(PLATFORM) {
            let is_there = read.iter().any(|(one, _)| one.id == entity.unique_id());
            if !is_there {
                entity.remove()?;
            }
        }
        let (mut known, mut all) = (Vec::new(), Vec::new());
        for (config, found) in read {
            let entity = add(&home, &config)?;
            if found.calendar.is_none() {
                entity.set_available(false)?;
            }
            known.push(Known {
                entity,
                calendar: Mutex::new(found.calendar.clone()),
                shown: Mutex::default(),
                added: Mutex::default(),
                config,
            });
            all.push(found);
        }
        let inner = Arc::new(Self {
            home,
            known,
            changed: Arc::default(),
            tasks: Mutex::default(),
            services: Mutex::default(),
            shelf,
        });
        let calendars = Arc::downgrade(&inner);
        let service = inner.home.add_service(get_events(), move |asked, wanted| {
            let calendars = calendars.upgrade();
            let id = asked.entity.unique_id;
            async move {
                let calendars = calendars.ok_or_else(gone)?;
                let known = calendars.known.iter().find(|known| known.config.id == id);
                let calendar = known.and_then(|known| calendars.read(known));
                let calendar = calendar.ok_or_else(gone)?;
                let clock = calendars.home.clock().clone();
                drop(calendars);
                let events = spawn_blocking(move || answer(&calendar, &clock, wanted)).await;
                events.map_err(|_| gone())?.map(Some)
            }
        })?;
        let calendars = Arc::downgrade(&inner);
        let creates = inner.home.add_service(create_event(), move |asked, new| {
            let calendars = calendars.upgrade();
            let id = asked.entity.unique_id;
            async move {
                let calendars = calendars.ok_or_else(gone)?;
                let added = spawn_blocking(move || calendars.add(&id, &new)).await;
                added.map_err(|_| gone())?.map(|()| None)
            }
        })?;
        *inner.services.lock() = vec![service, creates];
        inner
            .home
            .set_calendars(Some(Arc::new(Rules(Arc::downgrade(&inner)))));
        Ok((inner, all))
    }

    /// What there is of `known`: what somebody has read last, or that of all in
    /// the group, also through others, each once. `None` if there is nothing yet.
    fn read(&self, known: &Known) -> Option<group::Read> {
        let mut seen = BTreeSet::new();
        let (mut next, mut found) = (vec![known], Vec::new());
        while let Some(known) = next.pop() {
            if !seen.insert(known.config.id.as_str()) {
                continue;
            }
            if let Source::Group(ids) = &known.config.source {
                let one = |id: &String| self.known.iter().find(|known| known.is(id));
                next.extend(ids.iter().rev().filter_map(one));
            } else {
                found.extend(known.calendar.lock().clone());
            }
        }
        group::Read::of(found)
    }

    /// Show what the calendars say at this moment. Returns how long that stays
    /// so.
    async fn look(&self) -> Duration {
        let mut pause = LOOK;
        for known in &self.known {
            let Some(calendar) = self.read(known) else {
                continue;
            };
            let clock = self.home.clock();
            let now = clock.now();
            let (asked, theirs) = (calendar.clone(), clock.clone());
            let next = spawn_blocking(move || asked.next(&theirs, now)).await;
            let Ok(next) = next else { continue };
            if let Some(event) = &next {
                let edge = if event.start > now {
                    event.start
                } else {
                    event.end
                };
                let left = Duration::try_from(edge - now).unwrap_or_default();
                pause = pause.min(left);
            }
            let mut view = View::of(next.as_ref(), now, &known.config.source);
            if let Source::Group(ids) = &known.config.source {
                view.attributes.insert("entity_id".to_owned(), json!(ids));
            }
            self.home.bus().in_turn(&mut || {
                // There may be a newer one, and somebody looks at that soon.
                if self.read(known).is_some_and(|newest| newest.is(&calendar)) {
                    known.show(&view);
                }
            });
        }
        pause
    }

    /// Add `new` to the calendar `id`, which the home keeps itself.
    fn add(&self, id: &str, new: &New) -> Result<(), ControlError> {
        let mut all = self.known.iter().enumerate();
        let found = all.find(|(_, known)| known.config.id == id);
        let (place, known) = found.ok_or_else(gone)?;
        if known.config.source != Source::Own {
            return Err(ControlError::NotSupported);
        }
        let clock = self.home.clock();
        let added = self.shelf.change_own(id, |before| {
            let now = clock.running();
            let mut added = known.added.lock();
            added.retain(|then| now.saturating_sub(*then) < DAY);
            if added.len() >= MOST_A_DAY {
                return Err(NotAdded::No(unsuitable(
                    "there were 500 events in one day, so no more are added until tomorrow — a \
                     rule may run again and again",
                )));
            }
            let (text, calendar) = new.put_into(before, clock).map_err(NotAdded::No)?;
            added.push(now);
            drop(added);
            Ok((text, calendar))
        });
        match added {
            Ok(Some(calendar)) => {
                self.take(place, calendar);
                Ok(())
            }
            Ok(None) => Err(gone()),
            Err(NotAdded::No(why)) => Err(why),
            Err(NotAdded::Disk(error)) => Err(ControlError::Unreachable(format!(
                "the disk of your home does not take it ({error})"
            ))),
        }
    }

    /// The calendar at `place` has been read.
    fn take(&self, place: usize, calendar: Calendar) {
        if let Some(known) = self.known.get(place) {
            *known.calendar.lock() = Some(Arc::new(calendar));
            self.changed.notify_one();
        }
    }

    fn known(&self, place: usize) -> Option<&Known> {
        self.known.get(place)
    }
}

/// Why an event was not added.
enum NotAdded {
    No(ControlError),
    Disk(std::io::Error),
}

impl From<std::io::Error> for NotAdded {
    fn from(error: std::io::Error) -> Self {
        Self::Disk(error)
    }
}

fn gone() -> ControlError {
    ControlError::Unreachable("nobody has read it yet".to_owned())
}

impl Known {
    /// Whether it is `entity_id` in the home.
    fn is(&self, entity_id: &str) -> bool {
        self.entity.id().as_deref() == Some(entity_id)
    }

    fn show(&self, view: &View) {
        let before = self.shown.lock().replace(view.clone());
        if before.as_ref() != Some(view) {
            let state = if view.is_on { "on" } else { "off" };
            // A home that has stopped takes nothing any more, and an entity
            // that somebody has removed neither.
            let _ = self.entity.report(state, view.attributes.clone());
        }
    }
}

impl View {
    /// `event` as Home Assistant shows it (`CalendarEntity.state_attributes`).
    fn of(event: Option<&Event>, now: OffsetDateTime, source: &Source) -> Self {
        let form = format_description!("[year]-[month]-[day] [hour]:[minute]:[second]");
        let time = |moment: OffsetDateTime| moment.format(&form).unwrap_or_default();
        let attributes = event.map(|event| {
            let attributes = [
                ("message", json!(event.summary())),
                ("all_day", json!(event.all_day)),
                ("start_time", json!(time(event.start))),
                ("end_time", json!(time(event.end))),
                ("location", json!(event.location().unwrap_or_default())),
                (
                    "description",
                    json!(event.description().unwrap_or_default()),
                ),
            ];
            attributes.map(|(name, value)| (name.to_owned(), value))
        });
        let can = (*source == Source::Own).then_some(CREATE_EVENT);
        Self {
            is_on: event.is_some_and(|event| event.start <= now && now < event.end),
            attributes: attributes
                .into_iter()
                .flatten()
                .chain(can.map(|can| ("supported_features".to_owned(), json!(can))))
                .collect(),
        }
    }
}

/// Add `calendar.<id>`.
///
/// The home makes the id of an entity from its name, and keeps it when the name
/// changes. So something new comes in under its id first.
fn add(home: &Home, config: &CalendarConfig) -> Result<OwnEntity, CalendarError> {
    let entity = |name: &str| NewEntity {
        platform: PLATFORM.to_owned(),
        unique_id: config.id.clone(),
        domain: PLATFORM.to_owned(),
        name: name.to_owned(),
        device: None,
    };
    let own = home.own_entities(PLATFORM);
    if !own.iter().any(|entity| entity.unique_id() == config.id) {
        home.add(entity(&config.id), None)?;
    }
    Ok(home.add(entity(config.name.trim()), None)?)
}

/// Waits until `pause` is over that was `begun` when the clock had been running
/// for so long. What somebody has done since then is a part of it.
fn rest(
    clock: &Clock,
    begun: Duration,
    pause: Duration,
) -> impl Future<Output = ()> + Send + use<> {
    let passed = clock.running().saturating_sub(begun);
    clock.sleep(pause.saturating_sub(passed))
}

/// Show what begins and ends, for as long as somebody has the calendars.
async fn keep(calendars: Weak<Inner>, changed: Arc<Notify>) {
    loop {
        let Some(inner) = calendars.upgrade() else {
            return;
        };
        let clock = inner.home.clock().clone();
        let begun = clock.running();
        let pause = inner.look().await;
        let pause = rest(&clock, begun, pause);
        // Whoever drops the calendars ends this.
        drop(inner);
        tokio::select! {
            () = pause => {}
            () = changed.notified() => {}
        }
    }
}

/// Read the calendar at `place` again and again.
async fn follow(calendars: Weak<Inner>, place: usize, found: Found) {
    let Some(inner) = calendars.upgrade() else {
        return;
    };
    let Some(config) = inner.known(place).map(|known| known.config.clone()) else {
        return;
    };
    let clock = inner.home.clock().clone();
    let (has_one, shelf) = (found.calendar.is_some(), inner.shelf.clone());
    drop(inner);
    match &config.source {
        Source::File(_) | Source::Own => {
            let reader = FileReader {
                stamp: found.stamp,
                ..FileReader::of(&config, &shelf)
            };
            follow_file(calendars, place, reader, &clock, found.looked).await;
        }
        Source::Internet { address, every } => {
            let every = *every;
            let asker = Asker {
                config: &config,
                address,
                marks: found.marks,
                content: found.content,
                told: Vec::new(),
                has_one,
                shelf,
                clock: &clock,
                failures: 0,
            };
            asker.follow(calendars, place, every, found.pause).await;
        }
        // Those in it are followed.
        Source::Group(_) => {}
    }
}

/// What there is of the calendar at the start.
fn first_look(config: &CalendarConfig, shelf: &Shelf, clock: &Clock) -> Found {
    match &config.source {
        Source::Group(_) => Found::default(),
        Source::File(_) | Source::Own => {
            let mut reader = FileReader::of(config, shelf);
            let calendar = reader.look().map(Arc::new);
            if let Some(calendar) = &calendar {
                tell_if_too_much(&config.name, calendar, clock);
            }
            Found {
                calendar,
                stamp: reader.stamp,
                ..Found::default()
            }
        }
        Source::Internet { address, every } => {
            let Some(kept) = shelf.take(&config.id, address) else {
                return Found::default();
            };
            let Kept {
                bytes,
                marks,
                asked,
            } = kept;
            let Ok(Read { calendar, .. }) = Calendar::read(&bytes) else {
                return Found::default();
            };
            // A home that is started again and again does not ask each time.
            let since = clock.now().unix_timestamp() - asked;
            let every = interval(*every, &calendar);
            let since = u64::try_from(since).map(Duration::from_secs);
            let pause = since.ok().and_then(|since| every.checked_sub(since));
            Found {
                calendar: Some(Arc::new(calendar)),
                content: mark(&bytes),
                marks,
                pause: pause.unwrap_or_default(),
                ..Found::default()
            }
        }
    }
}

/// How long the home waits before it asks for `calendar` again.
fn interval(every: Option<Duration>, calendar: &Calendar) -> Duration {
    let theirs = || {
        calendar
            .refresh()
            .map_or(USUAL, |theirs| theirs.clamp(OFTEN, DAY))
    };
    every.unwrap_or_else(theirs)
}

/// Say what in the calendar `name` cannot be used.
fn tell(name: &str, problems: &[Problem]) {
    for problem in problems.iter().take(MOST_TOLD) {
        tracing::warn!(target: "cave_home_calendar", "the calendar `{name}`, {problem}");
    }
    if problems.len() > MOST_TOLD {
        let more = problems.len() - MOST_TOLD;
        tracing::warn!(
            target: "cave_home_calendar",
            "the calendar `{name}` has more lines like these ({more})"
        );
    }
}

fn tell_if_too_much(name: &str, calendar: &Calendar, clock: &Clock) {
    if !calendar.is_complete(clock, clock.now()) {
        tracing::warn!(
            target: "cave_home_calendar",
            "the calendar `{name}` repeats more than your home can follow, and some of its events \
             are missing"
        );
    }
}

/// What tells whether a file has been changed.
type Stamp = (Option<SystemTime>, u64);

/// A calendar in a file.
struct FileReader {
    name: String,
    path: PathBuf,
    /// The home makes it with the first event. Without it there is none.
    is_own: bool,
    stamp: Option<Stamp>,
}

impl FileReader {
    /// The reader of a calendar that is no address.
    fn of(config: &CalendarConfig, shelf: &Shelf) -> Self {
        let path = match &config.source {
            Source::File(path) => path.clone(),
            _ => shelf.own(&config.id),
        };
        Self {
            name: config.name.clone(),
            path,
            is_own: config.source == Source::Own,
            stamp: None,
        }
    }

    /// The calendar, if the file has changed since the last look and can be
    /// read. If it cannot, that is told once.
    fn look(&mut self) -> Option<Calendar> {
        let read = self.read_if_changed()?;
        match read {
            Ok(Read { calendar, problems }) => {
                tell(&self.name, &problems);
                Some(calendar)
            }
            Err(why) => {
                let name = &self.name;
                tracing::warn!(
                    target: "cave_home_calendar",
                    "the calendar `{name}` cannot be read: {why} — look at the file, and at its \
                     name in your settings"
                );
                None
            }
        }
    }

    fn read_if_changed(&mut self) -> Option<Result<Read, String>> {
        let path = self.path.display().to_string();
        let about = fs::metadata(&self.path).ok();
        // One that has gone may come back with the same content.
        let stamp = about.map(|about| (about.modified().ok(), about.len()));
        let stamp = stamp.unwrap_or((None, u64::MAX));
        if self.stamp.replace(stamp) == Some(stamp) {
            return None;
        }
        let mut bytes = Vec::new();
        let read = fs::File::open(&self.path).and_then(|file| {
            let most = u64::try_from(MAX_BYTES).unwrap_or(u64::MAX);
            file.take(most + 1).read_to_end(&mut bytes)
        });
        Some(match read {
            Ok(_) => Calendar::read(&bytes).map_err(|problem| problem.to_string()),
            Err(error) if error.kind() == ErrorKind::NotFound && self.is_own => Ok(Read::empty()),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                Err(format!("there is no file `{path}`"))
            }
            Err(error) => Err(format!("the file `{path}` cannot be opened ({error})")),
        })
    }
}

async fn follow_file(
    calendars: Weak<Inner>,
    place: usize,
    mut reader: FileReader,
    clock: &Clock,
    mut looked: Duration,
) {
    loop {
        rest(clock, looked, LOOK).await;
        looked = clock.running();
        let (name, clock) = (reader.name.clone(), clock.clone());
        let looked = spawn_blocking(move || {
            let calendar = reader.look();
            if let Some(calendar) = &calendar {
                tell_if_too_much(&name, calendar, &clock);
            }
            (reader, calendar)
        });
        let Ok((again, calendar)) = looked.await else {
            return;
        };
        reader = again;
        let Some(inner) = calendars.upgrade() else {
            return;
        };
        if let Some(calendar) = calendar {
            inner.take(place, calendar);
        }
    }
}

/// Who asks a server for a calendar.
struct Asker<'c> {
    config: &'c CalendarConfig,
    address: &'c Address,
    marks: Marks,
    /// The mark of the text that the home goes by.
    content: String,
    /// What was wrong with it, which was told.
    told: Vec<Problem>,
    /// Whether there is an older one to go by.
    has_one: bool,
    shelf: Shelf,
    clock: &'c Clock,
    /// How often there was no answer since the last one.
    failures: u32,
}

impl Asker<'_> {
    async fn follow(
        mut self,
        calendars: Weak<Inner>,
        place: usize,
        every: Option<Duration>,
        mut pause: Duration,
    ) {
        let client = match fetch::client() {
            Ok(client) => client,
            Err(trouble) => return self.fail(&trouble.to_string()),
        };
        let mut asked = self.clock.running();
        loop {
            rest(self.clock, asked, pause).await;
            asked = self.clock.running();
            pause = match self.ask(&client).await {
                Ok(new) => {
                    self.succeed();
                    let Some(inner) = calendars.upgrade() else {
                        return;
                    };
                    if let Some(new) = new {
                        inner.take(place, new);
                    }
                    let known = inner
                        .known(place)
                        .and_then(|known| known.calendar.lock().clone());
                    known.map_or(USUAL, |calendar| interval(every, &calendar))
                }
                Err((why, wait)) => {
                    self.fail(&why);
                    let grown = 1_u32.checked_shl(self.failures - 1).unwrap_or(u32::MAX);
                    let grown = FIRST_PAUSE.saturating_mul(grown);
                    grown.max(wait.unwrap_or_default()).min(DAY)
                }
            };
        }
    }

    /// The calendar, if it is another one than before.
    async fn ask(
        &mut self,
        client: &Client,
    ) -> Result<Option<Calendar>, (String, Option<Duration>)> {
        let marks = if self.has_one {
            self.marks.clone()
        } else {
            Marks::default()
        };
        let answer = fetch::fetch(client, self.address, &marks).await;
        let answer = answer.map_err(|Failure { trouble, wait }| (trouble.to_string(), wait))?;
        let (asked, has_one) = (self.clock.now().unix_timestamp(), self.has_one);
        let (id, address, place) = (
            self.config.id.clone(),
            self.address.clone(),
            self.shelf.clone(),
        );
        let (name, clock) = (self.config.name.clone(), self.clock.clone());
        let (had, told) = (self.content.clone(), self.told.clone());
        let read = spawn_blocking(move || {
            let (bytes, mut marks, read) = match answer {
                Answer::Same if has_one => (None, marks, None),
                Answer::Same => return Err("it does not send it".to_owned()),
                Answer::New { bytes, marks } => {
                    let read = Calendar::read(&bytes).map_err(|problem| problem.to_string())?;
                    (Some(bytes), marks, Some(read))
                }
            };
            let content = bytes.as_deref().map_or_else(|| had.clone(), mark);
            let put = place.put(&id, &address, bytes.as_deref(), &content, &marks, asked);
            if let Err(error) = put {
                tracing::warn!(
                    target: "cave_home_calendar",
                    "the calendar `{name}` cannot be kept for the next start of your home \
                     ({error}) — make room on the disk, and make the folder writable for cave-home"
                );
                // The next answer is a whole one, and is written then.
                marks = Marks::default();
            }
            let Some(Read { calendar, problems }) = read else {
                return Ok((None, marks, content, told));
            };
            // A server that does not know what the home has sends it each time.
            if problems != told {
                tell(&name, &problems);
            }
            if content != had {
                tell_if_too_much(&name, &calendar, &clock);
            }
            Ok((Some(calendar), marks, content, problems))
        });
        let read = read
            .await
            .unwrap_or_else(|_| Err("your home has stopped".to_owned()));
        let (calendar, marks, content, told) = read.map_err(|why: String| (why, None))?;
        (self.marks, self.content, self.told) = (marks, content, told);
        self.has_one = true;
        Ok(calendar)
    }

    fn succeed(&mut self) {
        if std::mem::take(&mut self.failures) > 0 {
            let name = &self.config.name;
            tracing::info!(target: "cave_home_calendar", "the calendar `{name}` can be read again");
        }
    }

    /// The first time is told, and not each one after it.
    fn fail(&mut self, why: &str) {
        self.failures = self.failures.saturating_add(1);
        if self.failures > 1 {
            return;
        }
        let name = &self.config.name;
        let until_then = if self.has_one {
            "your home goes by what it has read last"
        } else {
            "your home does not know its events yet"
        };
        tracing::warn!(
            target: "cave_home_calendar",
            "the calendar `{name}` cannot be read at the moment: {why} — {until_then}, and tries \
             again later"
        );
    }
}
