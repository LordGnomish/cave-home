// SPDX-License-Identifier: Apache-2.0
//! The start, a new configuration and the stop.

use crate::support::{Lived, TestResult, config, for_entity};
use cave_home_helpers::HelpersError;
use cave_home_hub::Event;
use parking_lot::Mutex;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

/// Every id for which something was written.
fn changes(lived: &Lived) -> (Arc<Mutex<Vec<String>>>, cave_home_hub::ListenerHandle) {
    let ids: Arc<Mutex<Vec<String>>> = Arc::default();
    let heard = ids.clone();
    let listener = move |event: &Event| {
        let id = event.data["entity_id"].as_str().unwrap_or_default();
        heard.lock().push(id.to_owned());
    };
    let bus = lived.home.bus();
    (
        ids,
        bus.async_listen_dyn("state_changed", Arc::new(listener)),
    )
}

#[tokio::test]
async fn what_did_not_change_goes_on_as_if_nothing_had_happened() -> TestResult {
    let lived = Lived::new(
        "timer: {a: {duration: 60}}\ninput_boolean: {stays: {}, other: {}, goes: {}}\n",
    )?;
    lived.call("timer.start", for_entity("timer.a")).await?;
    lived
        .call("input_boolean.turn_on", for_entity("all"))
        .await?;
    let hall = lived.home.areas().create("Hall")?;
    let entities = lived.home.entities();
    entities.set_area("input_boolean.stays", Some(&hall.id))?;
    let (written, _listening) = changes(&lived);

    lived.helpers.reload(config(
        "timer: {a: {duration: 60}}\n\
         input_boolean: {stays: {}, other: {name: Another, icon: mdi:star}, comes: {}}\n",
    )?)?;
    let mut ids = written.lock().clone();
    ids.dedup();
    let expected = [
        "input_boolean.goes",
        "input_boolean.other",
        "input_boolean.comes",
    ];
    assert_eq!(ids, expected);
    assert_eq!(lived.state("input_boolean.goes"), None);
    assert_eq!(lived.state("input_boolean.other").as_deref(), Some("on"));
    let name = lived.attribute("input_boolean.other", "friendly_name");
    assert_eq!(name, json!("Another"));
    assert_eq!(
        lived.attribute("input_boolean.other", "icon"),
        json!("mdi:star")
    );
    let room = entities.area_of("input_boolean.stays").map(|room| room.id);
    assert_eq!(room, Some(hall.id));
    lived.hands.pass(Duration::from_secs(61));
    lived.becomes("timer.a", "idle").await?;
    lived.stop().await
}

/// Something that is taken out while its timer runs does nothing any more.
#[tokio::test]
async fn a_timer_that_is_removed_does_not_end() -> TestResult {
    let lived = Lived::new("timer: {a: {duration: 60}}\n")?;
    lived.call("timer.start", for_entity("timer.a")).await?;
    lived.helpers.reload(config("")?)?;
    lived.hands.pass(Duration::from_secs(61));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!lived.heard.has("timer.finished"));
    assert_eq!(lived.state("timer.a"), None);
    lived.stop().await
}

/// A name that something else has already.
#[tokio::test]
async fn an_id_that_is_taken_gets_a_number() -> TestResult {
    let lived = Lived::new("")?;
    let other = cave_home_hub::NewEntity {
        platform: "test".to_owned(),
        unique_id: "1".to_owned(),
        domain: "input_boolean".to_owned(),
        name: "a".to_owned(),
        device: None,
    };
    lived.home.add_entity(other, None)?;
    lived
        .helpers
        .reload(config("input_boolean: {a: {name: Mine}}\n")?)?;
    let mine = "input_boolean.a_2";
    lived
        .call("input_boolean.turn_on", for_entity(mine))
        .await?;
    assert_eq!(lived.state(mine).as_deref(), Some("on"));
    let lived = lived
        .restart("input_boolean: {a: {name: Mine}}\n", Duration::ZERO)
        .await?;
    assert_eq!(lived.state(mine).as_deref(), Some("on"));
    lived.stop().await
}

#[tokio::test]
async fn after_the_stop_nothing_is_left() -> TestResult {
    let lived = Lived::new("timer: {a: {duration: 60}}\ninput_boolean: {b: {}}\n")?;
    lived.call("timer.start", for_entity("timer.a")).await?;
    lived.helpers.stop().await?;
    let state = |id| lived.home.states().get(id).map(|state| state.state);
    assert_eq!(state("timer.a").as_deref(), Some("unavailable"));
    assert_eq!(state("input_boolean.b").as_deref(), Some("unavailable"));
    assert!(!lived.home.services().has_service("timer", "start"));
    lived.hands.pass(Duration::from_secs(61));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!lived.heard.has("timer.finished"));
    lived.home.stop().await?;
    Ok(())
}

/// The folder may belong to another home by then, so nothing is written.
#[tokio::test]
async fn a_home_that_stops_first_is_told() -> TestResult {
    let lived = Lived::new("input_boolean: {a: {}}\n")?;
    lived
        .call("input_boolean.turn_on", for_entity("input_boolean.a"))
        .await?;
    lived.home.stop().await?;
    let refused = lived.helpers.reload(config("")?);
    assert!(matches!(refused, Err(HelpersError::Stopped)));
    let stopped = lived.helpers.stop().await;
    assert!(
        matches!(stopped, Err(HelpersError::NotSaved { .. })),
        "{stopped:?}"
    );
    Ok(())
}

/// A home with more helpers than anybody has starts and goes on at once.
#[tokio::test]
async fn a_thousand_helpers_are_no_burden() -> TestResult {
    use std::fmt::Write;
    let mut text = "counter:\n".to_owned();
    for number in 0..1000 {
        writeln!(text, "  c{number}: {{name: Number {number}}}")?;
    }
    let begun = std::time::Instant::now();
    let lived = Lived::new(&text)?;
    lived.call("counter.increment", for_entity("all")).await?;
    lived.helpers.reload(config(&text)?)?;
    let took = begun.elapsed();
    assert_eq!(lived.state("counter.c999").as_deref(), Some("1"));
    assert_eq!(lived.home.states().all(Some("counter")).len(), 1000);
    // Far more than it needs, and far less than something that takes a
    // thousand times as long for a thousand as for one.
    assert!(took < Duration::from_secs(20), "{took:?}");
    lived.stop().await
}
