// SPDX-License-Identifier: Apache-2.0
//! What the services of the home ask, and what becomes of it.

use crate::point::{Line, Obeys};
use crate::support::{Changes, House, TestResult, within};
use futures_util::future::join_all;
use serde_json::{Value, json};
use std::time::Duration;

#[tokio::test]
async fn lamps_and_switches_do_what_the_home_wants() -> TestResult {
    let house = House::start().await?;
    house
        .call("light.turn_off", "light.kitchen_ceiling", Value::Null)
        .await?;
    house.until_state("light.kitchen_ceiling", "off").await?;
    house
        .call("light.turn_on", "light.kitchen_ceiling", Value::Null)
        .await?;
    house.until_state("light.kitchen_ceiling", "on").await?;
    let data = json!({ "brightness_pct": 42 });
    house
        .call("light.turn_on", "light.kitchen_ceiling", data)
        .await?;
    house
        .until_has("light.kitchen_ceiling", "brightness", &json!(107))
        .await?;
    // The least there is, is not off.
    let data = json!({ "brightness": 1 });
    house
        .call("light.turn_on", "light.kitchen_ceiling", data)
        .await?;
    let last = |name: &str| house.point.commands(name);
    assert_eq!(
        last("Kitchen ceiling"),
        [(1, "0"), (1, "1"), (17, "42"), (17, "1")].map(|(at, value)| (at, value.to_owned()))
    );
    house
        .call("switch.toggle", "switch.coffee_machine", Value::Null)
        .await?;
    house.until_state("switch.coffee_machine", "on").await?;
    house
        .call("light.toggle", "light.reading_lamp", Value::Null)
        .await?;
    house.until_state("light.reading_lamp", "off").await?;
    house.stop().await
}

/// The state is what the access point says, and never what somebody wanted.
#[tokio::test]
async fn a_command_changes_nothing_until_the_access_point_says_so() -> TestResult {
    let house = House::start().await?;
    house
        .point
        .behave(|manners| manners.obeys = Obeys::Silently);
    let light = Changes::of(&house.home, "light.bedroom_ceiling");
    let door = Changes::of(&house.home, "lock.front_door");
    house
        .call("light.turn_on", "light.bedroom_ceiling", Value::Null)
        .await?;
    house
        .call("lock.unlock", "lock.front_door", Value::Null)
        .await?;
    house.until_heard().await?;
    assert!(light.so_far().is_empty() && door.so_far().is_empty());
    house.point.says("Bedroom ceiling", 256, "1")?;
    house.until_state("light.bedroom_ceiling", "on").await?;
    house.stop().await
}

#[tokio::test]
async fn a_command_that_fails_says_so_to_whoever_called() -> TestResult {
    let house = House::start().await?;
    for (obeys, reason) in [
        (Obeys::Not, "free@home has refused the command"),
        (Obeys::Error, "free@home could not carry out the command"),
        (
            Obeys::Unreadably,
            "free@home could not carry out the command",
        ),
        (
            Obeys::WithoutResult,
            "free@home could not carry out the command",
        ),
    ] {
        house.point.behave(|manners| manners.obeys = obeys);
        for (service, id) in [
            ("light.turn_on", "light.bedroom_ceiling"),
            ("switch.turn_on", "switch.bath_fan"),
            ("cover.close_cover", "cover.kitchen_blind"),
            ("lock.unlock", "lock.front_door"),
        ] {
            let why = house.refused(service, id, Value::Null).await?;
            assert!(why.contains(id) && why.contains(reason), "{why}");
        }
    }
    house.stop().await
}

/// Several at once, and one among them that cannot do it.
#[tokio::test]
async fn one_call_can_be_for_many() -> TestResult {
    let house = House::start().await?;
    let ids = "cover.kitchen_blind, cover.roof_window, cover.no_such_thing";
    house.call("cover.close_cover", ids, Value::Null).await?;
    house.until_state("cover.kitchen_blind", "closing").await?;
    house.until_state("cover.roof_window", "closing").await?;
    house.call("cover.open_cover", "all", Value::Null).await?;
    let opened: Vec<_> = house
        .point
        .written()
        .into_iter()
        .filter(|written| (written.pairing, &*written.value) == (32, "0"))
        .map(|written| written.name)
        .collect();
    assert_eq!(opened.len(), 4, "{opened:?}");
    house.call("cover.open_cover", "none", Value::Null).await?;
    let ids = "cover.kitchen_blind,cover.bedroom_shutter";
    let data = json!({ "tilt_position": 50 });
    let why = house
        .refused("cover.set_cover_tilt_position", ids, data)
        .await?;
    assert!(why.contains("cover.bedroom_shutter"), "{why}");
    assert!(!why.contains("cover.kitchen_blind"), "{why}");
    let last = house.point.commands("Kitchen blind").pop();
    // Nobody is asked then.
    assert_eq!(last, Some((32, "0".to_owned())));
    house.stop().await
}

#[tokio::test]
async fn what_a_service_does_not_take_is_an_error_before_anybody_is_asked() -> TestResult {
    let house = House::start().await?;
    let blind = "cover.kitchen_blind";
    let heating = "climate.living_room_heating";
    for (service, id, data, why) in [
        (
            "cover.open_cover",
            blind,
            json!({ "brightness": 1 }),
            "does not take `brightness`",
        ),
        (
            "cover.set_cover_position",
            blind,
            Value::Null,
            "needs a `position`",
        ),
        (
            "cover.set_cover_position",
            blind,
            json!({ "position": 101 }),
            "takes 0 to 100",
        ),
        (
            "cover.set_cover_position",
            blind,
            json!({ "position": "far" }),
            "takes a whole number",
        ),
        ("cover.close_cover", "kitchen", Value::Null, "no entity id"),
        (
            "climate.set_temperature",
            heating,
            Value::Null,
            "needs a `temperature`",
        ),
        (
            "climate.set_temperature",
            heating,
            json!({ "temperature": 36 }),
            "takes 7 to 35",
        ),
        (
            "climate.set_temperature",
            heating,
            json!({ "temperature": 6.9 }),
            "takes 7 to 35",
        ),
        (
            "climate.set_preset_mode",
            heating,
            json!({ "preset_mode": "away" }),
            "takes `none`, `eco`",
        ),
        (
            "climate.set_hvac_mode",
            heating,
            Value::Null,
            "needs a `hvac_mode`",
        ),
        (
            "climate.set_hvac_mode",
            heating,
            json!({ "hvac_mode": "dry" }),
            "takes `heat_cool`, `off`",
        ),
    ] {
        let said = house.refused(service, id, data).await?;
        assert!(said.contains(why), "{service}: {said}");
    }
    let services = house.home.services();
    let nobody = services.call("lock", "unlock", None, None, false).await;
    assert!(nobody.is_err());
    assert_eq!(house.point.written(), []);
    house.stop().await
}

/// Two people in two rooms at the same moment: each of them gets an answer,
/// and the lamp ends as the later one wanted.
#[tokio::test]
async fn two_people_at_once() -> TestResult {
    let house = House::start().await?;
    house
        .point
        .behave(|manners| manners.slow_command = Duration::from_millis(50));
    let lamp = "light.kitchen_ceiling";
    let (on, off, blind) = tokio::join!(
        house.call("light.turn_on", lamp, json!({ "brightness_pct": 10 })),
        house.call("light.turn_off", lamp, Value::Null),
        house.call("cover.close_cover", "cover.kitchen_blind", Value::Null),
    );
    on?;
    off?;
    blind?;
    house.until_state(lamp, "off").await?;
    house.until_state("cover.kitchen_blind", "closing").await?;
    let last = house.point.commands("Kitchen ceiling").pop();
    assert_eq!(last, Some((1, "0".to_owned())));
    house.stop().await
}

/// Nobody waits for ever for an access point that does not answer.
#[tokio::test]
async fn a_command_without_an_answer_ends() -> TestResult {
    let house = House::start().await?;
    let looks = house.point.looks();
    house.point.behave(|manners| manners.obeys = Obeys::Never);
    let why = house
        .refused("switch.turn_on", "switch.bath_fan", Value::Null)
        .await?;
    assert!(why.contains("free@home is not responding"), "{why}");
    // It is asked once and not again, and somebody looks how things are.
    assert_eq!(house.point.commands("Bath fan").len(), 1);
    house
        .until("somebody looks", || house.point.looks() > looks)
        .await?;
    within(house.stop()).await?
}

/// The access point ends a connection when it likes. Nobody notices.
#[tokio::test]
async fn a_connection_that_was_closed_is_made_again() -> TestResult {
    let house = House::start().await?;
    house.point.behave(|manners| manners.line = Line::HangsUp);
    for _ in 0..10 {
        house
            .call("switch.toggle", "switch.bath_fan", Value::Null)
            .await?;
        let state = house
            .point
            .commands("Bath fan")
            .pop()
            .map(|(_, value)| value);
        let state = if state.as_deref() == Some("1") {
            "on"
        } else {
            "off"
        };
        house.until_state("switch.bath_fan", state).await?;
    }
    assert_eq!(house.point.commands("Bath fan").len(), 10);
    house.stop().await
}

/// It ends the connection in the middle of a command. A lamp is asked again:
/// being on twice is being on. A button is not: it would be pressed twice.
#[tokio::test]
async fn a_command_that_was_cut_off_is_tried_once_more() -> TestResult {
    let house = House::start().await?;
    let hang_up = || {
        house
            .point
            .behave(|manners| manners.obeys = Obeys::HangsUpOnce);
    };
    hang_up();
    house
        .call("switch.turn_on", "switch.bath_fan", Value::Null)
        .await?;
    house.until_state("switch.bath_fan", "on").await?;
    hang_up();
    let id = "button.stairs_light";
    let why = house.refused("button.press", id, Value::Null).await?;
    assert!(why.contains("free@home is not responding"), "{why}");
    assert_eq!(house.point.commands("Stairs light").len(), 1);
    house.stop().await
}

/// Everything in the house, and an access point that never answers: nobody
/// waits longer because others wait as well.
#[tokio::test]
async fn many_commands_without_an_answer_end_together() -> TestResult {
    let house = House::start().await?;
    house.point.behave(|manners| manners.obeys = Obeys::Never);
    let ids: Vec<String> = ["light", "switch", "cover"]
        .into_iter()
        .flat_map(|domain| house.home.states().all(Some(domain)))
        .map(|state| state.entity_id)
        .collect();
    assert!(ids.len() > 8, "{ids:?}");
    let started = std::time::Instant::now();
    let asked = ids.iter().map(|id| async {
        let service = if id.starts_with("cover") {
            "cover.open_cover"
        } else {
            "homeassistant.turn_on"
        };
        house.refused(service, id, Value::Null).await
    });
    for why in join_all(asked).await {
        let why = why?;
        assert!(why.contains("free@home is not responding"), "{why}");
    }
    assert!(started.elapsed() < Duration::from_secs(15));
    house.stop().await
}

/// The access point is a small computer.
#[tokio::test]
async fn four_commands_at_once_are_the_most() -> TestResult {
    let house = House::start().await?;
    house
        .point
        .behave(|manners| manners.slow_command = Duration::from_millis(100));
    house.call("switch.turn_on", "all", Value::Null).await?;
    house.call("cover.open_cover", "all", Value::Null).await?;
    let (switches, covers) = tokio::join!(
        house.call("switch.turn_off", "all", Value::Null),
        house.call("cover.close_cover", "all", Value::Null),
    );
    switches?;
    covers?;
    assert_eq!(house.point.most_at_once(), 4);
    house.stop().await
}

/// One that had to wait first has no answer either, and somebody looks.
#[tokio::test]
async fn a_command_that_waited_and_has_no_answer_is_looked_after() -> TestResult {
    let house = House::start().await?;
    let looks = house.point.looks();
    house
        .point
        .behave(|manners| manners.slow_command = Duration::from_secs(2));
    let lamp = "light.kitchen_ceiling";
    let (first, second) = tokio::join!(house.call("light.turn_off", lamp, Value::Null), async {
        let commands = || house.point.commands("Kitchen ceiling").len();
        house
            .until("the first is there", || commands() == 1)
            .await?;
        house.point.behave(|manners| manners.obeys = Obeys::Never);
        house.refused("light.turn_on", lamp, Value::Null).await
    });
    first?;
    assert!(second?.contains("free@home is not responding"));
    house
        .until("somebody looks", || house.point.looks() > looks)
        .await?;
    house.stop().await
}
