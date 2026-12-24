// SPDX-License-Identifier: Apache-2.0
//! Locks behind a bridge.

use crate::bridge::{Behind, Bridge, Does, FRONT, front_door};
use crate::lock::{Lock, front_door as says};
use crate::support::{Events, FRONT_DOOR, Hub, Scratch, TestResult, error, pace};
use cave_home_lock::home::Pace;
use serde_json::json;
use std::time::Duration;

/// A home with the front door behind a bridge.
async fn house(pace: Pace) -> Result<(Scratch, Bridge, Hub), crate::support::TestError> {
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&[(FRONT, front_door())]).await?;
    let hub = Hub::with(&scratch, bridge.at(pace)).await?;
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    Ok((scratch, bridge, hub))
}

#[tokio::test]
async fn a_lock_behind_a_bridge_is_in_the_home() -> TestResult {
    let (_scratch, bridge, hub) = house(pace()).await?;
    let mut shown = hub.shown();
    shown.sort();
    let expected = [
        ("binary_sensor.front_door", "off"),
        ("binary_sensor.front_door_battery", "off"),
        ("binary_sensor.front_door_battery_charging", "off"),
        (FRONT_DOOR, "locked"),
        ("sensor.front_door_battery", "61"),
    ];
    assert_eq!(
        shown,
        expected.map(|(id, state)| (id.to_owned(), state.to_owned()))
    );
    bridge.happens(FRONT, "doorsensorState", 3);
    hub.until_it_is("binary_sensor.front_door", "on").await?;
    bridge.happens(FRONT, "state", 3);
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    assert_eq!(
        hub.has("changed_by"),
        json!(null),
        "a bridge does not say who"
    );
    // The lock itself is asked once. The rest is what the bridge remembers.
    bridge.is_asked("list", 5).await?;
    assert_eq!(bridge.asked("lockState").len(), 1);
    hub.stop().await?;
    assert_eq!(bridge.state().at_once, 1, "it can do one thing at a time");
    Ok(())
}

#[tokio::test]
async fn a_lock_behind_a_bridge_does_what_the_home_wants() -> TestResult {
    let (_scratch, bridge, hub) = house(pace()).await?;
    for (service, data, does, state, action) in [
        ("lock.unlock", json!({}), 3, "unlocked", "1"),
        ("lock.lock", json!({}), 1, "locked", "2"),
        ("lock.open", json!({}), 5, "open", "3"),
        ("nuki.lock_n_go", json!({}), 6, "unlocked", "4"),
        ("nuki.lock_n_go", json!({ "unlatch": true }), 5, "open", "5"),
    ] {
        bridge.state().does = Does::Its(does);
        hub.call(service, FRONT_DOOR, data).await?;
        hub.until_it_is(FRONT_DOOR, state).await?;
        assert_eq!(hub.has("changed_by"), "Your home", "{service}");
        let asked = bridge.asked("lockAction").pop().ok_or("no command")?;
        let expected = [
            ("action", action),
            ("deviceType", "4"),
            ("nowait", "0"),
            ("nukiId", "721482180"),
        ];
        let expected = expected.map(|(name, value)| (name.to_owned(), value.to_owned()));
        assert_eq!(asked, expected.into());
    }
    assert_eq!(bridge.asked("lockAction").len(), 5);
    hub.stop().await
}

#[tokio::test]
async fn a_bridge_says_that_something_failed_and_the_lock_says_why() -> TestResult {
    let (_scratch, bridge, hub) = house(pace()).await?;
    bridge.state().does = Does::Fails(254);
    let said = error(hub.call("lock.lock", FRONT_DOOR, json!({})).await);
    assert!(said.contains("the lock is jammed"), "{said}");
    assert_eq!(hub.state(FRONT_DOOR).as_deref(), Some("jammed"));
    bridge.state().does = Does::Fails(3);
    let said = error(hub.call("lock.lock", FRONT_DOOR, json!({})).await);
    assert!(said.contains("the lock has not done it"), "{said}");
    assert_eq!(hub.state(FRONT_DOOR).as_deref(), Some("unlocked"));
    hub.stop().await
}

#[tokio::test]
async fn a_busy_bridge_is_asked_again_for_as_long_as_somebody_expects_it() -> TestResult {
    let fresh = Duration::from_millis(1200);
    let (_scratch, bridge, hub) = house(Pace { fresh, ..pace() }).await?;
    {
        let mut state = bridge.state();
        state.does = Does::Its(3);
        state.is_busy = 1;
    }
    hub.call("lock.unlock", FRONT_DOOR, json!({})).await?;
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    bridge.state().is_busy = 1000;
    let said = error(hub.call("lock.lock", FRONT_DOOR, json!({})).await);
    assert!(
        said.contains("does not reach the lock, or is busy, so nothing was done"),
        "{said}"
    );
    let commands = bridge.asked("lockAction").len();
    assert!(commands <= 2 + 3, "none is made when it would be too late");
    bridge.state().is_busy = 0;
    bridge.is_asked("list", 3).await?;
    assert_eq!(
        bridge.asked("lockAction").len(),
        commands,
        "it is not tried later"
    );
    hub.stop().await
}

/// The way to the bridge is closed for a while, as it is with a bad WLAN.
#[tokio::test]
async fn a_command_does_not_arrive_when_nobody_expects_it_any_more() -> TestResult {
    let (short, long) = (Duration::from_millis(700), Duration::from_secs(30));
    for (fresh, goes_away) in [(short, false), (long, true)] {
        let pace = Pace {
            fresh,
            trust: long,
            ..pace()
        };
        let (_scratch, bridge, hub) = house(pace).await?;
        let full = bridge.takes_nobody().await?;
        let call = hub.asks("lock.unlock", json!({}));
        tokio::time::sleep(2 * short).await;
        if goes_away {
            call.abort();
        }
        let bridge = Bridge::takes_everybody(full)?;
        match call.await {
            Ok(called) => {
                let said = error(called);
                assert!(said.contains("nothing was done"), "{said}");
            }
            Err(ended) => assert!(goes_away && ended.is_cancelled()),
        }
        bridge.is_asked("list", 2).await?;
        assert_eq!(bridge.asked("lockAction").len(), 0, "{fresh:?}");
        assert_eq!(hub.state(FRONT_DOOR).as_deref(), Some("locked"));
        hub.stop().await?;
    }
    Ok(())
}

/// Somebody removes the lock from the bridge, and the home has not looked since.
#[tokio::test]
async fn a_command_for_a_lock_that_the_bridge_does_not_know_is_not_repeated() -> TestResult {
    let poll = Duration::from_secs(60 * 60);
    let (_scratch, bridge, hub) = house(Pace { poll, ..pace() }).await?;
    bridge.state().locks.clear();
    let said = error(hub.call("lock.lock", FRONT_DOOR, json!({})).await);
    assert!(said.contains("does not reach the lock"), "{said}");
    assert_eq!(bridge.asked("lockAction").len(), 1);
    hub.until_it_is(FRONT_DOOR, "unavailable").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_bridge_is_not_asked_all_the_time() -> TestResult {
    let poll = Duration::from_millis(200);
    let (_scratch, bridge, hub) = house(Pace { poll, ..pace() }).await?;
    bridge.is_asked("list", 1).await?;
    let started = tokio::time::Instant::now();
    bridge.is_asked("list", 3).await?;
    let time = started.elapsed();
    assert!(time >= 2 * poll, "{time:?}");
    hub.stop().await
}

#[tokio::test]
async fn a_bridge_that_does_not_answer_a_command_leaves_it_open() -> TestResult {
    let action = Duration::from_millis(300);
    let (_scratch, bridge, hub) = house(Pace { action, ..pace() }).await?;
    bridge.state().does = Does::Hangs;
    let first = hub.asks("lock.unlock", json!({}));
    bridge
        .until("the command", |bridge| {
            !bridge.asked("lockAction").is_empty()
        })
        .await?;
    let said = error(first.await?);
    assert!(
        said.contains("has not said whether it has done it"),
        "{said}"
    );
    assert_eq!(bridge.asked("lockAction").len(), 1, "it is not told twice");
    bridge.is_asked("list", 2).await?;
    assert_eq!(
        hub.state(FRONT_DOOR).as_deref(),
        Some("locked"),
        "the lock says so"
    );
    hub.stop().await
}

/// A bridge remembers `locked` for ever.
#[tokio::test]
async fn a_lock_without_batteries_is_not_locked() -> TestResult {
    let silence = Duration::from_millis(300);
    let (_scratch, bridge, hub) = house(Pace { silence, ..pace() }).await?;
    bridge.is_asked("list", 10).await?;
    assert_eq!(
        bridge.asked("lockState").len(),
        1,
        "the bridge hears it all the time"
    );
    bridge.reaches(FRONT, false);
    hub.until_it_is(FRONT_DOOR, "unavailable").await?;
    bridge.happens(FRONT, "state", 3);
    bridge.reaches(FRONT, true);
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    hub.stop().await
}

/// The hub starts, and the bridge remembers something from last week.
#[tokio::test]
async fn what_a_bridge_remembers_is_not_how_it_is() -> TestResult {
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&[(FRONT, front_door())]).await?;
    bridge.reaches(FRONT, false);
    let hub = Hub::with(&scratch, bridge.config()).await?;
    hub.until_it_is(FRONT_DOOR, "unavailable").await?;
    bridge.is_asked("list", 3).await?;
    assert_eq!(hub.state(FRONT_DOOR).as_deref(), Some("unavailable"));
    // Three times, because the bridge could have been busy, and then not again
    // for a while: that takes something from the batteries.
    assert_eq!(bridge.asked("lockState").len(), 3);
    hub.stop().await
}

/// It does not say which locks it hears. So the lock is asked, now and then.
#[tokio::test]
async fn a_bridge_that_does_not_say_what_it_hears_is_no_reason_to_trust_it() -> TestResult {
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&[(FRONT, front_door())]).await?;
    bridge.state().tells_range = false;
    let silence = Duration::from_millis(300);
    let hub = Hub::with(&scratch, bridge.at(Pace { silence, ..pace() })).await?;
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    bridge.is_asked("lockState", 2).await?;
    assert_eq!(hub.state(FRONT_DOOR).as_deref(), Some("locked"));
    bridge.reaches(FRONT, false);
    hub.until_it_is(FRONT_DOOR, "unavailable").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_bridge_that_starts_again_changes_nothing_if_it_is_quick() -> TestResult {
    let trust = Duration::from_secs(30);
    let (_scratch, bridge, hub) = house(Pace { trust, ..pace() }).await?;
    let mut changes = Events::of(&hub.home, "state_changed");
    let off = bridge.loses_power().await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let bridge = Bridge::back(off).await?;
    bridge.happens(FRONT, "batteryChargeState", 60);
    hub.until_it_is("sensor.front_door_battery", "60").await?;
    assert_eq!(changes.states_of(FRONT_DOOR), [""; 0]);
    hub.stop().await
}

/// It is there again, and has not heard anything of its locks yet.
#[tokio::test]
async fn a_bridge_that_has_forgotten_its_locks_is_no_reason_not_to_know() -> TestResult {
    let (_scratch, bridge, hub) = house(pace()).await?;
    let mut changes = Events::of(&hub.home, "state_changed");
    // The lock can say more than the bridge.
    if let Some(lock) = bridge.state().locks.get_mut(&FRONT) {
        lock.is["state"] = json!(3);
    }
    bridge.forgets();
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    assert_eq!(changes.states_of(FRONT_DOOR), ["unlocked"]);
    // The lock is gone as well, and the bridge knows nothing of it.
    bridge.reaches(FRONT, false);
    bridge.forgets();
    hub.until_it_is(FRONT_DOOR, "unavailable").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_bridge_without_power_knows_nothing() -> TestResult {
    let (_scratch, bridge, hub) = house(pace()).await?;
    let off = bridge.loses_power().await;
    hub.until_it_is(FRONT_DOOR, "unavailable").await?;
    let bridge = Bridge::back(off).await?;
    let before = bridge.asked("lockState").len();
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    assert!(
        bridge.asked("lockState").len() > before,
        "the lock itself says so"
    );
    hub.stop().await
}

#[tokio::test]
async fn a_lock_that_the_bridge_does_not_know_any_more_is_gone() -> TestResult {
    let scratch = Scratch::new()?;
    let cellar = Behind {
        name: "Cellar",
        ..front_door()
    };
    let bridge = Bridge::start(&[(FRONT, front_door()), (7, cellar)]).await?;
    let hub = Hub::with(&scratch, bridge.config()).await?;
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    hub.until_it_is("lock.cellar", "locked").await?;
    let mut changes = Events::of(&hub.home, "state_changed");
    bridge.state().locks.remove(&FRONT);
    hub.until_it_is(FRONT_DOOR, "unavailable").await?;
    bridge.is_asked("list", 2).await?;
    assert_eq!(changes.states_of("lock.cellar"), [""; 0]);
    hub.stop().await
}

/// A lock of the third generation can have both. Its own connection says who
/// was at the door.
#[tokio::test]
async fn a_lock_that_is_reached_in_two_ways_is_there_once() -> TestResult {
    let (_scratch, bridge, hub) = house(pace()).await?;
    let mut lock = Lock::connect(&hub, &says()).await?;
    hub.until_it_is("sensor.front_door_battery", "74").await?;
    assert_eq!(hub.home.devices().list().len(), 1);
    // The bridge has nothing to say any more, and its lock is not asked.
    let asked = bridge.asked("lockState").len();
    bridge.happens(FRONT, "state", 3);
    bridge.is_asked("list", 3).await?;
    assert_eq!(hub.state(FRONT_DOOR).as_deref(), Some("locked"));
    assert_eq!(bridge.asked("lockState").len(), asked);
    let call = hub.asks("lock.unlock", json!({}));
    assert_eq!(lock.is_told().await?, "1");
    lock.tells("commandResponse", "0").await?;
    call.await??;
    assert_eq!(bridge.asked("lockAction").len(), 0);
    // It loses its connection, and the bridge still reaches it.
    lock.loses_connection();
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    assert_eq!(
        hub.state("sensor.front_door_battery").as_deref(),
        Some("61")
    );
    bridge.state().does = Does::Its(1);
    hub.call("lock.lock", FRONT_DOOR, json!({})).await?;
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    hub.stop().await
}

/// A house with a second lock, in the cellar.
fn two_locks() -> [(u64, Behind); 2] {
    let cellar = Behind {
        name: "Cellar",
        ..front_door()
    };
    [(7, cellar), (FRONT, front_door())]
}

/// The battery of the lock in the cellar is empty, and the bridge looks for it
/// for a long time whenever it is asked.
#[tokio::test]
async fn nobody_waits_at_the_door_because_another_lock_is_gone() -> TestResult {
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&two_locks()).await?;
    let pace = Pace {
        silence: Duration::from_millis(300),
        fresh: Duration::from_secs(5),
        ..pace()
    };
    let hub = Hub::with(&scratch, bridge.at(pace)).await?;
    hub.until_it_is("lock.cellar", "locked").await?;
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    bridge.state().searches = Duration::from_secs(20);
    bridge.reaches(7, false);
    bridge.is_asked("lockState", 1).await?;
    bridge.state().does = Does::Its(3);
    hub.call("lock.unlock", FRONT_DOOR, json!({})).await?;
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    // The question for the other one is not forgotten.
    bridge.state().searches = Duration::ZERO;
    hub.until_it_is("lock.cellar", "unavailable").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_bridge_that_has_looked_for_long_is_not_asked_to_look_again() -> TestResult {
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&two_locks()).await?;
    bridge.reaches(7, false);
    bridge.state().searches = Duration::from_millis(1200);
    let hub = Hub::with(&scratch, bridge.config()).await?;
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    let asked = bridge.asked("lockState").into_iter();
    let asked = asked.filter(|with| with["nukiId"] == "7");
    assert_eq!(asked.count(), 1);
    assert_eq!(hub.state("lock.cellar").as_deref(), Some("unavailable"));
    hub.stop().await
}
