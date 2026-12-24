// SPDX-License-Identifier: Apache-2.0
//! More heat for a while, and the way back from it.

use crate::bridge::{HEATING, HOT_WATER};
use crate::log::{Log, own};
use crate::support::{Hub, TestResult, impatient, quick, within};
use crate::vitocal::{Mood, Vitocal, winter};
use cave_home_hub::{Clock, TestClock};
use cave_home_hvac::home::{ExtraHeat, HeatPumps, NotStarted, Open3e};
use serde_json::{Value, json};
use std::time::Duration;
use time::macros::datetime;

const EXTRA: &str = "switch.heat_pump_extra_heat";
const FILE: &str = "heat-pump-extra-heat.json";

/// A hub with a clock that the test turns, and a heat pump on a day in winter.
async fn at_noon() -> Result<(Hub, TestClock, Vitocal), crate::support::TestError> {
    let hands = TestClock::at(datetime!(2026-02-03 12:00 UTC));
    let mut hub = Hub::by_clock(hands.clock()).await?;
    hub.look_after(vec![Open3e::default().table()], quick())
        .await?;
    let pump = Vitocal::connect(hub.address, winter()).await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.until_it_has(HEATING, "temperature", json!(21.0))
        .await?;
    hub.until_it_is(EXTRA, "off").await?;
    Ok((hub, hands, pump))
}

/// Wait until the extra heat ends in this `minute`. The clock of the test goes on by
/// itself, so on a busy computer it is not the first second of it.
async fn until_the_minute(hub: &Hub, minute: &str) -> TestResult {
    hub.until(minute, |hub| {
        let until = hub.attribute(EXTRA, "until");
        until
            .as_str()
            .is_some_and(|until| until.starts_with(minute))
    })
    .await
}

#[tokio::test]
async fn the_hot_water_gets_warmer_for_two_hours() -> TestResult {
    let (hub, hands, pump) = at_noon().await?;
    hub.call("switch.turn_on", EXTRA, json!({})).await?;
    hub.until_it_is(EXTRA, "on").await?;
    assert_eq!(hub.state(HOT_WATER).as_deref(), Some("52"));
    until_the_minute(&hub, "2026-02-03T14:00:").await?;
    hands.pass(Duration::from_secs(119 * 60));
    // Nothing happens before the time is over: this is sent after it.
    hub.call("switch.turn_on", "switch.heat_pump_quiet_times", json!({}))
        .await?;
    assert_eq!(pump.written().len(), 2);
    hands.pass(Duration::from_secs(60));
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.until_it_is(EXTRA, "off").await?;
    assert_eq!(pump.written().last(), Some(&json!([[396, 47]])));
    hub.until("the end of the file", |hub| {
        !hub.scratch.path().join(FILE).exists()
    })
    .await?;
    hub.stop().await
}

#[tokio::test]
async fn somebody_can_say_how_much_and_how_long() -> TestResult {
    let (hub, hands, pump) = at_noon().await?;
    let wish = json!({ "duration": "00:30:00", "hot_water": 55, "rooms_by": 1 });
    hub.call("heat_pump.extra_heat", EXTRA, wish).await?;
    assert_eq!(
        pump.written(),
        [json!([[396, 55]]), json!([["424.Standard", 22]])]
    );
    hub.until_it_is(EXTRA, "on").await?;
    // Once more, with less: the way back is still the one to the beginning.
    let less = json!({ "duration": { "minutes": 10 }, "hot_water": 50 });
    hub.call("heat_pump.extra_heat", EXTRA, less).await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    hands.pass(Duration::from_secs(10 * 60));
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.until_it_has(HEATING, "temperature", json!(21.0))
        .await?;
    // It cannot be made colder with this, nor something else than a heat pump
    // warmer.
    let why = hub
        .refused("heat_pump.extra_heat", EXTRA, json!({ "hot_water": 40 }))
        .await?;
    assert!(why.contains("that warm already"), "{why}");
    let quiet = "switch.heat_pump_quiet_times";
    assert!(
        hub.refused("heat_pump.extra_heat", quiet, json!({}))
            .await
            .is_ok()
    );
    let odd = hub
        .refused("heat_pump.extra_heat", EXTRA, json!({ "rooms_by": 40 }))
        .await?;
    assert!(odd.contains("rooms_by"), "{odd}");
    hub.stop().await
}

#[tokio::test]
async fn it_ends_when_somebody_ends_it() -> TestResult {
    let (hub, _hands, pump) = at_noon().await?;
    hub.call("switch.turn_on", EXTRA, json!({})).await?;
    hub.call("switch.turn_off", EXTRA, json!({})).await?;
    // The answer came when it was as before.
    assert_eq!(hub.state(HOT_WATER).as_deref(), Some("47"));
    assert_eq!(pump.written(), [json!([[396, 52]]), json!([[396, 47]])]);
    hub.until_it_is(EXTRA, "off").await?;
    hub.call("switch.turn_off", EXTRA, json!({})).await?;
    assert_eq!(pump.written().len(), 2);
    hub.stop().await
}

#[tokio::test]
async fn it_finds_its_way_back_after_a_restart_in_the_middle() -> TestResult {
    // The restart takes a minute, and then it goes on; or three hours, and then
    // it is over.
    for (away, is_over) in [(60, false), (3 * 60 * 60, true)] {
        let (mut hub, hands, pump) = at_noon().await?;
        hub.call("switch.turn_on", EXTRA, json!({})).await?;
        hub.restart(hands.clock()).await?;
        hands.pass(Duration::from_secs(away));
        hub.look_after(vec![Open3e::default().table()], quick())
            .await?;
        if !is_over {
            hub.until_it_is(EXTRA, "on").await?;
            assert_eq!(hub.state(HOT_WATER).as_deref(), Some("52"));
            hands.pass(Duration::from_secs(2 * 60 * 60));
        }
        hub.until_it_is(HOT_WATER, "47").await?;
        hub.until_it_is(EXTRA, "off").await?;
        assert_eq!(pump.written(), [json!([[396, 52]]), json!([[396, 47]])]);
        hub.stop().await?;
    }
    Ok(())
}

/// A small computer without a clock of its own may believe that it is 1970
/// when it starts. Nothing lasts longer than was wished because of that.
#[tokio::test]
async fn a_clock_that_was_set_back_does_not_make_it_longer() -> TestResult {
    let (mut hub, hands, _pump) = at_noon().await?;
    hub.call("switch.turn_on", EXTRA, json!({})).await?;
    hub.restart(hands.clock()).await?;
    hands.set(datetime!(1970-01-01 00:10 UTC));
    hub.look_after(vec![Open3e::default().table()], quick())
        .await?;
    hub.until_it_has(EXTRA, "until", json!("1970-01-01T02:10:00+00:00"))
        .await?;
    hands.pass(Duration::from_secs(2 * 60 * 60));
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.stop().await
}

#[tokio::test]
async fn what_somebody_changes_meanwhile_stays() -> TestResult {
    let (hub, hands, pump) = at_noon().await?;
    hub.call(
        "heat_pump.extra_heat",
        EXTRA,
        json!({ "hot_water": 55, "rooms_by": 1 }),
    )
    .await?;
    hub.until_it_is(EXTRA, "on").await?;
    // At the device.
    pump.changes(396, "", json!(42.0));
    hub.until_it_is(HOT_WATER, "42").await?;
    hands.pass(Duration::from_secs(3 * 60 * 60));
    hub.until_it_has(HEATING, "temperature", json!(21.0))
        .await?;
    hub.until_it_is(EXTRA, "off").await?;
    assert_eq!(pump.written().last(), Some(&json!([["424.Standard", 21]])));
    assert_eq!(hub.state(HOT_WATER).as_deref(), Some("42"));
    hub.stop().await
}

#[tokio::test]
async fn a_heat_pump_that_was_away_at_the_end_is_set_back_when_it_returns() -> TestResult {
    let (hub, hands, pump) = at_noon().await?;
    hub.call("switch.turn_on", EXTRA, json!({})).await?;
    let model = pump.goes().await?;
    hub.until_it_is(EXTRA, "unavailable").await?;
    hands.pass(Duration::from_secs(3 * 60 * 60));
    let pump = Vitocal::connect(hub.address, model).await?;
    pump.until("the way back", |model| {
        model.written.last() == Some(&json!([[396, 47]]))
    })
    .await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.stop().await
}

#[tokio::test]
async fn the_way_back_is_tried_until_it_is_done() -> TestResult {
    let hands = TestClock::at(datetime!(2026-02-03 12:00 UTC));
    let mut hub = Hub::by_clock(hands.clock()).await?;
    hub.look_after(vec![Open3e::default().table()], impatient())
        .await?;
    let pump = Vitocal::connect(hub.address, winter()).await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.until_it_is(EXTRA, "off").await?;
    hub.call("switch.turn_on", EXTRA, json!({})).await?;
    pump.with(|model| model.mood = Mood::Stubborn);
    // Whoever ends it hears that it has not worked.
    let why = hub.refused("switch.turn_off", EXTRA, json!({})).await?;
    assert!(why.contains("has not done it"), "{why}");
    pump.until("a second try", |model| model.written.len() >= 3)
        .await?;
    pump.with(|model| model.mood = Mood::Willing);
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.stop().await
}

#[tokio::test]
async fn half_of_it_is_nothing() -> TestResult {
    let hands = TestClock::at(datetime!(2026-02-03 12:00 UTC));
    let mut hub = Hub::by_clock(hands.clock()).await?;
    let mut pace = impatient();
    pace.between_writes = Duration::from_millis(500);
    hub.look_after(vec![Open3e::default().table()], pace)
        .await?;
    let pump = Vitocal::connect(hub.address, winter()).await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.until_it_has(HEATING, "temperature", json!(21.0))
        .await?;
    let home = hub.home.clone();
    let wish = json!({ "hot_water": 55, "rooms_by": 1 });
    let call = tokio::spawn(async move {
        crate::support::call(home, "heat_pump.extra_heat", EXTRA, wish).await
    });
    hub.until_it_is(HOT_WATER, "55").await?;
    pump.with(|model| model.mood = Mood::Stubborn);
    assert!(call.await?.is_err());
    pump.with(|model| model.mood = Mood::Willing);
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.until_it_is(EXTRA, "off").await?;
    hub.stop().await
}

/// The way back is known before anything is raised: with a file that cannot be
/// written nothing is.
#[tokio::test]
async fn without_a_note_of_the_way_back_nothing_is_raised() -> TestResult {
    let (hub, _hands, pump) = at_noon().await?;
    std::fs::create_dir(hub.scratch.path().join(format!(".{FILE}.unfinished")))?;
    let why = hub.refused("switch.turn_on", EXTRA, json!({})).await?;
    assert!(why.contains("changed nothing"), "{why}");
    assert_eq!(pump.written(), Vec::<Value>::new());
    hub.stop().await
}

#[tokio::test]
async fn a_damaged_note_is_not_thrown_away() -> TestResult {
    let hub = Hub::empty().await?;
    std::fs::write(hub.scratch.path().join(FILE), "{ half")?;
    let config = hub.config(Vec::new(), quick()).await?;
    let started = HeatPumps::start(config, &hub.home).await;
    assert!(matches!(started, Err(NotStarted::WayBack { .. })));
    assert!(hub.scratch.path().join(FILE).exists());
    hub.stop().await
}

#[tokio::test]
async fn how_much_it_is_usually_is_in_the_settings() -> TestResult {
    let mut hub = Hub::empty().await?;
    let mut config = hub.config(vec![Open3e::default().table()], quick()).await?;
    config.extra_heat =
        serde_json::from_value::<ExtraHeat>(json!({ "hot_water_by": 30, "rooms_by": 0.5 }))?;
    hub.start(config).await?;
    let pump = Vitocal::connect(hub.address, winter()).await?;
    hub.until_it_has(HEATING, "temperature", json!(21.0))
        .await?;
    hub.until_it_is(HOT_WATER, "47").await?;
    hub.call("switch.turn_on", EXTRA, json!({})).await?;
    // Not more than the heat pump takes.
    assert_eq!(
        pump.written(),
        [json!([[396, 60]]), json!([["424.Standard", 21.5]])]
    );
    hub.restart(Clock::system()).await?;
    hub.stop().await
}

/// A rule that looks at the sun every few minutes wishes the same again and
/// again. That makes it longer, and nothing is written for it.
#[tokio::test]
async fn the_same_wish_once_more_only_makes_it_longer() -> TestResult {
    let (hub, hands, pump) = at_noon().await?;
    let wish = || json!({ "duration": "00:30:00", "hot_water": 55 });
    for _ in 0..4 {
        hub.call("heat_pump.extra_heat", EXTRA, wish()).await?;
        hub.until_it_is(EXTRA, "on").await?;
        hands.pass(Duration::from_secs(20 * 60));
    }
    assert_eq!(pump.written(), [json!([[396, 55]])]);
    assert_eq!(hub.state(HOT_WATER).as_deref(), Some("55"));
    hands.pass(Duration::from_secs(10 * 60));
    hub.until_it_is(HOT_WATER, "47").await?;
    // On its way back it is wanted warm once more.
    hub.call("heat_pump.extra_heat", EXTRA, wish()).await?;
    hub.until_it_is(HOT_WATER, "55").await?;
    hub.stop().await
}

#[tokio::test]
async fn it_is_for_a_day_at_most() -> TestResult {
    let (mut hub, _hands, pump) = at_noon().await?;
    let two = json!({ "duration": { "days": 2 } });
    let why = hub.refused("heat_pump.extra_heat", EXTRA, two).await?;
    assert!(why.contains("a day"), "{why}");
    assert_eq!(pump.written(), Vec::<Value>::new());
    let one = json!({ "duration": { "days": 1 } });
    hub.call("heat_pump.extra_heat", EXTRA, one).await?;
    until_the_minute(&hub, "2026-02-04T12:00:").await?;
    hub.stop_adapter().await?;
    for wrong in [
        json!({ "minutes": 1441 }),
        json!({ "hot_water_by": -1 }),
        json!({ "rooms_by": 1e300 }),
    ] {
        let mut config = hub.config(Vec::new(), quick()).await?;
        config.extra_heat = serde_json::from_value(wrong)?;
        let started = HeatPumps::start(config, &hub.home).await;
        assert!(matches!(started, Err(NotStarted::ExtraHeat)));
    }
    hub.stop().await
}

/// Somebody has written it into the file.
#[tokio::test]
async fn a_note_of_the_way_back_is_for_a_day_at_most_as_well() -> TestResult {
    let (mut hub, _hands, _pump) = at_noon().await?;
    hub.call("switch.turn_on", EXTRA, json!({})).await?;
    hub.stop_adapter().await?;
    let path = hub.scratch.path().join(FILE);
    let mut note: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    for name in ["until", "lasts"] {
        note["open3e"][name] = json!(4_000_000_000_i64);
    }
    std::fs::write(&path, note.to_string())?;
    hub.look_after(vec![Open3e::default().table()], quick())
        .await?;
    until_the_minute(&hub, "2026-02-04T12:00:").await?;
    hub.stop().await
}

/// The hub was off when the time was over, and somebody has made the water
/// cooler at the device. The first thing it says is about something else.
#[tokio::test]
async fn what_was_changed_while_the_hub_was_off_stays() -> TestResult {
    let (mut hub, hands, pump) = at_noon().await?;
    hub.call("switch.turn_on", EXTRA, json!({})).await?;
    hub.restart(hands.clock()).await?;
    // Until this is said, answers from before may still be on their way.
    let mut ear = hub.server.local_client("ear").await?;
    ear.subscribe("open3e/DomesticHotWaterTemperatureSetpoint")
        .await?;
    pump.changes(396, "", json!(42.0));
    within("the new temperature", async {
        while let Some(message) = ear.next().await {
            if &message.payload[..] == b"42.0" {
                break;
            }
        }
    })
    .await?;
    hands.pass(Duration::from_secs(3 * 60 * 60));
    hub.look_after(vec![Open3e::default().table()], quick())
        .await?;
    hub.until_it_is(HOT_WATER, "42").await?;
    hub.until_it_is(EXTRA, "off").await?;
    hub.until("the end of the file", |hub| {
        !hub.scratch.path().join(FILE).exists()
    })
    .await?;
    assert_eq!(pump.written(), [json!([[396, 52]])]);
    hub.stop().await
}

/// The same while the box at the heat pump was without power.
#[tokio::test]
async fn what_was_changed_while_the_bridge_was_away_stays() -> TestResult {
    let (hub, hands, pump) = at_noon().await?;
    hub.call("switch.turn_on", EXTRA, json!({})).await?;
    let mut model = pump.goes().await?;
    hub.until_it_is(HOT_WATER, "unavailable").await?;
    if let Some((_, target)) = model.points.get_mut(&396) {
        *target = json!(42.0);
    }
    hands.pass(Duration::from_secs(3 * 60 * 60));
    let pump = Vitocal::connect(hub.address, model).await?;
    hub.until_it_is(HOT_WATER, "42").await?;
    hub.until("the end of the file", |hub| {
        !hub.scratch.path().join(FILE).exists()
    })
    .await?;
    assert_eq!(pump.written(), [json!([[396, 52]])]);
    hub.stop().await
}

#[tokio::test]
async fn a_file_that_cannot_be_written_is_said_once() -> TestResult {
    let (log, _guard) = Log::new();
    let (hub, _hands, pump) = at_noon().await?;
    hub.call("switch.turn_on", EXTRA, json!({})).await?;
    let path = hub.scratch.path().join(FILE);
    std::fs::remove_file(&path)?;
    std::fs::create_dir(&path)?;
    hub.call("switch.turn_off", EXTRA, json!({})).await?;
    // It is tried again after every tenth of a second here.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let lines = own(&log);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("check the disk"), "{lines:?}");
    assert_eq!(pump.written().len(), 2);
    std::fs::remove_dir(&path)?;
    hub.stop().await
}
