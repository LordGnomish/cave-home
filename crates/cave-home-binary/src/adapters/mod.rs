// SPDX-License-Identifier: Apache-2.0
//! Everything that brings devices and services into the home: how each adapter
//! reads its section of `configuration.yaml`, how it starts and stops, and in
//! which order.
//!
//! **An adapter is entered here**, with an [`Adapter`] in a file of its own and a
//! line in [`ALL`]. What a person writes for it stands in a page of its own below
//! `docs/devices/`. Everything else is the same for all of them:
//!
//! - They start one after the other, before the rules and the page: whoever
//!   follows what happens first, then who is there, then the devices. The next one
//!   waits for it, so that the rules find everything there is, but not longer than
//!   its time ([`Patience`]). None of them waits for a bridge that is away.
//! - One that cannot start is a line in the log, and the others go on. If it may
//!   work later ([`NotNow::Later`]), it is tried again, with pauses that grow up
//!   to [`LONGEST_PAUSE`].
//! - They stop the other way round, before the home does. What one of them has not
//!   done in its time is left.

mod airgradient;
mod alarm;
mod announced;
mod calendars;
mod cameras;
mod ecowitt;
mod energy;
mod esphome;
mod evcc;
mod finder;
mod forecast;
mod freeathome;
mod groups;
mod helpers;
mod history;
mod house;
mod hue;
mod knx;
mod lists;
mod matter;
mod messages;
mod nuki;
mod opendtu;
mod opengarage;
mod opensprinkler;
mod presence;
mod somfy;
mod sunspec;
mod tasmota;
mod unifi;
mod vacuums;
mod vicare;
mod wled;
mod zigbee;

pub use cameras::Cameras;
pub use finder::{looks, where_it_is_off};
pub use unifi::to_ask as unifi_console;
pub use vicare::{account, for_its_user, forget_the_account};

use crate::Component;
use crate::configuration::{HomeSettings, Reading};
use crate::log::log_line;
use crate::memory::Memory;
use crate::messaging::Clients;
use crate::orders::Orders;
use cave_home_configuration::Configuration;
use cave_home_finder::Known;
use cave_home_hub::{BoxFuture, Home};
use cave_home_portal_server::Deliveries;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::sync::{Mutex as Turns, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout_at};

/// Every adapter, in the order in which they start.
const ALL: &[Entry] = &[
    entry::<history::History>(),
    entry::<presence::WhoIsThere>(),
    entry::<calendars::Calendars>(),
    entry::<lists::Lists>(),
    entry::<tasmota::Tasmota>(),
    entry::<nuki::Nuki>(),
    // Behind them: what both know is found by the one that knows more about it.
    entry::<announced::Announced>(),
    entry::<hue::Hue>(),
    entry::<knx::Knx>(),
    entry::<matter::MatterDevices>(),
    entry::<zigbee::ZigbeeStick>(),
    entry::<wled::LightStrips>(),
    entry::<opensprinkler::Garden>(),
    entry::<ecowitt::WeatherStations>(),
    entry::<airgradient::AirMonitors>(),
    entry::<sunspec::Inverters>(),
    entry::<evcc::Wallboxes>(),
    entry::<opendtu::Microinverters>(),
    entry::<esphome::Esphome>(),
    entry::<somfy::Somfy>(),
    entry::<opengarage::OpenGarage>(),
    entry::<freeathome::FreeAtHome>(),
    entry::<vacuums::Robots>(),
    entry::<unifi::Console>(),
    entry::<vicare::HeatPump>(),
    // These two look at the sensors of all the others.
    entry::<forecast::Forecast>(),
    entry::<energy::Balance>(),
    entry::<messages::Messages>(),
    // What they do is for all the others.
    entry::<alarm::AlarmOfTheHouse>(),
    entry::<helpers::Helpers>(),
    entry::<groups::Groups>(),
    // The last one: what the others have is not new.
    entry::<finder::LooksAround>(),
];

/// How long the home waits for one adapter, at its start and at its stop. Each of
/// them has pauses of its own that are shorter.
const EACH: Duration = Duration::from_secs(10);

/// How long it waits for all of them. The system that has started the home ends it
/// a minute after it has asked it to stop, and by then everything has to be saved.
const TOGETHER: Duration = Duration::from_secs(20);

/// What one of them gets also when others have taken all of that.
const AT_LEAST: Duration = Duration::from_secs(1);

/// The pause before an adapter that could not start is tried again. The next one
/// is twice as long.
const FIRST_PAUSE: Duration = Duration::from_secs(1);

const LONGEST_PAUSE: Duration = Duration::from_secs(60);

/// A part of the home that brings something into it.
trait Adapter: 'static {
    /// What the log calls it: `your KNX installation`.
    const NAME: &'static str;

    /// Without this part of the plan ([`crate::bootstrap`]) it does not start.
    const COMPONENT: Component = Component::Integrations;

    /// What stands in its sections.
    type Settings: Send + Sync + 'static;

    /// It while it runs.
    type Running: Send + 'static;

    /// Reads its sections. `None` is a home without it.
    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<Self::Settings>;

    /// Starts it. It does not wait for a device that is away: that is for the
    /// adapter to do while it runs.
    fn start(
        settings: &Self::Settings,
        with: &With,
    ) -> impl Future<Output = Result<Self::Running, NotNow>> + Send;

    /// What `cave-home check-config` says beside the mistakes: that somebody has to
    /// do something so that it works, by what is in `folder`, the data folder.
    fn advice(_: &Self::Settings, _folder: &Path) -> Option<String> {
        None
    }

    /// The home follows its rules from now on. It is told once, and one that
    /// starts later than the rules hears it right after its start.
    fn rules_are_there(_: &Self::Running) {}

    fn stop(running: Self::Running) -> impl Future<Output = ()> + Send;

    /// What it has in the home at this moment, so that nobody is told to add it.
    /// Devices with a hardware address in the home core need not be in it.
    fn known(_: &Self::Settings, _folder: &Path) -> Vec<Known> {
        Vec::new()
    }
}

/// Says what an adapter has at the moment ([`Adapter::known`]), for the data
/// folder of the home.
type Has = Box<dyn Fn(&Path) -> Vec<Known> + Send + Sync>;

/// Why an adapter does not run.
#[derive(Debug)]
pub enum NotNow {
    /// It never will as things are, for this reason.
    Never(String),
    /// It is to be tried again. The reason is told once, if there is one: that
    /// nobody has paired a bridge yet is none.
    Later(Option<String>),
}

/// What an adapter is started with.
pub struct With {
    pub home: Home,
    /// The data folder.
    pub folder: PathBuf,
    /// The way to the devices that speak MQTT, if this node has one.
    pub devices: Option<Clients>,
    /// The address of this computer for the phones of the family.
    pub address: String,
    /// Here an adapter says that it takes orders of a person while it runs.
    pub orders: Orders,
    /// It takes the secrets out of what is told.
    pub hiding: Arc<Configuration>,
    /// Where a device that only sends finds the home.
    pub deliveries: Deliveries,
    /// Where the page asks what the home remembers.
    pub memory: Memory,
    /// The one with the cameras says so here, and whoever shows them asks.
    pub cameras: Cameras,
    /// What the adapters of this home have. [`Adapters::start`] fills it.
    pub at_home: AtHome,
}

/// What the adapters of a home have.
#[derive(Clone, Default)]
pub struct AtHome(Arc<Mutex<Vec<(&'static str, Has)>>>);

impl AtHome {
    /// The adapter `name` has this from now on.
    fn is_now(&self, name: &'static str, has: Option<Has>) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|(known, _)| *known != name);
        all.extend(has.map(|has| (name, has)));
    }

    /// At this moment, in the home with its data in `folder`.
    fn now(&self, folder: &Path) -> Vec<Known> {
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.iter().flat_map(|(_, has)| has(folder)).collect()
    }
}

/// An adapter in the list of all of them.
struct Entry {
    name: &'static str,
    component: Component,
    read: fn(&mut Reading, &HomeSettings) -> Option<Box<dyn Part>>,
}

const fn entry<A: Adapter>() -> Entry {
    Entry {
        name: A::NAME,
        component: A::COMPONENT,
        read: |reading, home| {
            let settings = A::read(reading, home)?;
            Some(Box::new(Ready::<A> {
                settings: Arc::new(settings),
                running: None,
            }))
        },
    }
}

/// An adapter that has read its sections, whichever it is.
pub trait Part: Send {
    fn name(&self) -> &'static str;
    /// See [`Adapter::advice`].
    fn advice(&self, _folder: &Path) -> Option<String> {
        None
    }
    fn start<'p>(&'p mut self, with: &'p With) -> BoxFuture<'p, Result<(), NotNow>>;
    /// The rules are there, and it runs.
    fn rules_are_there(&self);
    /// Does nothing if it does not run.
    fn stop(&mut self) -> BoxFuture<'_, ()>;
    /// What it has in the home.
    fn known(&self) -> Has;
}

struct Ready<A: Adapter> {
    settings: Arc<A::Settings>,
    running: Option<A::Running>,
}

impl<A: Adapter> Part for Ready<A> {
    fn name(&self) -> &'static str {
        A::NAME
    }

    fn advice(&self, folder: &Path) -> Option<String> {
        A::advice(&self.settings, folder)
    }

    fn start<'p>(&'p mut self, with: &'p With) -> BoxFuture<'p, Result<(), NotNow>> {
        Box::pin(async {
            self.running = Some(A::start(&self.settings, with).await?);
            Ok(())
        })
    }

    fn rules_are_there(&self) {
        if let Some(running) = &self.running {
            A::rules_are_there(running);
        }
    }

    fn stop(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(async {
            if let Some(running) = self.running.take() {
                A::stop(running).await;
            }
        })
    }

    fn known(&self) -> Has {
        let settings = self.settings.clone();
        Box::new(move |folder| A::known(&settings, folder))
    }
}

/// Has every adapter read its sections, those of parts that `is_there` does not
/// know as well: what is wrong is wrong. Returns those that this home has, in the
/// order in which they start.
pub fn read(
    reading: &mut Reading,
    home: &HomeSettings,
    is_there: impl Fn(Component) -> bool,
) -> Vec<Box<dyn Part>> {
    let mut parts = Vec::new();
    for entry in ALL {
        let part = (entry.read)(reading, home);
        parts.extend(part.filter(|_| is_there(entry.component)));
    }
    parts
}

/// The adapter for light strips, for [`read_again`] and [`Again::with`].
pub const LIGHT_STRIPS: &str = <wled::LightStrips as Adapter>::NAME;

/// Has the adapter `name` read its sections in `folder` once more, as at a start.
/// `None` if this home does not have it.
pub fn read_again(folder: &Path, name: &str) -> Option<Box<dyn Part>> {
    let mut reading = Reading::of(folder);
    let home = HomeSettings::read(&mut reading);
    let entry = ALL.iter().find(|entry| entry.name == name)?;
    (entry.read)(&mut reading, &home)
}

/// The adapters of a home that runs.
#[derive(Default)]
pub struct Adapters {
    all: Arc<Turns<All>>,
    /// Whether the home follows its rules already.
    rules: watch::Sender<bool>,
    /// What they were started with.
    with: Option<Arc<With>>,
}

#[derive(Default)]
struct All {
    /// In the order in which they have started.
    running: Vec<Running>,
    /// The home stops, and none of them starts any more.
    is_over: bool,
}

/// Has one of them start again while the home runs.
#[derive(Clone)]
pub struct Again {
    all: Arc<Turns<All>>,
    rules: watch::Receiver<bool>,
    with: Arc<With>,
}

struct Running {
    name: &'static str,
    /// Used to end it.
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

/// The time the adapters have at the start of the home or at its stop.
struct Patience(Instant);

impl Patience {
    /// It begins now.
    fn begin() -> Self {
        Self(Instant::now() + TOGETHER)
    }

    /// Until when the next one has time.
    fn next(&self) -> Instant {
        let now = Instant::now();
        self.0.min(now + EACH).max(now + AT_LEAST)
    }
}

impl Adapters {
    /// Starts `parts`, one after the other.
    pub async fn start(parts: Vec<Box<dyn Part>>, mut with: With) -> Self {
        with.at_home = AtHome::default();
        for part in &parts {
            with.at_home.is_now(part.name(), Some(part.known()));
        }
        let (with, patience) = (Arc::new(with), Patience::begin());
        let adapters = Self {
            with: Some(with.clone()),
            ..Self::default()
        };
        let mut all = adapters.all.lock().await;
        for part in parts {
            let rules = adapters.rules.subscribe();
            let running = Running::begin(part, with.clone(), rules, patience.next());
            all.running.push(running.await);
        }
        drop(all);
        adapters
    }

    /// The way to start one of them again. `None` for a home that has not started
    /// any.
    pub fn again(&self) -> Option<Again> {
        Some(Again {
            all: self.all.clone(),
            rules: self.rules.subscribe(),
            with: self.with.clone()?,
        })
    }

    /// The home follows its rules from now on.
    pub fn rules_are_there(&self) {
        self.rules.send_replace(true);
    }

    /// Stops them, the last one first, and waits until none of them runs any
    /// more, or has had its time.
    pub async fn stop(self) {
        let patience = Patience::begin();
        let mut all = self.all.lock().await;
        all.is_over = true;
        while let Some(last) = all.running.pop() {
            last.end(patience.next()).await;
        }
    }
}

impl Again {
    /// Ends the adapter `name`, and has `part` take its place. The others go on as
    /// they are.
    pub async fn with(&self, name: &'static str, part: Option<Box<dyn Part>>) {
        let mut all = self.all.lock().await;
        if all.is_over {
            return;
        }
        let patience = Patience::begin();
        let before = all.running.iter().position(|one| one.name == name);
        if let Some(before) = before {
            all.running.remove(before).end(patience.next()).await;
        }
        let known = part.as_ref().map(|part| part.known());
        self.with.at_home.is_now(name, known);
        let Some(part) = part else { return };
        let running = Running::begin(part, self.with.clone(), self.rules.clone(), patience.next());
        let running = running.await;
        // One that is new has the place that it has at a start as well.
        let place = |name| ALL.iter().position(|entry| entry.name == name);
        let is_later = |one: &Running| place(one.name) > place(name);
        let later = || all.running.iter().position(is_later);
        let at = before.or_else(|| place(name).and_then(|_| later()));
        let at = at.unwrap_or(all.running.len());
        all.running.insert(at, running);
    }

    #[cfg(test)]
    fn at_home(&self) -> AtHome {
        self.with.at_home.clone()
    }
}

impl Running {
    /// Has `part` run from now on. It is back when that has started, or has tried to,
    /// or at `end`.
    async fn begin(
        part: Box<dyn Part>,
        with: Arc<With>,
        rules: watch::Receiver<bool>,
        end: Instant,
    ) -> Self {
        let (stop, stopped) = oneshot::channel();
        let (tried, first) = oneshot::channel();
        let name = part.name();
        let task = tokio::spawn(look_after(part, with, rules, stopped, tried));
        // Whatever has come of it, the next one can start.
        let _ = timeout_at(end, first).await;
        Self { name, stop, task }
    }

    /// Stops it, and waits for that until `end`.
    async fn end(self, end: Instant) {
        let Self {
            name,
            stop,
            mut task,
        } = self;
        let _ = stop.send(());
        if timeout_at(end, &mut task).await.is_err() {
            log_line(&format!("{name} did not end in time, and is left as it is"));
            task.abort();
        }
    }
}

/// Has `part` run from now on until somebody says `stop`. It says when it has
/// `tried` to start for the first time.
async fn look_after(
    mut part: Box<dyn Part>,
    with: Arc<With>,
    mut rules: watch::Receiver<bool>,
    mut stop: oneshot::Receiver<()>,
    tried: oneshot::Sender<()>,
) {
    let mut tried = Some(tried);
    let mut pause = FIRST_PAUSE;
    let mut told = None;
    loop {
        let started = part.start(&with).await;
        if let Some(line) = about(part.name(), &started, &mut told) {
            log_line(&with.hiding.without_secrets(&line));
        }
        if let Some(tried) = tried.take() {
            let _ = tried.send(());
        }
        match started {
            Ok(()) => break,
            Err(NotNow::Never(_)) => return,
            Err(NotNow::Later(_)) => {}
        }
        tokio::select! {
            _ = &mut stop => return,
            () = sleep(pause) => pause = (pause * 2).min(LONGEST_PAUSE),
        }
    }
    // The home may stop before it has any.
    let are_there = tokio::select! {
        _ = &mut stop => false,
        found = rules.wait_for(|are_there| *are_there) => found.is_ok(),
    };
    if are_there {
        part.rules_are_there();
        let _ = stop.await;
    }
    part.stop().await;
}

/// The line about the adapter `name` when it has `started`, or has not, if there
/// is something new to say. `told` is the reason that somebody has read last.
fn about(name: &str, started: &Result<(), NotNow>, told: &mut Option<String>) -> Option<String> {
    match started {
        Ok(()) => told.take().map(|_| format!("{name} works now")),
        Err(NotNow::Never(why)) => Some(format!("your home starts without {name}: {why}")),
        Err(NotNow::Later(None)) => None,
        Err(NotNow::Later(Some(why))) => {
            let before = told.replace(why.clone());
            (before.as_ref() != Some(why))
                .then(|| format!("your home starts without {name}, and tries it again: {why}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::newcomers::Newcomers;
    use cave_home_finder::{Found, Kind, Language, Notice, Standing, Step};
    use cave_home_hub::HomeConfig;
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Mutex, PoisonError};
    use tokio::time::advance;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// What the finder finds for each adapter. A new one has its line here, and
    /// its step in `cave_home_finder::Notice`: until then a person reads of the
    /// device that the home cannot take it in yet.
    const FINDS: [(&str, &[Kind]); 32] = [
        ("the history of your home", &[]),
        ("the sun, the zones and the people of your home", &[]),
        ("the calendars of your home", &[]),
        ("the lists of your home", &[]),
        ("your devices with Tasmota", &[Kind::Tasmota]),
        ("your Nuki locks", &[]),
        ("your devices that introduce themselves", &[]),
        ("your Hue bridge", &[Kind::HueBridge]),
        ("your KNX installation", &[Kind::KnxGateway]),
        ("Matter", &[Kind::MatterToAdd]),
        (
            "your Zigbee stick",
            &[Kind::ZigbeeStick, Kind::ZigbeeOrThreadStick],
        ),
        ("your light strips", &[Kind::Wled]),
        ("your OpenSprinkler", &[]),
        ("your weather station", &[]),
        ("your monitors for the air", &[Kind::AirMonitor]),
        (
            "your inverters and meters with SunSpec",
            &[Kind::SolarInverter],
        ),
        ("evcc with your wallboxes", &[]),
        ("your inverters behind OpenDTU", &[]),
        ("your ESPHome devices", &[Kind::EspHome]),
        ("your Somfy box", &[]),
        ("your garage door", &[]),
        ("your free@home system", &[Kind::FreeAtHome]),
        ("your robot vacuums", &[Kind::RobotVacuum]),
        (
            "your UniFi console",
            &[Kind::UnifiConsole, Kind::UnifiCamera, Kind::UnifiDoorbell],
        ),
        ("your heat pump", &[]),
        ("the forecast for your roofs", &[]),
        ("the energy of your home", &[]),
        ("the messages to your phones", &[]),
        ("the alarm of your house", &[]),
        ("the part with your timers, scenes and scripts", &[]),
        ("the part with your groups", &[]),
        ("the search for new devices", &[]),
    ];

    #[test]
    fn whatever_the_home_can_take_in_has_a_step_that_leads_there() -> TestResult {
        let names: Vec<_> = ALL.iter().map(|entry| entry.name).collect();
        assert_eq!(names, FINDS.map(|(name, _)| name));
        let address = "192.0.2.21:80".parse()?;
        for kind in Kind::ALL {
            let found = Found {
                id: "a:1".to_owned(),
                kind,
                name: None,
                model: None,
                unique_id: "1".to_owned(),
                place: cave_home_finder::Place::Network(vec![address]),
                details: BTreeMap::new(),
                also: Vec::new(),
                standing: Standing::New,
                is_here: true,
            };
            let step = Notice::of(&found, Language::English, "").step;
            let leads_there = !matches!(step, Step::NotYet | Step::Nothing);
            let has_an_adapter = FINDS.iter().any(|(_, kinds)| kinds.contains(&kind));
            assert_eq!(leads_there, has_an_adapter, "{kind:?}: {step:?}");
        }
        Ok(())
    }

    /// What has happened, and when, in seconds from the start of the test.
    #[derive(Clone)]
    struct Diary {
        begin: Instant,
        lines: Arc<Mutex<Vec<(u64, String)>>>,
    }

    impl Diary {
        fn new() -> Self {
            Self {
                begin: Instant::now(),
                lines: Arc::default(),
            }
        }

        fn note(&self, what: &str) {
            let line = (self.begin.elapsed().as_secs(), what.to_owned());
            let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
            lines.push(line);
        }

        fn take(&self) -> Vec<(u64, String)> {
            let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut lines)
        }
    }

    /// A part that does what a test wants.
    struct Actor {
        name: &'static str,
        diary: Diary,
        /// What comes of each start, the last one first. None is a good one.
        starts: Vec<NotNow>,
        /// How long a start and a stop take.
        slow: Duration,
        /// How many devices it has.
        has: usize,
        runs: bool,
    }

    impl Part for Actor {
        fn name(&self) -> &'static str {
            self.name
        }

        fn start<'p>(&'p mut self, with: &'p With) -> BoxFuture<'p, Result<(), NotNow>> {
            Box::pin(async {
                self.diary.note(&format!("{} tries", self.name));
                let all = with.at_home.now(&with.folder).len();
                if all > 0 {
                    self.diary.note(&format!("{} sees {all}", self.name));
                }
                sleep(self.slow).await;
                self.starts.pop().map_or(Ok(()), Err)?;
                self.diary.note(&format!("{} runs", self.name));
                self.runs = true;
                Ok(())
            })
        }

        fn rules_are_there(&self) {
            self.diary
                .note(&format!("{} hears of the rules", self.name));
        }

        fn stop(&mut self) -> BoxFuture<'_, ()> {
            Box::pin(async {
                assert!(self.runs, "{} was never started", self.name);
                self.diary.note(&format!("{} stops", self.name));
                sleep(self.slow).await;
                self.diary.note(&format!("{} has stopped", self.name));
            })
        }

        fn known(&self) -> Has {
            let has = self.has;
            Box::new(move |_| vec![Known::default(); has])
        }
    }

    /// A home in a folder of its own, which is removed when the test is over.
    struct Place(With);

    impl Place {
        fn new() -> Result<Self, Box<dyn std::error::Error>> {
            /// Tells the folders of one test process apart.
            static NUMBER: AtomicU32 = AtomicU32::new(0);
            let number = NUMBER.fetch_add(1, Ordering::Relaxed);
            let name = format!("cave-home-adapters-{}-{number}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&folder);
            let data_dir = folder.clone();
            Ok(Self(With {
                home: Home::start(HomeConfig { data_dir })?,
                folder,
                devices: None,
                address: String::new(),
                orders: Orders::default(),
                deliveries: Deliveries::default(),
                hiding: Arc::default(),
                at_home: AtHome::default(),
                memory: Memory::default(),
                cameras: Cameras::default(),
            }))
        }

        fn with(&self) -> With {
            With {
                home: self.0.home.clone(),
                folder: self.0.folder.clone(),
                devices: None,
                address: String::new(),
                orders: Orders::default(),
                deliveries: Deliveries::default(),
                hiding: Arc::default(),
                at_home: AtHome::default(),
                memory: Memory::default(),
                cameras: Cameras::default(),
            }
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0.folder);
        }
    }

    fn actor(name: &'static str, diary: &Diary) -> Actor {
        Actor {
            name,
            diary: diary.clone(),
            starts: Vec::new(),
            slow: Duration::ZERO,
            has: 0,
            runs: false,
        }
    }

    fn expect(diary: &Diary, expected: &[(u64, &str)]) {
        let lines = diary.take();
        let lines: Vec<(u64, &str)> = lines.iter().map(|(at, what)| (*at, &**what)).collect();
        assert_eq!(lines, expected);
    }

    /// It is tried every minute, and nobody wants to read that every minute.
    #[test]
    fn a_reason_is_told_once_and_that_it_works_to_whoever_has_read_it() {
        let later = |why: &str| Err(NotNow::Later(Some(why.to_owned())));
        let without =
            |why: &str| format!("your home starts without your bridge, and tries it again: {why}");
        let works = || "your bridge works now".to_owned();
        let mut told = None;
        for (started, expected) in [
            // Nobody has paired one yet.
            (Err(NotNow::Later(None)), None),
            (Ok(()), None),
            (later("it is away"), Some(without("it is away"))),
            (later("it is away"), None),
            (later("it is new"), Some(without("it is new"))),
            (Ok(()), Some(works())),
            (Ok(()), None),
            (later("it is new"), Some(without("it is new"))),
            (
                Err(NotNow::Never("it is a toaster".to_owned())),
                Some("your home starts without your bridge: it is a toaster".to_owned()),
            ),
        ] {
            assert_eq!(about("your bridge", &started, &mut told), expected);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn they_start_one_after_the_other_and_stop_the_other_way_round() -> TestResult {
        let (place, diary) = (Place::new()?, Diary::new());
        let slow = Duration::from_secs(2);
        let parts: Vec<Box<dyn Part>> = vec![
            Box::new(Actor {
                slow,
                ..actor("a", &diary)
            }),
            Box::new(actor("b", &diary)),
        ];
        let adapters = Adapters::start(parts, place.with()).await;
        expect(
            &diary,
            &[(0, "a tries"), (2, "a runs"), (2, "b tries"), (2, "b runs")],
        );
        adapters.stop().await;
        expect(
            &diary,
            &[
                (2, "b stops"),
                (2, "b has stopped"),
                (2, "a stops"),
                (4, "a has stopped"),
            ],
        );
        Ok(())
    }

    /// Somebody has added a device on the page: the others do not notice it.
    #[tokio::test(start_paused = true)]
    async fn one_of_them_starts_again_with_other_settings() -> TestResult {
        let (place, diary) = (Place::new()?, Diary::new());
        let parts: Vec<Box<dyn Part>> =
            vec![Box::new(actor("a", &diary)), Box::new(actor("b", &diary))];
        let adapters = Adapters::start(parts, place.with()).await;
        adapters.rules_are_there();
        sleep(Duration::from_millis(100)).await;
        diary.take();
        let again = adapters.again().ok_or("it has not started")?;
        let new = Actor {
            has: 2,
            ..actor("a", &diary)
        };
        again.with("a", Some(Box::new(new))).await;
        sleep(Duration::from_millis(100)).await;
        let began = [
            (0, "a stops"),
            (0, "a has stopped"),
            (0, "a tries"),
            (0, "a sees 2"),
            (0, "a runs"),
            (0, "a hears of the rules"),
        ];
        expect(&diary, &began);
        assert_eq!(again.at_home().now(Path::new("")).len(), 2);
        // One that was not there before.
        again.with("c", Some(Box::new(actor("c", &diary)))).await;
        sleep(Duration::from_millis(100)).await;
        let began = [
            (0, "c tries"),
            (0, "c sees 2"),
            (0, "c runs"),
            (0, "c hears of the rules"),
        ];
        expect(&diary, &began);
        adapters.stop().await;
        let ends: Vec<String> = diary.take().into_iter().map(|line| line.1).collect();
        let is_first = |what: &str| ends.iter().position(|line| line == what);
        assert!(is_first("b stops") < is_first("a stops"), "{ends:?}");
        assert_eq!(ends.len(), 6, "{ends:?}");
        // The home stops, and nothing begins any more.
        again.with("a", Some(Box::new(actor("a", &diary)))).await;
        expect(&diary, &[]);
        Ok(())
    }

    /// Somebody has written something wrong next to the devices of the page since the
    /// start. The strips that the home has go on without the new one, and nobody reads
    /// that it is being added.
    #[tokio::test]
    async fn a_strip_that_is_kept_out_takes_no_other_along() -> TestResult {
        let (place, diary) = (Place::new()?, Diary::new());
        let write = |name: &str, text: &str| std::fs::write(place.0.folder.join(name), text);
        let found = r#"{"version": 1, "found": [{"id": "wled:1", "kind": "wled",
            "name": null, "model": null, "unique_id": "1",
            "place": {"network": ["127.0.0.3:9"]}, "ids": ["service:1"]}]}"#;
        write("found-devices.json", found)?;
        let parts: Vec<Box<dyn Part>> = vec![Box::new(actor(LIGHT_STRIPS, &diary))];
        let adapters = Adapters::start(parts, place.with()).await;
        let home = Newcomers::new(place.0.folder.clone(), true, adapters.again());
        diary.take();
        for by_hand in ["", "wled: 127.0.0.2:9\n"] {
            write("configuration.yaml", by_hand)?;
            write("added-devices.yaml", "wled a: 127.0.0.4:9/x\n")?;
            let refused = home.add("wled:1").await.err().ok_or("it was added")?;
            assert!(refused.reason.unwrap_or_default().contains("check-config"));
            expect(&diary, &[]);
        }
        // Once that is corrected it is a part of the home, and of a second press
        // nobody notices anything.
        write("added-devices.yaml", "wled a: 127.0.0.4:9\n")?;
        let ends = ["stops", "has stopped"].map(|what| format!("{LIGHT_STRIPS} {what}"));
        home.add("wled:1")
            .await
            .map_err(|error| format!("{error:?}"))?;
        expect(&diary, &[(0, &ends[0]), (0, &ends[1])]);
        let written = std::fs::read(place.0.folder.join("added-devices.yaml"))?;
        write("added-devices.yaml", "")?;
        home.add("wled:1")
            .await
            .map_err(|error| format!("{error:?}"))?;
        assert_eq!(
            std::fs::read(place.0.folder.join("added-devices.yaml"))?,
            b""
        );
        assert!(String::from_utf8(written)?.ends_with("\nwled 1: 127.0.0.3:9\n"));
        adapters.stop().await;
        Ok(())
    }

    /// Whoever has something to tell the rules does so when they are there, and one
    /// that starts later than the rules at once.
    #[tokio::test(start_paused = true)]
    async fn they_hear_that_the_rules_are_there() -> TestResult {
        let (place, diary) = (Place::new()?, Diary::new());
        let parts: Vec<Box<dyn Part>> = vec![
            Box::new(actor("a", &diary)),
            Box::new(Actor {
                starts: vec![NotNow::Later(None)],
                ..actor("later", &diary)
            }),
        ];
        let adapters = Adapters::start(parts, place.with()).await;
        sleep(Duration::from_millis(100)).await;
        expect(&diary, &[(0, "a tries"), (0, "a runs"), (0, "later tries")]);
        adapters.rules_are_there();
        sleep(Duration::from_millis(100)).await;
        expect(&diary, &[(0, "a hears of the rules")]);
        sleep(Duration::from_secs(1)).await;
        expect(
            &diary,
            &[
                (1, "later tries"),
                (1, "later runs"),
                (1, "later hears of the rules"),
            ],
        );
        adapters.stop().await;
        Ok(())
    }

    /// A bridge that does not answer holds up nobody, and one that cannot start
    /// is asked again with pauses that grow.
    #[tokio::test(start_paused = true)]
    async fn one_that_cannot_start_stops_no_other_and_is_tried_again() -> TestResult {
        let (place, diary) = (Place::new()?, Diary::new());
        let later = || NotNow::Later(Some("the port is taken".to_owned()));
        let parts: Vec<Box<dyn Part>> = vec![
            Box::new(Actor {
                slow: Duration::from_secs(60),
                ..actor("slow", &diary)
            }),
            Box::new(Actor {
                starts: vec![NotNow::Never("no such thing".to_owned())],
                ..actor("never", &diary)
            }),
            Box::new(Actor {
                starts: vec![NotNow::Later(None), later(), later(), later()],
                ..actor("later", &diary)
            }),
            Box::new(actor("last", &diary)),
        ];
        let adapters = Adapters::start(parts, place.with()).await;
        // It has waited for the first one as long as it waits for anybody.
        expect(
            &diary,
            &[
                (0, "slow tries"),
                (10, "never tries"),
                (10, "later tries"),
                (10, "last tries"),
                (10, "last runs"),
            ],
        );
        for _ in 0..30 {
            advance(Duration::from_secs(1)).await;
            tokio::task::yield_now().await;
        }
        expect(
            &diary,
            &[
                (11, "later tries"),
                (13, "later tries"),
                (17, "later tries"),
                (25, "later tries"),
                (25, "later runs"),
            ],
        );
        // The slow one is still at its start: it gets its time, and no more.
        adapters.stop().await;
        let lines = diary.take();
        let lines: Vec<&str> = lines.iter().map(|(_, what)| &**what).collect();
        assert_eq!(
            lines,
            [
                "last stops",
                "last has stopped",
                "later stops",
                "later has stopped"
            ]
        );
        Ok(())
    }

    /// The search for new devices is one of them, and asks what the others have.
    #[tokio::test(start_paused = true)]
    async fn each_of_them_can_see_what_all_of_them_have() -> TestResult {
        let (place, diary) = (Place::new()?, Diary::new());
        let parts: Vec<Box<dyn Part>> = vec![
            Box::new(Actor {
                has: 2,
                ..actor("a", &diary)
            }),
            Box::new(Actor {
                has: 1,
                ..actor("b", &diary)
            }),
        ];
        let adapters = Adapters::start(parts, place.with()).await;
        let lines = diary.take();
        let seen = lines.iter().filter(|(_, line)| line.ends_with("sees 3"));
        assert_eq!(seen.count(), 2, "{lines:?}");
        adapters.stop().await;
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn the_pauses_do_not_grow_without_end() -> TestResult {
        let (place, diary) = (Place::new()?, Diary::new());
        let starts = (0..12).map(|_| NotNow::Later(None)).collect();
        let parts: Vec<Box<dyn Part>> = vec![Box::new(Actor {
            starts,
            ..actor("a", &diary)
        })];
        let adapters = Adapters::start(parts, place.with()).await;
        for _ in 0..600 {
            advance(Duration::from_secs(1)).await;
            tokio::task::yield_now().await;
        }
        let tries: Vec<u64> = diary.take().iter().map(|(at, _)| *at).collect();
        let pauses: Vec<u64> = tries.windows(2).map(|pair| pair[1] - pair[0]).collect();
        assert_eq!(pauses, [1, 2, 4, 8, 16, 32, 60, 60, 60, 60, 60, 60, 0]);
        // One that waits for its next try is not waited for.
        let begin = Instant::now();
        adapters.stop().await;
        assert_eq!(begin.elapsed(), Duration::ZERO);
        Ok(())
    }

    /// After a power cut the router is not there yet, and five of them ask it for
    /// something. And the system does not wait for more than a minute when the
    /// home is to stop.
    #[tokio::test(start_paused = true)]
    async fn many_that_are_slow_have_a_time_together() -> TestResult {
        let (place, diary) = (Place::new()?, Diary::new());
        let parts: Vec<Box<dyn Part>> = (0..5)
            .map(|_| {
                let slow = Duration::from_secs(40);
                Box::new(Actor {
                    slow,
                    ..actor("slow", &diary)
                }) as Box<dyn Part>
            })
            .collect();
        let adapters = Adapters::start(parts, place.with()).await;
        let tries = [0, 10, 20, 21, 22].map(|at| (at, "slow tries"));
        expect(&diary, &tries);
        assert_eq!(diary.begin.elapsed().as_secs(), 23);
        // All of them run in the end.
        sleep(Duration::from_secs(60)).await;
        diary.take();
        let begin = Instant::now();
        adapters.stop().await;
        assert_eq!(begin.elapsed().as_secs(), 23);
        let stops = [83, 93, 103, 104, 105].map(|at| (at, "slow stops"));
        expect(&diary, &stops);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_does_not_wait_for_ever() -> TestResult {
        let (place, diary) = (Place::new()?, Diary::new());
        let parts: Vec<Box<dyn Part>> = vec![
            Box::new(actor("a", &diary)),
            Box::new(Actor {
                slow: Duration::from_millis(2900),
                ..actor("b", &diary)
            }),
        ];
        let adapters = Adapters::start(parts, place.with()).await;
        // From now on it hangs.
        let hangs = tokio::spawn(std::future::pending::<()>());
        let before = std::mem::replace(&mut adapters.all.lock().await.running[1].task, hangs);
        diary.take();
        let begin = Instant::now();
        adapters.stop().await;
        assert_eq!(begin.elapsed(), EACH);
        let lines = diary.take();
        assert!(
            lines.iter().any(|(_, line)| line == "a has stopped"),
            "{lines:?}"
        );
        before.await?;
        Ok(())
    }
}
