// SPDX-License-Identifier: Apache-2.0
// Source: home-assistant/core homeassistant/components/manual/alarm_control_panel.py
//! The alarms in a running home.
//!
//! Everything that happens to an alarm happens in the turn of the home: two people
//! who do something at once do it one after the other, and whoever hears of the
//! first change hears of it before the second one.

use super::AlarmsError;
use super::config::{Config, PLATFORM, SECTION, Settings};
use super::kept::{self, All, Found, Kept, Missed};
use super::panel::{Mode, Panel, Phase, Rest};
use super::tries::{Tried, Tries, is_the_same};
use cave_home_hub::command::{Alarm, Code};
use cave_home_hub::feature::alarm_control_panel as feature;
use cave_home_hub::{
    Attributes, BoxFuture, Command, Context, Control, ControlError, Event, EventOrigin, Home,
    NewEntity, OwnEntity, Refused,
};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;
use time::OffsetDateTime;
use tokio::runtime::Handle;
use tokio::sync::Notify;
use tokio::task::JoinSet;

/// The event of a wrong code, as there.
const WRONG_CODE: &str = "manual_alarm_bad_code_attempt";

/// The pauses before a save that has failed is tried again.
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

/// How long an alarm that sounds at the start waits for the rules, which are to
/// hear of it.
const PATIENCE: Duration = Duration::from_secs(30);

/// How soon the home notices that somebody has set its clock. The file says by that
/// clock when a time is over.
const LOOKS_AT_THE_CLOCK: Duration = Duration::from_secs(60);

/// A clock is always set a little, and that changes nothing.
const SLIGHTLY: time::Duration = time::Duration::seconds(2);

/// The alarms of a home. They end when this is dropped.
pub struct Alarms {
    running: Arc<Running>,
    tasks: JoinSet<()>,
}

struct Running {
    home: Home,
    folder: PathBuf,
    units: Vec<Arc<Unit>>,
    /// Those that are in the file, and that nobody could read in
    /// `configuration.yaml`.
    others: All,
    /// Told when something has to be saved.
    changed: Notify,
    /// Held while the file is written.
    writing: Mutex<()>,
    /// Whether it has been saved for the last time: nothing happens after that.
    has_ended: AtomicBool,
}

struct Unit {
    settings: Settings,
    entity: OnceLock<OwnEntity>,
    panel: Mutex<Panel>,
    /// How it sounds as soon as the rules are there, if it did at the start.
    /// What it is until then stands in front.
    held: Mutex<Option<(Phase, Phase)>>,
    tries: Tries,
    /// Told when its time may be another one.
    changed: Notify,
}

impl std::fmt::Debug for Alarms {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Alarms").finish_non_exhaustive()
    }
}

impl Alarms {
    /// Have the alarms of `config` in `home`, each as it was when the home has
    /// stopped. Their times run in the Tokio runtime this is called in.
    ///
    /// It reads a file, and the rules are added after it.
    ///
    /// # Errors
    /// [`AlarmsError`]
    pub fn start(config: Config, home: &Home) -> Result<Self, AlarmsError> {
        let runtime = Handle::try_current().map_err(|_| AlarmsError::NoRuntime)?;
        let folder = home.file_path().parent().unwrap_or_else(|| Path::new("."));
        let kept = kept::read(folder)?;
        let known = home.own_entities(PLATFORM);
        if !config.is_not_read {
            for own in &known {
                let is_there = |one: &Settings| one.key == own.unique_id();
                if own.domain() == SECTION && !config.alarms.iter().any(is_there) {
                    // The only error is that it is gone.
                    let _ = own.remove();
                }
            }
        }
        let (now, shown) = (home.clock().running(), home.clock().now());
        let units = config.alarms.into_iter().map(|settings| {
            let was_there = known.iter().any(|own| own.unique_id() == settings.key);
            let before = kept.as_ref().map(|kept| kept.get(&settings.key));
            let wrong = before.flatten().map_or(0, |kept| kept.wrong_codes);
            let panel = Panel::new(settings.plan.clone(), Phase::Rests(Rest::Unknown));
            let found = match before {
                Some(Some(kept)) => kept.now(&panel, now, shown),
                // A new one.
                Some(None) if !was_there => Some(Found {
                    phase: Phase::Rests(Rest::Disarmed),
                    what: None,
                }),
                _ => None,
            };
            tell_about_the_start(&settings.name, found.as_ref());
            let phase = found.map_or_else(|| panel.phase(), |found| found.phase);
            let sounds = matches!(phase, Phase::Sounds { .. }).then_some(phase);
            let phase = match phase {
                Phase::Sounds { from, .. } => Phase::Pending {
                    from,
                    until: now.saturating_add(PATIENCE),
                },
                phase => phase,
            };
            Arc::new(Unit {
                panel: Mutex::new(Panel::new(settings.plan.clone(), phase)),
                settings,
                held: Mutex::new(sounds.map(|sounds| (phase, sounds))),
                entity: OnceLock::new(),
                tries: Tries::after(wrong, now),
                changed: Notify::new(),
            })
        });
        let running = Arc::new(Running {
            home: home.clone(),
            folder: folder.to_owned(),
            units: units.collect(),
            others: if config.is_not_read {
                kept.unwrap_or_default()
            } else {
                All::new()
            },
            changed: Notify::new(),
            writing: Mutex::default(),
            has_ended: AtomicBool::default(),
        });
        let mut tasks = JoinSet::new();
        for unit in &running.units {
            running.add(unit)?;
            tasks.spawn_on(watch(running.clone(), unit.clone()), &runtime);
        }
        running.changed.notify_one();
        tasks.spawn_on(keep(running.clone()), &runtime);
        Ok(Self { running, tasks })
    }

    /// The rules are there. An alarm that sounded when the home stopped, or was
    /// about to, was `pending` until now and is `triggered` from here on, so that
    /// the rule for the siren hears of it.
    ///
    /// Without this they are so half a minute after the start.
    pub fn rules_are_there(&self) {
        for unit in &self.running.units {
            let held = unit.held.lock().take();
            let Some((waits, held)) = held else {
                continue;
            };
            // In a home that has stopped there is nobody to tell.
            let _ = self
                .running
                .happens(unit, |panel, now| panel.go_on(waits, held, now));
        }
    }

    /// End, and save how they are. Their entities are not available then.
    ///
    /// # Errors
    /// The disk refuses: what has changed last is lost.
    pub async fn stop(mut self) -> io::Result<()> {
        self.tasks.shutdown().await;
        let running = self.running.clone();
        // Whoever comes after this is told that it is over, and not that it is done.
        let saved = running.in_turn(|| {
            running.has_ended.store(true, Ordering::SeqCst);
            running.all()
        });
        let saved = match saved {
            Ok(all) => save(&running, all).await,
            // Without the home the folder may belong to somebody else already.
            Err(_) => Err(io::Error::other("the home had stopped already")),
        };
        for unit in &running.units {
            if let Some(entity) = unit.entity.get() {
                // A home that has stopped says so, and that is as good.
                let _ = entity.set_available(false);
            }
        }
        saved
    }
}

fn tell_about_the_start(name: &str, found: Option<&Found>) {
    let what = match found {
        None => {
            "nobody knows whether it was armed. It is not armed now; arm it or disarm it, and it is \
             as you say"
        }
        Some(found) => match found.what {
            None => return,
            Some(Missed::Watch) => {
                "it is armed. While your home did not run, nobody watched the house"
            }
            Some(Missed::Start) => {
                "it was about to sound when your home stopped, and it sounds now"
            }
            Some(Missed::End) => "it sounded when your home stopped. The time for that is over",
        },
    };
    tracing::warn!(target: "cave_home_alarm", "the alarm `{name}`: {what}");
}

/// Go on with `unit` whenever its time is over.
async fn watch(running: Arc<Running>, unit: Arc<Unit>) {
    loop {
        let changed = unit.changed.notified();
        let until = unit.panel.lock().phase().until();
        let clock = running.home.clock();
        let Some(until) = until else {
            changed.await;
            continue;
        };
        let left = until.saturating_sub(clock.running());
        tokio::select! {
            () = clock.sleep(left) => {}
            () = changed => continue,
        }
        if running.happens(&unit, |_, _| {}).is_err() {
            return;
        }
    }
}

/// Write down how they are whenever that has changed.
async fn keep(running: Arc<Running>) {
    let mut pause = FIRST_PAUSE;
    let mut has_failed = false;
    let mut set = running.clock_is_set();
    loop {
        if has_failed {
            tokio::time::sleep(pause).await;
            pause = LONGEST_PAUSE.min(pause * 2);
        } else {
            tokio::select! {
                () = running.changed.notified() => {}
                () = tokio::time::sleep(LOOKS_AT_THE_CLOCK) => {
                    if (running.clock_is_set() - set).abs() < SLIGHTLY {
                        continue;
                    }
                }
            }
        }
        set = running.clock_is_set();
        let Ok(all) = running.in_turn(|| running.all()) else {
            return;
        };
        match save(&running, all).await {
            Ok(()) if has_failed => {
                (has_failed, pause) = (false, FIRST_PAUSE);
                // A warning, so that whoever has read the line below reads this
                // one too.
                tracing::warn!(target: "cave_home_alarm", "how your alarms are is saved now");
            }
            Err(error) if !has_failed => {
                has_failed = true;
                tracing::error!(
                    target: "cave_home_alarm",
                    "how your alarms are is not saved yet, and nobody will know it after a power \
                     failure: {error} — make room on the disk, and make the folder writable for \
                     cave-home"
                );
            }
            _ => {}
        }
    }
}

async fn save(running: &Arc<Running>, all: All) -> io::Result<()> {
    let running = running.clone();
    let save = move || {
        let _turn = running.writing.lock();
        kept::write(&running.folder, all)
    };
    let saved = tokio::task::spawn_blocking(save).await;
    saved.map_err(io::Error::other).and_then(|saved| saved)
}

impl Running {
    /// Do `step` in its turn, unless the home has stopped.
    fn in_turn<T>(&self, mut step: impl FnMut() -> T) -> Result<T, Refused> {
        let mut done = None;
        self.home.bus().in_turn(&mut || done = Some(step()));
        done.ok_or(Refused::Stopped)
    }

    /// What the clock shows without the time the home has been running: another
    /// moment as soon as somebody has set it.
    fn clock_is_set(&self) -> OffsetDateTime {
        self.home.clock().now() - self.home.clock().running()
    }

    fn all(&self) -> All {
        let (now, shown) = (self.home.clock().running(), self.home.clock().now());
        let mut all = self.others.clone();
        for unit in &self.units {
            let mut kept = Kept::of(unit.panel.lock().phase(), now, shown);
            kept.wrong_codes = unit.tries.wrong();
            all.insert(unit.settings.key.clone(), kept);
        }
        all
    }

    /// Have `unit` as an entity of the home.
    fn add(self: &Arc<Self>, unit: &Arc<Unit>) -> Result<(), AlarmsError> {
        let settings = &unit.settings;
        let control: Arc<dyn Control> = Arc::new(Asked {
            running: Arc::downgrade(self),
            unit: Arc::downgrade(unit),
        });
        let entity = |name: &str| NewEntity {
            platform: PLATFORM.to_owned(),
            unique_id: settings.key.clone(),
            domain: SECTION.to_owned(),
            name: name.to_owned(),
            device: None,
        };
        let added = self.home.add(entity(&settings.name), Some(control));
        match added {
            Ok(own) => {
                let _ = unit.entity.set(own);
                let told = self.in_turn(|| Self::tell(unit));
                told.map_err(|_| AlarmsError::Stopped)
            }
            Err(Refused::Stopped) => Err(AlarmsError::Stopped),
            Err(error) => {
                tracing::error!(
                    target: "cave_home_alarm",
                    "the alarm `{}` cannot be shown: {error} — start your home again, and update \
                     it if that does not help",
                    settings.name
                );
                Ok(())
            }
        }
    }

    /// Do `step` with `unit`, and tell the home if it is another one then.
    fn happens(
        &self,
        unit: &Unit,
        mut step: impl FnMut(&mut Panel, Duration),
    ) -> Result<(), Refused> {
        self.in_turn(|| {
            if self.has_ended.load(Ordering::SeqCst) {
                return Err(Refused::Stopped);
            }
            let now = self.home.clock().running();
            // One thing after the other: whoever waits for the alarm to sound
            // hears of it also if it is disarmed in the same moment.
            for is_step in [false, true] {
                let mut panel = unit.panel.lock();
                let before = panel.phase();
                if is_step {
                    step(&mut panel, now);
                } else {
                    panel.pass(now);
                }
                let is_new = panel.phase() != before;
                drop(panel);
                if is_new {
                    Self::tell(unit);
                    unit.changed.notify_one();
                    self.changed.notify_one();
                }
            }
            Ok(())
        })?
    }

    /// Tell the home how `unit` is. The turn is ours.
    fn tell(unit: &Unit) {
        let phase = unit.panel.lock().phase();
        let settings = &unit.settings;
        let format = settings
            .code
            .as_ref()
            .map(|code| if code.is_number() { "number" } else { "text" });
        let modes = settings.modes.iter().map(|mode| match mode {
            Mode::Away => feature::ARM_AWAY,
            Mode::Home => feature::ARM_HOME,
            Mode::Night => feature::ARM_NIGHT,
            Mode::Vacation => feature::ARM_VACATION,
            Mode::Custom => feature::ARM_CUSTOM,
        });
        let features = modes.fold(feature::TRIGGER, |all, one| all | one);
        let attributes = [
            ("code_format", json!(format)),
            ("changed_by", Value::Null),
            (
                "code_arm_required",
                json!(settings.code_arms && settings.code.is_some()),
            ),
            ("previous_state", json!(phase.before().map(Rest::word))),
            ("next_state", json!(phase.next())),
            ("supported_features", json!(features)),
        ];
        let attributes = attributes.map(|(name, value)| (name.to_owned(), value));
        let attributes: Attributes = attributes.into_iter().collect();
        let Some(entity) = unit.entity.get() else {
            return;
        };
        if let Err(error) = entity.report(phase.word(), attributes) {
            tracing::error!(
                target: "cave_home_alarm",
                "the alarm `{}` cannot be shown: {error} — start your home again, and update it \
                 if that does not help",
                settings.name
            );
        }
    }

    async fn ask(
        &self,
        unit: &Unit,
        alarm: Alarm,
        typed: Option<Code>,
    ) -> Result<(), ControlError> {
        let mode = match alarm {
            // Whoever needs help has no time for a code.
            Alarm::Trigger => {
                let done = self.happens(unit, Panel::trigger);
                return done.map_err(|error| gone(&error));
            }
            Alarm::Disarm => None,
            Alarm::ArmAway => Some(Mode::Away),
            Alarm::ArmHome => Some(Mode::Home),
            Alarm::ArmNight => Some(Mode::Night),
            Alarm::ArmVacation => Some(Mode::Vacation),
            Alarm::ArmCustom => Some(Mode::Custom),
        };
        let settings = &unit.settings;
        let is_checked = settings.code.is_none()
            || mode.is_none()
            || settings.code_arms
            || unit.panel.lock().is_alarmed();
        if is_checked {
            self.has_the_code(unit, mode, typed.as_ref()).await?;
        }
        self.do_so(unit, mode, is_checked)
    }

    /// Arm it like `mode`, or disarm it. `may_silence` says whether somebody has
    /// typed the code.
    fn do_so(
        &self,
        unit: &Unit,
        mode: Option<Mode>,
        may_silence: bool,
    ) -> Result<(), ControlError> {
        *unit.held.lock() = None;
        let mut is_refused = false;
        let done = self.happens(unit, |panel, now| match mode {
            None => panel.disarm(),
            Some(_) if panel.is_alarmed() && !may_silence => is_refused = true,
            Some(mode) => panel.arm(mode, now),
        });
        done.map_err(|error| gone(&error))?;
        if is_refused {
            let why = "the alarm goes off; it needs its `code` to be armed in another way";
            return Err(ControlError::Unsuitable(why.to_owned()));
        }
        Ok(())
    }

    /// Whether `typed` is the code of `unit`, when it has its turn.
    async fn has_the_code(
        &self,
        unit: &Unit,
        mode: Option<Mode>,
        typed: Option<&Code>,
    ) -> Result<(), ControlError> {
        let refused = |why: &str| Err(ControlError::Unsuitable(why.to_owned()));
        let tell = || {
            let target = mode.map_or("disarmed", Mode::word);
            let id = unit.entity.get().and_then(OwnEntity::id);
            let data = json!({ "entity_id": id, "user_id": null, "target_state": target });
            let (origin, context) = (EventOrigin::Local, Context::new());
            let event = Event::new(WRONG_CODE.to_owned(), data, origin, context);
            self.home.bus().fire(event);
        };
        let Some(code) = &unit.settings.code else {
            return Ok(());
        };
        let Some(typed) = typed else {
            tell();
            return refused(Code::UNSUITABLE);
        };
        let is_right = || is_the_same(code.as_str(), typed.as_str());
        match unit.tries.look_at(self.home.clock(), is_right).await {
            Tried::Right => {
                self.changed.notify_one();
                Ok(())
            }
            Tried::NotNow => {
                let why = "others are trying codes at this moment";
                Err(ControlError::NotDone(why.to_owned()))
            }
            Tried::Wrong => {
                self.changed.notify_one();
                tell();
                refused(Code::UNSUITABLE)
            }
        }
    }
}

fn gone(refused: &Refused) -> ControlError {
    ControlError::Unreachable(refused.to_string())
}

/// The way from the home to one of them.
struct Asked {
    running: Weak<Running>,
    unit: Weak<Unit>,
}

impl Control for Asked {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let Command::Alarm(alarm, code) = command else {
                return Err(ControlError::NotSupported);
            };
            let (Some(running), Some(unit)) = (self.running.upgrade(), self.unit.upgrade()) else {
                return Err(gone(&Refused::Stopped));
            };
            running.ask(&unit, alarm, code).await
        })
    }
}
