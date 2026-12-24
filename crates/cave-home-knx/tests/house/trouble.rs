// SPDX-License-Identifier: Apache-2.0
//! A bus that is slow, large or gone, and the end in every order.

use crate::hub::{Changes, Hub, config};
use crate::interface::Interface;
use crate::support::{TestResult, within};
use cave_home_hub::{Attributes, NewEntity};
use cave_home_knx::Payload;
use cave_home_knx::home::Knx;
use cave_home_knx::knxip::{Status, Transport};
use cave_home_knx::line::Way;
use serde_json::json;
use std::fmt::Write;
use std::time::Duration;

const ON: Payload = Payload::Small(1);
const OFF: Payload = Payload::Small(0);

const LAMP: &str = "light: {name: Lamp, address: 1/0/1, state_address: 1/1/1}";

/// An interface with one lamp that tells what it does.
async fn lamp(transport: Transport) -> Result<Interface, crate::support::TestError> {
    let interface = Interface::start(transport).await?;
    interface.has_actuator("1/0/1", "1/1/1")?;
    interface.knows("1/1/1", OFF)?;
    Ok(interface)
}

#[tokio::test]
async fn a_bus_that_is_gone_makes_everything_unavailable() -> TestResult {
    for transport in [Transport::Udp, Transport::Tcp] {
        let interface = lamp(transport).await?;
        let hub = Hub::start(&interface, LAMP).await?;
        hub.until_it_is("light.lamp", "off").await?;
        let mut changes = Changes::of(&hub.home, "light.lamp");
        interface.knows("1/1/1", ON)?;
        interface.hangs_up();
        hub.until_it_is("light.lamp", "on").await?;
        // Somebody may have switched it in the meantime: it is asked anew.
        assert_eq!(changes.so_far(), ["unavailable", "unknown", "on"]);
        let address = interface.address;
        drop(interface);
        if transport == Transport::Udp {
            // Nobody hears that the interface is gone. A command brings it to
            // light.
            let refusal = hub.refusal("light.turn_off", "light.lamp", json!({}));
            assert!(refusal.await?.contains("no connection to KNX"));
        }
        hub.until_it_is("light.lamp", "unavailable").await?;
        // Nobody can be asked for anything now, and nothing waits for later.
        hub.call("light.turn_off", "light.lamp", json!({})).await?;
        hub.call("homeassistant.turn_off", "light.lamp", json!({}))
            .await?;
        let interface = Interface::start_at(transport, address).await?;
        interface.knows("1/1/1", ON)?;
        hub.until_it_is("light.lamp", "on").await?;
        hub.call("light.turn_off", "light.lamp", json!({})).await?;
        assert_eq!(interface.command().await?, ("1/0/1".to_owned(), OFF));
        hub.stop().await?;
        assert_eq!(interface.mistakes(), [""; 0]);
    }
    Ok(())
}

/// The hub starts before the interface does.
#[tokio::test]
async fn an_interface_may_come_later() -> TestResult {
    let interface = lamp(Transport::Udp).await?;
    interface.behaves(|conduct| conduct.refuses = Some(Status::NoMoreConnections));
    let hub = Hub::start_with(config(interface.way(), LAMP)?)?;
    interface.asked(3).await?;
    assert_eq!(hub.state("light.lamp").as_deref(), Some("unavailable"));
    interface.behaves(|conduct| conduct.refuses = None);
    hub.until_it_is("light.lamp", "off").await?;
    hub.stop().await
}

/// The interface hangs up while a command is on its way.
#[tokio::test]
async fn a_disconnect_in_the_middle_of_a_command() -> TestResult {
    let interface = lamp(Transport::Udp).await?;
    let hub = Hub::start(&interface, LAMP).await?;
    hub.until_it_is("light.lamp", "off").await?;
    interface.questions();
    interface.behaves(|conduct| conduct.is_slow = Duration::from_secs(3600));
    let command = hub.refusal("light.turn_on", "light.lamp", json!({}));
    let hang_up = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        interface.behaves(|conduct| conduct.is_slow = Duration::ZERO);
        interface.hangs_up();
    };
    let (refusal, ()) = tokio::join!(command, hang_up);
    assert!(refusal?.contains("no connection to KNX"));
    interface.opened(2).await?;
    hub.until_it_is("light.lamp", "off").await?;
    // The command does not come after all.
    hub.call("light.turn_on", "light.lamp", json!({})).await?;
    assert_eq!(interface.command().await?, ("1/0/1".to_owned(), ON));
    hub.until_it_is("light.lamp", "on").await?;
    hub.stop().await?;
    assert_eq!(interface.mistakes(), [""; 0]);
    Ok(())
}

/// Two people at once, over a network that loses and repeats.
#[tokio::test]
async fn two_commands_at_once() -> TestResult {
    let interface = lamp(Transport::Udp).await?;
    interface.has_actuator("1/0/2", "1/1/2")?;
    let text = "
light:
  - {name: Lamp, address: 1/0/1, state_address: 1/1/1}
  - {name: Other, address: 1/0/2, state_address: 1/1/2}
";
    let hub = Hub::start(&interface, text).await?;
    hub.until_it_is("light.lamp", "off").await?;
    interface.questions();
    interface.behaves(|conduct| {
        conduct.loses_telegrams = 1;
        conduct.says_twice = 3;
        conduct.is_slow = Duration::from_millis(20);
    });
    let (one, other) = tokio::join!(
        hub.call("light.turn_on", "light.lamp", json!({})),
        hub.call("light.turn_on", "light.other", json!({})),
    );
    one?;
    other?;
    hub.until_it_is("light.lamp", "on").await?;
    hub.until_it_is("light.other", "on").await?;
    let mut commands = [interface.command().await?.0, interface.command().await?.0];
    commands.sort();
    assert_eq!(commands, ["1/0/1", "1/0/2"]);
    hub.stop().await?;
    assert_eq!(interface.mistakes(), [""; 0]);
    Ok(())
}

/// A house with more than a hundred groups: all of them are asked, each one
/// once, some answer late and some never, and a command does not wait for all
/// of that.
#[tokio::test]
async fn a_house_with_many_groups() -> TestResult {
    let interface = lamp(Transport::Udp).await?;
    interface.behaves(|conduct| conduct.is_slow = Duration::from_millis(5));
    let mut text = format!("{LAMP}\nsensor:\n");
    for number in 1..=130 {
        writeln!(
            text,
            "  - {{name: S{number}, state_address: 5/0/{number}, type: pulse}}"
        )?;
        // Three do not answer.
        if number % 50 != 0 && number != 20 {
            let value = Payload::Bytes(vec![number]);
            interface.knows(&format!("5/0/{number}"), value)?;
        }
    }
    let hub = Hub::start(&interface, &text).await?;
    hub.call("light.turn_on", "light.lamp", json!({})).await?;
    hub.until_it_is("light.lamp", "on").await?;
    let is_waiting = |hub: &Hub| {
        let states = hub.home.states().all(Some("sensor"));
        let unknown = states.iter().filter(|state| state.state == "unknown");
        unknown.count()
    };
    assert!(
        is_waiting(&hub) > 3,
        "the command has waited for everything"
    );
    hub.until("all sensors but three", |hub| is_waiting(hub) == 3)
        .await?;
    assert_eq!(hub.state("sensor.s129").as_deref(), Some("129"));
    let mut questions = interface.questions();
    questions.retain(|group| group.starts_with("5/"));
    let count = questions.len();
    questions.sort();
    questions.dedup();
    assert_eq!((count, questions.len()), (130, 130));
    hub.stop().await?;
    assert_eq!(interface.mistakes(), [""; 0]);
    Ok(())
}

#[tokio::test]
async fn the_end_comes_in_every_order() -> TestResult {
    // The home first.
    let interface = lamp(Transport::Udp).await?;
    let mut hub = Hub::start(&interface, LAMP).await?;
    within("the stop of the home", hub.home.stop()).await??;
    interface.says("1/1/1", ON)?;
    interface.is_free().await?;
    let knx = hub.knx.take().ok_or("no adapter")?;
    within("the stop of KNX", knx.stop()).await?;
    drop(hub);

    // Only dropped.
    let mut hub = Hub::start(&interface, LAMP).await?;
    drop(hub.knx.take());
    interface.is_free().await?;
    hub.until_it_is("light.lamp", "unavailable").await?;

    // Started again in the same home, with the same ids.
    hub.knx = Some(Knx::start(config(interface.way(), LAMP)?, &hub.home)?);
    hub.until_it_is("light.lamp", "on").await?;
    assert_eq!(hub.home.entities().list().len(), 1);
    interface.behaves(|conduct| conduct.is_silent = true);
    // The goodbye is not answered, and the stop does not wait for ever.
    hub.stop().await?;

    // Nobody is there at all.
    let way = Way::tunnel("nobody.invalid");
    let hub = Hub::start_with(config(way, LAMP)?)?;
    assert_eq!(hub.state("light.lamp").as_deref(), Some("unavailable"));
    hub.stop().await
}

/// A person does not want something in the home any more, and its name is given to
/// something else. The bus does not speak for that.
#[tokio::test]
async fn what_a_person_has_removed_is_gone() -> TestResult {
    let interface = lamp(Transport::Udp).await?;
    interface.knows("1/1/1", ON)?;
    let text = format!("{LAMP}\nswitch: {{name: Pump, address: 1/2/1}}");
    let hub = Hub::start(&interface, &text).await?;
    hub.until_it_is("light.lamp", "on").await?;
    hub.home.remove_entity("light.lamp")?;
    let other = NewEntity {
        platform: "example".to_owned(),
        unique_id: "1".to_owned(),
        domain: "light".to_owned(),
        name: "Lamp".to_owned(),
        device: None,
    };
    let other = hub.home.add(other, None)?;
    assert_eq!(other.id().as_deref(), Some("light.lamp"));
    other.report("on", Attributes::new())?;
    interface.says("1/1/1", OFF)?;
    // The rest of the house goes on.
    interface.says("1/2/1", ON)?;
    hub.until_it_is("switch.pump", "on").await?;
    assert_eq!(hub.state("light.lamp").as_deref(), Some("on"));
    interface.hangs_up();
    hub.until_it_is("switch.pump", "unavailable").await?;
    assert_eq!(hub.state("light.lamp").as_deref(), Some("on"));
    hub.stop().await
}

/// A finger on a slider over a slow bus: the newest place is what counts, and
/// nobody waits behind all the others.
#[tokio::test]
async fn only_the_newest_value_waits() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let text = "light: {name: Lamp, address: 1/0/1, brightness_address: 1/0/2}\nswitch: {name: \
                Pump, address: 1/2/1}";
    let hub = Hub::start(&interface, text).await?;
    interface.behaves(|conduct| conduct.is_slow = Duration::from_millis(50));
    let to = |brightness: u8| {
        let data = json!({ "brightness": brightness });
        hub.call("light.turn_on", "light.lamp", data)
    };
    let answers = futures::future::join_all((1..=60).map(to)).await;
    // All of them hear how the last one went.
    for answer in answers {
        answer?;
    }
    hub.call("switch.turn_on", "switch.pump", json!({})).await?;
    let mut said = vec![interface.command().await?];
    while said.last().is_none_or(|(address, _)| address != "1/2/1") {
        said.push(interface.command().await?);
    }
    assert!(said.len() <= 5, "{said:?}");
    let last = said.iter().rev().nth(1);
    assert_eq!(last, Some(&("1/0/2".to_owned(), Payload::Bytes(vec![60]))));
    hub.stop().await
}

/// Whoever does not wait any longer does not want it any more.
#[tokio::test]
async fn what_nobody_waits_for_is_not_sent() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let text = "switch: [{name: A, address: 1/2/1}, {name: B, address: 1/2/2}, {name: C, address: \
                1/2/3}]";
    let hub = Hub::start(&interface, text).await?;
    interface.behaves(|conduct| conduct.is_slow = Duration::from_millis(300));
    let on = |id| hub.call("switch.turn_on", id, json!({}));
    let impatient = tokio::time::timeout(Duration::from_millis(100), on("switch.b"));
    let (first, impatient) = tokio::join!(on("switch.a"), impatient);
    first?;
    assert!(impatient.is_err());
    on("switch.c").await?;
    assert_eq!(interface.command().await?.0, "1/2/1");
    assert_eq!(interface.command().await?.0, "1/2/3");
    hub.stop().await
}

/// Half a color is none that anybody has wanted.
#[tokio::test]
async fn what_has_begun_is_brought_to_its_end() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let text = "light: {name: Lamp, address: 1/0/1, brightness_address: 1/0/2, hue_address: \
                1/0/3, saturation_address: 1/0/4}";
    let hub = Hub::start(&interface, text).await?;
    interface.behaves(|conduct| conduct.is_slow = Duration::from_millis(100));
    let data = json!({ "hs_color": [120, 100], "brightness": 9 });
    let call = hub.call("light.turn_on", "light.lamp", data);
    let impatient = tokio::time::timeout(Duration::from_millis(50), call).await;
    assert!(impatient.is_err());
    for address in ["1/0/3", "1/0/4", "1/0/2"] {
        assert_eq!(interface.command().await?.0, address);
    }
    hub.stop().await
}

/// Two scenes at one address are two wishes.
#[tokio::test]
async fn every_scene_is_called() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let text = "scene: [{name: A, address: 8/0/1, scene_number: 1}, {name: B, address: 8/0/1, \
                scene_number: 2}, {name: C, address: 8/0/1, scene_number: 3}]";
    let hub = Hub::start(&interface, text).await?;
    interface.behaves(|conduct| conduct.is_slow = Duration::from_millis(20));
    let call = |id| hub.call("scene.turn_on", id, json!({}));
    let (a, b, c) = tokio::join!(call("scene.a"), call("scene.b"), call("scene.c"));
    a.and(b).and(c)?;
    let mut called = Vec::new();
    for _ in 0..3 {
        called.push(interface.command().await?.1);
    }
    for number in 0..3 {
        assert!(called.contains(&Payload::Bytes(vec![number])), "{called:?}");
    }
    hub.stop().await
}

/// What waits when the connection ends has failed, and does not come later.
#[tokio::test]
async fn nothing_waits_for_a_new_connection() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let text = "switch: [{name: A, address: 1/2/1}, {name: B, address: 1/2/2}, {name: C, address: \
                1/2/3}]";
    let hub = Hub::start(&interface, text).await?;
    interface.behaves(|conduct| conduct.is_slow = Duration::from_millis(200));
    let on = |id| hub.refusal("switch.turn_on", id, json!({}));
    let end = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        interface.hangs_up();
    };
    let (a, b, c, ()) = tokio::join!(on("switch.a"), on("switch.b"), on("switch.c"), end);
    for refusal in [a?, b?, c?] {
        assert!(refusal.contains("no connection"), "{refusal}");
    }
    hub.stop().await
}

/// A color and a brightness at one address are told one after the other, if two
/// people want one each.
#[tokio::test]
async fn both_halves_of_a_telegram() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let text = "light: {name: Lamp, address: 1/0/1, xyy_address: 1/0/2}\nswitch: {name: Pump, \
                address: 1/2/1}";
    let hub = Hub::start(&interface, text).await?;
    interface.says("1/0/1", ON)?;
    hub.until_it_is("light.lamp", "on").await?;
    interface.behaves(|conduct| conduct.is_slow = Duration::from_millis(50));
    let lamp = |data| hub.call("light.turn_on", "light.lamp", data);
    let (pump, color, brightness) = tokio::join!(
        hub.call("switch.turn_on", "switch.pump", json!({})),
        lamp(json!({ "xy_color": [0.5, 0.4] })),
        lamp(json!({ "brightness": 9 })),
    );
    pump.and(color).and(brightness)?;
    let mut meant = Vec::new();
    while meant.len() < 2 {
        if let (address, Payload::Bytes(bytes)) = interface.command().await? {
            assert_eq!(address, "1/0/2");
            meant.extend(bytes.last().copied());
        }
    }
    meant.sort_unstable();
    assert_eq!(meant, [1, 2]);
    hub.stop().await
}

/// A rule sends steps faster than the bus takes them. Some of them are too many, and
/// whoever wanted those is told. Everything else goes on.
#[tokio::test]
async fn too_many_steps() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let text = "cover: {name: Slats, move_long_address: 3/0/1, move_short_address: 3/1/1}\nswitch: \
                {name: Pump, address: 1/2/1}";
    let hub = Hub::start(&interface, text).await?;
    interface.behaves(|conduct| conduct.is_slow = Duration::from_millis(20));
    let steps = (0..200).map(|_| hub.call("cover.open_cover_tilt", "cover.slats", json!({})));
    let steps = futures::future::join_all(steps);
    let pump = async {
        // The first of them is on the bus, and the others wait.
        interface.command().await?;
        hub.call("switch.turn_on", "switch.pump", json!({})).await
    };
    let (steps, pump) = tokio::join!(steps, pump);
    pump?;
    let refused: Vec<String> = steps
        .into_iter()
        .filter_map(|step| step.err().map(|error| error.to_string()))
        .collect();
    assert!(refused.len() > 100, "{} were too many", refused.len());
    let why = "too many commands for it are waiting for the KNX cable already";
    assert!(
        refused.iter().all(|error| error.contains(why)),
        "{refused:?}"
    );
    // There is room again.
    hub.call("cover.open_cover_tilt", "cover.slats", json!({}))
        .await?;
    hub.stop().await
}

/// A finger on a slider for the brightness of a lamp that takes it together with its
/// color. These are not steps: only the newest one is needed.
#[tokio::test]
async fn only_the_newest_brightness_of_a_color_waits() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let text = "light: {name: Lamp, address: 1/0/1, xyy_address: 1/0/2}\nswitch: {name: Pump, \
                address: 1/2/1}";
    let hub = Hub::start(&interface, text).await?;
    interface.says("1/0/1", ON)?;
    hub.until_it_is("light.lamp", "on").await?;
    interface.behaves(|conduct| conduct.is_slow = Duration::from_millis(20));
    let to = |brightness: u8| {
        let data = json!({ "brightness": brightness });
        hub.call("light.turn_on", "light.lamp", data)
    };
    for answer in futures::future::join_all((1..=90).map(to)).await {
        answer?;
    }
    hub.call("switch.turn_on", "switch.pump", json!({})).await?;
    let mut said = vec![interface.command().await?];
    while said.last().is_none_or(|(address, _)| address != "1/2/1") {
        said.push(interface.command().await?);
    }
    assert!(said.len() <= 8, "{} telegrams", said.len());
    let last = said.iter().rev().nth(1);
    let brightness = Payload::Bytes(vec![0, 0, 0, 0, 90, 1]);
    assert_eq!(last, Some(&("1/0/2".to_owned(), brightness)));
    hub.stop().await
}
