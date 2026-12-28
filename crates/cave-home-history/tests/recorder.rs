// SPDX-License-Identifier: Apache-2.0
//! The recorder in a running home, on a real disk.
#![cfg(feature = "recorder")]

use cave_home_history::recorder::{Choice, Recorder, RecorderSettings};
use cave_home_history::store::Value as State;
use cave_home_history::store::{Change, Description, FOLDER_NAME, History, HistoryError};
use cave_home_hub::{Attributes, Home, HomeConfig, NewEntity};
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime};

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects one to be quick.
const WAIT: Duration = Duration::from_secs(60);

static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A folder that is removed when the test is over.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> std::io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-history-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    fn home(&self) -> Result<Home, TestError> {
        let data_dir = self.0.clone();
        Ok(Home::start(HomeConfig { data_dir })?)
    }

    fn record(&self, home: &Home) -> Result<Recorder, TestError> {
        Ok(Recorder::start(home, &self.0, settings())?)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn settings() -> RecorderSettings {
    let mut settings = RecorderSettings {
        save_every: Duration::from_millis(20),
        ..RecorderSettings::default()
    };
    // The disk of the computer that runs the tests may be nearly full.
    settings.history.keep_free = 0;
    settings
}

fn add(home: &Home, domain: &str, name: &str) -> Result<String, TestError> {
    let entity = NewEntity {
        platform: "test".to_owned(),
        unique_id: name.to_owned(),
        domain: domain.to_owned(),
        name: name.to_owned(),
        device: None,
    };
    Ok(home.add_entity(entity, None)?)
}

fn unit(unit: &str) -> Attributes {
    Attributes::from([("unit_of_measurement".to_owned(), Value::from(unit))])
}

fn now() -> Result<i64, TestError> {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
    Ok(i64::try_from(since.as_millis())?)
}

/// The states that `history` has of `id`, `-` for a time nothing is known of.
fn told(history: &History, id: &str) -> Vec<String> {
    let states = history.states(&[id], 0, i64::MAX).remove(0).changes;
    let text = |value: String| {
        if value.is_empty() {
            "-".to_owned()
        } else {
            value
        }
    };
    states.iter().map(|s| text(s.value.to_string())).collect()
}

/// Wait until `history` has `count` states of `id`.
async fn has(history: &Arc<History>, id: &str, count: usize) -> TestResult {
    let start = Instant::now();
    while told(history, id).len() < count {
        if start.elapsed() > WAIT {
            return Err(format!("only {:?}", told(history, id)).into());
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn it_writes_down_what_happens_and_keeps_it_through_a_restart() -> TestResult {
    let scratch = Scratch::new()?;
    let before = now()?;
    let home = scratch.home()?;
    // One is there before the recorder starts.
    let bath = add(&home, "sensor", "Bath")?;
    home.report(&bath, "21.50", unit("°C"))?;
    let recorder = scratch.record(&home)?;
    let hall = add(&home, "light", "Hall")?;
    home.report(&hall, "on", Attributes::new())?;
    // The same again, and something no graph needs.
    home.report(&hall, "on", Attributes::new())?;
    let bright = Attributes::from([("brightness".to_owned(), Value::from(7))]);
    home.report(&hall, "on", bright)?;
    home.report(&bath, "22", unit("°C"))?;
    home.set_available(&bath, false)?;
    let history = recorder.history();
    has(&history, &bath, 3).await?;
    has(&history, &hall, 2).await?;
    recorder.stop().await?;
    home.stop().await?;
    assert_eq!(told(&history, &bath), ["21.50", "22", "unavailable", "-"]);
    assert_eq!(told(&history, &hall), ["unknown", "on", "-"]);
    drop(history);

    let home = scratch.home()?;
    let recorder = scratch.record(&home)?;
    let history = recorder.history();
    // That the home knows the entities from before says nothing about them.
    let known = add(&home, "sensor", "Bath")?;
    assert_eq!(known, bath);
    home.report(&bath, "20", unit("°C"))?;
    has(&history, &bath, 6).await?;
    let expected = ["21.50", "22", "unavailable", "-", "unknown", "20"];
    assert_eq!(told(&history, &bath), expected);
    assert_eq!(told(&history, &hall).last().map(String::as_str), Some("-"));
    let after = now()?;
    let states = history.states(&[&bath], 0, i64::MAX).remove(0).changes;
    // Two clocks that count milliseconds, and never two states in one.
    let (before, after) = (before - 10, after + 10);
    assert!(states.iter().all(|s| (before..=after).contains(&s.at)));
    let known = history.described(&bath, after).ok_or("no description")?;
    assert_eq!(known.name.as_deref(), Some("Bath"));
    // Also after a state that had no unit.
    assert_eq!(known.unit.as_deref(), Some("°C"));
    recorder.stop().await?;
    home.stop().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_power_cut_nobody_knows_what_was_until_the_start() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let recorder = scratch.record(&home)?;
    let hall = add(&home, "light", "Hall")?;
    home.report(&hall, "on", Attributes::new())?;
    has(&recorder.history(), &hall, 2).await?;
    // Until it is on the disk, and not only in memory.
    tokio::time::sleep(Duration::from_millis(200)).await;
    // What the disk has at this moment.
    let copy = Scratch::new()?;
    std::fs::create_dir(copy.0.join(FOLDER_NAME))?;
    for file in std::fs::read_dir(scratch.0.join(FOLDER_NAME))? {
        let file = file?;
        std::fs::copy(file.path(), copy.0.join(FOLDER_NAME).join(file.file_name()))?;
    }
    recorder.stop().await?;
    home.stop().await?;

    let home = copy.home()?;
    let recorder = copy.record(&home)?;
    let history = recorder.history();
    assert_eq!(told(&history, &hall), ["unknown", "on", "-"]);
    recorder.stop().await?;
    home.stop().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn entities_can_be_left_out() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let exclude = Choice {
        entity_ids: ["light.secret".to_owned()].into(),
        kinds: ["sensor".to_owned()].into(),
        ..Choice::default()
    };
    let settings = RecorderSettings {
        exclude,
        ..settings()
    };
    let recorder = Recorder::start(&home, &scratch.0, settings)?;
    for (domain, name) in [("light", "Secret"), ("sensor", "Bath"), ("light", "Hall")] {
        let id = add(&home, domain, name)?;
        home.report(&id, "on", Attributes::new())?;
    }
    has(&recorder.history(), "light.hall", 2).await?;
    let entities = recorder.history().entities();
    let ids: Vec<_> = entities.iter().map(|e| &*e.entity_id).collect();
    assert_eq!(ids, ["light.hall"]);
    recorder.stop().await?;
    home.stop().await?;
    Ok(())
}

/// Everything that is named can be included, and that by name.
fn all_of(ids: &[&str]) -> Choice {
    let kind = |id: &&str| id.split('.').next().map(str::to_owned);
    Choice {
        entity_ids: ids.iter().map(|id| (*id).to_owned()).collect(),
        kinds: ids.iter().filter_map(kind).collect(),
        globs: vec!["*ada*".to_owned(), "*".to_owned()],
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn where_people_are_is_never_recorded_whatever_is_included() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let ids = ["person.ada", "device_tracker.ada", "zone.ada", "notify.ada"];
    let settings = RecorderSettings {
        include: all_of(&ids),
        ..settings()
    };
    // Two that are there at the start, and two that come later.
    let say = |id: &str| -> TestResult {
        let kind = id.split('.').next().ok_or("no kind")?;
        assert_eq!(add(&home, kind, "Ada")?, id);
        home.report(id, "home", Attributes::new())?;
        Ok(())
    };
    say(ids[0])?;
    say(ids[1])?;
    let recorder = Recorder::start(&home, &scratch.0, settings)?;
    say(ids[2])?;
    say(ids[3])?;
    home.report(ids[0], "not_home", Attributes::new())?;
    let lamp = add(&home, "light", "Ada")?;
    home.report(&lamp, "on", Attributes::new())?;
    has(&recorder.history(), &lamp, 2).await?;
    let entities = recorder.history().entities();
    let ids: Vec<_> = entities.iter().map(|e| &*e.entity_id).collect();
    assert_eq!(ids, [&*lamp]);
    recorder.stop().await?;
    home.stop().await?;
    Ok(())
}

/// Wait until some file of the history has `text` in it. The history knows
/// it a little earlier.
async fn gets_written(scratch: &Scratch, text: &str) -> TestResult {
    let start = Instant::now();
    while !is_written(scratch, text)? {
        if start.elapsed() > WAIT {
            return Err(format!("{text:?} is in no file").into());
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    Ok(())
}

/// Whether some file of the history has `text` in it.
fn is_written(scratch: &Scratch, text: &str) -> Result<bool, TestError> {
    for file in std::fs::read_dir(scratch.0.join(FOLDER_NAME))? {
        let content = std::fs::read(file?.path())?;
        if content
            .windows(text.len())
            .any(|part| part == text.as_bytes())
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[tokio::test(flavor = "multi_thread")]
async fn what_was_recorded_before_there_was_that_rule_goes() -> TestResult {
    let scratch = Scratch::new()?;
    let history = History::open(&scratch.0, &settings().history)?;
    let changes = ["zone.home", "light.hall"].map(|id| Change {
        entity_id: id.into(),
        at: 1_800_000_000_000,
        value: State::Word("one".into()),
        description: None,
    });
    history.record(&changes);
    history.save()?;
    drop(history);
    assert!(is_written(&scratch, "zone.home")?);
    let home = scratch.home()?;
    let recorder = scratch.record(&home)?;
    let entities = recorder.history().entities();
    let ids: Vec<_> = entities.iter().map(|e| &*e.entity_id).collect();
    assert_eq!(ids, ["light.hall"]);
    recorder.stop().await?;
    assert!(!is_written(&scratch, "zone.home")?);
    home.stop().await?;
    Ok(())
}

fn mode(mode: &str) -> Attributes {
    Attributes::from([("mode".to_owned(), Value::from(mode))])
}

#[tokio::test(flavor = "multi_thread")]
async fn a_text_that_is_a_password_is_in_no_file() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    // One that is there at the start, one that comes later, and one that
    // becomes a password.
    let early = add(&home, "text", "Early")?;
    home.report(&early, "open please 1", mode("password"))?;
    let settings = RecorderSettings {
        include: all_of(&["text.early", "input_text.late", "text.garage"]),
        ..settings()
    };
    let recorder = Recorder::start(&home, &scratch.0, settings)?;
    let history = recorder.history();
    let late = add(&home, "input_text", "Late")?;
    home.report(&late, "open please 2", mode("password"))?;
    let garage = add(&home, "text", "Garage")?;
    home.report(&garage, "open please 3", mode("text"))?;
    gets_written(&scratch, "open please 3").await?;
    home.report(&garage, "open please 4", mode("password"))?;
    // It says nothing of that while it is away, and is one all the same.
    home.set_available(&garage, false)?;
    home.report(&garage, "open please 5", Attributes::new())?;
    let lamp = add(&home, "light", "Hall")?;
    home.report(&lamp, "on", Attributes::new())?;
    has(&history, &lamp, 2).await?;
    // It stays one until the next start, whatever it says.
    let known = || told(&history, &garage);
    assert_eq!(known(), [""; 0]);
    home.report(&garage, "open please 6", mode("text"))?;
    let bath = add(&home, "light", "Bath")?;
    home.report(&bath, "on", Attributes::new())?;
    has(&history, &bath, 2).await?;
    assert_eq!(known(), [""; 0]);
    recorder.stop().await?;
    drop(history);
    assert!(!is_written(&scratch, "open please")?);
    home.report(&garage, "a poem", mode("text"))?;
    let recorder = scratch.record(&home)?;
    has(&recorder.history(), &garage, 1).await?;
    recorder.stop().await?;
    assert!(is_written(&scratch, "a poem")?);
    home.stop().await?;
    Ok(())
}

/// The home remembers over a restart that a text was a password. So one that
/// says something else at once is still one until the start after that.
#[tokio::test(flavor = "multi_thread")]
async fn a_text_that_was_a_password_is_one_until_the_second_start() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let garage = add(&home, "text", "Garage")?;
    home.report(&garage, "open please", mode("password"))?;
    home.stop().await?;
    for (says, lamp, expected) in [("a poem", "Hall", &[][..]), ("a song", "Bath", &["a song"])] {
        let home = scratch.home()?;
        assert_eq!(add(&home, "text", "Garage")?, garage);
        let recorder = scratch.record(&home)?;
        let history = recorder.history();
        home.report(&garage, says, mode("text"))?;
        let lamp = add(&home, "light", lamp)?;
        home.report(&lamp, "on", Attributes::new())?;
        has(&history, &lamp, 2).await?;
        let mut told = told(&history, &garage);
        // At first nobody knows what it says.
        told.retain(|state| !["unknown", "unavailable"].contains(&&**state));
        assert_eq!(told, expected);
        recorder.stop().await?;
        home.stop().await?;
    }
    assert!(!is_written(&scratch, "open please")?);
    assert!(!is_written(&scratch, "a poem")?);
    Ok(())
}

/// Many texts that turn out to be passwords, one after the other, are taken out
/// together.
#[tokio::test(flavor = "multi_thread")]
async fn texts_that_become_passwords_are_taken_out_together() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let recorder = scratch.record(&home)?;
    let history = recorder.history();
    let lamp = add(&home, "light", "Hall")?;
    home.report(&lamp, "on", Attributes::new())?;
    has(&history, &lamp, 2).await?;
    // The first file has its name then.
    gets_written(&scratch, &lamp).await?;
    let names = || -> Result<Vec<_>, TestError> {
        let mut names = Vec::new();
        for file in std::fs::read_dir(scratch.0.join(FOLDER_NAME))? {
            names.push(file?.file_name());
        }
        names.sort();
        Ok(names)
    };
    let before = names()?;
    for number in 0..20 {
        let text = add(&home, "text", &format!("Note {number}"))?;
        home.report(&text, "open please", mode("text"))?;
        has(&history, &text, 2).await?;
        home.report(&text, "open please", mode("password"))?;
        let start = Instant::now();
        while !told(&history, &text).is_empty() {
            assert!(start.elapsed() < WAIT, "{text} is still there");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    // One that changes its mind without a pause is no reason either.
    let hasty = add(&home, "text", "Hasty")?;
    for number in 0..200 {
        let says = if number % 2 == 0 { "text" } else { "password" };
        home.report(&hasty, "open please", mode(says))?;
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    // The files are put in order once a minute.
    assert_eq!(names()?, before);
    recorder.stop().await?;
    drop(history);
    assert!(!is_written(&scratch, "open please")?);
    home.stop().await?;
    Ok(())
}

/// The files cannot be written when the home stops. What happened last is there
/// all the same, and the text goes at the next start.
#[tokio::test(flavor = "multi_thread")]
async fn a_text_that_cannot_go_at_the_stop_goes_at_the_next_start() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let recorder = scratch.record(&home)?;
    let history = recorder.history();
    let note = add(&home, "text", "Note")?;
    home.report(&note, "open please", mode("text"))?;
    has(&history, &note, 2).await?;
    home.report(&note, "open please", mode("password"))?;
    let lamp = add(&home, "light", "Hall")?;
    home.report(&lamp, "on", Attributes::new())?;
    has(&history, &lamp, 2).await?;
    assert_eq!(told(&history, &note), [""; 0]);
    // Something else has the names of the next files.
    let folder = scratch.0.join(FOLDER_NAME);
    let names: Vec<PathBuf> = (0..100)
        .map(|number| folder.join(format!("unfinished-{number}")))
        .collect();
    for name in &names {
        std::fs::create_dir(name)?;
    }
    recorder.stop().await?;
    home.stop().await?;
    drop(history);
    for name in &names {
        std::fs::remove_dir(name)?;
    }

    let history = History::open(&scratch.0, &settings().history)?;
    assert!(!is_written(&scratch, "open please")?);
    assert_eq!(told(&history, &lamp), ["unknown", "on", "-"]);
    Ok(())
}

/// Other kinds have a `mode` as well, with any word in it, and it is no secret.
#[tokio::test(flavor = "multi_thread")]
async fn only_a_text_can_be_a_password() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let recorder = scratch.record(&home)?;
    let history = recorder.history();
    for (kind, first, last) in [
        ("switch", "off", "on"),
        ("sensor", "5", "6"),
        ("number", "5", "6"),
        ("event", "2026-12-24T08:00:00", "2026-12-24T09:00:00"),
    ] {
        let id = add(&home, kind, "Garage")?;
        home.report(&id, first, mode("box"))?;
        home.report(&id, last, mode("password"))?;
        has(&history, &id, 3).await?;
        assert_eq!(told(&history, &id), ["unknown", first, last]);
    }
    recorder.stop().await?;
    home.stop().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_password_from_before_goes_also_when_it_is_left_out_now() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let recorder = scratch.record(&home)?;
    let garage = add(&home, "text", "Garage")?;
    home.report(&garage, "open please", mode("text"))?;
    has(&recorder.history(), &garage, 2).await?;
    recorder.stop().await?;
    home.report(&garage, "open please", mode("password"))?;
    let settings = RecorderSettings {
        exclude: Choice {
            kinds: ["text".to_owned()].into(),
            ..Choice::default()
        },
        ..settings()
    };
    let recorder = Recorder::start(&home, &scratch.0, settings)?;
    recorder.stop().await?;
    assert!(!is_written(&scratch, "open please")?);
    home.stop().await?;
    Ok(())
}

fn members(ids: &[&str]) -> Attributes {
    Attributes::from([("entity_id".to_owned(), Value::from(ids.to_vec()))])
}

fn class(class: &str) -> Attributes {
    Attributes::from([("device_class".to_owned(), Value::from(class))])
}

/// Whoever is at home can be seen in more than the kinds that are made for it.
#[tokio::test(flavor = "multi_thread")]
async fn whatever_says_who_is_at_home_is_in_no_file() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let ada = add(&home, "person", "Ada")?;
    // A phone that is seen by something else, all of the family, how many of
    // them there are, a group in a group, and one with a phone in it that only
    // shows later what it is.
    let phone = add(&home, "binary_sensor", "Phone")?;
    let family = add(&home, "group", "Family")?;
    let count = add(&home, "sensor", "Count")?;
    let all = add(&home, "group", "All")?;
    let late = add(&home, "binary_sensor", "Late")?;
    let with_late = add(&home, "binary_sensor", "A pair")?;
    let room = add(&home, "sensor", "Room")?;
    let lamps = add(&home, "group", "Lamps")?;
    let motion = add(&home, "binary_sensor", "Motion")?;
    home.report(&with_late, "on", members(&[&late, &motion]))?;
    home.report(&family, "home", members(&[&ada]))?;
    let hidden = [&phone, &family, &count, &all, &late, &with_late, &room];
    let settings = RecorderSettings {
        include: all_of(&hidden.map(String::as_str)),
        ..settings()
    };
    let recorder = Recorder::start(&home, &scratch.0, settings)?;
    let history = recorder.history();
    home.report(&phone, "on", class("presence"))?;
    home.report(&count, "2", members(&["zone.home"]))?;
    home.report(&all, "on", members(&[&family, "light.hall"]))?;
    home.report(&late, "on", Attributes::new())?;
    home.report(&room, "kitchen", Attributes::new())?;
    home.report(&lamps, "on", members(&["light.hall"]))?;
    home.report(&motion, "on", class("motion"))?;
    has(&history, &motion, 2).await?;
    // What shows only now that it is about somebody goes with all of before.
    home.report(&late, "off", class("presence"))?;
    home.report(&room, "not_home", Attributes::new())?;
    home.set_available(&phone, false)?;
    home.report(&motion, "off", class("motion"))?;
    has(&history, &motion, 3).await?;
    let entities = history.entities();
    let ids: Vec<_> = entities.iter().map(|e| &*e.entity_id).collect();
    assert_eq!(ids, [&*motion, &*lamps]);
    recorder.stop().await?;
    for id in hidden {
        assert!(!is_written(&scratch, id)?, "{id}");
    }
    home.stop().await?;
    Ok(())
}

/// An earlier program has written it down, and the home does not have it any
/// more.
#[tokio::test(flavor = "multi_thread")]
async fn who_was_at_home_goes_out_of_an_earlier_history() -> TestResult {
    let scratch = Scratch::new()?;
    let history = History::open(&scratch.0, &settings().history)?;
    let said = [
        ("binary_sensor.phone", Some("presence"), "on"),
        ("binary_sensor.hall", Some("motion"), "on"),
        ("group.family", None, "not_home"),
        ("group.guests", None, "home"),
        ("group.lamps", None, "off"),
        ("sensor.ada", None, "not_home"),
        ("sensor.mode", None, "home"),
    ];
    let changes = said.map(|(id, class, state)| Change {
        entity_id: id.into(),
        at: 1_800_000_000_000,
        value: State::Word(state.into()),
        description: Some(Arc::new(Description {
            device_class: class.map(Into::into),
            ..Description::default()
        })),
    });
    history.record(&changes);
    history.save()?;
    drop(history);
    let home = scratch.home()?;
    let recorder = scratch.record(&home)?;
    let entities = recorder.history().entities();
    let ids: Vec<_> = entities.iter().map(|e| &*e.entity_id).collect();
    assert_eq!(ids, ["binary_sensor.hall", "group.lamps", "sensor.mode"]);
    recorder.stop().await?;
    let private = ["binary_sensor.phone", "group.family", "group.guests"];
    for id in private.into_iter().chain(["sensor.ada"]) {
        assert!(!is_written(&scratch, id)?, "{id}");
    }
    home.stop().await?;
    Ok(())
}

/// What can happen to an `event`.
fn can_be(types: &[&str]) -> Attributes {
    Attributes::from([("event_types".to_owned(), Value::from(types.to_vec()))])
}

/// A door that knows who opens it says when somebody came home. That is nobody
/// else's business, also where the settings name it.
#[tokio::test(flavor = "multi_thread")]
async fn when_somebody_came_home_is_not_written_down() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let passed = add(&home, "event", "Street door access")?;
    let bell = add(&home, "event", "Street door doorbell")?;
    let who_passes = can_be(&["access_denied", "access_granted"]);
    // One has come in before the recorder starts.
    home.report(&passed, "2026-12-01T07:00:00.000+00:00", who_passes.clone())?;
    let settings = RecorderSettings {
        include: Choice {
            entity_ids: [passed.clone(), bell.clone()].into(),
            ..Choice::default()
        },
        private_events: ["access_granted".to_owned()].into(),
        ..settings()
    };
    let recorder = Recorder::start(&home, &scratch.0, settings)?;
    home.report(&passed, "2026-12-01T07:30:00.000+00:00", who_passes)?;
    home.set_available(&passed, false)?;
    home.remove_entity(&passed)?;
    home.report(&bell, "2026-12-01T08:00:00.000+00:00", can_be(&["ring"]))?;
    let history = recorder.history();
    has(&history, &bell, 2).await?;
    assert_eq!(told(&history, &passed), [""; 0]);
    assert_eq!(
        told(&history, &bell),
        ["unknown", "2026-12-01T08:00:00.000+00:00"]
    );
    recorder.stop().await?;
    home.stop().await?;
    Ok(())
}

/// A family is at home as long as one of them is, and a family of one says who.
#[tokio::test(flavor = "multi_thread")]
async fn a_group_with_somebody_in_it_is_not_written_down() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let of = |members: &[&str]| {
        Attributes::from([("entity_id".to_owned(), Value::from(members.to_vec()))])
    };
    // One is there at the start, and the others come later.
    let family = add(&home, "group", "Family")?;
    home.report(&family, "home", of(&["person.ada"]))?;
    let settings = RecorderSettings {
        include: all_of(&[&family, "group.house", "group.evening"]),
        ..settings()
    };
    let recorder = Recorder::start(&home, &scratch.0, settings)?;
    home.report(&family, "not_home", of(&["person.ada"]))?;
    let house = add(&home, "group", "House")?;
    let guests = add(&home, "group", "Guests")?;
    home.report(&guests, "home", of(&["light.hall", "device_tracker.ben"]))?;
    // Through another one, and round in a circle.
    home.report(&house, "on", of(&["group.house", "light.hall", &guests]))?;
    home.remove_entity(&house)?;
    let evening = add(&home, "group", "Evening")?;
    let members = of(&["light.hall", "group.evening", "group.none"]);
    home.report(&evening, "on", members)?;
    let history = recorder.history();
    has(&history, &evening, 2).await?;
    assert_eq!(told(&history, &family), [""; 0]);
    // Neither is that they were there before anybody was in them.
    for id in [&house, &guests] {
        assert_eq!(told(&history, id), [""; 0], "{id}");
    }
    recorder.stop().await?;
    home.stop().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_history_that_was_taken_out_stays_out() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let recorder = scratch.record(&home)?;
    let history = recorder.history();
    let hall = add(&home, "light", "Hall")?;
    let bright = Attributes::from([("brightness".to_owned(), Value::from(7))]);
    home.report(&hall, "on", bright)?;
    has(&history, &hall, 2).await?;
    // First the history, and then the lamp itself.
    recorder.remove(&hall).await?;
    home.remove_entity(&hall)?;
    let bath = add(&home, "light", "Bath")?;
    home.report(&bath, "on", Attributes::new())?;
    has(&history, &bath, 2).await?;
    let ids = |history: &History| -> Vec<String> {
        let entities = history.entities().into_iter();
        entities.map(|e| e.entity_id.to_string()).collect()
    };
    assert_eq!(ids(&history), [&*bath]);
    recorder.stop().await?;
    home.stop().await?;
    drop(history);
    assert!(!is_written(&scratch, &hall)?);

    let home = scratch.home()?;
    let recorder = scratch.record(&home)?;
    assert_eq!(ids(&recorder.history()), [&*bath]);
    recorder.stop().await?;
    home.stop().await?;
    assert!(!is_written(&scratch, &hall)?);
    Ok(())
}

/// The state of an `event` is when it happened, and the logbook says what.
#[tokio::test(flavor = "multi_thread")]
async fn the_logbook_says_what_an_event_was() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let recorder = scratch.record(&home)?;
    let history = recorder.history();
    let bell = add(&home, "event", "Bell")?;
    let pressed = ["single", "single", "double"];
    for (second, kind) in (1..).zip(pressed) {
        let at = format!("2026-12-23T12:00:0{second}.000+00:00");
        let kind = Attributes::from([("event_type".to_owned(), Value::from(kind))]);
        home.report(&bell, &at, kind)?;
    }
    has(&history, &bell, 4).await?;
    let lamp = add(&home, "light", "Hall")?;
    home.report(&lamp, "off", Attributes::new())?;
    home.report(&lamp, "on", Attributes::new())?;
    has(&history, &lamp, 3).await?;
    recorder.stop().await?;
    let events = history.events(&[], 0, i64::MAX, 100);
    let told: Vec<_> = events
        .iter()
        .map(|event| (&*event.entity_id, event.kind.as_deref()))
        .collect();
    let expected = [
        ("event.bell", Some("single")),
        ("event.bell", Some("single")),
        ("event.bell", Some("double")),
        ("light.hall", None),
    ];
    assert_eq!(told, expected);
    home.stop().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_name_and_a_removal_are_written_down() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let recorder = scratch.record(&home)?;
    let history = recorder.history();
    let hall = add(&home, "light", "Hall")?;
    home.report(&hall, "on", Attributes::new())?;
    has(&history, &hall, 2).await?;
    let between = now()?;
    tokio::time::sleep(Duration::from_millis(5)).await;
    home.entities().rename(&hall, Some("Corridor"))?;
    home.remove_entity(&hall)?;
    has(&history, &hall, 3).await?;
    // A name is no change of the state.
    assert_eq!(told(&history, &hall), ["unknown", "on", "-"]);
    let name = |at| history.described(&hall, at).and_then(|d| d.name.clone());
    assert_eq!(name(between).as_deref(), Some("Hall"));
    assert_eq!(name(now()?).as_deref(), Some("Corridor"));
    recorder.stop().await?;
    home.stop().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn more_than_the_queue_holds_is_counted_and_holds_nobody_up() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let settings = RecorderSettings {
        queue: 100,
        save_every: Duration::from_secs(3_600),
        ..settings()
    };
    let recorder = Recorder::start(&home, &scratch.0, settings)?;
    let bath = add(&home, "sensor", "Bath")?;
    for n in 0..1_000 {
        home.report(&bath, &n.to_string(), Attributes::new())?;
    }
    // Two of 1001 are the one that was unknown and the last one.
    assert_eq!(recorder.counts().lost, 1_001 - 101);
    let history = recorder.history();
    recorder.stop().await?;
    let told = told(&history, &bath);
    assert_eq!((told.len(), told[100].as_str()), (102, "999"));
    home.stop().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recorder_that_is_dropped_writes_what_it_has() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let settings = RecorderSettings {
        save_every: Duration::from_secs(3_600),
        ..settings()
    };
    let recorder = Recorder::start(&home, &scratch.0, settings)?;
    let hall = add(&home, "light", "Hall")?;
    let history = recorder.history();
    drop(recorder);
    has(&history, &hall, 2).await?;
    assert_eq!(told(&history, &hall), ["unknown", "-"]);
    // Nothing is listened to any more.
    home.report(&hall, "on", Attributes::new())?;
    assert!(
        home.bus()
            .async_listeners()
            .iter()
            .all(|(kind, _)| kind != "state_changed")
    );
    home.stop().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_files_are_for_their_owner_only() -> TestResult {
    let scratch = Scratch::new()?;
    let folder = scratch.0.join(FOLDER_NAME);
    std::fs::create_dir(&folder)?;
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755))?;
    let home = scratch.home()?;
    let recorder = scratch.record(&home)?;
    add(&home, "light", "Hall")?;
    has(&recorder.history(), "light.hall", 1).await?;
    recorder.stop().await?;
    home.stop().await?;
    let mode = |path: &Path| Ok::<_, TestError>(path.metadata()?.permissions().mode() & 0o777);
    assert_eq!(mode(&folder)?, 0o700);
    let mut files = 0;
    for file in std::fs::read_dir(&folder)? {
        assert_eq!(mode(&file?.path())?, 0o600);
        files += 1;
    }
    assert!(files > 0);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_that_cannot_be_used_is_said_in_a_sentence() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    std::fs::write(scratch.0.join(FOLDER_NAME), "a file")?;
    let refused = scratch.record(&home).err().ok_or("it has started")?;
    let refused = refused.downcast::<HistoryError>()?;
    assert!(matches!(*refused, HistoryError::Folder { .. }));
    let sentence = refused.to_string();
    assert!(
        sentence.starts_with("the history of your home in `"),
        "{sentence}"
    );
    home.stop().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn only_one_program_writes_to_a_history() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let recorder = scratch.record(&home)?;
    let refused = scratch.record(&home).err().ok_or("it has started")?;
    let refused = refused.downcast::<HistoryError>()?;
    assert!(matches!(*refused, HistoryError::InUse { .. }), "{refused}");
    recorder.stop().await?;
    let recorder = scratch.record(&home)?;
    recorder.stop().await?;
    home.stop().await?;
    Ok(())
}

fn attributes<const N: usize>(pairs: [(&str, Value); N]) -> Attributes {
    let pair = |(name, value): (&str, Value)| (name.to_owned(), value);
    pairs.into_iter().map(pair).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn attributes_people_look_at_have_a_history() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let recorder = scratch.record(&home)?;
    let history = recorder.history();
    let lamp = add(&home, "light", "Lamp")?;
    let looks = |level: u8, kelvin: u32| {
        attributes([
            ("brightness", level.into()),
            ("color_temp_kelvin", kelvin.into()),
            ("effect", "rainbow".into()),
        ])
    };
    home.report(&lamp, "on", looks(100, 2700))?;
    // The state is the same, and so is the colour.
    home.report(&lamp, "on", looks(200, 2700))?;
    let off = attributes([("brightness", Value::Null)]);
    home.report(&lamp, "off", off)?;
    let bath = add(&home, "climate", "Bath")?;
    let warmth = attributes([
        ("current_temperature", 19.5.into()),
        ("temperature", 21.into()),
        ("current_humidity", 60.into()),
        ("hvac_action", "heating".into()),
        ("hvac_modes", Value::from(vec!["heat", "off"])),
    ]);
    home.report(&bath, "heat", warmth)?;
    home.set_available(&bath, false)?;
    let blind = add(&home, "cover", "Blind")?;
    let position = attributes([
        ("current_position", 40.into()),
        ("current_tilt_position", 10.into()),
    ]);
    home.report(&blind, "open", position)?;
    let fan = add(&home, "fan", "Fan")?;
    home.report(&fan, "on", attributes([("percentage", 33.into())]))?;
    let button = add(&home, "event", "Button")?;
    home.report(
        &button,
        "pressed",
        attributes([("battery_level", 80.into())]),
    )?;
    let meter = add(&home, "sensor", "Meter")?;
    let since = attributes([("last_reset", "2027-01-01T00:00:00+00:00".into())]);
    home.report(&meter, "5", since)?;
    has(&history, &meter, 2).await?;

    let told = |id: &str, name: &str| told(&history, &format!("{id}#{name}"));
    assert_eq!(told(&lamp, "brightness"), ["100", "200", "-"]);
    assert_eq!(told(&lamp, "color_temp_kelvin"), ["2700", "-"]);
    assert_eq!(told(&bath, "current_temperature"), ["19.5", "-"]);
    assert_eq!(told(&bath, "hvac_action"), ["heating", "-"]);
    assert_eq!(told(&blind, "current_tilt_position"), ["10"]);
    assert_eq!(told(&fan, "percentage"), ["33"]);
    assert_eq!(told(&button, "battery_level"), ["80"]);
    let all = |id: &str| -> Vec<String> {
        let names = history.attributes(id).into_iter();
        names.map(|name| name.to_string()).collect()
    };
    assert_eq!(all(&lamp), ["brightness", "color_temp_kelvin"]);
    assert_eq!(all(&meter), ["last_reset"]);
    let warm = [
        "current_humidity",
        "current_temperature",
        "hvac_action",
        "temperature",
    ];
    assert_eq!(all(&bath), warm);
    let known = history.described(&format!("{bath}#temperature"), now()?);
    let known = known.ok_or("no description")?;
    assert_eq!(
        (known.name.as_deref(), known.unit.as_deref()),
        (Some("Bath"), Some("°C"))
    );
    recorder.stop().await?;
    assert_eq!(told(&fan, "percentage"), ["33", "-"]);
    // When a meter began again stays true.
    assert_eq!(told(&meter, "last_reset").len(), 1);
    home.stop().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_history_goes_with_its_entity_or_away() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let recorder = scratch.record(&home)?;
    let history = recorder.history();
    let hall = add(&home, "light", "Hall")?;
    home.report(&hall, "on", attributes([("brightness", 7.into())]))?;
    // Not waited for: it is written before the history moves.
    recorder.rename(&hall, "light.corridor").await?;
    assert_eq!(told(&history, "light.corridor"), ["unknown", "on"]);
    assert_eq!(told(&history, "light.corridor#brightness"), ["7"]);
    assert_eq!(told(&history, &hall), [""; 0]);
    let corridor = add(&home, "light", "Corridor")?;
    assert_eq!(corridor, "light.corridor");
    home.report(&corridor, "off", Attributes::new())?;
    has(&history, &corridor, 4).await?;
    let expected = ["unknown", "on", "unknown", "off"];
    assert_eq!(told(&history, &corridor), expected);
    recorder.remove(&corridor).await?;
    assert_eq!(told(&history, &corridor), [""; 0]);
    assert_eq!(history.entities(), []);
    // It begins anew, with what it is known to be now.
    home.report(&corridor, "on", Attributes::new())?;
    has(&history, &corridor, 1).await?;
    assert_eq!(told(&history, &corridor), ["on"]);
    recorder.stop().await?;
    home.stop().await?;
    Ok(())
}
