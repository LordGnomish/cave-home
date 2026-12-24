// SPDX-License-Identifier: Apache-2.0
//! The copies that a home makes of itself every night, and what the family sees of
//! them.
//!
//! The home runs in the process of the test, as in [`crate::stop`], and goes by a
//! clock that the test turns. The command is the real program.

use crate::browser::{OpenPage, Phone, tiles};
use crate::program::says;
use crate::scratch::Scratch;
use crate::stop::Hub;
use crate::support::{TestError, TestResult, within};
use cave_home_automation::service::{SupportsResponse, service_handler};
use cave_home_backup::{Contents, RecoveryKey, check};
use cave_home_binary::version::BuildInfo;
use cave_home_hub::{State, TestClock};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use time::{OffsetDateTime, Time};
use tokio::sync::mpsc::unbounded_channel;
use tokio::time::sleep;

const LAST: &str = "sensor.last_backup";
const PROBLEM: &str = "binary_sensor.backup_problem";

/// How long a test looks on to see that nothing happens. The home looks at its
/// clock many times meanwhile.
const QUIET: Duration = Duration::from_millis(500);

/// A folder for a home, a stick, and the clock on the wall.
struct Family {
    scratch: Scratch,
    hands: TestClock,
}

impl Family {
    /// They live where it is between seven and eight in the evening at this moment.
    /// The command goes by the clock of this computer, and so does the home until a
    /// test turns its clock.
    fn new() -> Result<Self, TestError> {
        let scratch = Scratch::new()?;
        for folder in ["home", "stick"] {
            fs::create_dir(scratch.path().join(folder))?;
        }
        let now = OffsetDateTime::now_utc();
        let behind = (i32::from(now.hour()) + 24 + 12 - 19) % 24 - 12;
        // In these names, `+3` is three hours behind Greenwich.
        let settings = format!("homeassistant:\n  name: Villa\n  time_zone: Etc/GMT{behind:+}\n");
        fs::write(scratch.path().join("home/configuration.yaml"), settings)?;
        let hands = TestClock::at(now);
        Ok(Self { scratch, hands })
    }

    /// Let time pass until the clock on the wall of the home shows `hour` and
    /// `minute` next.
    fn pass_until(&self, hub: &Hub, hour: u8, minute: u8) -> TestResult {
        let now = hub.home.clock().now();
        let mut then = now.replace_time(Time::from_hms(hour, minute, 0)?);
        if then <= now {
            then += time::Duration::DAY;
        }
        self.hands.pass((then - now).try_into()?);
        Ok(())
    }

    fn at(&self, name: &str) -> PathBuf {
        self.scratch.path().join(name)
    }

    /// Start the home, and wait until its page opens: that is the last thing it
    /// starts. From then on a test turns its clock.
    async fn start(&self) -> Result<Hub, TestError> {
        let (home, clock) = (self.at("home"), self.hands.clock());
        let hub = Hub::start_with(&home, |settings| {
            settings.clock = clock;
            settings.copies.look_every = Duration::from_millis(20);
        })
        .await?;
        Phone::new(hub.page).open("/sign-in").await?;
        Ok(hub)
    }

    /// `cave-home backup` with these `words` behind it, which ends well.
    async fn backup(&self, words: &[&str]) -> Result<String, TestError> {
        let home = self.at("home").to_string_lossy().into_owned();
        let words = [&["backup"], words, &["--data-dir", &home]].concat();
        let words: Vec<String> = words.into_iter().map(str::to_owned).collect();
        // The home that runs has to answer it meanwhile.
        let said = tokio::task::spawn_blocking(move || {
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            says(&words)
        });
        said.await?
    }

    /// Have the copies go to the stick, and make the first one. Returns the key and
    /// what the command has said.
    async fn choose(&self) -> Result<(RecoveryKey, String), TestError> {
        let stick = self.at("stick").to_string_lossy().into_owned();
        let said = self.backup(&[&stick, "--print-key"]).await?;
        let key = said.lines().find(|line| line.contains("AGE-SECRET-KEY-1"));
        let key = key.ok_or("no key")?.parse()?;
        Ok((key, said))
    }

    /// The names of what is on the stick, in their order.
    fn on_the_stick(&self) -> Result<BTreeSet<String>, TestError> {
        let names = fs::read_dir(self.at("stick"))?.map(|entry| {
            let name = entry?.file_name();
            Ok(name.to_string_lossy().into_owned())
        });
        names.collect()
    }

    fn contents(&self, copy: &str, key: &RecoveryKey) -> Result<Contents, TestError> {
        let copy = self.at("stick").join(copy);
        Ok(check(&copy, key, BuildInfo::current().version)?)
    }
}

/// The name of the last copy that the home speaks of, as soon as it is none of those
/// that are `known`.
async fn new_copy(hub: &Hub, known: &BTreeSet<String>) -> Result<String, TestError> {
    let name = |last: &State| {
        let name = last.attributes.get("file").and_then(|file| file.as_str());
        name.map(str::to_owned)
    };
    let is_new = |last: &State| name(last).is_some_and(|name| !known.contains(&name));
    let last = hub.until(LAST, is_new).await?;
    Ok(name(&last).ok_or("no name")?)
}

/// What of a home is in a copy.
fn names(copy: &Contents) -> BTreeSet<&Path> {
    copy.items.iter().map(|item| &*item.path).collect()
}

/// Load the page whenever it hears something, until it is as `wanted`.
async fn until_it_says(
    phone: &mut Phone,
    open: &mut OpenPage,
    wanted: impl Fn(&str) -> bool + Send,
) -> Result<String, TestError> {
    let says = async {
        loop {
            let page = phone.home().await?;
            if wanted(&page) {
                return Ok(page);
            }
            let news = open.hears().await?;
            news.ok_or("the page has lost the home")?;
        }
    };
    within("what the page says", says).await?
}

/// One of the night is as good as one of the command: the same key opens it, and
/// all that is in one of them is in the other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_home_makes_a_copy_of_itself_every_night() -> TestResult {
    let family = Family::new()?;
    let hub = family.start().await?;
    let (key, said) = family.choose().await?;
    assert!(
        said.contains("makes one there every night by itself"),
        "{said}"
    );
    // The home hears of the place and of the first copy while it runs.
    let first = new_copy(&hub, &BTreeSet::new()).await?;
    let evening = family.on_the_stick()?;
    assert!(evening.contains(&first), "{evening:?}");

    family.pass_until(&hub, 23, 0)?;
    sleep(QUIET).await;
    assert_eq!(family.on_the_stick()?, evening);
    family.pass_until(&hub, 5, 0)?;
    let night = new_copy(&hub, &evening).await?;
    let night = family.contents(&night, &key)?;
    assert_eq!((&*night.home, night.lacks()), ("Villa", None));
    assert!(names(&night).contains(Path::new("portal-sign-in.txt")));

    let before = family.on_the_stick()?;
    let said = family.backup(&[]).await?;
    // That is said once, when a place is chosen.
    assert!(!said.contains("every night"), "{said}");
    let known = family.on_the_stick()?;
    let by_hand = known.difference(&before).next().ok_or("no copy")?;
    let by_hand = family.contents(by_hand, &key)?;
    family.pass_until(&hub, 5, 0)?;
    let next = new_copy(&hub, &known).await?;
    let next = family.contents(&next, &key)?;
    // A home gets more files in its first minutes: each copy has what the one before
    // it has.
    assert!(names(&night).is_subset(&names(&by_hand)));
    assert!(names(&by_hand).is_subset(&names(&next)));
    for copy in [&by_hand, &next] {
        assert_eq!((&copy.home, &copy.program), (&night.home, &night.program));
    }
    let _ = hub.stop.send(());
    within("the stop of the hub", hub.running).await???;
    Ok(())
}

/// Whoever stops the home does not wait for its copy, and nothing is left of one
/// that was not finished.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_home_that_stops_in_the_middle_of_a_copy_leaves_nothing_of_it() -> TestResult {
    let family = Family::new()?;
    family.choose().await?;
    let before = family.on_the_stick()?;
    let large = family.at("home/large");
    // It takes nobody's disk: it is all zeros that are not written.
    fs::File::create(&large)?.set_len(20_000_000_000)?;
    let hub = family.start().await?;
    family.pass_until(&hub, 5, 0)?;
    let is_unfinished =
        |name: &String| Path::new(name).extension().is_some_and(|end| end == "part");
    let begins = async {
        while !family.on_the_stick()?.iter().any(is_unfinished) {
            sleep(Duration::from_millis(5)).await;
        }
        Ok::<_, TestError>(())
    };
    within("the beginning of a copy", begins).await??;
    let _ = hub.stop.send(());
    within("the stop of the hub", hub.running).await???;
    assert_eq!(family.on_the_stick()?, before);

    // The next start makes up for it.
    fs::remove_file(large)?;
    let hub = family.start().await?;
    family.pass_until(&hub, 6, 0)?;
    new_copy(&hub, &before).await?;
    let _ = hub.stop.send(());
    within("the stop of the hub", hub.running).await???;
    Ok(())
}

/// On the first evening there is a lamp to add, and nobody has to think of a disk
/// that breaks. The next morning the page says so, and how to begin.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_home_without_copies_says_so_the_next_morning() -> TestResult {
    let family = Family::new()?;
    let hub = family.start().await?;
    let mut phone = Phone::new(hub.page);
    phone.sign_in(&hub.people).await?;
    let mut open = phone.leave_open().await?;
    let evening = phone.home().await?;
    assert_eq!(tiles(&evening), []);
    assert!(!evening.to_lowercase().contains("backup"), "{evening}");

    family.pass_until(&hub, 9, 0)?;
    let begin = "with the folder of your stick: sudo cave-home backup /media/stick";
    let says_how = |page: &str| page.contains(begin);
    let morning = until_it_says(&mut phone, &mut open, says_how).await?;
    let names: Vec<_> = tiles(&morning).into_iter().map(|tile| tile.name).collect();
    assert_eq!(names, ["Backup problem"]);
    // There is still no lamp.
    let steps = |page: &str| page.contains("<ol");
    assert!(steps(&evening) && steps(&morning), "{morning}");

    family.choose().await?;
    let is_good = |page: &str| tiles(page).iter().all(|tile| tile.name == "Last backup");
    let page = until_it_says(&mut phone, &mut open, |page| {
        is_good(page) && page.contains("Last backup")
    });
    assert!(!page.await?.contains(begin));
    let _ = hub.stop.send(());
    within("the stop of the hub", hub.running).await???;
    Ok(())
}

/// Somebody has pulled the stick out. It is on the page in the morning, with what to
/// do, and gone an hour after it is back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_home_that_cannot_write_to_its_place_says_so_on_its_page() -> TestResult {
    let family = Family::new()?;
    family.choose().await?;
    let away = family.at("away");
    fs::rename(family.at("stick"), &away)?;
    let hub = family.start().await?;
    let mut phone = Phone::new(hub.page);
    phone.sign_in(&hub.people).await?;
    let mut open = phone.leave_open().await?;
    family.pass_until(&hub, 5, 0)?;
    let plug_it_in = "The stick or the drive for the backup of your home is not there. Plug it in";
    let is_said = |page: &str| page.contains(plug_it_in);
    let page = until_it_says(&mut phone, &mut open, is_said).await?;
    let names: Vec<_> = tiles(&page).into_iter().map(|tile| tile.name).collect();
    assert_eq!(names, ["Backup problem", "Last backup"]);
    let problem = hub.until_it_is(PROBLEM, "on");
    problem.await?;
    let attributes = hub
        .home
        .states()
        .get(PROBLEM)
        .ok_or("it is gone")?
        .attributes;
    assert_eq!(attributes["kind"], "not_there");

    fs::rename(&away, family.at("stick"))?;
    family.pass_until(&hub, 6, 30)?;
    let is_good = |page: &str| !page.contains("Backup problem");
    let page = until_it_says(&mut phone, &mut open, is_good).await?;
    assert!(page.contains("Last backup"), "{page}");
    let _ = hub.stop.send(());
    within("the stop of the hub", hub.running).await???;
    Ok(())
}

/// The rule on the page about copies writes to the family in the morning, as long as
/// something is wrong, and not at night.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_rule_of_the_page_about_copies_reaches_a_phone() -> TestResult {
    let family = Family::new()?;
    let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/backup.md");
    let page = fs::read_to_string(page)?;
    let mut examples = page.split("```yaml\n").skip(1);
    let rule = examples.find(|rest| rest.starts_with("automation:"));
    let rule = rule.and_then(|rest| rest.split("```\n").next());
    let settings = family.at("home/configuration.yaml");
    let written = fs::read_to_string(&settings)? + rule.ok_or("no rule")?;
    fs::write(&settings, written)?;

    let hub = family.start().await?;
    let (sender, mut messages) = unbounded_channel();
    let write = service_handler(move |call| {
        let sent = sender.send(call.data["message"].clone());
        async move {
            // The test may have ended.
            let _ = sent;
            Ok(None)
        }
    });
    let services = hub.home.services();
    services.register("notify", "family", write, None, SupportsResponse::None);

    family.pass_until(&hub, 5, 0)?;
    hub.until_it_is(PROBLEM, "on").await?;
    family.pass_until(&hub, 8, 55)?;
    sleep(QUIET).await;
    assert!(messages.try_recv().is_err());
    family.pass_until(&hub, 9, 1)?;
    let message = within("a message", messages.recv())
        .await?
        .ok_or("nobody")?;
    let message = message.as_str().ok_or("no text")?;
    assert!(message.contains("sudo cave-home backup"), "{message}");

    // Nothing is wrong the next morning.
    family.choose().await?;
    hub.until_it_is(PROBLEM, "off").await?;
    family.pass_until(&hub, 9, 1)?;
    sleep(QUIET).await;
    assert!(messages.try_recv().is_err());
    let _ = hub.stop.send(());
    within("the stop of the hub", hub.running).await???;
    Ok(())
}
