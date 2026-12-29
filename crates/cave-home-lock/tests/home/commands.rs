// SPDX-License-Identifier: Apache-2.0
//! What a lock that is connected to the home is told, and what becomes of it.

use crate::ear::Ear;
use crate::lock::{ID, Lock, but, front_door};
use crate::support::{FRONT_DOOR, Hub, Scratch, TestResult, error};
use cave_home_lock::home::{NukiConfig, Pace};
use serde_json::json;
use std::time::Duration;

/// A home that waits `fresh` for a lock that is busy, and `action` for one that
/// does not answer.
fn hurried(fresh: u64, action: u64) -> NukiConfig {
    NukiConfig {
        pace: Pace {
            fresh: Duration::from_millis(fresh),
            action: Duration::from_millis(action),
            ..Pace::default()
        },
        ..NukiConfig::default()
    }
}

#[tokio::test]
async fn a_lock_does_what_the_home_wants() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lock = Lock::at(&hub).await?;
    for (service, data, code, states, state, action) in [
        (
            "lock.unlock",
            json!({}),
            "1",
            &[2, 3][..],
            "unlocked",
            "unlock",
        ),
        ("lock.lock", json!({}), "2", &[4, 1], "locked", "lock"),
        ("lock.open", json!({}), "3", &[7, 5], "open", "unlatch"),
        (
            "nuki.lock_n_go",
            json!({}),
            "4",
            &[6, 4, 1],
            "locked",
            "lock_n_go",
        ),
        (
            "nuki.lock_n_go",
            json!({ "unlatch": true }),
            "5",
            &[7, 5],
            "open",
            "lock_n_go_unlatch",
        ),
    ] {
        let before = hub.state(FRONT_DOOR);
        let asked = hub.asks(service, data);
        assert_eq!(lock.is_told().await?, code, "{service}");
        assert_eq!(hub.state(FRONT_DOOR), before, "nothing is assumed");
        lock.tells("lockActionEvent", &format!("{code},172,0,0,0"))
            .await?;
        lock.moves(states).await?;
        hub.until_it_is(FRONT_DOOR, state).await?;
        assert!(!asked.is_finished(), "it has not answered yet");
        lock.tells("commandResponse", "0").await?;
        asked.await??;
        assert_eq!(hub.has("changed_by"), "Your home", "{service}");
        assert_eq!(hub.has("last_action"), action);
    }
    // Another program locks the door right after that.
    lock.tells("lockActionEvent", "2,172,0,0,0").await?;
    lock.moves(&[4, 1]).await?;
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    assert_eq!(hub.has("changed_by"), "Another program in your home");
    hub.stop().await
}

#[tokio::test]
async fn a_command_that_failed_says_so() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lock = Lock::at(&hub).await?;
    lock.moves(&[3]).await?;
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    for (code, sentence) in [
        ("66", "the lock is jammed — look at the door"),
        (
            "69",
            "the lock is doing something else at the moment — try it again",
        ),
        ("73", "the batteries of the lock are too weak — change them"),
        (
            "255",
            "the lock has not done it, and gives 255 as the reason — look at the door",
        ),
    ] {
        let asked = hub.asks("lock.lock", json!({}));
        assert_eq!(lock.is_told().await?, "2");
        lock.tells("commandResponse", code).await?;
        let said = error(asked.await?);
        assert!(said.contains(sentence), "{said}");
        assert_eq!(hub.state(FRONT_DOOR).as_deref(), Some("unlocked"));
    }
    let asked = hub.asks("lock.lock", json!({}));
    lock.is_told().await?;
    lock.moves(&[4, 254]).await?;
    lock.tells("commandResponse", "66").await?;
    assert!(error(asked.await?).contains("jammed"));
    hub.until_it_is(FRONT_DOOR, "jammed").await?;
    hub.stop().await
}

#[tokio::test]
async fn two_commands_at_once_go_out_one_after_the_other() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lock = Lock::at(&hub).await?;
    let first = hub.asks("lock.unlock", json!({}));
    assert_eq!(lock.is_told().await?, "1");
    let second = hub.asks("lock.lock", json!({}));
    // An answer that nobody understands is none.
    lock.tells("commandResponse", "done").await?;
    lock.moves(&[2]).await?;
    hub.until_it_is(FRONT_DOOR, "unlocking").await?;
    assert!(!first.is_finished() && !second.is_finished());
    // Each has the answer that is for it. One that comes twice is for nobody
    // else.
    lock.tells("commandResponse", "0").await?;
    first.await??;
    assert_eq!(lock.is_told().await?, "2");
    lock.tells("commandResponse", "66").await?;
    assert!(error(second.await?).contains("jammed"));
    lock.tells("commandResponse", "66").await?;
    lock.moves(&[254]).await?;
    hub.until_it_is(FRONT_DOOR, "jammed").await?;
    let third = hub.asks("lock.lock", json!({}));
    assert_eq!(lock.is_told().await?, "2");
    lock.tells("commandResponse", "0").await?;
    third.await??;
    hub.stop().await
}

#[tokio::test]
async fn a_command_that_waits_too_long_is_not_carried_out() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::with(&scratch, hurried(300, 60_000)).await?;
    let mut lock = Lock::at(&hub).await?;
    let first = hub.asks("lock.unlock", json!({}));
    assert_eq!(lock.is_told().await?, "1");
    let second = hub.asks("lock.open", json!({}));
    let said = error(second.await?);
    assert!(
        said.contains("busy for too long, so nothing was done"),
        "{said}"
    );
    lock.tells("commandResponse", "0").await?;
    first.await??;
    // The next thing it hears is the next thing somebody wants.
    let third = hub.asks("lock.lock", json!({}));
    assert_eq!(lock.is_told().await?, "2");
    lock.tells("commandResponse", "0").await?;
    third.await??;
    hub.stop().await
}

#[tokio::test]
async fn a_lock_that_does_not_answer_is_not_taken_for_locked() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::with(&scratch, hurried(10_000, 200)).await?;
    let mut lock = Lock::at(&hub).await?;
    lock.moves(&[3]).await?;
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    let asked = hub.asks("lock.lock", json!({}));
    assert_eq!(lock.is_told().await?, "2");
    let said = error(asked.await?);
    assert!(
        said.contains("has not said whether it has done it"),
        "{said}"
    );
    assert_eq!(hub.state(FRONT_DOOR).as_deref(), Some("unlocked"));
    hub.stop().await
}

#[tokio::test]
async fn a_lock_that_goes_in_the_middle_leaves_nobody_waiting() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lock = Lock::at(&hub).await?;
    let first = hub.asks("lock.unlock", json!({}));
    assert_eq!(lock.is_told().await?, "1");
    let second = hub.asks("lock.lock", json!({}));
    lock.moves(&[2]).await?;
    hub.until_it_is(FRONT_DOOR, "unlocking").await?;
    lock.loses_connection();
    let said = error(first.await?);
    assert!(said.contains("nobody knows whether it was"), "{said}");
    let said = error(second.await?);
    assert!(
        said.contains("not connected to your home, so nothing was done"),
        "{said}"
    );
    assert_eq!(hub.state(FRONT_DOOR).as_deref(), Some("unavailable"));
    hub.stop().await
}

/// The broker keeps for this lock what it misses. A command is not among it.
#[tokio::test]
async fn an_old_command_does_not_arrive_when_the_lock_is_back() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lock = Lock::arrive(&hub, ID, false).await?;
    lock.listen().await?;
    lock.introduce(&front_door()).await?;
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    lock.loses_connection();
    hub.until_it_is(FRONT_DOOR, "unavailable").await?;
    // The entity takes no command now, and somebody asks all the same.
    let gone = hub.call("lock.unlock", FRONT_DOOR, json!({})).await;
    drop(gone);
    let mut lock = Lock::arrive(&hub, ID, false).await?;
    lock.introduce(&front_door()).await?;
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    let asked = hub.asks("lock.lock", json!({}));
    assert_eq!(lock.is_told().await?, "2", "this one is new");
    lock.tells("commandResponse", "0").await?;
    asked.await??;
    hub.stop().await
}

/// The lock vanishes without the broker noticing, and somebody wants something
/// in that moment: the command must not wait at the broker.
#[tokio::test]
async fn a_command_is_sent_so_that_nobody_keeps_it() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lock = Lock::at(&hub).await?;
    let asked = hub.asks("lock.lock", json!({}));
    let heard = lock.hears().await?;
    assert_eq!((heard.qos, heard.retained), (0, false));
    lock.tells("commandResponse", "0").await?;
    asked.await??;
    hub.stop().await
}

/// The ten seconds that Nuki recommends begin when somebody has asked. A command
/// that has waited for the lock counts for what is left of them.
#[tokio::test]
async fn a_command_says_how_long_it_counts() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lock = Lock::at(&hub).await?;
    let mut ear = Ear::at(hub.address, &format!("nuki/{ID}/lockAction")).await?;
    let first = hub.asks("lock.unlock", json!({}));
    assert_eq!(lock.is_told().await?, "1");
    let second = hub.asks("lock.lock", json!({}));
    let (command, left) = ear.hears().await?;
    assert_eq!(command, "1");
    // Ten, or less on a machine that is very busy.
    assert!(matches!(left, Some(5..=10)), "{left:?}");
    // The lock takes more than a second.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    lock.tells("commandResponse", "0").await?;
    first.await??;
    assert_eq!(lock.is_told().await?, "2");
    let (command, left) = ear.hears().await?;
    assert_eq!(command, "2");
    assert!(matches!(left, Some(1..=9)), "{left:?}");
    lock.tells("commandResponse", "0").await?;
    second.await??;
    hub.stop().await
}

#[tokio::test]
async fn a_lock_that_takes_no_commands_says_where_to_allow_them() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lock = Lock::arrive(&hub, ID, true).await?;
    lock.introduce(&front_door()).await?;
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    let said = error(hub.call("lock.unlock", FRONT_DOOR, json!({})).await);
    assert!(said.contains("switch on `Allow locking`"), "{said}");
    hub.stop().await
}

#[tokio::test]
async fn whoever_waits_when_the_adapter_stops_is_told() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::start(&scratch).await?;
    let mut lock = Lock::at(&hub).await?;
    let first = hub.asks("lock.unlock", json!({}));
    lock.is_told().await?;
    hub.stop_listening().await?;
    let said = error(first.await?);
    assert!(
        said.contains("does not listen to the lock any more"),
        "{said}"
    );
    hub.stop().await
}

/// A lock that is so already answers that it is done, and tells of no state.
#[tokio::test]
async fn a_lock_that_nobody_knows_is_as_it_has_answered() -> TestResult {
    for (service, code, state) in [
        ("lock.lock", "2", "locked"),
        ("lock.unlock", "1", "unlocked"),
    ] {
        let scratch = Scratch::new()?;
        let hub = Hub::start(&scratch).await?;
        let mut lock = Lock::connect(&hub, &but(front_door(), &[("state", "")])).await?;
        hub.until_it_is(FRONT_DOOR, "unknown").await?;
        let asked = hub.asks(service, json!({}));
        assert_eq!(lock.is_told().await?, code);
        lock.tells("commandResponse", "0").await?;
        asked.await??;
        hub.until_it_is(FRONT_DOOR, state).await?;
        lock.says("state", "254").await?;
        hub.until_it_is(FRONT_DOOR, "jammed").await?;
        hub.stop().await?;
    }
    Ok(())
}

#[tokio::test]
async fn an_answer_that_may_be_for_something_else_says_nothing_about_the_door() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::with(&scratch, hurried(10_000, 300)).await?;
    let mut lock = Lock::connect(&hub, &but(front_door(), &[("state", "")])).await?;
    hub.until_it_is(FRONT_DOOR, "unknown").await?;
    // Neither an error nor something that leads to more than one state.
    for (service, answer) in [("lock.lock", "66"), ("lock.open", "0")] {
        let asked = hub.asks(service, json!({}));
        lock.is_told().await?;
        lock.tells("commandResponse", answer).await?;
        let _ = asked.await?;
    }
    // The first one has not been answered, and the answer can be for either.
    let first = hub.asks("lock.unlock", json!({}));
    lock.is_told().await?;
    assert!(error(first.await?).contains("has not said"));
    let second = hub.asks("lock.lock", json!({}));
    lock.is_told().await?;
    lock.tells("commandResponse", "0").await?;
    second.await??;
    lock.says("batteryChargeState", "50").await?;
    hub.until_it_is("sensor.front_door_battery", "50").await?;
    assert_eq!(hub.state(FRONT_DOOR).as_deref(), Some("unknown"));
    hub.stop().await
}
