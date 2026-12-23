// SPDX-License-Identifier: Apache-2.0
//! `mqtt:`: devices and bridges that introduce themselves at the port for the
//! devices, in the format Home Assistant 2026.5.2 calls MQTT discovery
//! (<https://www.home-assistant.io/integrations/mqtt/#mqtt-discovery>). They need
//! no section: whatever signs in to the home and says what it is, is a part of it.
//!
//! Of what Home Assistant has had in that section two fields count, `discovery`
//! and `discovery_prefix`. The rest is about a connection that this home does not
//! need, and about things that do not introduce themselves.

use super::{Adapter, FIRST_PAUSE, LONGEST_PAUSE, NotNow, With};
use crate::configuration::{HomeSettings, Reading, Section, all_of};
use crate::log::log_line;
use crate::messaging::Clients;
use cave_home_configuration::{Expected, Node, Value};
use cave_home_hub::Home;
use cave_home_mqtt_discovery::{MqttDiscovery, Settings};
use std::future::Future;
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Instant, sleep};

pub struct Announced;

const WHAT: &str = "your devices that introduce themselves";

/// What the topics of the announcements begin with for everybody who changes
/// nothing.
const USUAL_PREFIX: &str = "homeassistant";

/// What else can stand in the section: the connection to the devices
/// (`config_integration.py` of the integration), and each kind of thing.
const UNUSED: [&str; 41] = [
    "alarm_control_panel",
    "binary_sensor",
    "birth_message",
    "broker",
    "button",
    "camera",
    "certificate",
    "client_cert",
    "client_id",
    "client_key",
    "climate",
    "cover",
    "date",
    "datetime",
    "device_tracker",
    "event",
    "fan",
    "humidifier",
    "image",
    "keepalive",
    "lawn_mower",
    "light",
    "lock",
    "notify",
    "number",
    "password",
    "port",
    "protocol",
    "scene",
    "select",
    "sensor",
    "siren",
    "switch",
    "text",
    "time",
    "update",
    "username",
    "vacuum",
    "valve",
    "water_heater",
    "will_message",
];

impl Adapter for Announced {
    const NAME: &'static str = WHAT;
    type Settings = Settings;
    type Running = Kept;

    fn read(reading: &mut Reading, _: &HomeSettings) -> Option<Settings> {
        let written = reading.section("mqtt", settings);
        // Who says no means it, also next to a slip.
        let says_no = |node: &Node| {
            let wish = node.field("discovery").map(Node::to_bool);
            matches!(wish, Some(Ok(false)))
        };
        if reading.is_in_doubt("mqtt") && reading.whatever_counts("mqtt").iter().any(says_no) {
            return None;
        }
        // A home without the section has them all the same.
        let (is_wanted, settings) = written.unwrap_or_else(|| (true, Settings::default()));
        is_wanted.then_some(settings)
    }

    async fn start(settings: &Settings, with: &With) -> Result<Kept, NotNow> {
        let Some(devices) = &with.devices else {
            return Err(NotNow::Never(
                "this part of your home has no port for devices".to_owned(),
            ));
        };
        let first = begin(devices.clone(), with.home.clone(), settings.clone()).await?;
        let (devices, home, settings) = (devices.clone(), with.home.clone(), settings.clone());
        let again = move || begin(devices.clone(), home.clone(), settings.clone());
        Ok(Kept::new(first, again))
    }

    async fn stop(running: Kept) {
        running.stop().await;
    }
}

/// It takes in everything that devices have ever said about themselves before it
/// returns: in a task of its own nothing in it can end the home.
async fn begin(devices: Clients, home: Home, settings: Settings) -> Result<MqttDiscovery, NotNow> {
    let later = |why: String| NotNow::Later(Some(why));
    let client = devices.client("discovery").await;
    let client = client.map_err(|error| later(error.to_string()))?;
    let started = in_a_task_of_its_own(MqttDiscovery::start_with(client, home, settings)).await;
    let running = started.ok_or_else(|| {
        later("something they say about themselves is more than your home can read".to_owned())
    })?;
    running.map_err(|error| later(error.to_string()))
}

/// What comes of `work`, `None` if it fails. When nobody waits for it any more
/// it ends as well.
async fn in_a_task_of_its_own<T: Send + 'static>(
    work: impl Future<Output = T> + Send + 'static,
) -> Option<T> {
    let mut tasks = JoinSet::new();
    tasks.spawn(work);
    tasks.join_next().await?.ok()
}

/// Something that runs, and may end by itself.
trait Runs: Send + 'static {
    /// Waits until it does. Returns whether it has failed.
    fn ended(&mut self) -> impl Future<Output = bool> + Send;
    fn stop(self) -> impl Future<Output = ()> + Send;
}

impl Runs for MqttDiscovery {
    async fn ended(&mut self) -> bool {
        Self::ended(self).await
    }

    async fn stop(self) {
        Self::stop(self).await;
    }
}

/// What runs until it is stopped, and begins again when it has failed.
pub struct Kept {
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl Kept {
    /// `first` runs already, and `again` starts another one.
    fn new<R, S, E>(first: R, again: impl FnMut() -> S + Send + 'static) -> Self
    where
        R: Runs,
        S: Future<Output = Result<R, E>> + Send + 'static,
        E: Send + 'static,
    {
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(keep(first, again, stopped));
        Self { stop, task }
    }

    async fn stop(self) {
        // Nobody hears it if it has ended already.
        let _ = self.stop.send(());
        let _ = self.task.await;
    }
}

async fn keep<R, S, E>(
    mut running: R,
    mut again: impl FnMut() -> S + Send,
    mut stopped: oneshot::Receiver<()>,
) where
    R: Runs,
    S: Future<Output = Result<R, E>> + Send,
    E: Send,
{
    let mut pause = FIRST_PAUSE;
    loop {
        let since = Instant::now();
        let ended = tokio::select! {
            _ = &mut stopped => None,
            has_failed = running.ended() => Some(has_failed),
        };
        match ended {
            None => return running.stop().await,
            // The home ends.
            Some(false) => return drop(stopped.await),
            Some(true) => {}
        }
        log_line(&format!("{WHAT} have to begin again"));
        if since.elapsed() >= LONGEST_PAUSE {
            pause = FIRST_PAUSE;
        }
        running = loop {
            let next = async {
                sleep(pause).await;
                again().await
            };
            let started = tokio::select! {
                _ = &mut stopped => return,
                started = next => started,
            };
            pause = (pause * 2).min(LONGEST_PAUSE);
            if let Ok(started) = started {
                break started;
            }
        };
    }
}

/// Whether the home wants them, and where they say what they are.
fn settings(section: &Section<'_>) -> Option<(bool, Settings)> {
    let node = section.one()?;
    if let Value::List(things) = &node.value {
        // Home Assistant takes the things one after the other as well.
        if !things.is_empty() {
            section
                .found
                .note(&node.place, not_used("what stands in `mqtt`"));
        }
        return Some((true, Settings::default()));
    }
    let block = node.block(WHAT, section.found)?;
    let is_wanted = block.take("discovery", Node::to_bool).unwrap_or(true);
    let prefix = block.take("discovery_prefix", prefix);
    let unused: Vec<_> = UNUSED
        .into_iter()
        .filter_map(|name| block.field(name))
        .collect();
    if let Some(first) = unused.iter().map(|field| &field.place).min() {
        let names: Vec<String> = unused.iter().map(|field| field.name.clone()).collect();
        let names = format!("{} of `mqtt`", all_of(&names));
        section.found.note(first, not_used(&names));
    }
    block.finish();
    let prefix = prefix.unwrap_or_else(|| USUAL_PREFIX.to_owned());
    let settings = Settings {
        prefix,
        ..Settings::default()
    };
    Some((is_wanted, settings))
}

fn not_used(what: &str) -> String {
    format!(
        "{what} is not used: devices sign in to your home themselves, and are in it when they say \
         what they are"
    )
}

/// What the topics begin with: a word, or several with a slash between them.
fn prefix(node: &Node) -> Result<String, Expected> {
    let prefix = node.to_text()?.trim().trim_end_matches('/').to_owned();
    let is_one = !prefix.is_empty() && !prefix.contains(['+', '#', '\0']);
    let expected = Expected::Said("what your devices put in front, such as `homeassistant`");
    is_one.then_some(prefix).ok_or(expected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::Duration;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(text: &str) -> std::io::Result<(Option<String>, Vec<String>)> {
        let mut reading = home_with(text)?;
        let settings = Announced::read(&mut reading, &HomeSettings::default());
        Ok((settings.map(|settings| settings.prefix), told(reading)))
    }

    /// Something that runs for `lasts`, and fails then if it `fails`.
    struct Actor {
        lasts: Duration,
        fails: bool,
        diary: Diary,
    }

    type Diary = Arc<Mutex<Vec<(u64, &'static str)>>>;

    fn note(diary: &Diary, begin: Instant, what: &'static str) {
        let mut lines = diary.lock().unwrap_or_else(PoisonError::into_inner);
        lines.push((begin.elapsed().as_secs(), what));
    }

    impl Runs for Actor {
        async fn ended(&mut self) -> bool {
            sleep(self.lasts).await;
            self.fails
        }

        async fn stop(self) {
            let mut lines = self.diary.lock().unwrap_or_else(PoisonError::into_inner);
            lines.push((0, "stop"));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn what_ends_by_a_failure_begins_again() -> TestResult {
        let (diary, begin) = (Diary::default(), Instant::now());
        let actor = |lasts: u64, fails: bool| Actor {
            lasts: Duration::from_secs(lasts),
            fails,
            diary: diary.clone(),
        };
        // The last one first: it fails to start, runs a little, and for long.
        let mut starts = vec![Ok(actor(9_999, false)), Ok(actor(5, true)), Err(())];
        let noted = diary.clone();
        let again = move || {
            note(&noted, begin, "start");
            let started = starts.pop().unwrap_or(Err(()));
            async move { started }
        };
        let running = Kept::new(actor(10, true), again);
        sleep(Duration::from_secs(60)).await;
        running.stop().await;
        let lines = diary.lock().unwrap_or_else(PoisonError::into_inner).clone();
        assert_eq!(
            lines,
            [(11, "start"), (13, "start"), (22, "start"), (0, "stop")]
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn what_has_ended_as_it_should_stays_so() -> TestResult {
        let (diary, begin) = (Diary::default(), Instant::now());
        let noted = diary.clone();
        let first = Actor {
            lasts: Duration::from_secs(1),
            fails: false,
            diary: diary.clone(),
        };
        let again = move || {
            note(&noted, begin, "start");
            async { Err::<Actor, ()>(()) }
        };
        let running = Kept::new(first, again);
        sleep(Duration::from_secs(600)).await;
        // It is stopped while nothing runs, and at once.
        running.stop().await;
        assert!(
            diary
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_empty()
        );
        assert_eq!(begin.elapsed().as_secs(), 600);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_start_that_nobody_waits_for_ends() -> TestResult {
        let (done, mut is_done) = tokio::sync::oneshot::channel::<()>();
        let start = in_a_task_of_its_own(async move {
            sleep(Duration::from_secs(100)).await;
            let _ = done.send(());
        });
        let waited = tokio::time::timeout(Duration::from_secs(10), start).await;
        assert!(waited.is_err());
        sleep(Duration::from_secs(200)).await;
        assert!(is_done.try_recv().is_err());
        // One that fails is an error, and ends nothing else.
        assert_eq!(in_a_task_of_its_own(async { 7 }).await, Some(7));
        Ok(())
    }

    #[test]
    fn they_are_in_the_home_unless_somebody_says_no() -> TestResult {
        for (text, expected) in [
            ("zone: []\n", Some("homeassistant")),
            ("mqtt:\n", Some("homeassistant")),
            ("mqtt: []\n", Some("homeassistant")),
            ("mqtt: {discovery: true}\n", Some("homeassistant")),
            ("mqtt: {discovery: false}\n", None),
            ("mqtt: {discovery: off, discovery_prefix: a}\n", None),
            ("mqtt: {discovery_prefix: house/new/}\n", Some("house/new")),
        ] {
            let (prefix, told) = read(text)?;
            assert_eq!(prefix.as_deref(), expected, "{text}");
            let told: Vec<&String> = told.iter().filter(|line| line.contains("mqtt")).collect();
            assert!(told.is_empty(), "{text}: {told:?}");
        }
        Ok(())
    }

    /// Somebody moves from Home Assistant.
    #[test]
    fn what_else_stands_there_is_told_in_one_sentence() -> TestResult {
        let end = "is not used: devices sign in to your home themselves, and are in it when they \
                   say what they are";
        let (prefix, told) = read(
            "mqtt:\n  broker: 192.0.2.9\n  username: a\n  password: b\n  sensor: [{name: x}]\n",
        )?;
        assert_eq!(prefix.as_deref(), Some("homeassistant"));
        let names = "`broker`, `password`, `sensor` and `username` of `mqtt`";
        assert_eq!(told, [format!("line 2: {names} {end}")]);
        let (prefix, told) = read("mqtt:\n  - sensor: {name: x}\n  - light: {name: y}\n")?;
        assert_eq!(prefix.as_deref(), Some("homeassistant"));
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(
            told[0].contains("what stands in `mqtt` is not used"),
            "{told:?}"
        );
        Ok(())
    }

    /// Without the section they are in the home, and so they are with one that
    /// cannot be used.
    #[test]
    fn a_mistake_is_told() -> TestResult {
        for (text, about) in [
            ("mqtt: {discovery: maybe}\n", "`discovery`"),
            ("mqtt: {discovery_prefix: a/#}\n", "`discovery_prefix`"),
            ("mqtt: {discovery_prefix: \"/\"}\n", "`discovery_prefix`"),
            ("mqtt: {discover: false}\n", "did you mean `discovery`"),
            ("mqtt: yes\n", "your devices that introduce themselves"),
        ] {
            let (prefix, told) = read(text)?;
            assert_eq!(prefix.as_deref(), Some("homeassistant"), "{text}");
            assert!(told.iter().any(|line| line.contains(about)), "{told:?}");
        }
        Ok(())
    }

    /// A slip next to it does not take the wish away.
    #[test]
    fn who_says_no_means_it_next_to_a_slip() -> TestResult {
        for (text, is_there) in [
            ("mqtt: {discovery: false, discovery_prefix: a/#}\n", false),
            ("mqtt: {discovery: off, port: 1883, colour: red}\n", false),
            ("mqtt: {discovery: true, discovery_prefix: a/#}\n", true),
            ("mqtt: {discovery: [false], discovery_prefix: a}\n", true),
        ] {
            assert_eq!(read(text)?.0.is_some(), is_there, "{text}");
        }
        Ok(())
    }
}
