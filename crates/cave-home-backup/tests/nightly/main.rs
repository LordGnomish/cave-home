// SPDX-License-Identifier: Apache-2.0
//! The copies that a running home makes by itself, by the clock of that home.

use cave_home_backup::{About, Backup, BackupError, Kind, Nightly, NightlySettings, RecoveryKey};
use cave_home_hub::{Event, Home, HomeConfig, ListenerHandle, State, TestClock};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use time::OffsetDateTime;
use time::macros::datetime;
use tokio::time::{sleep, timeout};

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult<T = ()> = Result<T, TestError>;

/// Upper bound for any single step. No test expects one to be quick.
const WAIT: Duration = Duration::from_secs(60);

/// How long a test looks on to see that nothing happens. The home looks at its
/// clock a hundred times in that time.
const QUIET: Duration = Duration::from_millis(500);

const HOUR: Duration = Duration::from_secs(3_600);

const SENSOR: &str = "sensor.last_backup";
const PROBLEM: &str = "binary_sensor.backup_problem";

static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A home that runs, its clock, and what it has said about its copies.
struct Living {
    folder: PathBuf,
    home: Home,
    hands: TestClock,
    backup: Backup,
    events: Arc<Mutex<Vec<Event>>>,
    _listeners: [ListenerHandle; 2],
}

/// What makes the copies of the home in `folder`. A program has one of its own: it
/// makes none any more when it was stopped.
fn backup_of(folder: &Path) -> Backup {
    let about = About {
        program: "1.4.0".to_owned(),
        home: "Our home".to_owned(),
    };
    Backup::new(folder.join("home"), about)
}

impl Living {
    fn at(moment: OffsetDateTime) -> TestResult<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-nightly-test-{}-{number}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(folder.join("stick"))?;
        let config = HomeConfig {
            data_dir: folder.join("home"),
        };
        let hands = TestClock::at(moment);
        let clock = hands.clock().in_zone("Europe/Istanbul")?;
        let home = Home::prepare(config)?.with_clock(clock).start();
        let events: Arc<Mutex<Vec<Event>>> = Arc::default();
        let listen = |name: &str| {
            let events = events.clone();
            let listener = move |event: &Event| {
                let mut events = events.lock().unwrap_or_else(PoisonError::into_inner);
                events.push(event.clone());
            };
            home.bus().async_listen_dyn(name, Arc::new(listener))
        };
        let listeners = [listen("backup_made"), listen("backup_failed")];
        Ok(Self {
            backup: backup_of(&folder),
            folder,
            home,
            hands,
            events,
            _listeners: listeners,
        })
    }

    fn stick(&self) -> PathBuf {
        self.folder.join("stick")
    }

    fn choose(&self) -> TestResult<RecoveryKey> {
        let chosen = self.backup.choose(&self.stick())?;
        Ok(chosen.key.ok_or("no key")?)
    }

    fn start(&self) -> TestResult<Nightly> {
        self.start_looking_every(Duration::from_millis(5))
    }

    fn start_looking_every(&self, look_every: Duration) -> TestResult<Nightly> {
        let settings = NightlySettings {
            look_every,
            ..NightlySettings::default()
        };
        let backup = backup_of(&self.folder);
        Ok(Nightly::start(&self.home, backup, settings)?)
    }

    /// Be where the command is while it chooses a place or makes a copy, until
    /// what this returns is dropped.
    fn at_the_copies(&self) -> TestResult<fs::File> {
        let lock = fs::File::open(self.folder.join("home/.backup.lock"))?;
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)?;
        Ok(lock)
    }

    fn copies(&self) -> TestResult<Vec<String>> {
        let mut names = Vec::new();
        for entry in fs::read_dir(self.stick())? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if name.starts_with("cave-home-") {
                names.push(name);
            }
        }
        names.sort();
        Ok(names)
    }

    /// Whether there is a copy on the stick that is not finished.
    fn is_writing(&self) -> TestResult<bool> {
        for entry in fs::read_dir(self.stick())? {
            if entry?.file_name().to_string_lossy().ends_with(".part") {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn events(&self) -> Vec<Event> {
        let events = self.events.lock();
        events.unwrap_or_else(PoisonError::into_inner).clone()
    }

    async fn until_events(&self, many: usize) -> TestResult<Vec<Event>> {
        timeout(WAIT, async {
            while self.events().len() < many {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .map_err(|_| format!("{many} events: {:?}", self.events()))?;
        Ok(self.events())
    }

    /// What the home says is wrong with its copies: the word for it, and the
    /// sentence. `None` if nothing is.
    async fn problem(&self) -> TestResult<Option<(String, String)>> {
        let problem = self
            .until_state(PROBLEM, |state| state.state != "unknown")
            .await?;
        let text = |name: &str| {
            let text = problem.attributes.get(name);
            text.and_then(|text| text.as_str()).map(str::to_owned)
        };
        assert_eq!(problem.state == "on", text("kind").is_some(), "{problem:?}");
        Ok(text("kind").zip(text("reason")))
    }

    async fn until_state(&self, id: &str, wanted: impl Fn(&State) -> bool) -> TestResult<State> {
        let begun = Instant::now();
        loop {
            let state = self.home.states().get(id);
            if let Some(state) = state.as_ref().filter(|state| wanted(state)) {
                return Ok(state.clone());
            }
            if begun.elapsed() > WAIT {
                return Err(format!("{id} is {state:?}").into());
            }
            sleep(Duration::from_millis(5)).await;
        }
    }
}

/// Wait until the home has found out by itself that something is wrong, whatever
/// its entities say from before.
async fn until_wrong(nightly: &Nightly) -> TestResult<Kind> {
    let begun = Instant::now();
    loop {
        if let Some(kind) = nightly.state().kind {
            return Ok(kind);
        }
        if begun.elapsed() > WAIT {
            return Err(format!("{:?}", nightly.state()).into());
        }
        sleep(Duration::from_millis(5)).await;
    }
}

impl Drop for Living {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// The quiet hours are those of the clock on the wall, three hours before UTC.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_is_made_every_night_and_only_one() -> TestResult {
    let living = Living::at(datetime!(2027-06-01 20:00 UTC))?;
    living.choose()?;
    // There is one of today already.
    living
        .backup
        .clone()
        .by_clock(living.home.clock().clone())
        .make()?;
    let nightly = living.start()?;
    sleep(QUIET).await;
    assert_eq!(living.copies()?.len(), 1);
    let next = nightly.state().next.ok_or("no next one")?.to_string();
    assert!(
        ("2027-06-02T00:10:00Z".."2027-06-02T01:50:00Z").contains(&next.as_str()),
        "{next}"
    );

    for night in 1..=3 {
        // Up to an hour before the earliest minute: nothing.
        living
            .hands
            .set(datetime!(2027-06-01 23:59 UTC) + (night - 1) * 24 * HOUR);
        sleep(QUIET).await;
        assert_eq!(living.events().len(), usize::try_from(night - 1)?);
        living
            .hands
            .set(datetime!(2027-06-02 01:51 UTC) + (night - 1) * 24 * HOUR);
        let events = living.until_events(usize::try_from(night)?).await?;
        assert!(
            events.iter().all(|event| event.event_type == "backup_made"),
            "{events:?}"
        );
        living.hands.pass(3 * HOUR);
        sleep(QUIET).await;
        assert_eq!(living.copies()?.len(), usize::try_from(night)? + 1);
    }
    nightly.stop().await;
    Ok(())
}

/// The family, a page and a rule see the same.
#[tokio::test(flavor = "multi_thread")]
async fn the_home_says_how_its_copies_are_doing() -> TestResult {
    let living = Living::at(datetime!(2027-06-01 20:00 UTC))?;
    living.choose()?;
    let nightly = living.start()?;
    let made = nightly.copy_now().await?;
    let sensor = living
        .until_state(SENSOR, |state| state.state.starts_with("2027"))
        .await?;
    assert_eq!(
        sensor.state,
        made.made.strftime("%Y-%m-%dT%H:%M:%S+00:00").to_string()
    );
    assert_eq!(sensor.attributes["device_class"], "timestamp");
    assert_eq!(sensor.attributes["bytes"], made.bytes);
    assert_eq!(sensor.attributes["file"], made.name);
    assert_eq!(
        sensor.attributes["folder"],
        made.folder.to_string_lossy().as_ref()
    );
    assert!(
        sensor.attributes["next"]
            .as_str()
            .is_some_and(|next| next.starts_with("2027-06-02"))
    );
    let problem = living
        .until_state(PROBLEM, |state| state.state == "off")
        .await?;
    assert_eq!(problem.attributes["device_class"], "problem");
    let events = living.until_events(1).await?;
    assert_eq!(events[0].event_type, "backup_made");
    assert_eq!(events[0].data["bytes"], made.bytes);
    assert_eq!(events[0].data["file"], made.name);
    assert_eq!(nightly.state().status.last_good, Some(made));
    nightly.stop().await;
    Ok(())
}

/// The hub was off at night, or for a week.
#[tokio::test(flavor = "multi_thread")]
async fn a_night_that_was_missed_is_made_up_for_soon_after_the_start() -> TestResult {
    let living = Living::at(datetime!(2027-06-10 12:00 UTC))?;
    living.choose()?;
    let nightly = living.start()?;
    // Not at once: everybody else starts as well.
    sleep(QUIET).await;
    assert_eq!(living.copies()?, [""; 0]);
    living.hands.pass(Duration::from_secs(11 * 60));
    living.until_events(1).await?;
    assert_eq!(living.copies()?.len(), 1);
    nightly.stop().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_that_fails_is_said_and_tried_again_every_hour() -> TestResult {
    let living = Living::at(datetime!(2027-06-10 12:00 UTC))?;
    living.choose()?;
    let away = living.folder.join("away");
    fs::rename(living.stick(), &away)?;
    let nightly = living.start()?;
    living.hands.pass(Duration::from_secs(11 * 60));
    let events = living.until_events(1).await?;
    assert_eq!(events[0].event_type, "backup_failed");
    let reason = events[0].data["reason"]
        .as_str()
        .ok_or("no reason")?
        .to_owned();
    assert!(reason.contains("plug the stick in"), "{reason}");
    let problem = living
        .until_state(PROBLEM, |state| state.state == "on")
        .await?;
    assert_eq!(problem.attributes["reason"], reason);

    living.hands.pass(HOUR / 2);
    sleep(QUIET).await;
    assert_eq!(living.events().len(), 1);
    living.hands.pass(HOUR / 2 + Duration::from_secs(1));
    let events = living.until_events(2).await?;
    assert_eq!(events[1].event_type, "backup_failed");

    fs::rename(&away, living.stick())?;
    living.hands.pass(HOUR + Duration::from_secs(1));
    let events = living.until_events(3).await?;
    assert_eq!(events[2].event_type, "backup_made");
    let problem = living
        .until_state(PROBLEM, |state| state.state == "off")
        .await?;
    assert!(!problem.attributes.contains_key("reason"));
    nightly.stop().await;
    Ok(())
}

/// A home without copies looks like one with copies until the card breaks.
#[tokio::test(flavor = "multi_thread")]
async fn a_home_without_a_place_for_copies_says_so() -> TestResult {
    let living = Living::at(datetime!(2027-06-10 12:00 UTC))?;
    let nightly = living.start()?;
    living.hands.pass(48 * HOUR);
    let problem = living
        .until_state(PROBLEM, |state| state.state == "on")
        .await?;
    let reason = problem.attributes["reason"]
        .as_str()
        .ok_or("no reason")?
        .to_owned();
    assert!(reason.contains("cave-home backup"), "{reason}");
    assert_eq!(nightly.state().next, None);
    let error = nightly.copy_now().await.err();
    assert!(
        matches!(error, Some(BackupError::NoPlaceChosen)),
        "{error:?}"
    );

    // Somebody says it with the command, which is another program.
    living.choose()?;
    living.until_events(1).await?;
    living
        .until_state(PROBLEM, |state| state.state == "off")
        .await?;
    assert_eq!(living.copies()?.len(), 1);
    // And makes one with the command.
    living.hands.pass(HOUR);
    let by_hand = living
        .backup
        .clone()
        .by_clock(living.home.clock().clone())
        .make()?;
    let sensor = |state: &State| {
        state
            .attributes
            .get("file")
            .is_some_and(|file| *file == by_hand.name.as_str())
    };
    living.until_state(SENSOR, sensor).await?;
    nightly.stop().await;
    Ok(())
}

/// Somebody chooses a place or makes a copy with the command just then. That is
/// over in a moment, and the home does not wait an hour as after a copy that has
/// failed.
#[tokio::test(flavor = "multi_thread")]
async fn a_home_that_finds_the_command_at_its_copies_waits_for_it_only() -> TestResult {
    let living = Living::at(datetime!(2027-06-10 12:00 UTC))?;
    living.choose()?;
    let command = living.at_the_copies()?;
    let nightly = living.start()?;
    living.hands.pass(Duration::from_secs(11 * 60));
    sleep(QUIET).await;
    assert_eq!(living.copies()?, [""; 0]);
    assert!(living.events().is_empty());
    let problem = living
        .until_state(PROBLEM, |state| state.state != "unknown")
        .await?;
    assert_eq!(problem.state, "off");
    drop(command);
    let events = living.until_events(1).await?;
    assert_eq!(events[0].event_type, "backup_made");
    sleep(QUIET).await;
    assert_eq!(living.copies()?.len(), 1);
    nightly.stop().await;
    Ok(())
}

/// Somebody has just set the home up, and starts it more than once while they do.
/// That there are no copies is a problem when a night has gone by in which there
/// could have been one, and then it is one after the next start as well.
#[tokio::test(flavor = "multi_thread")]
async fn nobody_has_to_think_of_copies_on_the_first_evening() -> TestResult {
    // Seven in the evening on the wall, and a quarter past.
    let living = Living::at(datetime!(2027-06-10 16:00 UTC))?;
    let nightly = living.start()?;
    assert_eq!(living.problem().await?, None);
    living.hands.pass(HOUR / 4);
    sleep(QUIET).await;
    assert_eq!(living.problem().await?, None);
    nightly.stop().await;

    let nightly = living.start()?;
    // Ten minutes before the last quiet minute of the night.
    living.hands.set(datetime!(2027-06-11 01:40 UTC));
    sleep(QUIET).await;
    assert_eq!(living.problem().await?, None);
    assert!(nightly.state().problem.is_none());
    living.hands.set(datetime!(2027-06-11 01:51 UTC));
    let said = living.until_state(PROBLEM, |state| state.state == "on");
    assert_eq!(said.await?.attributes["kind"], "no_place");
    nightly.stop().await;

    // Nobody waits for another night.
    let nightly = living.start()?;
    assert_eq!(until_wrong(&nightly).await?, Kind::NoPlace);
    nightly.stop().await;
    Ok(())
}

/// The command may need an hour for its copy. The home asks again when it looks
/// at its clock the next time, and not all the while.
#[tokio::test(flavor = "multi_thread")]
async fn a_home_that_waits_for_the_command_is_in_no_hurry() -> TestResult {
    let living = Living::at(datetime!(2027-06-10 12:00 UTC))?;
    living.choose()?;
    let command = living.at_the_copies()?;
    let nightly = living.start_looking_every(WAIT * 60)?;
    // It has looked once, and does not look by itself again in this test. Until
    // then its state is `unknown`.
    living
        .until_state(PROBLEM, |state| state.state == "off")
        .await?;
    living.hands.pass(Duration::from_secs(11 * 60));
    let error = nightly.copy_now().await.err();
    assert!(matches!(error, Some(BackupError::Busy)), "{error:?}");
    drop(command);
    sleep(QUIET).await;
    assert_eq!(living.copies()?, [""; 0]);
    // A person who asks once more does not wait for that.
    nightly.copy_now().await?;
    assert_eq!(living.copies()?.len(), 1);
    nightly.stop().await;
    Ok(())
}

/// A small computer has no clock that goes on without power. At the first start it
/// is the day its system was made, until the network says which day it is.
#[tokio::test(flavor = "multi_thread")]
async fn a_clock_that_is_put_right_is_no_night() -> TestResult {
    let living = Living::at(datetime!(2027-01-02 03:04 UTC))?;
    let nightly = living.start()?;
    assert_eq!(living.problem().await?, None);
    living.hands.set(datetime!(2027-06-10 16:00 UTC));
    sleep(QUIET).await;
    assert_eq!(living.problem().await?, None);
    nightly.stop().await;
    let nightly = living.start()?;
    sleep(QUIET).await;
    assert_eq!(living.problem().await?, None);
    // The other way round: what was written down is from the future.
    living.hands.set(datetime!(2027-06-01 16:00 UTC));
    sleep(QUIET).await;
    assert_eq!(living.problem().await?, None);
    living.hands.pass(24 * HOUR);
    living
        .until_state(PROBLEM, |state| state.state == "on")
        .await?;
    nightly.stop().await;
    Ok(())
}

/// A page says it in the language of its reader, and a rule goes by it: each kind
/// of problem has a word.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_wrong_has_a_word() -> TestResult {
    let living = Living::at(datetime!(2027-06-10 12:00 UTC))?;
    living.choose()?;
    let nightly = living.start()?;
    nightly.copy_now().await?;
    assert_eq!(living.problem().await?, None);
    let away = living.folder.join("away");
    fs::rename(living.stick(), &away)?;
    assert!(nightly.copy_now().await.is_err());
    let events = living.until_events(2).await?;
    assert_eq!(events[1].data["kind"], "not_there");
    assert_eq!(living.problem().await?.ok_or("nothing")?.0, "not_there");
    // The next start reads it.
    nightly.stop().await;
    let nightly = living.start()?;
    assert_eq!(until_wrong(&nightly).await?, Kind::NotThere);

    fs::rename(&away, living.stick())?;
    let link = living.folder.join("home/history");
    std::os::unix::fs::symlink("nowhere", &link)?;
    nightly.copy_now().await?;
    let (kind, reason) = living.problem().await?.ok_or("nothing")?;
    assert_eq!(kind, "incomplete");
    assert!(reason.contains("`history`"), "{reason}");
    fs::remove_file(link)?;
    nightly.copy_now().await?;
    assert_eq!(living.problem().await?, None);
    nightly.stop().await;

    fs::write(living.folder.join("home/backup.json"), "{")?;
    let nightly = living.start()?;
    let said = living.until_state(PROBLEM, |state| state.state == "on");
    assert_eq!(said.await?.attributes["kind"], "other");
    nightly.stop().await;
    Ok(())
}

/// A line for cron from before makes a copy at seventeen minutes past three, and
/// that is the one of this night. The home does not make another one.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_that_was_made_this_night_counts() -> TestResult {
    let living = Living::at(datetime!(2027-06-10 12:00 UTC))?;
    // This home has its quiet minute after that.
    let mut number = 0;
    let next = loop {
        let _ = fs::remove_file(living.folder.join("home/backup.json"));
        let _ = fs::remove_file(living.stick().join("about-these-copies.txt"));
        living.choose()?;
        let nightly = living.start()?;
        let begun = Instant::now();
        while nightly.state().next.is_none() {
            assert!(begun.elapsed() < WAIT, "no next one");
            sleep(Duration::from_millis(5)).await;
        }
        let next = nightly.state().next.ok_or("no next one")?;
        nightly.stop().await;
        if next.to_string().as_str() > "2027-06-11T00:20:00Z" {
            break next;
        }
        number += 1;
        assert!(number < 100, "it is always early");
    };
    living.hands.set(datetime!(2027-06-11 00:17 UTC));
    let by_clock = living.home.clock().clone();
    backup_of(&living.folder).by_clock(by_clock).make()?;
    let nightly = living.start()?;
    living.hands.set(datetime!(2027-06-11 02:30 UTC));
    sleep(QUIET).await;
    assert_eq!(living.copies()?.len(), 1, "{next}");
    // The next night has one of its own.
    living.hands.set(datetime!(2027-06-12 01:51 UTC));
    living.until_events(1).await?;
    assert_eq!(living.copies()?.len(), 2);
    nightly.stop().await;
    Ok(())
}

/// What the home knows about its copies cannot be read or written: it makes them
/// all the same, and not one after the other.
#[tokio::test(flavor = "multi_thread")]
async fn a_status_that_cannot_be_kept_does_not_keep_the_home_from_copies() -> TestResult {
    let living = Living::at(datetime!(2027-06-10 12:00 UTC))?;
    living.choose()?;
    fs::create_dir(living.folder.join("home/backup-status.json"))?;
    let nightly = living.start()?;
    living.hands.pass(Duration::from_secs(11 * 60));
    living.until_events(1).await?;
    living.hands.pass(2 * HOUR);
    sleep(QUIET).await;
    assert_eq!(living.copies()?.len(), 1);
    let problem = living
        .until_state(PROBLEM, |state| state.state == "on")
        .await?;
    let reason = problem.attributes["reason"].as_str().ok_or("no reason")?;
    assert!(reason.contains("backup-status.json"), "{reason}");
    living.hands.pass(24 * HOUR);
    living.until_events(2).await?;
    sleep(QUIET).await;
    assert_eq!(living.copies()?.len(), 2);

    // The same for one that fails.
    fs::rename(living.stick(), living.folder.join("away"))?;
    living.hands.pass(24 * HOUR);
    let events = living.until_events(3).await?;
    assert_eq!(events[2].event_type, "backup_failed");
    living.hands.pass(HOUR / 2);
    sleep(QUIET).await;
    assert_eq!(living.events().len(), 3);
    nightly.stop().await;
    Ok(())
}

/// A copy without the history is a copy, and the family has to do something.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_that_lacks_something_is_a_problem() -> TestResult {
    let living = Living::at(datetime!(2027-06-10 12:00 UTC))?;
    living.choose()?;
    let link = living.folder.join("home/history");
    std::os::unix::fs::symlink("nowhere", &link)?;
    let nightly = living.start()?;
    nightly.copy_now().await?;
    let problem = living
        .until_state(PROBLEM, |state| state.state == "on")
        .await?;
    let reason = problem.attributes["reason"].as_str().ok_or("no reason")?;
    assert!(reason.contains("`history`"), "{reason}");
    fs::remove_file(link)?;
    nightly.copy_now().await?;
    living
        .until_state(PROBLEM, |state| state.state == "off")
        .await?;
    nightly.stop().await;
    Ok(())
}

/// The clock was a year ahead when the home started, and somebody sets it.
#[tokio::test(flavor = "multi_thread")]
async fn a_clock_that_is_set_back_does_not_keep_the_home_from_copies() -> TestResult {
    let living = Living::at(datetime!(2028-06-10 12:00 UTC))?;
    living.choose()?;
    let nightly = living.start()?;
    sleep(QUIET).await;
    living.hands.set(datetime!(2027-06-10 12:00 UTC));
    sleep(QUIET).await;
    assert_eq!(living.copies()?, [""; 0]);
    living.hands.pass(Duration::from_secs(11 * 60));
    living.until_events(1).await?;
    assert_eq!(living.copies()?.len(), 1);
    nightly.stop().await;
    Ok(())
}

/// A stop does not wait for the whole copy, and leaves none that is not whole.
#[tokio::test(flavor = "multi_thread")]
async fn a_home_that_stops_does_not_wait_for_its_copy() -> TestResult {
    let living = Living::at(datetime!(2027-06-10 12:00 UTC))?;
    living.choose()?;
    let large = fs::File::create(living.folder.join("home/large"))?;
    // It takes nobody's disk: it is all zeros that are not written.
    large.set_len(20_000_000_000)?;
    let nightly = living.start()?;
    living.hands.pass(Duration::from_secs(11 * 60));
    let begun = Instant::now();
    // The thread is faster now and then than the home that has started it.
    while !living.is_writing()? || !nightly.state().is_being_made {
        assert!(begun.elapsed() < WAIT, "no copy is made");
        sleep(Duration::from_millis(5)).await;
    }
    let error = nightly.copy_now().await.err();
    assert!(matches!(error, Some(BackupError::Busy)), "{error:?}");

    // A drive that does not answer looks like this as well.
    living.hands.pass(5 * HOUR);
    sleep(QUIET).await;
    let problem = living.until_state(PROBLEM, |_| true).await?;
    assert_eq!(problem.state, "off");
    living.hands.pass(HOUR + Duration::from_secs(60));
    let problem = living
        .until_state(PROBLEM, |state| state.state == "on")
        .await?;
    let reason = problem.attributes["reason"].as_str().ok_or("no reason")?;
    assert!(reason.contains("unusually long"), "{reason}");
    timeout(WAIT, nightly.stop()).await?;
    assert_eq!(living.copies()?, [""; 0]);
    assert!(!living.is_writing()?);
    assert!(living.events().is_empty());
    assert_eq!(living.backup.status()?.problem, None);
    Ok(())
}
