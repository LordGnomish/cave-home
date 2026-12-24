// SPDX-License-Identifier: Apache-2.0
//! Official warnings of the weather for a region in Germany.
//!
//! [`Warnings::start`] adds two sensors for each region, with the names, states
//! and attributes that the integration `dwd_weather_warnings` of Home Assistant
//! gives them: the highest level of the warnings that there are, from 0 (none) to
//! 4 (extreme), and the same for a first word about severe weather to come.
//!
//! ```no_run
//! use cave_home_hub::Home;
//! use cave_home_weather::warnings::{Region, Warnings, WarningsConfig};
//!
//! # async fn run(home: Home) -> Result<(), Box<dyn std::error::Error>> {
//! let config = WarningsConfig::new(vec![Region::new("Zwiesel")?]);
//! let warnings = Warnings::start(config, home).await?;
//! // … and before the home stops:
//! warnings.stop().await;
//! # Ok(())
//! # }
//! ```
//!
//! # Who is asked, and what they hear
//!
//! The German weather service, Deutscher Wetterdienst, at <https://maps.dwd.de>.
//! **Nobody is asked before [`Warnings::start`]**, and that is for a household to
//! switch on. What leaves the house then is the region as the household has
//! written it, its number, the name of the program, `cave-home`, and the address of
//! the connection. The place of the home does not.
//!
//! # The terms
//!
//! "All open spatial data and spatial data services" of the service may be used
//! under CC BY 4.0 if the source is named
//! (<https://www.dwd.de/EN/service/legal_notice/legal_notice.html>), without
//! registration. The words for that are in the attribute `attribution`
//! ([`ATTRIBUTION`]). A warning that somebody has changed may not have them
//! (<https://www.dwd.de/EN/service/legal_notice/templates_dwd_as_source.html>). So
//! the texts of a warning are shown as they came, in German, or not at all. What
//! the home says in its own language are words of its own, next to them.
//!
//! # A warning that is missing
//!
//! "No warning" is only what the service has said. When it has not answered for
//! three quarters of an hour, the sensors are `unavailable`, and not 0.
//!
//! This is a help in the house. It is no replacement for the warnings of the
//! authorities.

mod message;
mod names;
mod region;

pub use names::Lang;
pub use region::Region;

use crate::ask::{self, Failure, Trouble};
use crate::forecast::moment;
use crate::kept::{delete, write};
use crate::{WeatherError, pace};
use cave_home_hub::{Attributes, Clock, DeviceInfo, Home, NewEntity, OwnEntity};
use message::Warning;
use parking_lot::Mutex;
use region::Area;
use reqwest::{Client, Url};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use tokio::task::{JoinHandle, spawn_blocking};

/// The service that is asked.
pub const SERVICE: &str = "https://maps.dwd.de/geoserver/dwd/ows";

/// What the sensors say about where the warnings come from, as the terms of the
/// data want it.
pub const ATTRIBUTION: &str = "Source: Deutscher Wetterdienst (https://www.dwd.de), CC BY 4.0 \
                               (https://creativecommons.org/licenses/by/4.0/)";

pub const PLATFORM: &str = "dwd_weather_warnings";

/// The file in the folder of the home with the regions that the service knows.
const FILE: &str = "weather-warnings-kept.json";

/// How long the home goes by an answer. In this time it asks three times.
const HOLDS: Duration = Duration::from_secs(45 * 60);

/// How often it asks whether there is still such a region.
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// How long nobody looks at the clock, which somebody may have set.
const LOOK: Duration = Duration::from_secs(60);

/// How many warnings are told one by one. There are seldom more than three.
const MOST: usize = 10;

/// For which regions a home wants to be warned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarningsConfig {
    pub regions: Vec<Region>,
    /// The language of the names.
    pub language: Lang,
    /// The service that is asked: [`SERVICE`], or one of your own that answers in
    /// the same way.
    pub service: String,
}

impl WarningsConfig {
    #[must_use]
    pub fn new(regions: Vec<Region>) -> Self {
        Self {
            regions,
            language: Lang::default(),
            service: SERVICE.to_owned(),
        }
    }
}

/// The warnings of a home. A clone is the same.
///
/// It is to be stopped before the home ([`stop`](Self::stop)). If it is only
/// dropped, it ends as well and leaves what it has shown as it is.
#[derive(Clone)]
pub struct Warnings(Arc<Inner>);

struct Inner {
    posts: Vec<Arc<Post>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

impl fmt::Debug for Warnings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Warnings").finish_non_exhaustive()
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        for task in self.tasks.get_mut() {
            task.abort();
        }
    }
}

impl Warnings {
    /// Bring the warnings for these regions into `home`, and keep them up to date.
    /// The service is asked later, and the sensors of a new region are there when
    /// it has said which one that is.
    ///
    /// # Errors
    /// The address of the service makes no sense, the home has stopped, or there
    /// is no Tokio runtime here. Nothing was added then, and nobody is asked.
    pub async fn start(config: WarningsConfig, home: Home) -> Result<Self, WeatherError> {
        tokio::runtime::Handle::try_current().map_err(|_| WeatherError::NoRuntime)?;
        let service = ask::service(&config.service)?;
        let client = ask::client("cave-home").map_err(|_| WeatherError::NoRuntime)?;
        let keys: Vec<String> = config.regions.iter().map(Region::key).collect();
        let file = file(&home);
        let there = file.clone();
        let areas = spawn_blocking(move || read_areas(&there, &keys)).await;
        let areas = areas.map_err(|_| WeatherError::Stopped)?;
        for entity in home.own_entities(PLATFORM) {
            let is_ours = |region: &Region| {
                [false, true]
                    .map(|is_ahead| unique_id(region, is_ahead))
                    .contains(&entity.unique_id().to_owned())
            };
            if !config.regions.iter().any(is_ours) {
                entity.remove()?;
            }
        }
        let shelf = Arc::new(Shelf {
            file,
            areas: Mutex::new(Some(areas.clone())),
        });
        let (mut posts, mut tasks) = (Vec::new(), Vec::new());
        for region in config.regions {
            let area = areas.get(&region.key()).cloned();
            let post = Arc::new(Post {
                home: home.clone(),
                language: config.language,
                region: region.clone(),
                sensors: Mutex::default(),
                known: Mutex::default(),
                changed: Notify::new(),
                shelf: shelf.clone(),
            });
            if let Some(area) = &area {
                post.add_sensors(area)?;
            }
            let asker = Asker {
                client: client.clone(),
                questions: region.questions(&service),
                service: service.clone(),
                region,
                area,
                checked: None,
                clock: home.clock().clone(),
                failures: 0,
                told: None,
            };
            tasks.push(tokio::spawn(keep(post.clone())));
            tasks.push(tokio::spawn(asker.follow(post.clone())));
            posts.push(post);
        }
        Ok(Self(Arc::new(Inner {
            posts,
            tasks: Mutex::new(tasks),
        })))
    }

    /// Take everything out of `home` that an earlier start has left there. This is
    /// for a home that does not want to be warned any more, while nothing is
    /// started. Nobody is asked.
    ///
    /// # Errors
    /// The home has stopped, or there is no Tokio runtime here.
    pub async fn forget(home: &Home) -> Result<(), WeatherError> {
        tokio::runtime::Handle::try_current().map_err(|_| WeatherError::NoRuntime)?;
        for entity in home.own_entities(PLATFORM) {
            entity.remove()?;
        }
        let file = file(home);
        let forgotten = spawn_blocking(move || delete(&file)).await;
        if let Err(error) = forgotten.map_err(|_| WeatherError::Stopped)? {
            tracing::warn!(
                target: "cave_home_weather",
                "the regions of your home are still on its disk, in `{FILE}`, and cannot be deleted \
                 ({error}) — delete it by hand"
            );
        }
        Ok(())
    }

    /// Stop, and wait until nothing goes on any more. The sensors are not
    /// available from then on. A second stop does nothing.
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
        for post in &self.0.posts {
            let kept = post.shelf.clone();
            let _ = spawn_blocking(move || kept.close()).await;
            *post.known.lock() = None;
            post.look();
        }
    }
}

fn file(home: &Home) -> PathBuf {
    let folder = home.file_path().parent().map(Path::to_owned);
    folder.unwrap_or_default().join(FILE)
}

fn unique_id(region: &Region, is_ahead: bool) -> String {
    let kind = if is_ahead { "advance" } else { "current" };
    format!("{}-{kind}_warning_level", region.key())
}

/// The regions of an earlier start, so that their sensors are there at once. Only
/// the home can read the file: it says roughly where the home is.
struct Shelf {
    file: PathBuf,
    /// `None` when nothing is put there any more.
    areas: Mutex<Option<Areas>>,
}

/// By what the household has written.
type Areas = BTreeMap<String, Area>;

fn read_areas(file: &Path, keys: &[String]) -> Areas {
    let bytes = std::fs::read(file).unwrap_or_default();
    let mut areas: Areas = serde_json::from_slice(&bytes).unwrap_or_default();
    let before = areas.len();
    areas.retain(|key, _| keys.contains(key));
    if areas.len() < before {
        // Nothing stays there of what is not in the settings any more. It is no
        // loss when all of it goes: the service knows the others.
        let bytes = serde_json::to_vec(&areas).unwrap_or_default();
        if write(file, &bytes).is_err() {
            let _ = std::fs::remove_file(file);
        }
    }
    areas
}

impl Shelf {
    fn put(&self, key: &str, area: Option<&Area>) -> std::io::Result<()> {
        let mut areas = self.areas.lock();
        let Some(known) = &mut *areas else {
            return Ok(());
        };
        let before = match area {
            Some(area) => known.insert(key.to_owned(), area.clone()),
            None => known.remove(key),
        };
        if before.as_ref() != area {
            write(&self.file, &serde_json::to_vec(known)?)?;
        }
        drop(areas);
        Ok(())
    }

    /// Wait until what is being put there is there. Nothing is afterwards.
    fn close(&self) {
        *self.areas.lock() = None;
    }
}

/// What the home shows about one region.
struct Post {
    home: Home,
    language: Lang,
    region: Region,
    /// For the warnings, and for the first words. `None` until it is known which
    /// region that is.
    sensors: Mutex<Option<[OwnEntity; 2]>>,
    known: Mutex<Option<Arc<Known>>>,
    /// Told when there is another answer.
    changed: Notify,
    shelf: Arc<Shelf>,
}

/// The last answer of the service.
struct Known {
    area: Area,
    warnings: Vec<Warning>,
    /// The second, and how long the clock had been running.
    second: i64,
    running: Duration,
}

impl Post {
    fn add_sensors(&self, area: &Area) -> Result<(), WeatherError> {
        let add = |is_ahead| {
            let device = DeviceInfo {
                identifiers: vec![(PLATFORM.to_owned(), self.region.key())],
                name: Some(area.name.clone()),
                ..DeviceInfo::default()
            };
            let sensor = NewEntity {
                platform: PLATFORM.to_owned(),
                unique_id: unique_id(&self.region, is_ahead),
                domain: "sensor".to_owned(),
                name: format!("{} {}", area.name, names::sensor(is_ahead, self.language)),
                device: Some(device),
            };
            self.home.add_unavailable(sensor, None)
        };
        let mut sensors = self.sensors.lock();
        if sensors.is_none() {
            *sensors = Some([add(false)?, add(true)?]);
        }
        drop(sensors);
        Ok(())
    }

    /// Show the warnings at this moment. Returns how long that stays so.
    fn look(&self) -> Duration {
        let mut pause = LOOK;
        self.home.bus().in_turn(&mut || {
            let sensors = self.sensors.lock().clone();
            let Some(sensors) = sensors else { return };
            let clock = self.home.clock();
            let (now, running) = (clock.now().unix_timestamp(), clock.running());
            let known = self.known.lock().clone();
            let left = known.as_ref().and_then(|known| {
                let left = HOLDS.checked_sub(running.saturating_sub(known.running))?;
                Some(left).filter(|left| !left.is_zero())
            });
            for (sensor, is_ahead) in sensors.iter().zip([false, true]) {
                // A home that has stopped takes nothing any more, and a sensor that
                // somebody has removed neither.
                let _ = match (&known, left) {
                    (Some(known), Some(left)) => {
                        pause = pause.min(left);
                        let there = known.warnings.iter().filter(|one| {
                            one.is_ahead == is_ahead && one.end.is_none_or(|end| end > now)
                        });
                        let there: Vec<&Warning> = there.collect();
                        for end in there.iter().filter_map(|one| one.end) {
                            pause = pause.min(Duration::from_secs((end - now).unsigned_abs()));
                        }
                        let level = there.iter().map(|one| one.level).max().unwrap_or(0);
                        let says = attributes(known, &there, level, self.language);
                        sensor.report(&level.to_string(), says)
                    }
                    _ => sensor.set_available(false),
                };
            }
        });
        pause
    }
}

/// What a sensor says besides its level. The first of them are those of Home
/// Assistant. `level_name`, `levels` and `warning_1_about` are ours.
fn attributes(known: &Known, there: &[&Warning], level: u8, language: Lang) -> Attributes {
    let mut says = Attributes::from_iter([
        ("attribution".to_owned(), json!(ATTRIBUTION)),
        ("region_name".to_owned(), json!(known.area.name)),
        (
            "region_id".to_owned(),
            json!(known.area.id.parse::<u64>().ok()),
        ),
        ("last_update".to_owned(), moment(known.second)),
        ("warning_count".to_owned(), json!(there.len())),
        (
            "level_name".to_owned(),
            json!(names::level(level, language)),
        ),
    ]);
    let mut levels: BTreeMap<&str, u8> = BTreeMap::new();
    for warning in there {
        for about in &warning.about {
            let level = levels.entry(about).or_default();
            *level = warning.level.max(*level);
        }
    }
    says.insert("levels".to_owned(), json!(levels));
    for (place, warning) in (1..).zip(there.iter().take(MOST)) {
        // Numbers for now, as Home Assistant has them.
        let number = warning.number.parse::<u64>();
        let number = number.map_or_else(|_| json!(warning.number), |number| json!(number));
        let (start, end) = (warning.start.map(moment), warning.end.map(moment));
        let mut say = |name: &str, value: Value| {
            says.insert(format!("warning_{place}{name}"), value);
        };
        say("_name", json!(warning.name));
        say("_type", number.clone());
        say("_level", json!(warning.level));
        say("_headline", json!(warning.headline));
        say("_description", json!(warning.description));
        say("_instruction", json!(warning.instruction));
        say("_start", json!(start));
        say("_end", json!(end));
        say("_parameters", json!(warning.parameters));
        say("_color", json!(warning.color));
        let about = names::kind(&warning.number, warning.is_ahead, language);
        say("_about", json!(about));
        let whole = Map::from_iter([
            ("start_time".to_owned(), json!(start)),
            ("end_time".to_owned(), json!(end)),
            ("event".to_owned(), json!(warning.name)),
            ("event_code".to_owned(), number),
            ("headline".to_owned(), json!(warning.headline)),
            ("description".to_owned(), json!(warning.description)),
            ("instruction".to_owned(), json!(warning.instruction)),
            (
                "urgency".to_owned(),
                json!(if warning.is_ahead {
                    "future"
                } else {
                    "immediate"
                }),
            ),
            ("level".to_owned(), json!(warning.level)),
            ("parameters".to_owned(), json!(warning.parameters)),
            ("color".to_owned(), json!(warning.color)),
        ]);
        say("", Value::Object(whole));
    }
    says
}

/// Take away what is over, until whoever has the warnings drops them.
async fn keep(post: Arc<Post>) {
    let clock = post.home.clock();
    loop {
        let until = clock.running() + post.look();
        tokio::select! {
            () = clock.sleep(until.saturating_sub(clock.running())) => {}
            () = post.changed.notified() => {}
        }
    }
}

/// Why there are no warnings from the service.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Reason {
    Trouble(Trouble),
    NoRegion,
    Several,
}

impl fmt::Display for Reason {
    /// None of them says the region.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const LIST: &str = "https://www.dwd.de/DE/leistungen/opendata/hilfe.html";
        match self {
            Self::Trouble(trouble) => trouble.fmt(f),
            Self::NoRegion => write!(
                f,
                "the German weather service does not know the region in \
                 `region_identifier` — the numbers and names of all of them are at {LIST}"
            ),
            Self::Several => write!(
                f,
                "there are several regions with the name in `region_identifier` — write the \
                 number of yours instead, which is at {LIST}"
            ),
        }
    }
}

/// Who asks the service about one region.
struct Asker {
    client: Client,
    service: Url,
    questions: [Url; 4],
    region: Region,
    /// `None` until the service has said which one it is.
    area: Option<Area>,
    /// When it has said so last, since this start.
    checked: Option<Duration>,
    clock: Clock,
    /// How often there was no answer since the last one.
    failures: u32,
    /// Why there was none, as it was told last.
    told: Option<Reason>,
}

impl Asker {
    async fn follow(mut self, post: Arc<Post>) {
        loop {
            let begun = self.clock.running();
            let asked = self.ask(&post).await;
            let pause = match asked {
                Ok(()) => {
                    self.failures = 0;
                    if self.told.take().is_some() {
                        tracing::info!(
                            target: "cave_home_weather",
                            "the weather service answers again, and your home hears of warnings"
                        );
                    }
                    pace::after_warnings()
                }
                Err((reason, wait)) => self.fail(reason, wait),
            };
            let passed = self.clock.running().saturating_sub(begun);
            self.clock.sleep(pause.saturating_sub(passed)).await;
        }
    }

    /// One look at the region and at its warnings.
    async fn ask(&mut self, post: &Post) -> Result<(), (Reason, Option<Duration>)> {
        let now = self.clock.running();
        let is_due = self
            .checked
            .is_none_or(|checked| now.saturating_sub(checked) >= DAY);
        if is_due {
            match self.find().await {
                Ok(area) => {
                    self.checked = Some(now);
                    self.show(post, Some(area)).await;
                }
                // The one of the last time is as good.
                Err((Reason::Trouble(_), _)) if self.area.is_some() => {}
                Err(reason) => {
                    if !matches!(reason.0, Reason::Trouble(_)) {
                        self.show(post, None).await;
                    }
                    return Err(reason);
                }
            }
        }
        let question = self
            .area
            .as_ref()
            .and_then(|area| area.question(&self.service));
        let (Some(area), Some(question)) = (self.area.clone(), question) else {
            self.area = None;
            return Err((Reason::Trouble(Trouble::Nonsense), None));
        };
        let bytes = self.answer(&question).await?;
        let read = spawn_blocking(move || message::read(&bytes)).await;
        let warnings = read.ok().flatten();
        let warnings = warnings.ok_or((Reason::Trouble(Trouble::Nonsense), None))?;
        *post.known.lock() = Some(Arc::new(Known {
            area,
            warnings,
            second: self.clock.now().unix_timestamp(),
            running: self.clock.running(),
        }));
        post.changed.notify_one();
        Ok(())
    }

    /// Asks which region that is: a town, a district, a lake or a coast.
    async fn find(&self) -> Result<Area, (Reason, Option<Duration>)> {
        for (kind, question) in self.questions.iter().enumerate() {
            let bytes = self.answer(question).await?;
            let mut areas = self
                .region
                .found(kind, &bytes)
                .ok_or((Reason::Trouble(Trouble::Nonsense), None))?;
            match (areas.pop(), areas.is_empty()) {
                (Some(area), true) => return Ok(area),
                // The warnings for another town would be worse than none.
                (Some(_), false) => return Err((Reason::Several, None)),
                (None, _) => {}
            }
        }
        Err((Reason::NoRegion, None))
    }

    async fn answer(&self, question: &Url) -> Result<Vec<u8>, (Reason, Option<Duration>)> {
        let answer = ask::ask(&self.client, question, None).await;
        let answer =
            answer.map_err(|Failure { trouble, wait }| (Reason::Trouble(trouble), wait))?;
        answer
            .bytes
            .ok_or((Reason::Trouble(Trouble::Nonsense), None))
    }

    /// The service has said which region that is, or that there is none.
    async fn show(&mut self, post: &Post, area: Option<Area>) {
        self.area.clone_from(&area);
        if let Some(area) = &area {
            // In a home that has stopped there is nothing to be done.
            let _ = post.add_sensors(area);
        } else {
            *post.known.lock() = None;
        }
        post.changed.notify_one();
        let (kept, key) = (post.shelf.clone(), self.region.key());
        // Without it the sensors are there a little later at the next start.
        let _ = spawn_blocking(move || kept.put(&key, area.as_ref())).await;
    }

    /// A reason that was not told last is told, and not each time. Returns how long
    /// to wait.
    fn fail(&mut self, reason: Reason, wait: Option<Duration>) -> Duration {
        self.failures = self.failures.saturating_add(1);
        let pause = match &reason {
            Reason::Trouble(trouble @ (Trouble::Unwanted | Trouble::Pause)) => {
                pace::after_a_no(*trouble == Trouble::Unwanted, wait)
            }
            Reason::Trouble(_) => pace::after_silence(self.failures).min(pace::WARNINGS),
            Reason::NoRegion | Reason::Several => DAY,
        };
        if self.told.as_ref() != Some(&reason) {
            tracing::warn!(
                target: "cave_home_weather",
                "your home does not hear of warnings of the weather at the moment: {reason}"
            );
            self.told = Some(reason);
        }
        pause
    }
}
