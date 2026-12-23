// SPDX-License-Identifier: Apache-2.0
//! The clock of a home: the time it shows, in the zone the home stands in.

use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use cave_home_automation::clock::{Clock, TestClock};
use cave_home_automation::{InMemoryEventBus, StateMachine};
use std::collections::BTreeMap;
use time::macros::datetime;

use crate::support::TestResult;

/// The same moment in five places: with summer time, without, and with a zone
/// that is not whole hours away from the others.
#[test]
fn a_clock_shows_the_time_of_its_zone() -> TestResult {
    let summer = TestClock::at(datetime!(2027-07-01 12:00:00 UTC)).clock();
    let winter = TestClock::at(datetime!(2027-01-15 12:00:00 UTC)).clock();
    for (zone, in_summer, in_winter) in [
        ("Europe/Istanbul", "15:00 +3:00", "15:00 +3:00"),
        ("Europe/Berlin", "14:00 +2:00", "13:00 +1:00"),
        ("America/New_York", "8:00 -4:00", "7:00 -5:00"),
        ("Asia/Kathmandu", "17:45 +5:45", "17:45 +5:45"),
        ("UTC", "12:00 +0:00", "12:00 +0:00"),
    ] {
        for (clock, expected) in [(&summer, in_summer), (&winter, in_winter)] {
            let clock = clock.clone().in_zone(zone)?;
            let now = clock.now();
            let (hours, minutes, _) = now.offset().as_hms();
            let shown = format!(
                "{}:{:02} {hours:+}:{:02}",
                now.hour(),
                now.minute(),
                minutes.abs()
            );
            assert_eq!(shown, expected, "{zone}");
            assert_eq!(clock.zone(), Some(zone));
        }
    }
    Ok(())
}

#[test]
fn a_zone_that_does_not_exist_is_told() {
    for name in ["Europe/Istanbu", "Istanbul", "", "+03:00", "../UTC"] {
        let unknown = Clock::system().in_zone(name).err();
        assert_eq!(
            unknown.map(|unknown| unknown.to_string()).as_deref(),
            Some(
                format!("there is no time zone `{name}`; a name looks like `Europe/Istanbul`")
                    .as_str()
            )
        );
    }
}

/// What the next test reads.
#[test]
fn says_its_zone() {
    let clock = Clock::system();
    println!("<{:?} {}>", clock.zone(), clock.now().offset());
}

/// The zone of a computer is what its environment or its settings say. It
/// cannot be changed inside a running program, so another one is asked.
#[test]
fn without_a_name_it_is_the_zone_of_the_computer() -> TestResult {
    for (zone, expected) in [
        ("Asia/Kathmandu", "<Some(\"Asia/Kathmandu\") +05:45:00>"),
        ("Europe/Istanbul", "<Some(\"Europe/Istanbul\") +03:00:00>"),
        // The computer itself goes by UTC then.
        ("Nowhere/Nothing", "+00:00:00>"),
    ] {
        let output = Command::new(std::env::current_exe()?)
            .args(["clock::says_its_zone", "--exact", "--nocapture"])
            .env("TZ", zone)
            .output()?;
        let said = String::from_utf8(output.stdout)?;
        assert!(said.contains(expected), "{zone}: {said}");
    }
    Ok(())
}

/// A test clock goes with the time of Tokio, which stands still in a test
/// until everybody waits.
#[tokio::test(start_paused = true)]
async fn a_test_turns_its_clock() -> TestResult {
    let start = datetime!(2026-12-24 06:00:00 UTC);
    let hands = TestClock::at(start);
    let clock = hands.clock().in_zone("Europe/Istanbul")?;
    assert_eq!(clock.now(), start);
    tokio::time::sleep(Duration::from_secs(90)).await;
    assert_eq!(clock.now(), start + Duration::from_secs(90));
    hands.pass(Duration::from_secs(3600));
    assert_eq!(clock.now(), start + Duration::from_secs(3690));
    hands.set(datetime!(2026-12-24 05:00:00 UTC));
    assert_eq!(clock.now(), datetime!(2026-12-24 05:00:00 UTC));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(clock.now(), datetime!(2026-12-24 05:00:01 UTC));
    Ok(())
}

/// When a state has changed is told by the clock of the home.
#[test]
fn a_state_changes_by_the_clock_of_the_home() -> TestResult {
    let start = datetime!(2026-12-24 06:00:00 UTC);
    let hands = TestClock::at(start);
    let clock = hands.clock().in_zone("Asia/Kathmandu")?;
    let states = StateMachine::with_clock(Arc::new(InMemoryEventBus::new()), clock);
    assert_eq!(states.clock().zone(), Some("Asia/Kathmandu"));
    let set = |state: &str| states.async_set("light.a", state, BTreeMap::new(), false, None);
    set("on")?;
    hands.pass(Duration::from_secs(600));
    set("on")?;
    let state = states.get("light.a").ok_or("the state is there")?;
    let since = state.last_reported - state.last_changed;
    assert!(
        (600..=660).contains(&since.whole_seconds()),
        "{since} since it changed"
    );
    assert!(state.last_changed - start < Duration::from_secs(60));
    Ok(())
}
