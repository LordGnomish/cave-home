// SPDX-License-Identifier: Apache-2.0
//! Zones, and rules about who comes into one and goes out of it.

use crate::support::{Passed, Rig, TOWER, TestResult, add_tablet, family, square, within};
use cave_home_hub::{Attributes, Command, NewEntity};
use cave_home_presence::{PresenceConfig, Seen, Zone};
use serde_json::json;
use time::OffsetDateTime;
use time::macros::datetime;

const ISTANBUL: (OffsetDateTime, &str) = (datetime!(2021-06-01 9:00 +3), "Europe/Istanbul");
const PHONE: &str = "device_tracker.ayse_phone";

const ZONES: &str = "
zone:
  - name: Tower
    latitude: 41.0256
    longitude: 28.9741
    radius: 150
  - name: Old Town
    latitude: 41.0110
    longitude: 28.9700
    radius: 3000
    passive: true
  - name: Near the tower
    latitude: 41.0260
    longitude: 28.9750
    radius: 400
";

const fn at(latitude: f64, longitude: f64) -> Seen {
    Seen::At {
        latitude,
        longitude,
        accuracy: 0.0,
    }
}

fn config() -> Result<PresenceConfig, crate::support::TestError> {
    let zones = Zone::from_text(ZONES).map_err(|problems| format!("{problems:?}"))?;
    Ok(PresenceConfig {
        place: Some(square()?),
        zones,
        ..family()
    })
}

#[tokio::test]
async fn zones_are_in_the_home() -> TestResult {
    let rig = Rig::new(ISTANBUL, config()?, "")?;
    for (id, name, radius, passive) in [
        ("zone.home", "Home", 100.0, false),
        ("zone.tower", "Tower", 150.0, false),
        ("zone.old_town", "Old Town", 3000.0, true),
        ("zone.near_the_tower", "Near the tower", 400.0, false),
    ] {
        assert_eq!(rig.state(id), "unknown");
        assert_eq!(rig.attribute(id, "friendly_name"), name);
        assert_eq!(rig.attribute(id, "radius"), radius);
        assert_eq!(rig.attribute(id, "passive"), passive);
        assert_eq!(rig.attribute(id, "persons"), json!([]));
        assert!(rig.attribute(id, "latitude").is_f64());
    }
    // Of several zones the smallest one says where somebody is, and a passive one
    // never does.
    rig.presence.report(PHONE, TOWER)?;
    assert_eq!(rig.state(PHONE), "Tower");
    assert_eq!(
        rig.attribute(PHONE, "in_zones"),
        json!(["zone.tower", "zone.near_the_tower", "zone.old_town"])
    );
    rig.presence.report(PHONE, at(41.0262, 28.9752))?;
    assert_eq!(rig.state(PHONE), "Tower");
    rig.presence.report(PHONE, at(41.0275, 28.9760))?;
    assert_eq!(rig.state(PHONE), "Near the tower");
    rig.presence.report(PHONE, at(41.0110, 28.9700))?;
    assert_eq!(rig.state(PHONE), "not_home");
    assert_eq!(rig.attribute(PHONE, "in_zones"), json!(["zone.old_town"]));
    // Everybody counts in each zone that they are in, also in a passive one.
    rig.presence.report("person.deniz", TOWER)?;
    for (id, there) in [
        ("zone.old_town", json!(["person.ayse", "person.deniz"])),
        ("zone.near_the_tower", json!(["person.deniz"])),
        ("zone.tower", json!(["person.deniz"])),
        ("zone.home", json!([])),
    ] {
        assert_eq!(rig.attribute(id, "persons"), there, "{id}");
        let count = there.as_array().map_or(0, Vec::len);
        assert_eq!(rig.state(id), count.to_string(), "{id}");
    }
    assert_eq!(
        rig.attribute("zone.old_town", "device_trackers"),
        json!([PHONE])
    );
    rig.stop().await
}

/// A rule for the moment somebody comes into a zone, one for the moment they
/// leave it, and a condition about where somebody is.
#[tokio::test]
async fn rules_about_zones() -> TestResult {
    let text = r"
- id: arrives
  mode: single
  triggers:
    - trigger: zone
      entity_id: person.ayse
      zone: zone.old_town
      event: enter
  conditions:
    - not:
        - condition: zone
          entity_id: person.ayse
          zone: zone.tower
  actions:
    - action: light.turn_on
      target: { entity_id: light.lamp }
- id: leaves
  triggers:
    - trigger: zone
      entity_id: person.ayse
      zone: zone.old_town
      event: leave
  actions:
    - action: light.turn_off
      target: { entity_id: light.lamp }
";
    let far = at(40.0, 29.0);
    let old_town = at(41.0110, 28.9700);
    let mut rig = Rig::new(ISTANBUL, config()?, text)?;
    let presence = rig.presence.clone();
    // From nowhere: nobody has seen Ayşe come.
    presence.report(PHONE, old_town)?;
    presence.report(PHONE, far)?;
    let (command, _) = within(rig.asked.recv())
        .await?
        .ok_or("the home has ended")?;
    assert!(matches!(command, Command::TurnOff { .. }));
    presence.report(PHONE, old_town)?;
    let (command, _) = within(rig.asked.recv())
        .await?
        .ok_or("the home has ended")?;
    assert!(matches!(command, Command::TurnOn { .. }));
    // Another place in the same zone is no news.
    presence.report(PHONE, at(41.0120, 28.9710))?;
    crate::support::has_run(&rig.home, "arrives", 1).await?;
    crate::support::has_run(&rig.home, "leaves", 1).await?;
    // Into the zone and to the tower at once: the condition is not met.
    presence.report(PHONE, far)?;
    let (command, _) = within(rig.asked.recv())
        .await?
        .ok_or("the home has ended")?;
    assert!(matches!(command, Command::TurnOff { .. }));
    presence.report(PHONE, TOWER)?;
    crate::support::has_run(&rig.home, "arrives", 1).await?;
    rig.stop().await
}

/// A car of another adapter comes home: whatever has a position is watched.
#[tokio::test]
async fn a_car_comes_home() -> TestResult {
    let text = r"
- id: garage
  triggers: { trigger: zone, entity_id: device_tracker.car, zone: zone.home }
  actions: { action: light.turn_on, target: { entity_id: light.lamp } }
";
    let mut rig = Rig::new(ISTANBUL, config()?, text)?;
    let car = NewEntity {
        platform: "test".to_owned(),
        unique_id: "car".to_owned(),
        domain: "device_tracker".to_owned(),
        name: "Car".to_owned(),
        device: None,
    };
    let car = rig.home.add_entity(car, None)?;
    let there = |latitude: f64| {
        Attributes::from([
            ("latitude".to_owned(), latitude.into()),
            ("longitude".to_owned(), 28.98.into()),
        ])
    };
    rig.home.report(&car, "not_home", there(41.2))?;
    rig.home.report(&car, "home", there(41.0101))?;
    assert!(within(rig.asked.recv()).await?.is_some());
    rig.stop().await
}

/// A zone called Home in the file takes the place of the one the home makes.
#[tokio::test]
async fn a_zone_called_home() -> TestResult {
    let mut config = config()?;
    config.zones = vec![Zone::new("Home", 41.0256, 28.9741, 60.0)?];
    let rig = Rig::new(ISTANBUL, config, "")?;
    assert_eq!(rig.attribute("zone.home", "radius"), 60.0);
    rig.presence.report(PHONE, TOWER)?;
    assert_eq!(rig.state(PHONE), "home");
    assert_eq!(rig.state("zone.home"), "1");
    assert_eq!(rig.home.states().all(Some("zone")).len(), 1);
    rig.stop().await
}

/// How exact a position is counts: for the zone somebody is in, and for the
/// moment in which they come into one. Of two zones around the same point the
/// smaller one counts.
#[tokio::test]
async fn a_position_that_is_not_exact() -> TestResult {
    let mut config = config()?;
    config.zones = vec![
        Zone::new("Large", 41.1, 29.0, 500.0)?,
        Zone::new("Small", 41.1, 29.0, 100.0)?,
    ];
    let mut rig = Rig::new(ISTANBUL, config, ARRIVES)?;
    let near = |accuracy| Seen::At {
        // Some 220 metres to the north.
        latitude: 41.102,
        longitude: 29.0,
        accuracy,
    };
    rig.presence.report(PHONE, near(10.0))?;
    assert_eq!(rig.state(PHONE), "Large");
    rig.presence.report(PHONE, near(200.0))?;
    assert_eq!(rig.state(PHONE), "Small");
    assert_eq!(
        rig.attribute(PHONE, "in_zones"),
        json!(["zone.small", "zone.large"])
    );
    assert!(within(rig.asked.recv()).await?.is_some());
    rig.stop().await
}

const ARRIVES: &str = "
- id: arrives
  triggers: { trigger: zone, entity_id: person.ayse, zone: zone.small }
  actions: { action: light.turn_on, target: { entity_id: light.lamp } }
";

/// Something whose state is not known is in no zone, whatever position it still
/// has: it comes back into the zone when it is known again.
#[tokio::test]
async fn a_state_that_is_not_known_is_in_no_zone() -> TestResult {
    let mut config = config()?;
    config.zones = vec![Zone::new("Small", 41.1, 29.0, 100.0)?];
    let rules = ARRIVES.replace("person.ayse", "device_tracker.car");
    let mut rig = Rig::new(ISTANBUL, config, &rules)?;
    let car = NewEntity {
        platform: "test".to_owned(),
        unique_id: "car".to_owned(),
        domain: "device_tracker".to_owned(),
        name: "Car".to_owned(),
        device: None,
    };
    let car = rig.home.add_entity(car, None)?;
    let there = Attributes::from([
        ("latitude".to_owned(), 41.1.into()),
        ("longitude".to_owned(), 29.0.into()),
    ]);
    for state in ["Small", "unknown", "Small"] {
        rig.home.report(&car, state, there.clone())?;
    }
    assert!(within(rig.asked.recv()).await?.is_some());
    rig.stop().await
}

const TABLET: &str = "device_tracker.tablet";

/// Deniz has a tablet, which a router knows. The router says that it is in the
/// network, or that it is not, and nothing about zones.
fn with_a_router() -> Result<(Rig, Passed), crate::support::TestError> {
    let mut config = config()?;
    config.zones.truncate(2);
    config.people[1].devices = vec![TABLET.to_owned()];
    let rig = Rig::new(ISTANBUL, config, "")?;
    assert_eq!(add_tablet(&rig.home, "tablet")?, TABLET);
    let passed = Passed::listen(&rig.home);
    Ok((rig, passed))
}

fn say(rig: &Rig, state: &str) -> TestResult {
    let router = Attributes::from([("source_type".to_owned(), "router".into())]);
    Ok(rig.home.report(TABLET, state, router)?)
}

/// What the bus says when the tablet and Deniz come (`enter`) or go (`leave`): the
/// home is in the old town.
fn both(how: &str) -> [String; 4] {
    [
        format!("{TABLET} {how} zone.home"),
        format!("{TABLET} {how} zone.old_town"),
        format!("person.deniz {how} zone.home"),
        format!("person.deniz {how} zone.old_town"),
    ]
}

/// Somebody comes and goes by the network of the home alone. It takes no position
/// for a rule to hear of it.
#[tokio::test]
async fn somebody_comes_and_goes_by_the_network() -> TestResult {
    let (rig, passed) = with_a_router()?;
    // They may have been there all the time.
    say(&rig, "home")?;
    assert_eq!(passed.take(), [""; 0]);
    say(&rig, "not_home")?;
    assert_eq!(passed.take(), both("leave"));
    say(&rig, "home")?;
    assert_eq!(passed.take(), both("enter"));
    rig.stop().await
}

/// While the router does not answer nobody leaves, and nobody comes home when it
/// answers again. Whoever has come or gone meanwhile has done so then.
#[tokio::test]
async fn nobody_leaves_because_a_router_does_not_answer() -> TestResult {
    let (rig, passed) = with_a_router()?;
    let is_silent = || rig.home.set_available(TABLET, false);
    say(&rig, "home")?;
    is_silent()?;
    assert_eq!(rig.state("person.deniz"), "unknown");
    say(&rig, "home")?;
    assert_eq!(passed.take(), [""; 0]);
    is_silent()?;
    assert_eq!(passed.take(), [""; 0]);
    say(&rig, "not_home")?;
    assert_eq!(passed.take(), both("leave"));
    is_silent()?;
    say(&rig, "home")?;
    assert_eq!(passed.take(), both("enter"));
    rig.stop().await
}

/// Where somebody was seen last is forgotten when they are not followed any more,
/// also if nobody knows where they are at that moment.
#[tokio::test]
async fn where_somebody_was_last_is_forgotten_with_them() -> TestResult {
    let deniz = "person.deniz";
    let (rig, passed) = with_a_router()?;
    let is_silent = || rig.home.set_available(TABLET, false);
    say(&rig, "home")?;
    rig.presence.follow(deniz, false)?;
    say(&rig, "not_home")?;
    let of_the_tablet = both("leave");
    assert_eq!(passed.take(), of_the_tablet[..2]);
    rig.presence.follow(deniz, true)?;
    assert_eq!(rig.state(deniz), "not_home");
    assert_eq!(passed.take(), [""; 0]);

    say(&rig, "home")?;
    assert_eq!(passed.take(), both("enter"));
    is_silent()?;
    rig.presence.follow(deniz, false)?;
    rig.presence.follow(deniz, true)?;
    say(&rig, "not_home")?;
    assert_eq!(rig.state(deniz), "not_home");
    assert_eq!(passed.take(), [""; 0]);
    rig.stop().await
}
