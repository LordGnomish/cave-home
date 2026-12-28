// SPDX-License-Identifier: Apache-2.0
//! What becomes of a wish: what the devices are asked for, and what is not done.

use crate::support::{Family, TestResult, attributes, in_short};
use cave_home_hub::{Attributes, DeviceInfo, NewEntity};
use cave_home_voice::Lang;
use cave_home_voice::home::{Heard, House, carry_out};
use serde_json::json;

#[tokio::test]
async fn a_wish_reaches_the_lamps_of_the_room_and_no_other() -> TestResult {
    let mut family = Family::speaking(Lang::Tr)?;
    let heard = House::of(&family.home).hear("mutfaktaki bütün lambaları kapat", Lang::Tr);
    let Heard::Do(plan) = heard else {
        return Err(format!("{heard:?}").into());
    };
    assert_eq!(family.asked(), [""; 0], "to hear it does nothing");
    carry_out(&family.home, &plan).await?;
    let asked = family.asked();
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(asked[0].starts_with("ceiling: TurnOff"), "{asked:?}");
    assert!(asked[1].starts_with("counter: TurnOff"), "{asked:?}");
    family.home.stop().await?;
    Ok(())
}

/// The services of the hub take every wish of `said.json` that is to be done.
#[tokio::test]
async fn the_home_can_do_whatever_is_understood() -> TestResult {
    for lang in Lang::ALL {
        let mut family = Family::speaking(lang)?;
        let house = House::of(&family.home);
        for said in crate::compared::said(lang)?.into_keys() {
            let (Heard::Do(plan) | Heard::AskFirst(plan)) = house.hear(&said, lang) else {
                continue;
            };
            let done = carry_out(&family.home, &plan).await;
            done.map_err(|error| format!("{said}: {error}"))?;
            assert_eq!(family.asked().len(), plan.things.len(), "{said}");
        }
        family.home.stop().await?;
    }
    Ok(())
}

/// Two lamps of one name are in different rooms, or nobody knows which it is.
#[test]
fn of_two_with_one_name_the_room_says_which() -> TestResult {
    let family = Family::new()?;
    for room in ["Kitchen", "Hall"] {
        let lamp = NewEntity {
            platform: "test".to_owned(),
            unique_id: room.to_owned(),
            domain: "light".to_owned(),
            name: "Night lamp".to_owned(),
            device: None,
        };
        let lamp = family.add_entity(lamp, "off", Attributes::new())?;
        let room = family.home.areas().create(room)?;
        family.home.entities().set_area(&lamp, Some(&room.id))?;
    }
    let house = House::of(&family.home);
    let hear = |said| in_short(&house.hear(said, Lang::En));
    assert_eq!(
        hear("turn on the night lamp"),
        "which: light.night_lamp light.night_lamp_2"
    );
    assert_eq!(
        hear("turn on the night lamp in the hall"),
        "light.turn_on light.night_lamp_2"
    );
    Ok(())
}

/// A lock says "Battery" and "Bolt" about itself; the family calls it by the
/// device. What is a setting of it nobody asks for.
#[test]
fn a_device_is_known_by_its_own_name() -> TestResult {
    let family = Family::new()?;
    let part = |domain: &str, name: &str| NewEntity {
        platform: "test".to_owned(),
        unique_id: name.to_owned(),
        domain: domain.to_owned(),
        name: name.to_owned(),
        device: Some(DeviceInfo {
            identifiers: vec![("test".to_owned(), "1".to_owned())],
            name: Some("Front door".to_owned()),
            ..DeviceInfo::default()
        }),
    };
    family.add_entity(part("lock", "Bolt"), "locked", Attributes::new())?;
    family.add_entity(part("sensor", "Battery"), "80", Attributes::new())?;
    let setting = family
        .home
        .add_setting(part("switch", "Night mode"), None)?;
    setting.report("on", Attributes::new())?;
    let house = House::of(&family.home);
    let hear = |said| in_short(&house.hear(said, Lang::En));
    assert_eq!(hear("is the front door locked?"), "told: lock.bolt yes");
    assert_eq!(hear("lock the front door"), "lock.lock lock.bolt");
    assert_eq!(
        hear("turn off the front door"),
        "cannot: lock.bolt sensor.battery"
    );
    assert_eq!(hear("turn off night mode"), "not understood");
    Ok(())
}

/// What does not answer is not asked, and is not passed over in silence.
#[test]
fn what_does_not_answer_is_said() -> TestResult {
    let family = Family::speaking(Lang::En)?;
    let hear = |said| House::of(&family.home).hear(said, Lang::En);
    family.home.set_available("light.counter", false)?;
    let Heard::Do(plan) = hear("turn off all lamps in the kitchen") else {
        return Err("not to be done".into());
    };
    assert_eq!(plan.things, ["light.ceiling"]);
    assert_eq!(plan.out_of_reach, ["light.counter"]);
    assert_eq!(
        hear("turn on the counter"),
        Heard::OutOfReach(vec!["light.counter".to_owned()])
    );
    family.home.set_available("lock.front_door", false)?;
    assert_eq!(
        in_short(&hear("is the front door locked?")),
        "told: lock.front_door unknown"
    );
    Ok(())
}

/// A door, a gate and a garage open after a question, in whatever words
/// somebody wants it. To close and to lock is always one sentence.
#[test]
fn nothing_opens_for_people_without_a_question() -> TestResult {
    let family = Family::new()?;
    for class in ["door", "gate", "garage"] {
        let looks = [
            ("device_class", json!(class)),
            ("current_position", json!(0)),
        ];
        family.add("cover", &format!("My {class}"), "closed", attributes(looks))?;
    }
    let latch = attributes([("supported_features", json!(1))]);
    family.add("lock", "Porch", "locked", latch)?;
    let house = House::of(&family.home);
    for class in ["my door", "my gate", "my garage"] {
        for said in ["open X", "put X up", "raise X", "set X to 1 percent"] {
            let said = said.replace('X', class);
            let heard = house.hear(&said, Lang::En);
            assert!(matches!(heard, Heard::AskFirst(_)), "{said}: {heard:?}");
        }
        for said in ["close X", "stop X", "set X to 0 percent"] {
            let said = said.replace('X', class);
            let heard = house.hear(&said, Lang::En);
            assert!(matches!(heard, Heard::Do(_)), "{said}: {heard:?}");
        }
    }
    let hear = |said, lang| in_short(&house.hear(said, lang));
    assert_eq!(
        hear("open porch", Lang::En),
        "ask first: lock.open lock.porch"
    );
    assert_eq!(
        hear("unlock porch", Lang::En),
        "ask first: lock.unlock lock.porch"
    );
    // "Aç" is said of the lock and of the door: the lock then, and no more.
    assert_eq!(
        hear("porchu aç", Lang::Tr),
        "ask first: lock.unlock lock.porch"
    );
    Ok(())
}

/// Somebody puts a whole letter into the line.
#[test]
fn a_letter_is_no_wish_and_is_answered_at_once() -> TestResult {
    let family = Family::speaking(Lang::En)?;
    let house = House::of(&family.home);
    let begun = std::time::Instant::now();
    for words in [30, 40, 41, 20_000] {
        let letter = "turn on the lamp in the kitchen ".repeat(words / 7 + 1);
        let letter: Vec<&str> = letter.split(' ').take(words).collect();
        let heard = house.hear(&letter.join(" "), Lang::En);
        assert_eq!(heard, Heard::NotUnderstood, "{words} words");
    }
    // Far more than it takes, and far less than without a limit.
    assert!(begun.elapsed().as_secs() < 20, "{:?}", begun.elapsed());
    Ok(())
}

/// A drive that is set up as a switch does not say that it opens something. Its
/// name or its room does, in whichever language.
#[test]
fn a_switch_that_may_be_a_drive_asks_as_well() -> TestResult {
    let family = Family::new()?;
    let add = |domain: &str, name: &str| family.add(domain, name, "off", Attributes::new());
    for name in ["Garage", "Side gate", "Hoftor", "Kellertür", "Bahçe kapısı"] {
        add("switch", name)?;
    }
    let (relay, lamp) = (add("switch", "Relay")?, add("light", "Bulb")?);
    for (name, asks) in [("Radiator", false), ("Motor", false), ("Outdoor", false)] {
        add("switch", name)?;
        let heard = House::of(&family.home).hear(&format!("turn on {name}"), Lang::En);
        assert_eq!(
            matches!(heard, Heard::AskFirst(_)),
            asks,
            "{name}: {heard:?}"
        );
    }
    let room = family.home.areas().create("Garaj")?;
    for thing in [&relay, &lamp] {
        family.home.entities().set_area(thing, Some(&room.id))?;
    }
    let house = House::of(&family.home);
    for name in [
        "garage",
        "side gate",
        "hoftor",
        "kellertür",
        "bahçe kapısı",
        "relay",
        "bulb",
    ] {
        let heard = house.hear(&format!("turn on {name}"), Lang::En);
        assert!(matches!(heard, Heard::AskFirst(_)), "{name}: {heard:?}");
        let heard = house.hear(&format!("turn off {name}"), Lang::En);
        assert!(matches!(heard, Heard::Do(_)), "{name}: {heard:?}");
    }
    Ok(())
}
