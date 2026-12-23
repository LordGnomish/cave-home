// SPDX-License-Identifier: Apache-2.0
//! When something is written, and what a calendar that is set does.

use super::{Home, SECOND, TestResult, at, for_seconds, message, state, subscribe, time_left};
use cave_home_mqtt::broker::kept::Pressing;
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::storage::{SaveTimes, Schedule};
use std::time::{Duration, Instant};

const HOUR: Duration = Duration::from_secs(3600);

#[test]
fn what_is_said_once_is_written_after_a_second_and_once_a_minute() {
    let start = Instant::now();
    let mut schedule = Schedule::new(SaveTimes::DEFAULT);
    let due = |schedule: &Schedule| schedule.due().map(|due| (due - start).as_secs());
    assert_eq!(due(&schedule), None);
    schedule.changed(Pressing::Soon, start + 10 * SECOND);
    schedule.changed(Pressing::Soon, start + 10 * SECOND + SECOND / 2);
    assert_eq!(due(&schedule), Some(11));
    schedule.begins(start + 11 * SECOND);
    assert!(!schedule.ended(false, start + 12 * SECOND));
    assert_eq!(due(&schedule), None);
    // The next one a minute later, and the one after that at once.
    schedule.changed(Pressing::Soon, start + 13 * SECOND);
    assert_eq!(due(&schedule), Some(71));
    schedule.begins(start + 71 * SECOND);
    schedule.changed(Pressing::Soon, start + 200 * SECOND);
    assert_eq!(due(&schedule), Some(201));
}

#[test]
fn what_is_soon_replaced_is_written_every_five_minutes_and_holds_up_nothing() {
    let start = Instant::now();
    let mut schedule = Schedule::new(SaveTimes::DEFAULT);
    let due = |schedule: &Schedule| schedule.due().map(|due| (due - start).as_secs());
    for second in 0..300 {
        schedule.changed(Pressing::Later, start + second * SECOND);
        assert_eq!(due(&schedule), Some(300));
    }
    schedule.begins(start + 300 * SECOND);
    schedule.changed(Pressing::Later, start + 301 * SECOND);
    schedule.changed(Pressing::Soon, start + 302 * SECOND);
    assert_eq!(due(&schedule), Some(303));
    schedule.begins(start + 303 * SECOND);
    // It has been written with the other one.
    assert_eq!(due(&schedule), None);
}

#[test]
fn a_disk_that_fails_is_tried_again_ever_more_rarely() {
    let start = Instant::now();
    let mut now = start;
    let mut schedule = Schedule::new(SaveTimes::DEFAULT);
    schedule.changed(Pressing::Soon, now);
    let mut pauses = Vec::new();
    for attempt in 0..9 {
        schedule.begins(now);
        // It is news the first time.
        assert_eq!(schedule.ended(true, now), attempt == 0);
        schedule.changed(Pressing::Soon, now);
        let next = schedule.due().unwrap_or(now);
        pauses.push((next - now).as_secs() / 60);
        now = next;
    }
    assert_eq!(pauses, [1, 2, 4, 8, 16, 32, 60, 60, 60]);
    schedule.begins(now);
    // And when it works again.
    assert!(schedule.ended(false, now));
    assert_eq!(schedule.due(), None);
    schedule.changed(Pressing::Soon, now + 100 * SECOND);
    assert_eq!(schedule.due(), Some(now + 101 * SECOND));
}

#[test]
fn how_soon_something_has_to_be_on_disk() -> TestResult {
    let mut home = Home::new()?;
    let mut expect = |what: &str, pressing, change: &mut dyn FnMut(&mut Home)| {
        change(&mut home);
        assert_eq!(home.broker.take_pressing(), pressing, "{what}");
        assert_eq!(home.broker.take_pressing(), None, "{what}");
        home.save().map(|_| ())
    };
    let (soon, later) = (Some(Pressing::Soon), Some(Pressing::Later));
    expect("nothing", None, &mut |_| {})?;
    expect("a session that is not kept", None, &mut |home| {
        home.connect("hub", 0);
    })?;
    expect("the first message of a topic", soon, &mut |home| {
        home.publish("hub", state("meter", "1"));
    })?;
    expect("the next one", later, &mut |home| {
        home.publish("hub", state("meter", "2"));
    })?;
    expect("one that is not retained", None, &mut |home| {
        home.publish("hub", message("meter", "3"));
    })?;
    expect("the last one", soon, &mut |home| {
        home.publish("hub", state("meter", ""));
    })?;
    expect("a session", soon, &mut |home| {
        home.connect("valve", 3600);
    })?;
    expect("a subscription", soon, &mut |home| {
        home.broker
            .handle("valve", subscribe("valve", QoS::AtLeastOnce));
    })?;
    // Devices subscribe every time they connect.
    expect("the same subscription", None, &mut |home| {
        home.broker
            .handle("valve", subscribe("valve", QoS::AtLeastOnce));
    })?;
    let command = || at(QoS::AtLeastOnce, 1, message("valve", "open"));
    expect("a message to one who is there", later, &mut |home| {
        home.publish("hub", command());
    })?;
    expect("its acknowledgement", later, &mut |home| {
        home.broker.handle("valve", super::puback(1));
    })?;
    expect("the client leaves", later, &mut |home| {
        home.broker.network_disconnect("valve");
    })?;
    expect("a message to one who is away", soon, &mut |home| {
        home.publish("hub", command());
    })?;
    expect("the client is back and has it", later, &mut |home| {
        home.connect("valve", 3600);
        home.broker.handle("valve", super::puback(2));
    })?;
    expect("the session ends", soon, &mut |home| {
        home.connect("valve", 0);
    })?;
    Ok(())
}

/// The calendar is an hour or years behind or ahead when the hub is back. A
/// small computer without a battery for its clock begins at some day in the past
/// each time.
#[test]
fn a_calendar_that_is_wrong_after_a_restart() -> TestResult {
    for (set, left) in [
        // By the calendar no time has passed, and nobody knows how much has.
        (-1_710_000_000_000, Some(1000)),
        (-3_600_000, Some(1000)),
        (0, Some(1000)),
        (100_000, Some(900)),
        (3_600_000, None),
    ] {
        let mut home = Home::new()?;
        home.connect("hub", 0);
        home.connect("valve", 1000);
        home.publish("hub", for_seconds(1000, state("weather", "rain")));
        home.publish("hub", state("lamp", "on"));
        let mut home = {
            home.broker.network_disconnect("valve");
            home.save_as(true)?;
            home.clock.calendar = home.clock.calendar.saturating_add_signed(set);
            home.power_cut(Duration::ZERO)?
        };
        let retained = home.retained("#");
        assert_eq!(retained[0], state("lamp", "on"));
        assert_eq!(retained.get(1).and_then(time_left), left, "{set}");
        assert_eq!(home.broker.session_count(), usize::from(left.is_some()));
        // From here on time passes as it does.
        if let Some(left) = left {
            home.wait(Duration::from_secs(u64::from(left - 1)));
            assert_eq!(home.broker.session_count(), 1, "{set}");
            home.wait(SECOND);
            assert_eq!(home.broker.session_count(), 0, "{set}");
            assert_eq!(home.retained("#").len(), 1);
        }
    }
    Ok(())
}

/// The hub has started with a wrong calendar, which is then put right while it
/// runs.
#[test]
fn a_calendar_that_is_set_while_the_home_is_running() -> TestResult {
    for set in [1_000_000_000_000, -1_000_000_000_000, 11_000, -11_000] {
        let mut home = Home::new()?;
        home.connect("hub", 0);
        home.connect("valve", 1000);
        home.broker.network_disconnect("valve");
        home.publish("hub", for_seconds(1000, state("weather", "rain")));
        home.save()?;
        home.clock.calendar = home.clock.calendar.saturating_add_signed(set);
        home.wait(100 * SECOND);
        // Something else has changed, and not that.
        home.publish("hub", state("lamp", "on"));
        let mut home = home.restart(&["hub"], 100 * SECOND)?;
        let left = home.retained("weather").first().and_then(time_left);
        assert_eq!(left, Some(800), "{set}");
        home.wait(799 * SECOND);
        assert_eq!(home.broker.session_count(), 1, "{set}");
        home.wait(SECOND);
        assert_eq!(home.broker.session_count(), 0, "{set}");
    }
    Ok(())
}

/// Many restarts, some of them with a calendar that has been set forward or
/// back, and what has no end is there each time.
#[test]
fn restarts_in_a_row_with_a_calendar_that_jumps() -> TestResult {
    let mut home = Home::new()?;
    home.connect("valve", u32::MAX);
    home.broker
        .handle("valve", subscribe("valve", QoS::AtLeastOnce));
    home.broker.network_disconnect("valve");
    home.connect("hub", 0);
    home.publish("hub", state("name", "Zuhause"));
    home.publish("hub", for_seconds(u32::MAX, state("long", "1")));
    let hours = [0, 5, -3, 400, -1000, 1, -1, 24, 0, 8760];
    for (number, set) in (1..).zip(hours) {
        home.connect("hub", 0);
        let command = message("valve", &number.to_string());
        home.publish("hub", at(QoS::AtLeastOnce, number, command));
        home.clock.calendar = home.clock.calendar.saturating_add_signed(set * 3_600_000);
        home = if number % 2 == 0 {
            home.restart(&["hub"], SECOND)?
        } else {
            home.save()?;
            home.power_cut(HOUR)?
        };
        assert_eq!(home.retained("#").len(), 2, "{number}");
        let valve = home.known().clients.remove("valve").ok_or("no session")?;
        let waiting: Vec<_> = valve
            .messages
            .into_values()
            .map(|kept| kept.message)
            .collect();
        let waiting = super::exchanges(&waiting);
        assert_eq!(waiting.len(), usize::from(number), "{waiting:?}");
        assert_eq!(waiting.last(), Some(&(None, false, &*number.to_string())));
    }
    Ok(())
}

/// A time so long that no clock gets there is never.
#[test]
fn times_without_an_end() {
    const EVER: Duration = Duration::MAX;
    let now = Instant::now();
    let with = |soon, apart, later| Schedule::new(SaveTimes { soon, apart, later });
    let mut schedule = with(SECOND, SECOND, EVER);
    schedule.changed(Pressing::Later, now);
    assert_eq!(schedule.due(), None);
    // It goes with whatever comes first.
    schedule.changed(Pressing::Soon, now);
    assert_eq!(schedule.due(), Some(now + SECOND));

    let mut schedule = with(EVER, SECOND, SECOND);
    schedule.changed(Pressing::Soon, now);
    assert_eq!(schedule.due(), None);
    schedule.changed(Pressing::Later, now);
    assert_eq!(schedule.due(), Some(now + SECOND));

    let mut schedule = with(SECOND, EVER, HOUR);
    schedule.changed(Pressing::Soon, now);
    assert_eq!(schedule.due(), Some(now + SECOND));
    schedule.begins(now + SECOND);
    assert!(!schedule.ended(false, now + SECOND));
    schedule.changed(Pressing::Soon, now + SECOND);
    assert_eq!(schedule.due(), None);
    // And a disk that has failed is not tried again.
    schedule.begins(now + SECOND);
    assert!(schedule.ended(true, now + SECOND));
    schedule.changed(Pressing::Later, now + SECOND);
    assert_eq!(schedule.due(), None);
}
