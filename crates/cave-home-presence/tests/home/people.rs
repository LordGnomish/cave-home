// SPDX-License-Identifier: Apache-2.0
//! Who is at home: phones that come and go, people with several of them, and
//! rules about it.

use crate::support::{
    Rig, Scratch, TOWER, TestResult, add_rules, family, has_run, minutes, square, state, within,
};
use cave_home_hub::{Attributes, Command, NewEntity, Refused, TestClock};
use cave_home_presence::{Phone, Presence, PresenceConfig, PresenceError, Seen, Zone};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::macros::datetime;

const ISTANBUL: (OffsetDateTime, &str) = (datetime!(2021-06-01 9:00 +3), "Europe/Istanbul");

const AYSE: &str = "person.ayse";
const DENIZ: &str = "person.deniz";
const PHONE: &str = "device_tracker.ayse_phone";
const WATCH: &str = "device_tracker.ayse_watch";
const OTHER_PHONE: &str = "device_tracker.deniz_phone";

const HERE: Seen = Seen::At {
    latitude: 41.0101,
    longitude: 28.9801,
    accuracy: 5.0,
};

fn at_the_square() -> Result<PresenceConfig, crate::support::TestError> {
    Ok(PresenceConfig {
        place: Some(square()?),
        zones: vec![Zone::new("Tower", 41.0256, 28.9741, 150.0)?],
        ..family()
    })
}

/// When the last one has left, the heating goes down; when the first one is
/// back, it goes up. The lamp stands for the heating.
const HEATING: &str = r"
- id: down
  triggers:
    - trigger: numeric_state
      entity_id: zone.home
      below: 1
  actions:
    - action: light.turn_off
      target: { entity_id: light.lamp }
- id: up
  triggers:
    - trigger: numeric_state
      entity_id: zone.home
      above: 0
  actions:
    - action: light.turn_on
      target: { entity_id: light.lamp }
";

/// Two people with three devices come and go for a day.
#[tokio::test]
async fn two_people_with_three_devices() -> TestResult {
    let mut rig = Rig::new(ISTANBUL, at_the_square()?, HEATING)?;
    let presence = rig.presence.clone();
    for entity in [AYSE, DENIZ, PHONE, WATCH, OTHER_PHONE] {
        assert_eq!(rig.state(entity), "unknown", "{entity}");
    }
    assert_eq!(rig.state("zone.home"), "unknown");

    presence.report(PHONE, Seen::OnNetwork)?;
    presence.report(WATCH, Seen::OnNetwork)?;
    presence.report(OTHER_PHONE, Seen::OnNetwork)?;
    let (command, _) = within(rig.asked.recv())
        .await?
        .ok_or("the home has ended")?;
    assert!(matches!(command, Command::TurnOn { .. }));
    has_run(&rig.home, "up", 1).await?;
    assert_eq!(rig.state(AYSE), "home");
    assert_eq!(rig.state("zone.home"), "2");
    assert_eq!(rig.attribute("zone.home", "persons"), json!([AYSE, DENIZ]));

    // Ayşe goes to the tower with the phone. The watch stays on the charger.
    presence.report(PHONE, TOWER)?;
    rig.hands.pass(minutes(2));
    presence.report(WATCH, Seen::OnNetwork)?;
    presence.report(OTHER_PHONE, Seen::OnNetwork)?;
    assert_eq!(rig.state(PHONE), "home", "it was in the network just now");
    rig.hands.pass(minutes(2));
    presence.report(WATCH, Seen::OnNetwork)?;
    presence.report(OTHER_PHONE, Seen::OnNetwork)?;
    rig.until(PHONE, "Tower").await?;
    assert_eq!(
        rig.state(AYSE),
        "home",
        "the watch in the network counts more"
    );

    // The watch is switched off.
    rig.hands.pass(minutes(2));
    presence.report(OTHER_PHONE, Seen::OnNetwork)?;
    rig.hands.pass(minutes(2));
    presence.report(OTHER_PHONE, Seen::OnNetwork)?;
    rig.until(WATCH, "not_home").await?;
    rig.until(AYSE, "Tower").await?;
    assert_eq!(rig.attribute(AYSE, "source"), PHONE);
    assert_eq!(rig.state("zone.home"), "1");
    assert_eq!(rig.state("zone.tower"), "1");
    assert_eq!(rig.attribute("zone.tower", "persons"), json!([AYSE]));

    // Deniz leaves as well, and everybody is gone.
    rig.hands.pass(minutes(4));
    rig.until(DENIZ, "not_home").await?;
    let (command, _) = within(rig.asked.recv())
        .await?
        .ok_or("the home has ended")?;
    assert!(matches!(command, Command::TurnOff { .. }));
    has_run(&rig.home, "down", 1).await?;
    assert_eq!(rig.state("zone.home"), "0");

    // Somebody is back.
    presence.report(PHONE, HERE)?;
    let (command, _) = within(rig.asked.recv())
        .await?
        .ok_or("the home has ended")?;
    assert!(matches!(command, Command::TurnOn { .. }));
    assert_eq!(rig.state(AYSE), "home");
    assert_eq!(rig.state("zone.tower"), "0");
    rig.stop().await
}

/// A rule looks at more than what has started it: whoever hears that a phone is
/// away finds its owner away as well, and the house empty.
#[tokio::test]
async fn a_rule_finds_everything_as_it_is_now() -> TestResult {
    let text = r#"
- id: empty
  triggers: { trigger: state, entity_id: person.deniz, to: not_home }
  conditions: { condition: numeric_state, entity_id: zone.home, below: 1 }
  actions: { action: light.turn_off, target: { entity_id: light.lamp } }
- id: owner
  triggers: { trigger: state, entity_id: device_tracker.deniz_phone, to: home }
  conditions:
    - { condition: state, entity_id: person.deniz, state: home }
    - { condition: state, entity_id: zone.home, state: "1" }
  actions: { action: light.turn_on, target: { entity_id: light.lamp } }
"#;
    let mut rig = Rig::new(ISTANBUL, at_the_square()?, text)?;
    rig.presence.report(PHONE, TOWER)?;
    rig.presence.report(OTHER_PHONE, Seen::OnNetwork)?;
    let (command, _) = within(rig.asked.recv())
        .await?
        .ok_or("the home has ended")?;
    assert!(matches!(command, Command::TurnOn { .. }));
    rig.hands.pass(minutes(4));
    let (command, _) = within(rig.asked.recv())
        .await?
        .ok_or("the home has ended")?;
    assert!(matches!(command, Command::TurnOff { .. }));
    rig.stop().await
}

/// Whom the home knows from its Wi-Fi is in the zone of the home, and no rule for an
/// empty house begins.
#[tokio::test]
async fn who_is_in_the_network_is_in_the_zone_of_the_home() -> TestResult {
    let text = r"
- id: here
  triggers: { trigger: state, entity_id: person.deniz, to: home }
  conditions: { condition: zone, entity_id: person.deniz, zone: zone.home }
  actions: { action: light.turn_on, target: { entity_id: light.lamp } }
- id: empty
  triggers: { trigger: state, entity_id: person.deniz, to: home }
  conditions: { not: { condition: zone, entity_id: person.deniz, zone: zone.home } }
  actions: { action: light.turn_off, target: { entity_id: light.lamp } }
";
    let mut rig = Rig::new(ISTANBUL, at_the_square()?, text)?;
    rig.presence.report(OTHER_PHONE, Seen::OnNetwork)?;
    let (command, _) = within(rig.asked.recv())
        .await?
        .ok_or("the home has ended")?;
    assert!(matches!(command, Command::TurnOn { .. }), "{command:?}");
    rig.stop().await
}

/// A rule for an empty house, one that asks whether it is empty, and one that
/// also asks whether there is nobody whom the home does not know of.
const EMPTY: &str = r"
- id: left
  triggers: { trigger: numeric_state, entity_id: zone.home, below: 1 }
  actions: { action: light.turn_off, target: { entity_id: light.lamp } }
- id: asks
  triggers: { trigger: state, entity_id: person.ayse }
  conditions: { condition: numeric_state, entity_id: zone.home, below: 1 }
  actions: { action: light.turn_off, target: { entity_id: light.lamp } }
- id: nobody_else
  triggers: { trigger: numeric_state, entity_id: zone.home, below: 1 }
  conditions:
    condition: numeric_state
    entity_id: zone.home
    attribute: persons_unknown
    below: 1
  actions: { action: light.turn_off, target: { entity_id: light.lamp } }
";

/// Nobody was seen yet, or not everybody: that is no empty house. It is one
/// once everybody who is followed is known to be somewhere else.
#[tokio::test]
async fn a_house_is_empty_when_everybody_is_known_to_be_away() -> TestResult {
    let mut rig = Rig::new(ISTANBUL, at_the_square()?, EMPTY)?;
    let presence = rig.presence.clone();
    for zone in ["zone.home", "zone.tower"] {
        assert_eq!(rig.state(zone), "unknown", "{zone}");
        assert_eq!(rig.attribute(zone, "persons"), json!([]));
        assert_eq!(rig.attribute(zone, "persons_unknown"), 2);
    }

    presence.report(PHONE, TOWER)?;
    assert_eq!(rig.state(AYSE), "Tower");
    assert_eq!(rig.state("zone.tower"), "1", "one at least");
    assert_eq!(rig.state("zone.home"), "unknown", "Deniz may be there");
    assert_eq!(rig.attribute("zone.home", "persons_unknown"), 1);
    has_run(&rig.home, "left", 0).await?;
    has_run(&rig.home, "asks", 0).await?;

    presence.report(OTHER_PHONE, HERE)?;
    assert_eq!(rig.state("zone.home"), "1");
    assert_eq!(rig.attribute("zone.home", "persons_unknown"), 0);
    has_run(&rig.home, "left", 0).await?;

    presence.report(OTHER_PHONE, TOWER)?;
    assert_eq!(rig.state("zone.home"), "0");
    assert_eq!(rig.state("zone.tower"), "2");
    has_run(&rig.home, "left", 1).await?;
    has_run(&rig.home, "nobody_else", 1).await?;
    for _ in ["left", "nobody_else"] {
        assert!(within(rig.asked.recv()).await?.is_some());
    }
    presence.report(PHONE, Seen::OnNetwork)?;
    assert_eq!(rig.state("zone.home"), "1");
    has_run(&rig.home, "asks", 0).await?;
    rig.stop().await
}

/// Everybody is away, and the router cannot be reached now and then. The number
/// is `unknown` in between, and a rule by the number starts each time it is 0
/// again. One that says from what to what starts once.
#[tokio::test]
async fn a_router_that_comes_and_goes() -> TestResult {
    let rules = r#"
- id: each_time
  triggers: { trigger: numeric_state, entity_id: zone.home, below: 1 }
  actions: { action: light.turn_off, target: { entity_id: light.lamp } }
- id: once
  triggers: { trigger: state, entity_id: zone.home, from: "1", to: "0" }
  actions: { action: light.turn_off, target: { entity_id: light.lamp } }
"#;
    let mut config = at_the_square()?;
    config.people[1].devices = vec!["device_tracker.tablet".to_owned()];
    let mut rig = Rig::new(ISTANBUL, config, rules)?;
    let tablet = NewEntity {
        platform: "unifi".to_owned(),
        unique_id: "tablet".to_owned(),
        domain: "device_tracker".to_owned(),
        name: "Tablet".to_owned(),
        device: None,
    };
    let tablet = rig.home.add_entity(tablet, None)?;
    let router = Attributes::from([("source_type".to_owned(), "router".into())]);
    rig.presence.report(PHONE, TOWER)?;
    rig.home.report(&tablet, "home", router.clone())?;
    assert_eq!(rig.state("zone.home"), "1");
    rig.home.report(&tablet, "not_home", router.clone())?;
    has_run(&rig.home, "each_time", 1).await?;
    has_run(&rig.home, "once", 1).await?;
    for again in 1..=3 {
        rig.home.set_available(&tablet, false)?;
        assert_eq!(rig.state("zone.home"), "unknown");
        rig.home.report(&tablet, "not_home", router.clone())?;
        assert_eq!(rig.state("zone.home"), "0");
        has_run(&rig.home, "each_time", 1 + again).await?;
        has_run(&rig.home, "once", 1).await?;
    }
    for _ in 0..5 {
        assert!(within(rig.asked.recv()).await?.is_some());
    }
    rig.stop().await
}

/// Who is not followed is never known, and the others can still have left. The
/// zone says that there is somebody else.
#[tokio::test]
async fn who_is_not_followed_does_not_keep_the_house_full() -> TestResult {
    let mut config = at_the_square()?;
    config.people[1].is_followed = false;
    let mut rig = Rig::new(ISTANBUL, config, EMPTY)?;
    assert_eq!(rig.state("zone.home"), "unknown");
    rig.presence.report(PHONE, HERE)?;
    assert_eq!(rig.state("zone.home"), "1");
    rig.presence.report(PHONE, TOWER)?;
    assert_eq!(rig.state("zone.home"), "0");
    assert_eq!(rig.attribute("zone.home", "persons_unknown"), 1);
    has_run(&rig.home, "left", 1).await?;
    has_run(&rig.home, "asks", 1).await?;
    has_run(&rig.home, "nobody_else", 0).await?;
    for _ in ["left", "asks"] {
        assert!(within(rig.asked.recv()).await?.is_some());
    }

    // Deniz agrees, and was not seen yet.
    rig.presence.follow(DENIZ, true)?;
    assert_eq!(rig.state("zone.home"), "unknown");
    rig.presence.follow(DENIZ, false)?;
    assert_eq!(rig.state("zone.home"), "0");
    // The house has become empty once more for the rule.
    has_run(&rig.home, "left", 2).await?;
    assert!(within(rig.asked.recv()).await?.is_some());
    // Now nobody is followed any more.
    rig.presence.follow(AYSE, false)?;
    assert_eq!(rig.state("zone.home"), "unknown");
    assert_eq!(rig.attribute("zone.home", "persons_unknown"), 2);
    rig.stop().await
}

/// A home that was told of no people cannot say that nobody is there. A
/// template that takes `unknown` for a number says so all the same, and the
/// page about people warns of it.
#[tokio::test]
async fn a_home_without_people() -> TestResult {
    let rules = r#"
- id: right
  triggers: { trigger: event, event_type: bell }
  conditions: "{{ is_state('zone.home', '0') }}"
  actions: { action: light.turn_off, target: { entity_id: light.lamp } }
- id: with_a_default
  triggers: { trigger: event, event_type: bell }
  conditions: "{{ states('zone.home') | int(0) == 0 }}"
  actions: { event: rang }
- id: by_the_list
  triggers: { trigger: event, event_type: bell }
  conditions: "{{ state_attr('zone.home', 'persons') | count == 0 }}"
  actions: { event: rang }
"#;
    let mut config = at_the_square()?;
    config.people.clear();
    config.phones.clear();
    let rig = Rig::new(ISTANBUL, config, rules)?;
    let (origin, context) = (
        cave_home_hub::EventOrigin::Local,
        cave_home_hub::Context::new(),
    );
    rig.home
        .bus()
        .fire_parts("bell", Value::Null, origin, context);
    has_run(&rig.home, "with_a_default", 1).await?;
    has_run(&rig.home, "by_the_list", 1).await?;
    has_run(&rig.home, "right", 0).await?;
    assert_eq!(rig.state("zone.home"), "unknown");
    assert_eq!(rig.attribute("zone.home", "persons_unknown"), 0);
    rig.stop().await
}

/// A phone sleeps and is not in the network for four minutes. One that may
/// sleep for five has not been away, one that may for three has.
#[tokio::test]
async fn a_phone_that_is_away_for_four_minutes() -> TestResult {
    let mut config = at_the_square()?;
    config.phones[0].consider_home = minutes(5);
    let rig = Rig::new(ISTANBUL, config, "")?;
    let presence = &rig.presence;
    presence.report(PHONE, Seen::OnNetwork)?;
    presence.report(OTHER_PHONE, Seen::OnNetwork)?;
    presence.report(PHONE, Seen::OffNetwork)?;
    presence.report(OTHER_PHONE, Seen::OffNetwork)?;
    assert_eq!(rig.state(PHONE), "home", "it may only sleep");
    rig.hands.pass(minutes(4));
    // Both are looked at in the same step.
    rig.until(DENIZ, "not_home").await?;
    assert_eq!(rig.state(PHONE), "home");
    assert_eq!(rig.state(AYSE), "home");
    presence.report(PHONE, Seen::OnNetwork)?;
    presence.report(OTHER_PHONE, Seen::OnNetwork)?;
    assert_eq!(rig.state(DENIZ), "home", "back at once");
    rig.hands.pass(minutes(4));
    rig.until(DENIZ, "not_home").await?;
    assert_eq!(rig.state(AYSE), "home", "the five minutes begin anew");
    rig.hands.pass(minutes(2));
    rig.until(AYSE, "not_home").await?;
    rig.stop().await
}

/// It is no matter for a phone that sleeps that somebody sets the clock.
#[tokio::test]
async fn a_clock_that_is_set_sends_nobody_away() -> TestResult {
    let rig = Rig::new(ISTANBUL, at_the_square()?, "")?;
    rig.presence.report(PHONE, Seen::OnNetwork)?;
    rig.hands.set(datetime!(2021-06-01 21:30 +3));
    rig.hands.pass(minutes(2));
    // The sun has been looked at, and with it the phones.
    rig.until("sun.sun", "below_horizon").await?;
    assert_eq!(rig.state(AYSE), "home");
    rig.hands.pass(minutes(2));
    rig.until(AYSE, "not_home").await?;
    rig.stop().await
}

/// After a start nobody knows who is there until a phone is seen, and one that
/// is not seen has the whole time to wake up before it is away.
#[tokio::test]
async fn after_a_start() -> TestResult {
    let rig = Rig::new(ISTANBUL, at_the_square()?, "")?;
    rig.presence.report(PHONE, Seen::OffNetwork)?;
    assert_eq!(rig.state(PHONE), "unknown");
    assert_eq!(rig.state(AYSE), "unknown");
    rig.hands.pass(minutes(4));
    rig.until(AYSE, "not_home").await?;
    assert_eq!(rig.state(DENIZ), "unknown", "nobody has said a word");
    rig.stop().await
}

/// The order of the devices of a person, as Home Assistant 2026.5.2 has it
/// (`Person._update_state`, `components/person/__init__.py`): one in the
/// network, then the latest position, then whatever is away.
#[tokio::test]
async fn which_device_counts() -> TestResult {
    let rig = Rig::new(ISTANBUL, at_the_square()?, "")?;
    let presence = &rig.presence;
    presence.report(PHONE, HERE)?;
    assert_eq!(rig.attribute(PHONE, "source_type"), "gps");
    assert_eq!(rig.attribute(AYSE, "source"), PHONE);
    presence.report(WATCH, TOWER)?;
    assert_eq!(rig.state(AYSE), "Tower", "the later position");
    assert_eq!(rig.attribute(AYSE, "latitude"), 41.0256);
    assert_eq!(rig.attribute(AYSE, "gps_accuracy"), 10.0);
    assert_eq!(rig.attribute(AYSE, "in_zones"), json!(["zone.tower"]));
    presence.report(PHONE, HERE)?;
    assert_eq!(rig.state(AYSE), "home", "the same place again, but later");
    presence.report(PHONE, TOWER)?;
    presence.report(WATCH, Seen::OnNetwork)?;
    assert_eq!(rig.state(AYSE), "home", "the watch is in the network");
    assert_eq!(rig.attribute(AYSE, "source"), WATCH);
    assert_eq!(rig.attribute(WATCH, "source_type"), "router");
    // In the network is where the home is.
    assert_eq!(rig.attribute(AYSE, "latitude"), 41.01);
    assert_eq!(rig.attribute(AYSE, "id"), "ayse");
    assert_eq!(
        rig.attribute(AYSE, "device_trackers"),
        json!([PHONE, WATCH])
    );
    assert_eq!(rig.attribute(AYSE, "friendly_name"), "Ayşe");
    rig.stop().await
}

/// An app that knows its person and has no device of its own in the home.
#[tokio::test]
async fn a_report_about_a_person() -> TestResult {
    let mut config = at_the_square()?;
    config.people[1].devices.clear();
    let rig = Rig::new(ISTANBUL, config, "")?;
    rig.presence.report(DENIZ, TOWER)?;
    assert_eq!(rig.state(DENIZ), "Tower");
    assert_eq!(rig.attribute(DENIZ, "source"), Value::Null);
    rig.presence.report(DENIZ, Seen::OnNetwork)?;
    assert_eq!(rig.state(DENIZ), "home");
    rig.hands.pass(minutes(4));
    rig.until(DENIZ, "Tower").await?;
    rig.stop().await
}

/// A device that another part of the program shows in the home, as the `UniFi`
/// adapter does with the phones on the Wi-Fi.
#[tokio::test]
async fn a_device_of_another_adapter() -> TestResult {
    let mut config = at_the_square()?;
    config.people[1].devices = vec!["device_tracker.tablet".to_owned()];
    let rig = Rig::new(ISTANBUL, config, "")?;
    assert_eq!(rig.state(DENIZ), "unknown");
    let tablet = rig.home.add_entity(
        NewEntity {
            platform: "unifi".to_owned(),
            unique_id: "tablet".to_owned(),
            domain: "device_tracker".to_owned(),
            name: "Tablet".to_owned(),
            device: None,
        },
        None,
    )?;
    let router = Attributes::from([("source_type".to_owned(), "router".into())]);
    rig.home.report(&tablet, "home", router.clone())?;
    assert_eq!(rig.state(DENIZ), "home");
    assert_eq!(rig.state("zone.home"), "1");
    rig.home.report(&tablet, "not_home", router)?;
    assert_eq!(rig.state(DENIZ), "not_home");
    rig.home.set_available(&tablet, false)?;
    assert_eq!(rig.state(DENIZ), "unknown");
    rig.stop().await
}

/// Adds `device_tracker.<id>`, which another adapter shows.
fn add_device(rig: &Rig, id: &str) -> Result<String, Refused> {
    let device = NewEntity {
        platform: "test".to_owned(),
        unique_id: id.to_owned(),
        domain: "device_tracker".to_owned(),
        name: id.to_owned(),
        device: None,
    };
    rig.home.add_entity(device, None)
}

/// What an adapter says about a device with a position. `fix` is when that
/// position was found.
fn gps(fix: &str) -> Attributes {
    Attributes::from([
        ("source_type".to_owned(), "gps".into()),
        ("fix".to_owned(), fix.into()),
    ])
}

/// Two devices of other adapters that say where they are. The one with the
/// latest news counts. An adapter that asks its device every minute and gets
/// the same answer has none.
#[tokio::test]
async fn the_latest_news_of_other_adapters() -> TestResult {
    let mut config = at_the_square()?;
    let (car, bike) = ("device_tracker.car", "device_tracker.bike");
    config.people[1].devices = vec![car.to_owned(), bike.to_owned()];
    let rig = Rig::new(ISTANBUL, config, "")?;
    add_device(&rig, "car")?;
    add_device(&rig, "bike")?;
    for (device, state, fix, expected) in [
        (car, "Work", "8:00", "Work"),
        (bike, "School", "9:01", "School"),
        // Asked again, and it still stands where it stood.
        (car, "Work", "8:00", "School"),
        // The same place, and it has found out anew.
        (car, "Work", "9:03", "Work"),
    ] {
        rig.hands.pass(minutes(1));
        rig.home.report(device, state, gps(fix))?;
        assert_eq!(rig.state(DENIZ), expected, "{device} {fix}");
    }
    // It was out of reach, and says again what it has said before.
    rig.home.report(bike, "School", gps("9:04"))?;
    rig.home.set_available(car, false)?;
    rig.home.set_available(car, true)?;
    rig.home.report(car, "Work", gps("9:03"))?;
    assert_eq!(rig.state(DENIZ), "School", "it has been away");
    // Another name is no news.
    rig.home.report(bike, "School", gps("9:05"))?;
    rig.home.entities().rename(car, Some("Old car"))?;
    rig.home.report(bike, "School", gps("9:05"))?;
    assert_eq!(rig.state(DENIZ), "School");
    rig.stop().await
}

/// A position from before the phone came into the network does not become the
/// latest one when the phone leaves it.
#[tokio::test]
async fn an_old_position_stays_old() -> TestResult {
    let mut config = at_the_square()?;
    config.zones.push(Zone::new("Office", 41.1, 29.0, 100.0)?);
    let rig = Rig::new(ISTANBUL, config, "")?;
    let office = Seen::At {
        latitude: 41.1,
        longitude: 29.0,
        accuracy: 5.0,
    };
    for person in [false, true] {
        // The same for what is said about a person without a device.
        let who = if person { AYSE } else { PHONE };
        rig.presence.report(who, TOWER)?;
        rig.hands.pass(minutes(60));
        rig.presence.report(who, Seen::OnNetwork)?;
        assert_eq!(rig.state(AYSE), "home");
        rig.hands.pass(minutes(2));
        rig.presence.report(WATCH, office)?;
        assert_eq!(rig.state(AYSE), "home");
        rig.hands.pass(minutes(2));
        rig.until(AYSE, "Office").await?;
    }
    rig.stop().await
}

/// Somebody sets the clock back by an hour between two reports. The later one
/// is the later one all the same.
#[tokio::test]
async fn reports_around_a_clock_that_is_set_back() -> TestResult {
    let mut config = at_the_square()?;
    config.people[0]
        .devices
        .push("device_tracker.car".to_owned());
    let rig = Rig::new(ISTANBUL, config, "")?;
    add_device(&rig, "car")?;
    rig.presence.report(PHONE, TOWER)?;
    rig.hands.set(datetime!(2021-06-01 8:00 +3));
    rig.presence.report(WATCH, HERE)?;
    assert_eq!(rig.state(AYSE), "home");
    rig.hands.set(datetime!(2021-06-01 7:00 +3));
    rig.home
        .report("device_tracker.car", "Garage", gps("7:00"))?;
    assert_eq!(rig.state(AYSE), "Garage");
    rig.stop().await
}

/// A phone can sleep for as long as anybody likes.
#[tokio::test]
async fn a_phone_that_may_sleep_for_ever() -> TestResult {
    let mut config = at_the_square()?;
    config.phones[0].consider_home = std::time::Duration::MAX;
    let rig = Rig::new(ISTANBUL, config, "")?;
    rig.presence.report(PHONE, Seen::OnNetwork)?;
    rig.presence.report(OTHER_PHONE, Seen::OnNetwork)?;
    rig.hands.pass(minutes(60 * 24 * 365));
    rig.until(DENIZ, "not_home").await?;
    assert_eq!(rig.state(AYSE), "home");
    rig.stop().await
}

/// The clock is looked at once a minute, but a phone that may sleep for ten
/// seconds is gone after ten.
#[tokio::test]
async fn a_phone_that_may_not_sleep_long() -> TestResult {
    let mut config = at_the_square()?;
    config.phones[0].consider_home = std::time::Duration::from_secs(10);
    let rig = Rig::new(ISTANBUL, config, "")?;
    // The first look is over.
    rig.hands.pass(minutes(2));
    rig.until("sun.sun", "above_horizon").await?;
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let seen = rig.home.clock().now();
    rig.presence.report(PHONE, Seen::OnNetwork)?;
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    rig.hands.pass(std::time::Duration::from_secs(10));
    rig.until(AYSE, "not_home").await?;
    let away = rig.home.states().get(AYSE).ok_or("a person")?.last_changed;
    assert!(away - seen < time::Duration::seconds(40), "{}", away - seen);
    rig.stop().await
}

/// Nobody is followed who has not agreed, and whoever changes their mind is
/// forgotten.
#[tokio::test]
async fn nobody_is_followed_without_being_asked() -> TestResult {
    let mut config = at_the_square()?;
    config.people[0].is_followed = false;
    config.phones.push(Phone::new("lost", "Lost phone"));
    let rig = Rig::new(ISTANBUL, config, "")?;
    let presence = &rig.presence;
    for who in [AYSE, PHONE, "device_tracker.lost"] {
        let refused = presence.report(who, HERE);
        assert!(
            matches!(refused, Err(PresenceError::NotFollowed(_))),
            "{who}: {refused:?}"
        );
    }
    assert_eq!(rig.state(AYSE), "unknown");
    assert_eq!(rig.state(PHONE), "none", "the home does not even show it");

    presence.follow(AYSE, true)?;
    assert_eq!(rig.state(PHONE), "unknown", "nothing was remembered");
    presence.report(PHONE, HERE)?;
    assert_eq!(rig.state(AYSE), "home");
    presence.follow(AYSE, false)?;
    assert_eq!(rig.state(AYSE), "unknown");
    assert_eq!(rig.attribute(AYSE, "latitude"), Value::Null);
    assert_eq!(rig.attribute(AYSE, "source"), Value::Null);
    assert_eq!(rig.state(PHONE), "unavailable");
    assert_eq!(rig.attribute(PHONE, "latitude"), Value::Null);
    assert_eq!(rig.state("zone.home"), "unknown", "nobody else was seen");
    presence.follow(AYSE, true)?;
    assert_eq!(rig.state(AYSE), "unknown", "where they were is forgotten");
    // The same for what was said about them without a device.
    presence.report(AYSE, HERE)?;
    assert_eq!(rig.state(AYSE), "home");
    presence.follow(AYSE, false)?;
    presence.follow(AYSE, true)?;
    assert_eq!(rig.state(AYSE), "unknown");
    rig.stop().await
}

/// A switch that is off is off for all devices, also when somebody has taken one
/// of them out of the home.
#[tokio::test]
async fn a_switch_is_off_for_all_devices() -> TestResult {
    for by_settings in [false, true] {
        let rig = Rig::new(ISTANBUL, at_the_square()?, "")?;
        rig.presence.report(PHONE, TOWER)?;
        rig.presence.report(WATCH, TOWER)?;
        rig.home.remove_entity(PHONE)?;
        if by_settings {
            let mut config = at_the_square()?;
            config.people[0].is_followed = false;
            rig.presence.change(config)?;
        } else {
            rig.presence.follow(AYSE, false)?;
        }
        assert_eq!(rig.state(WATCH), "unavailable");
        assert_eq!(rig.attribute(WATCH, "latitude"), Value::Null);
        assert_eq!(rig.state(AYSE), "unknown");
        assert_eq!(rig.state("zone.tower"), "unknown", "nobody was seen");
        assert_eq!(rig.attribute("zone.tower", "persons"), json!([]));
        rig.presence.follow(AYSE, true)?;
        assert_eq!(rig.state(PHONE), "unknown", "it is back");
        rig.stop().await?;
    }
    Ok(())
}

/// Two devices of other adapters are there before anybody asks for them. The one
/// that has changed last counts, whenever the home begins to look at them.
#[tokio::test]
async fn devices_that_were_there_before() -> TestResult {
    let mut config = at_the_square()?;
    let (car, bike) = ("device_tracker.car", "device_tracker.bike");
    config.people.pop();
    let rig = Rig::new(ISTANBUL, config.clone(), "")?;
    add_device(&rig, "car")?;
    add_device(&rig, "bike")?;
    rig.home.report(car, "Work", gps("9:00"))?;
    rig.hands.pass(minutes(1));
    rig.home.report(bike, "School", gps("9:01"))?;
    rig.hands.pass(minutes(1));

    config.people[0].devices = vec![car.to_owned(), bike.to_owned()];
    rig.presence.change(config.clone())?;
    assert_eq!(rig.state(AYSE), "School", "after a change");
    rig.presence.follow(AYSE, false)?;
    rig.presence.follow(AYSE, true)?;
    assert_eq!(rig.state(AYSE), "School", "after the switch");
    rig.presence.stop().await;
    let presence = Presence::start(config.clone(), rig.home.clone())?;
    assert_eq!(rig.state(AYSE), "School", "after a start");

    // Somebody sets the clock back. What was before is before all the same.
    rig.hands.set(datetime!(2021-06-01 8:05 +3));
    presence.follow(AYSE, false)?;
    presence.follow(AYSE, true)?;
    rig.hands.pass(minutes(1));
    presence.report(AYSE, TOWER)?;
    assert_eq!(rig.state(AYSE), "Tower");
    presence.stop().await;
    rig.stop().await
}

/// A device that was taken out of the home and comes back has news, whatever it
/// says.
#[tokio::test]
async fn a_device_that_comes_back() -> TestResult {
    let mut config = at_the_square()?;
    let (car, bike) = ("device_tracker.car", "device_tracker.bike");
    config.people[1].devices = vec![car.to_owned(), bike.to_owned()];
    let rig = Rig::new(ISTANBUL, config, "")?;
    add_device(&rig, "car")?;
    add_device(&rig, "bike")?;
    rig.home.report(car, "Work", gps("9:00"))?;
    rig.hands.pass(minutes(1));
    rig.home.report(bike, "School", gps("9:01"))?;
    rig.home.remove_entity(car)?;
    rig.hands.pass(minutes(1));
    add_device(&rig, "car")?;
    rig.home.report(car, "Work", gps("9:00"))?;
    assert_eq!(rig.state(DENIZ), "Work");
    rig.stop().await
}

/// A device that two people share is followed for the one who has agreed, and
/// says nothing about the other.
#[tokio::test]
async fn a_device_that_two_people_share() -> TestResult {
    let mut config = at_the_square()?;
    config.people[0].is_followed = false;
    config.people[1].devices.push(PHONE.to_owned());
    let rig = Rig::new(ISTANBUL, config, "")?;
    rig.presence.report(PHONE, HERE)?;
    assert_eq!(rig.state(DENIZ), "home");
    assert_eq!(rig.state(AYSE), "unknown");
    rig.stop().await
}

/// Where somebody was is in no file, and not in the home after the next start.
#[tokio::test]
async fn where_somebody_was_is_not_kept() -> TestResult {
    let scratch = Scratch::new()?;
    let clock = || TestClock::at(ISTANBUL.0).clock().in_zone(ISTANBUL.1);
    let home = scratch.home(clock()?)?;
    let presence = Presence::start(at_the_square()?, home.clone())?;
    presence.report(PHONE, HERE)?;
    assert_eq!(state(&home, AYSE), "home");
    presence.stop().await;
    assert_eq!(state(&home, AYSE), "unavailable");
    assert!(matches!(
        presence.report(PHONE, HERE),
        Err(PresenceError::Stopped)
    ));
    home.stop().await?;
    let kept = std::fs::read_to_string(home.file_path())?;
    assert!(kept.contains("person.ayse"));
    assert!(
        !kept.contains("41.01") && !kept.contains("latitude"),
        "{kept}"
    );
    let home = scratch.home(clock()?)?;
    let presence = Presence::start(at_the_square()?, home.clone())?;
    assert_eq!(state(&home, AYSE), "unknown");
    presence.stop().await;
    home.stop().await?;
    Ok(())
}

/// A home without a place knows who is in its network. A position it can only
/// compare with zones that have one.
#[tokio::test]
async fn a_home_without_a_place() -> TestResult {
    let mut config = at_the_square()?;
    config.place = None;
    let mut rig = Rig::new(ISTANBUL, config, HEATING)?;
    assert_eq!(rig.state("sun.sun"), "none");
    assert_eq!(rig.attribute("zone.home", "latitude"), Value::Null);
    rig.presence.report(PHONE, Seen::OnNetwork)?;
    let (command, _) = within(rig.asked.recv())
        .await?
        .ok_or("the home has ended")?;
    assert!(matches!(command, Command::TurnOn { .. }));
    has_run(&rig.home, "up", 1).await?;
    assert_eq!(rig.state("zone.home"), "1");
    rig.presence.report(OTHER_PHONE, TOWER)?;
    assert_eq!(rig.state(DENIZ), "Tower");
    rig.presence.report(OTHER_PHONE, HERE)?;
    assert_eq!(rig.state(DENIZ), "unknown", "it may be at home or not");
    let by_the_sun = "
- id: evening
  triggers: { trigger: sun, event: sunset }
  actions: { action: light.turn_on, target: { entity_id: light.lamp } }
";
    let refused = add_rules(&rig.home, by_the_sun)
        .err()
        .ok_or("it was taken")?;
    assert_eq!(
        refused.to_string(),
        "the automation cannot be used: this rule needs to know where your home is, and your \
         home does not know that — give it its latitude and longitude"
    );
    rig.stop().await
}

#[tokio::test]
async fn reports_that_make_no_sense() -> TestResult {
    let rig = Rig::new(ISTANBUL, at_the_square()?, "")?;
    let nobody = rig.presence.report("person.nobody", Seen::OnNetwork);
    assert_eq!(
        nobody.map_err(|error| error.to_string()),
        Err("your home knows nobody and no phone called `person.nobody`".to_owned())
    );
    let nowhere = Seen::At {
        latitude: 141.0,
        longitude: 28.9,
        accuracy: 5.0,
    };
    let refused = rig.presence.report(PHONE, nowhere).err().ok_or("taken")?;
    assert_eq!(
        refused.to_string(),
        "this is no place: the latitude has to be a number from -90 to 90"
    );
    for accuracy in [f64::NAN, f64::INFINITY, -1.0] {
        let vague = Seen::At {
            latitude: 41.0,
            longitude: 28.9,
            accuracy,
        };
        let refused = rig.presence.report(PHONE, vague);
        assert_eq!(refused, Err(PresenceError::Accuracy));
    }
    assert_eq!(rig.state(PHONE), "unknown");
    rig.stop().await
}
