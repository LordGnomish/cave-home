// SPDX-License-Identifier: Apache-2.0
//! The zones of a home from the text of a file, and rules that name them.

use crate::support::TestResult;
use cave_home_automation::rules::{from_text, zones_from_text};
use serde_json::json;

/// The name, the numbers and whether it is passive, of each zone.
fn zones(text: &str) -> Result<Vec<(String, [f64; 3], bool)>, String> {
    let file = zones_from_text(text).map_err(|problems| {
        let problems: Vec<String> = problems.iter().map(ToString::to_string).collect();
        problems.join("\n")
    })?;
    let zones = file.zones.into_iter().map(|zone| {
        let circle = zone.circle;
        let numbers = [circle.latitude, circle.longitude, circle.radius];
        (zone.name, numbers, zone.is_passive)
    });
    Ok(zones.collect())
}

#[test]
fn zones_in_a_text() {
    let list = "
- name: Galata Tower
  latitude: 41.0256
  longitude: 28.9741
- name: The park
  latitude: \"41.0136\"
  longitude: -28.5
  radius: 250
  passive: yes
";
    let expected = Ok(vec![
        ("Galata Tower".to_owned(), [41.0256, 28.9741, 100.0], false),
        ("The park".to_owned(), [41.0136, -28.5, 250.0], true),
    ]);
    assert_eq!(zones(list), expected);
    assert_eq!(zones(&format!("zone:{list}")), expected);
    let one = "zone:\n  name: Work\n  latitude: 1\n  longitude: 2\n";
    let work = ("Work".to_owned(), [1.0, 2.0, 100.0], false);
    assert_eq!(zones(one), Ok(vec![work.clone()]));
    let two =
        format!("light: []\n{one}zone more:\n  - name: Work\n    latitude: 1\n    longitude: 2\n");
    assert_eq!(zones(&two), Ok(vec![work.clone(), work]));
    for nothing in ["", "zone:", "zone: []", "# later\n"] {
        assert_eq!(zones(nothing), Ok(vec![]), "{nothing}");
    }
}

/// A person is told what to change, and no number of a place is repeated.
#[test]
fn slips_in_zones() {
    for (text, expected) in [
        (
            "- name: Work\n  latitude: 41,0256\n  longitude: 281.9\n  radius: wide",
            "line 2: `latitude` needs a number from -90 to 90, with a point and no comma, not \
             what stands there\n\
             line 3: `longitude` needs a number from -180 to 180, with a point and no comma, not \
             what stands there\n\
             line 4: `radius` needs a number of metres, not what stands there",
        ),
        (
            "- latitude: 1\n  longitud: 2",
            "line 1: a zone needs `name`\n\
             line 2: `longitud` is not a field of a zone; did you mean `longitude`?",
        ),
        (
            "- Work",
            "line 1: `Work` stands where a zone is expected; it needs fields with a name and a \
             colon",
        ),
        (
            "- name: ''\n  latitude:\n  longitude: 2",
            "line 1: there is nothing in `name`\n\
             line 2: there is nothing behind `latitude`; it needs a number from -90 to 90, with a \
             point and no comma",
        ),
    ] {
        assert_eq!(zones(text), Err(expected.to_owned()), "{text}");
    }
}

/// What the engine gets of a rule that names zones: an event for each of the
/// entities, and a look at the states.
#[test]
fn rules_with_zones() -> TestResult {
    let text = r"
- alias: A
  triggers:
    - trigger: zone
      entity_id: [person.a, device_tracker.b]
      zone: zone.home
      event: leave
    - platform: zone
      entity_id: person.a
      zone: zone.work
  conditions:
    - condition: zone
      entity_id: person.a, person.b
      zone: [zone.home, zone.work]
  actions:
    - action: light.turn_on
";
    let file = from_text(text).map_err(|problems| format!("{problems:?}"))?;
    let config = serde_json::to_value(&file.rules[0].config)?;
    let event = |event: &str, entity_id: &str, zone: &str| {
        json!({
            "platform": "event",
            "event_type": event,
            "event_data": {"entity_id": entity_id, "zone": zone},
        })
    };
    assert_eq!(
        config["triggers"],
        json!([
            event("zone_left", "person.a", "zone.home"),
            event("zone_left", "device_tracker.b", "zone.home"),
            event("zone_entered", "person.a", "zone.work"),
        ])
    );
    let inside = |entity_id: &str| {
        json!({
            "condition": "state",
            "entity_id": entity_id,
            "state": {"inside": ["zone.home", "zone.work"]},
        })
    };
    let conditions = json!([{
        "condition": "and",
        "conditions": [inside("person.a"), inside("person.b")],
    }]);
    assert_eq!(config["conditions"], conditions);
    // And back again, for whoever keeps a rule as JSON.
    let back: cave_home_automation::automation::AutomationConfig =
        serde_json::from_value(config.clone())?;
    assert_eq!(serde_json::to_value(back)?, config);
    Ok(())
}
