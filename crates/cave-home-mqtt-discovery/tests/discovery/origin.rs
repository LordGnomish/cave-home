// SPDX-License-Identifier: Apache-2.0
//! A thing that the home knows is known by the topic it was announced at, also
//! after a restart. Two devices with one `unique_id` are told apart by that,
//! whichever of them is the first to say something.

use crate::log::{Log, line};
use crate::support::{Device, Hub, Scratch, TestError, TestResult, broker};
use cave_home_mqtt_discovery::Settings;
use serde_json::{Value, json};
use std::fs;
use std::sync::Arc;

/// The file with the topics, in the data folder.
const FILE: &str = "announced-devices.json";

fn topic(kind: &str, name: &str) -> String {
    format!("homeassistant/{kind}/{name}/config")
}

/// What the device `name` says about itself. All of them have one `unique_id`.
fn says(name: &str) -> Value {
    json!({
        "~": name, "name": "Door", "unique_id": "same",
        "command_topic": "~/set", "state_topic": "~/state",
    })
}

/// The device `name`, which introduces itself as a `kind`, now and to those who
/// come later.
async fn announce(hub: &Hub, kind: &str, name: &str) -> Result<Device, TestError> {
    let device = hub.device(name).await?;
    device.listen(&format!("{name}/set")).await?;
    device.say_for_later(&topic(kind, name), says(name)).await?;
    Ok(device)
}

/// The home in `scratch` with a broker that has kept nothing.
async fn start(scratch: &Scratch, locks: Option<bool>) -> Result<Hub, TestError> {
    let mut hub = Hub::without_adapter(scratch, Arc::new(broker()))?;
    let settings = Settings {
        locks,
        ..Settings::default()
    };
    hub.listen_with(settings).await?;
    Ok(hub)
}

pub fn known(from: &str) -> String {
    format!(
        "your home knows it from `{from}`, and it stays with that one — if it has moved, send an \
         empty message to its old place, and if not, give it a `unique_id` of its own"
    )
}

#[tokio::test]
async fn after_a_restart_a_thing_is_the_one_of_before() -> TestResult {
    let scratch = Scratch::new()?;
    let (log, _guard) = Log::new();
    let hub = start(&scratch, None).await?;
    let first = announce(&hub, "switch", "first").await?;
    first.say_for_later("first/state", "ON").await?;
    hub.until_it_is("switch.door", "on").await?;
    drop(first);
    hub.stop().await?;
    for turn in 0..2 {
        let hub = start(&scratch, None).await?;
        let mut second = announce(&hub, "switch", "second").await?;
        second.say_for_later("second/state", "OFF").await?;
        let reason = known("homeassistant/switch/first/config");
        let expected = line(&topic("switch", "second"), &reason);
        assert_eq!(log.take(1).await?, [expected], "turn {turn}");
        assert_eq!(hub.state("switch.door").as_deref(), Some("unavailable"));
        let mut first = announce(&hub, "switch", "first").await?;
        first.say_for_later("first/state", "ON").await?;
        hub.until_it_is("switch.door", "on").await?;
        hub.call("switch.turn_off", json!({ "entity_id": "switch.door" }))
            .await?;
        assert_eq!(first.hear().await?.0, "first/set");
        // Nothing has come to the other one: this is the first it hears.
        first.say("second/set", "end").await?;
        assert_eq!(second.hear().await?.1, "end");
        assert_eq!(hub.ids(), ["switch.door"]);
        hub.stop().await?;
    }
    Ok(())
}

/// With and without `locks: true`: the lock from before stays, and it is that one.
#[tokio::test]
async fn after_a_restart_a_lock_is_the_one_of_before() -> TestResult {
    for locks in [Some(true), None] {
        let scratch = Scratch::new()?;
        let (log, _guard) = Log::new();
        let hub = start(&scratch, Some(true)).await?;
        let first = announce(&hub, "lock", "first").await?;
        first.say_for_later("first/state", "LOCKED").await?;
        hub.until_it_is("lock.door", "locked").await?;
        drop(first);
        hub.stop().await?;

        let hub = start(&scratch, locks).await?;
        let mut second = announce(&hub, "lock", "second").await?;
        second.say_for_later("second/state", "UNLOCKED").await?;
        let reason = known("homeassistant/lock/first/config");
        let expected = line(&topic("lock", "second"), &reason);
        assert_eq!(log.take(1).await?, [expected], "{locks:?}");
        let mut first = announce(&hub, "lock", "first").await?;
        first.say_for_later("first/state", "LOCKED").await?;
        hub.until_it_is("lock.door", "locked").await?;
        hub.call("lock.unlock", json!({ "entity_id": "lock.door" }))
            .await?;
        assert_eq!(first.hear().await?.1, "UNLOCK");
        first.say("second/set", "end").await?;
        assert_eq!(second.hear().await?.1, "end");
        hub.stop().await?;
    }
    Ok(())
}

/// A home from before has no such file, and one that is damaged is as good as
/// none: the first one to introduce itself is the one, from then on.
#[tokio::test]
async fn what_is_not_known_yet_is_learned_from_the_first_announcement() -> TestResult {
    for content in [None, Some("{"), Some(r#"{"version":1}"#)] {
        let scratch = Scratch::new()?;
        let hub = start(&scratch, None).await?;
        drop(announce(&hub, "switch", "first").await?);
        hub.until_it_is("switch.door", "unknown").await?;
        hub.stop().await?;
        let path = scratch.path().join(FILE);
        match content {
            None => fs::remove_file(&path)?,
            Some(content) => fs::write(&path, content)?,
        }
        let hub = start(&scratch, None).await?;
        drop(announce(&hub, "switch", "second").await?);
        hub.until_it_is("switch.door", "unknown").await?;
        hub.stop().await?;

        let (log, _guard) = Log::new();
        let hub = start(&scratch, None).await?;
        let _first = announce(&hub, "switch", "first").await?;
        let reason = known("homeassistant/switch/second/config");
        let expected = line(&topic("switch", "first"), &reason);
        assert_eq!(log.take(1).await?, [expected], "{content:?}");
        hub.stop().await?;
    }
    Ok(())
}

/// A later cave-home may have written more than this one knows.
#[tokio::test]
async fn a_file_of_a_later_version_stays_as_it_is() -> TestResult {
    let scratch = Scratch::new()?;
    let (log, _guard) = Log::new();
    let path = scratch.path().join(FILE);
    let content = r#"{"version":2,"announced":"otherwise"}"#;
    fs::write(&path, content)?;
    let hub = start(&scratch, None).await?;
    drop(announce(&hub, "switch", "first").await?);
    hub.until_it_is("switch.door", "unknown").await?;
    hub.stop().await?;
    assert_eq!(fs::read_to_string(&path)?, content);
    let expected = format!(
        "`{}` is from a newer version of cave-home and stays as it is: until you update, each \
         device that introduces itself first is the right one",
        path.display()
    );
    assert_eq!(log.take(1).await?, [expected]);
    Ok(())
}

/// The two ways to say that something will be announced somewhere else, also
/// when the hub has started anew in between. It keeps its id.
#[tokio::test]
async fn a_thing_can_move() -> TestResult {
    for says_so in ["", r#"{"migrate_discovery":true}"#] {
        for has_restarted in [false, true] {
            let scratch = Scratch::new()?;
            let mut hub = start(&scratch, None).await?;
            let first = announce(&hub, "switch", "first").await?;
            hub.until_it_is("switch.door", "unknown").await?;
            if has_restarted {
                hub.stop().await?;
                hub = start(&scratch, None).await?;
            }
            let first = if has_restarted {
                hub.device("first").await?
            } else {
                first
            };
            first.say(&topic("switch", "first"), says_so).await?;
            let second = announce(&hub, "switch", "second").await?;
            second.say_for_later("second/state", "ON").await?;
            hub.until_it_is("switch.door", "on").await?;
            assert_eq!(hub.ids(), ["switch.door"], "{says_so} {has_restarted}");
            hub.stop().await?;
            let kept = fs::read_to_string(scratch.path().join(FILE))?;
            assert!(kept.contains("switch/second"), "{kept}");
            assert!(!kept.contains("switch/first"), "{kept}");
        }
    }
    Ok(())
}

/// That it moves is written down as well, for a hub that ends before it is
/// announced again.
#[tokio::test]
async fn a_thing_can_move_while_the_hub_is_off() -> TestResult {
    for (says_so, has_restarted) in [("", false), (r#"{"migrate_discovery":true}"#, true)] {
        let scratch = Scratch::new()?;
        let mut hub = start(&scratch, None).await?;
        let _first = announce(&hub, "switch", "first").await?;
        until_the_file(&scratch, |kept| kept.contains("switch/first")).await?;
        if has_restarted {
            hub.stop().await?;
            hub = start(&scratch, None).await?;
        }
        let somebody = hub.device("somebody").await?;
        somebody.say(&topic("switch", "first"), says_so).await?;
        until_the_file(&scratch, |kept| !kept.contains("switch/first")).await?;
        hub.stop().await?;
        let hub = start(&scratch, None).await?;
        let second = announce(&hub, "switch", "second").await?;
        second.say_for_later("second/state", "ON").await?;
        hub.until_it_is("switch.door", "on").await?;
        hub.stop().await?;
    }
    Ok(())
}

/// Whatever is written down while something is away, its place is there as well.
#[tokio::test]
async fn a_thing_that_is_away_keeps_its_place() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = start(&scratch, None).await?;
    drop(announce(&hub, "switch", "first").await?);
    hub.until_it_is("switch.door", "unknown").await?;
    hub.stop().await?;
    let hub = start(&scratch, None).await?;
    drop(announce(&hub, "light", "other").await?);
    until_the_file(&scratch, |kept| kept.contains("light/other")).await?;
    hub.stop().await?;

    let (log, _guard) = Log::new();
    let hub = start(&scratch, None).await?;
    let _second = announce(&hub, "switch", "second").await?;
    let reason = known("homeassistant/switch/first/config");
    let expected = line(&topic("switch", "second"), &reason);
    assert_eq!(log.take(1).await?, [expected]);
    hub.stop().await
}

/// With another `discovery_prefix` in the settings of the home everything is at
/// another place, and nobody listens at the old one.
#[tokio::test]
async fn with_another_prefix_every_place_is_learned_anew() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = start(&scratch, None).await?;
    drop(announce(&hub, "switch", "first").await?);
    hub.until_it_is("switch.door", "unknown").await?;
    hub.stop().await?;
    let mut hub = Hub::without_adapter(&scratch, Arc::new(broker()))?;
    let settings = Settings {
        prefix: "house".to_owned(),
        ..Settings::default()
    };
    hub.listen_with(settings).await?;
    let first = hub.device("first").await?;
    first
        .say("house/switch/first/config", says("first"))
        .await?;
    hub.until_it_is("switch.door", "unknown").await?;
    until_the_file(&scratch, |kept| kept.contains("house/switch/first")).await?;
    hub.stop().await
}

/// Many a hub ends with a power cut, so it does not wait for the stop.
#[tokio::test]
async fn it_is_written_soon() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = start(&scratch, None).await?;
    let _first = announce(&hub, "switch", "first").await?;
    until_the_file(&scratch, |kept| kept.contains("switch/first")).await?;
    hub.stop().await
}

/// Wait until the file in `scratch` is as it should be.
async fn until_the_file(
    scratch: &Scratch,
    is_so: impl Fn(&str) -> bool + Send + Sync,
) -> TestResult {
    let path = scratch.path().join(FILE);
    let is_written = || fs::read_to_string(&path).is_ok_and(|kept| is_so(&kept));
    crate::support::within("the file", async {
        while !is_written() {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
}
