// SPDX-License-Identifier: Apache-2.0
//! What the helpers are worth, in a file.

use crate::support::{Lived, Scratch, TestError, TestResult, config, for_entity, monday, until};
use cave_home_helpers::{FILE_NAME, Helpers, HelpersError};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

const HOME: &str =
    "input_boolean: {a: {name: The light}}\ninput_text: {note: {}}\ncounter: {c: {}}\n";

async fn set(lived: &Lived) -> TestResult {
    let data = json!({"entity_id": "input_text.note", "value": "Milk, süt 🥛"});
    lived.call("input_text.set_value", data).await?;
    lived
        .call("input_boolean.turn_on", for_entity("input_boolean.a"))
        .await?;
    lived
        .call("counter.increment", for_entity("counter.c"))
        .await?;
    Ok(())
}

fn is_as_set(lived: &Lived) {
    assert_eq!(
        lived.state("input_text.note").as_deref(),
        Some("Milk, süt 🥛")
    );
    assert_eq!(lived.state("input_boolean.a").as_deref(), Some("on"));
    assert_eq!(lived.state("counter.c").as_deref(), Some("1"));
}

#[tokio::test]
async fn helpers_are_worth_the_same_after_a_restart() -> TestResult {
    let lived = Lived::new(HOME)?;
    set(&lived).await?;
    let lived = lived.restart(HOME, Duration::from_secs(5)).await?;
    is_as_set(&lived);
    // They keep the ids that stand in the file, whatever they are called.
    assert_eq!(
        lived.attribute("input_boolean.a", "friendly_name"),
        json!("The light")
    );
    let file = fs::metadata(lived.scratch.path().join(FILE_NAME))?;
    assert_eq!(file.permissions().mode() & 0o777, 0o600);
    lived.stop().await
}

/// Nobody stops the home when the power fails. What was set a moment before
/// is in the file.
#[tokio::test]
async fn helpers_are_worth_the_same_after_a_power_failure() -> TestResult {
    let lived = Lived::new(HOME)?;
    set(&lived).await?;
    let path = lived.scratch.path().join(FILE_NAME);
    let is_written = || {
        let content = fs::read(&path).unwrap_or_default();
        let content: Value = serde_json::from_slice(&content).unwrap_or_default();
        content["states"]["counter.c"]["state"] == "1"
    };
    until("it is in the file", is_written).await?;
    // Another home, with the files as they are at this moment.
    let scratch = Scratch::new()?;
    for file in fs::read_dir(lived.scratch.path())? {
        let file = file?;
        // One that is just being written has another name in a moment.
        if file.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        fs::copy(file.path(), scratch.path().join(file.file_name()))?;
    }
    let after = Lived::with(HOME, monday(), scratch)?;
    is_as_set(&after);
    after.stop().await?;
    lived.stop().await
}

#[tokio::test]
async fn a_damaged_file_is_put_aside() -> TestResult {
    for content in [
        "",
        "{",
        "[]",
        r#"{"version": 1}"#,
        r#"{"version": 1, "states": {"a": 3}}"#,
    ] {
        let scratch = Scratch::new()?;
        fs::write(scratch.path().join(FILE_NAME), content)?;
        let lived = Lived::with(HOME, monday(), scratch)?;
        assert_eq!(
            lived.state("input_boolean.a").as_deref(),
            Some("off"),
            "{content}"
        );
        let aside = lived.scratch.path().join("helpers.json.damaged");
        assert_eq!(fs::read_to_string(aside)?, content);
        set(&lived).await?;
        let lived = lived.restart(HOME, Duration::ZERO).await?;
        is_as_set(&lived);
        lived.stop().await?;
    }
    Ok(())
}

/// Things that are in the file and make no sense for the helper they belong
/// to.
#[tokio::test]
async fn a_strange_state_is_no_reason_not_to_start() -> TestResult {
    let scratch = Scratch::new()?;
    let states = json!({
        "timer.a": {"state": "active", "attributes": {"duration": 3}},
        "timer.b": {"state": "paused"},
        "timer.c": {"state": "asleep", "attributes": {"duration": "soon", "finishes_at": "x"}},
        "counter.a": {"state": "many"},
        "input_datetime.a": {"state": "whenever"},
    });
    let content = json!({"version": 1, "states": states}).to_string();
    fs::write(scratch.path().join(FILE_NAME), content)?;
    let text = "timer: {a: &t {restore: true}, b: *t, c: *t}\ncounter: {a: {}}\n\
                input_datetime: {a: {has_time: true}}\n";
    let lived = Lived::with(text, monday(), scratch)?;
    for id in ["timer.a", "timer.b", "timer.c"] {
        assert_eq!(lived.state(id).as_deref(), Some("idle"), "{id}");
    }
    assert_eq!(lived.state("counter.a").as_deref(), Some("0"));
    assert_eq!(lived.state("input_datetime.a").as_deref(), Some("00:00:00"));
    lived.stop().await
}

#[tokio::test]
async fn a_file_of_a_newer_version_is_left_alone() -> TestResult {
    let scratch = Scratch::new()?;
    let content = r#"{"version": 2}"#;
    fs::write(scratch.path().join(FILE_NAME), content)?;
    let home = scratch.home(monday().clock())?;
    let refused = Helpers::start(config(HOME)?, &home).err();
    assert!(
        matches!(refused, Some(HelpersError::Newer { .. })),
        "{refused:?}"
    );
    assert!(refused.is_some_and(|error| error.to_string().contains("newer version")));
    assert_eq!(fs::read_to_string(scratch.path().join(FILE_NAME))?, content);
    home.stop().await?;
    Ok(())
}

/// Somebody takes a helper out of the file for a day. After a week nobody
/// remembers it any more.
#[tokio::test]
async fn a_helper_is_remembered_for_a_week() -> TestResult {
    const DAY: Duration = Duration::from_secs(24 * 3600);
    for (days, state) in [(1, "on"), (8, "off")] {
        let lived = Lived::new(HOME)?;
        set(&lived).await?;
        let lived = lived.restart("", Duration::ZERO).await?;
        assert_eq!(
            lived.state("input_boolean.a").as_deref(),
            Some("unavailable")
        );
        let lived = lived.restart(HOME, DAY * days).await?;
        assert_eq!(
            lived.state("input_boolean.a").as_deref(),
            Some(state),
            "{days}"
        );
        lived.stop().await?;
    }
    Ok(())
}

/// What was taken out of the file while the program stood still leaves the home
/// when its week is over, and nothing brings back what it was worth.
#[tokio::test]
async fn after_a_week_nothing_is_left() -> TestResult {
    const DAY: Duration = Duration::from_secs(24 * 3600);
    let scene = "scene: [{name: Film, entities: {}}]\n";
    let lived = Lived::new(&(HOME.to_owned() + scene))?;
    set(&lived).await?;
    let lived = lived.restart("", DAY).await?;
    for id in ["input_boolean.a", "scene.film"] {
        assert_eq!(lived.state(id).as_deref(), Some("unavailable"), "{id}");
    }
    // The program goes on for a long time.
    lived.hands.pass(DAY * 100);
    lived.helpers.reload(config(HOME)?)?;
    assert_eq!(lived.state("input_boolean.a").as_deref(), Some("off"));
    lived.helpers.reload(config("")?)?;
    let lived = lived.restart("", DAY).await?;
    for id in ["input_boolean.a", "scene.film"] {
        assert_eq!(lived.state(id), None, "{id}");
        assert!(lived.home.entities().get(id).is_none(), "{id}");
    }
    lived.stop().await
}

/// Without the file nobody knows since when something is gone, so its week
/// begins.
#[tokio::test]
async fn a_lost_file_takes_nothing_out_of_the_home() -> TestResult {
    const DAY: Duration = Duration::from_secs(24 * 3600);
    let lived = Lived::new(HOME)?;
    lived.helpers.stop().await?;
    lived.home.stop().await?;
    fs::remove_file(lived.scratch.path().join(FILE_NAME))?;
    let lived = Lived::with("", lived.hands, lived.scratch)?;
    let there = || Some("unavailable".to_owned());
    assert_eq!(lived.state("counter.c"), there());
    let lived = lived.restart("", DAY * 6).await?;
    assert_eq!(lived.state("counter.c"), there());
    let lived = lived.restart("", DAY * 2).await?;
    assert_eq!(lived.state("counter.c"), None);
    lived.stop().await
}

/// There is a mistake in a section, and nobody knows what it said before. That is
/// no reason to take anything out of the home, however long it lasts.
#[tokio::test]
async fn what_nobody_could_read_is_not_gone() -> TestResult {
    const DAY: Duration = Duration::from_secs(24 * 3600);
    let lived = Lived::new(HOME)?;
    set(&lived).await?;
    let without = || -> Result<_, TestError> {
        let mut config = config("")?;
        for section in ["input_boolean", "counter"] {
            config.is_not_read(section);
        }
        Ok(config)
    };
    // While the program runs, everything goes on.
    lived.helpers.reload(without()?)?;
    assert_eq!(lived.state("input_boolean.a").as_deref(), Some("on"));
    assert_eq!(lived.state("input_text.note"), None);
    let mut lived = lived;
    for _ in 0..3 {
        lived.hands.pass(DAY * 5);
        lived = lived.restart_with(without()?).await?;
        for id in ["input_boolean.a", "counter.c"] {
            assert_eq!(lived.state(id).as_deref(), Some("unavailable"), "{id}");
        }
    }
    let lived = lived.restart(HOME, DAY).await?;
    assert_eq!(lived.state("input_boolean.a").as_deref(), Some("on"));
    lived.stop().await
}

/// A text can say anything, also what the home says of a lamp without power.
#[tokio::test]
async fn a_text_can_be_any_word() -> TestResult {
    let lived = Lived::new(HOME)?;
    let write = |lived: &Lived, text: &str| {
        let data = json!({"entity_id": "input_text.note", "value": text});
        let services = lived.home.services().clone();
        async move {
            let call = services.call("input_text", "set_value", Some(data), None, false);
            call.await
        }
    };
    write(&lived, "unavailable").await?;
    write(&lived, "milk").await?;
    assert_eq!(lived.state("input_text.note").as_deref(), Some("milk"));
    write(&lived, "unavailable").await?;
    let lived = lived.restart(HOME, Duration::ZERO).await?;
    write(&lived, "bread").await?;
    assert_eq!(lived.state("input_text.note").as_deref(), Some("bread"));
    lived.stop().await
}
