// SPDX-License-Identifier: Apache-2.0
//! The parts of the recorder that need no home.

use super::dating::Dating;
use super::inbox::{Inbox, Report};
use super::writer::Writer;
use super::{Choice, wants};
use crate::store::{Description, History, LAST_RESET, Value};
use std::sync::Arc;

const SECOND: i64 = 1_000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
/// Some day in the year 2027.
const NOW: i64 = 1_800_000_000_000;

#[test]
fn a_clock_that_is_right_is_believed() {
    let mut dating = Dating::new(NOW - DAY / 2, NOW, 5_000);
    assert_eq!(dating.date(5_000), NOW);
    assert_eq!(dating.look(NOW + 60_000, 65_000), None);
    assert_eq!(dating.date(70_000), NOW + 65_000);
    // It is corrected a little now and then.
    assert_eq!(dating.look(NOW + 100_500, 105_000), None);
    assert_eq!(dating.date(105_000), NOW + 100_500);
    assert!(dating.may_expire(105_000));
}

#[test]
fn a_clock_that_starts_in_1970_goes_on_from_the_last_thing_that_happened() {
    let mut dating = Dating::new(NOW, 20 * SECOND, 20 * SECOND);
    let first = dating.date(20 * SECOND);
    assert!(first > NOW && first <= NOW + 2 * SECOND);
    assert_eq!(dating.look(50 * SECOND, 50 * SECOND), None);
    assert_eq!(dating.date(50 * SECOND), first + 30 * SECOND);
    assert!(!dating.may_expire(50 * SECOND));
    // The internet is there, and the hub was off for two hours.
    let right = NOW + 2 * HOUR;
    let by = dating.look(right, 60 * SECOND);
    assert_eq!(by, Some(right - (first + 40 * SECOND)));
    assert_eq!(dating.date(61 * SECOND), right + SECOND);
    assert_eq!(dating.look(right + SECOND, 61 * SECOND), None);
    assert!(dating.may_expire(61 * SECOND));
}

#[test]
fn a_new_home_with_a_wrong_clock_does_not_start_in_1970() {
    let dating = Dating::new(0, 20 * SECOND, 20 * SECOND);
    assert!(dating.date(20 * SECOND) > 1_760_000_000_000);
}

#[test]
fn a_clock_that_stays_behind_is_believed_after_a_while() {
    // What is there may be from a time when the clock was years ahead.
    let ahead = NOW + 700 * DAY;
    let mut dating = Dating::new(ahead, NOW, 0);
    assert!(dating.date(0) > ahead);
    assert_eq!(dating.look(NOW + HOUR / 2, HOUR / 2), None);
    let by = dating.look(NOW + 2 * HOUR, 2 * HOUR);
    assert!(by.is_some_and(|by| by < -699 * DAY));
    assert_eq!(dating.date(2 * HOUR), NOW + 2 * HOUR);
    // One that has never been set is not.
    let mut dating = Dating::new(NOW, 0, 0);
    assert_eq!(dating.look(5 * HOUR, 5 * HOUR), None);
    assert!(dating.date(5 * HOUR) > NOW);
}

#[test]
fn a_clock_that_was_ahead_moves_back() {
    let mut dating = Dating::new(NOW, NOW + 300 * DAY, 0);
    assert_eq!(dating.date(0), NOW + 300 * DAY);
    // Nothing goes as long as it may be wrong.
    assert!(!dating.may_expire(HOUR));
    assert!(dating.may_expire(25 * HOUR));
    assert_eq!(dating.look(NOW + HOUR, HOUR), Some(-300 * DAY));
    assert!(dating.may_expire(HOUR));
    // For one that is years ahead a day is not enough.
    let dating = Dating::new(NOW, NOW + 3_000 * DAY, 0);
    assert!(!dating.may_expire(30 * DAY));
}

#[test]
fn a_clock_that_jumps_ahead_while_the_home_runs_removes_nothing_on_that_day() {
    let mut dating = Dating::new(NOW, NOW, 0);
    assert!(dating.may_expire(HOUR));
    // Somebody sets the wrong year, and the right one an hour later.
    let wrong = NOW + 365 * DAY;
    assert_eq!(dating.look(wrong + HOUR, HOUR), Some(365 * DAY));
    assert!(!dating.may_expire(HOUR));
    assert_eq!(dating.look(NOW + 2 * HOUR, 2 * HOUR), Some(-365 * DAY));
    assert!(dating.may_expire(2 * HOUR));
    // One that stays ahead is right after all.
    assert_eq!(dating.look(wrong + 3 * HOUR, 3 * HOUR), Some(365 * DAY));
    assert!(!dating.may_expire(26 * HOUR));
    assert!(dating.may_expire(27 * HOUR));
}

#[test]
fn what_happened_later_is_later_whatever_the_clock_does() -> Result<(), Box<dyn std::error::Error>>
{
    let folder =
        std::env::temp_dir().join(format!("cave-home-history-order-{}", std::process::id()));
    let settings = crate::store::Settings {
        keep_free: 0,
        ..crate::store::Settings::default()
    };
    let history = Arc::new(History::open(&folder, &settings)?);
    let inbox = Arc::new(Inbox::new(10));
    let mut writer = Writer::new(history.clone(), inbox.clone(), Arc::default());
    let now = super::steady();
    for (steady, state) in [(now, "on"), (now, "off"), (now - 50, "open")] {
        inbox.put(Report {
            steady,
            ..report("light.hall", state)
        });
    }
    let saved = writer.write();
    let states = history.states(&["light.hall"], 0, i64::MAX).remove(0);
    // Under its new id it is as open as it was.
    let moved = writer.move_history("light.hall", Some("light.stairs"));
    inbox.put(report("light.stairs", "open"));
    let again = writer.write();
    let after = history.states(&["light.stairs"], 0, i64::MAX).remove(0);
    std::fs::remove_dir_all(&folder)?;
    saved.and(moved).and(again)?;
    assert_eq!(after.changes, states.changes);
    let states: Vec<_> = states.changes.iter().map(|s| s.value.to_string()).collect();
    assert_eq!(states, ["on", "off", "open"]);
    Ok(())
}

#[test]
fn a_meter_that_begins_again_in_the_moment_of_its_last_number_counts_from_0()
-> Result<(), Box<dyn std::error::Error>> {
    let folder =
        std::env::temp_dir().join(format!("cave-home-history-moment-{}", std::process::id()));
    let settings = crate::store::Settings {
        keep_free: 0,
        ..crate::store::Settings::default()
    };
    let history = Arc::new(History::open(&folder, &settings)?);
    let inbox = Arc::new(Inbox::new(10));
    let mut writer = Writer::new(history.clone(), inbox.clone(), Arc::default());
    let steady = super::steady();
    for (before, state, since) in [(50, "4", "monday"), (0, "5", "monday"), (0, "6", "tuesday")] {
        inbox.put(Report {
            steady: steady - before,
            description: Arc::new(Description {
                state_class: Some("total".into()),
                ..Description::default()
            }),
            parts: vec![(LAST_RESET, Value::Word(since.into()))],
            ..report("sensor.energy", state)
        });
    }
    let saved = writer.write();
    let end = history.known_until() + 1_000;
    history.know_until(end);
    let hours = history.statistics(
        &["sensor.energy"],
        end - DAY,
        end,
        crate::store::Period::Day,
        &crate::store::Zone::utc(),
    );
    std::fs::remove_dir_all(&folder)?;
    saved?;
    let growth: f64 = hours[0].1.iter().map(|hour| hour.growth).sum();
    assert!((growth - 7.0).abs() < 1e-9, "{growth}");
    Ok(())
}

#[test]
fn what_has_a_unit_measures_however_it_writes_its_numbers() {
    let said = |id: &str, unit: Option<&str>, state: &str| {
        let description = Description {
            unit: unit.map(Into::into),
            ..Description::default()
        };
        super::writer::value(id, state.into(), &description)
    };
    let number = |value: &Value| value.number().map(|number| number.to_string());
    let found = said("sensor.outside", Some("°C"), "+5.0");
    assert_eq!(number(&found).as_deref(), Some("5.0"));
    let found = said("sensor.outside", Some("°C"), "unavailable");
    assert_eq!(number(&found), None);
    // Without one it may be a telephone number.
    for word in ["+490000", "007"] {
        assert_eq!(said("sensor.caller", None, word), Value::Word(word.into()));
    }
}

fn report(id: &str, state: &str) -> Report {
    Report {
        entity_id: id.into(),
        steady: 0,
        state: Some(state.into()),
        is_private: false,
        members: Vec::new(),
        is_wanted: true,
        description: Arc::default(),
        parts: Vec::new(),
    }
}

#[test]
fn what_does_not_fit_is_counted_and_the_last_state_is_kept() {
    let inbox = Inbox::new(3);
    let states = [
        ("a", "1"),
        ("b", "1"),
        ("a", "2"),
        ("a", "3"),
        ("b", "2"),
        ("a", "4"),
    ];
    for (id, state) in states {
        inbox.put(report(id, state));
    }
    let taken = inbox.take();
    let taken: Vec<_> = taken
        .iter()
        .map(|r| (&*r.entity_id, r.state.as_deref().unwrap_or("")))
        .collect();
    assert_eq!(
        taken,
        [("a", "1"), ("b", "1"), ("a", "2"), ("b", "2"), ("a", "4")]
    );
    assert_eq!(inbox.lost(), 1);
    assert_eq!(inbox.take(), []);
    inbox.put(report("a", "5"));
    assert_eq!((inbox.take().len(), inbox.lost()), (1, 1));
}

fn choice(entity_ids: &[&str], kinds: &[&str], globs: &[&str]) -> Choice {
    let set = |list: &[&str]| list.iter().map(|text| (*text).to_owned()).collect();
    Choice {
        entity_ids: set(entity_ids),
        kinds: set(kinds),
        globs: globs.iter().map(|text| (*text).to_owned()).collect(),
    }
}

/// The cases of `helpers/entityfilter.py` of Home Assistant.
#[test]
fn who_is_recorded_is_decided_as_home_assistant_does() {
    let none = Choice::default();
    let all = ["light.a", "light.b", "sensor.a_1", "sensor.a_2", "lock.c"];
    let chosen = |include: &Choice, exclude: &Choice| -> Vec<&str> {
        let ids = all.into_iter();
        ids.filter(|id| wants(include, exclude, id)).collect()
    };
    assert_eq!(chosen(&none, &none), all);
    // Only includes.
    let some = choice(&["lock.c"], &["light"], &["sensor.*_1"]);
    assert_eq!(
        chosen(&some, &none),
        ["light.a", "light.b", "sensor.a_1", "lock.c"]
    );
    // Only excludes.
    assert_eq!(chosen(&none, &some), ["sensor.a_2"]);
    // An id decides before a pattern, a pattern before a kind.
    let include = choice(&["light.b"], &["sensor"], &["l*.?"]);
    let exclude = choice(&["light.a", "light.b"], &["lock"], &["*_2"]);
    assert_eq!(
        chosen(&include, &exclude),
        ["light.b", "sensor.a_1", "lock.c"]
    );
    // Single ids besides what is excluded.
    let include = choice(&["light.a"], &[], &[]);
    let exclude = choice(&["lock.c"], &["light"], &[]);
    assert_eq!(
        chosen(&include, &exclude),
        ["light.a", "sensor.a_1", "sensor.a_2"]
    );
    // Including somebody who is excluded by kind, as there.
    let include = choice(&["lock.c"], &["light"], &["*a_1"]);
    let exclude = choice(&[], &["light", "lock", "sensor"], &[]);
    assert_eq!(
        chosen(&include, &exclude),
        ["light.a", "light.b", "sensor.a_1", "lock.c"]
    );
    // What is private is not, whoever wants it.
    for id in [
        "person.ada",
        "device_tracker.ada",
        "zone.home",
        "notify.ada",
    ] {
        let (kind, _) = id.split_once('.').unwrap_or_default();
        let include = choice(&[id], &[kind], &["*"]);
        assert!(
            !wants(&include, &none, id) && !wants(&none, &none, id),
            "{id}"
        );
    }
    // And ids alone.
    let include = choice(&["light.a"], &[], &[]);
    let exclude = choice(&["light.a", "lock.c"], &[], &[]);
    assert_eq!(chosen(&include, &exclude), ["light.a"]);
}

/// Six hundred random settings, each asked of the code of Home Assistant itself
/// (`tests/data/ask_home_assistant.py`).
#[test]
fn whoever_home_assistant_records_is_recorded() -> Result<(), Box<dyn std::error::Error>> {
    let asked = include_str!("../../tests/data/home_assistant.json");
    let asked: serde_json::Value = serde_json::from_str(asked)?;
    let words = |json: &serde_json::Value| -> Vec<String> {
        let list = json.as_array().into_iter().flatten();
        list.filter_map(|word| Some(word.as_str()?.to_owned()))
            .collect()
    };
    let chosen = |json: &serde_json::Value| Choice {
        kinds: words(&json[0]).into_iter().collect(),
        entity_ids: words(&json[1]).into_iter().collect(),
        globs: words(&json[2]),
    };
    let ids = words(&asked["ids"]);
    let filters = asked["filters"].as_array().ok_or("no filters")?;
    assert_eq!((ids.len(), filters.len()), (6, 600));
    for filter in filters {
        let (include, exclude) = (chosen(&filter[0]), chosen(&filter[1]));
        for (id, expected) in ids.iter().zip(filter[2].as_array().ok_or("no answer")?) {
            let found = wants(&include, &exclude, id);
            assert_eq!(Some(found), expected.as_bool(), "{id}: {filter}");
        }
    }
    Ok(())
}

#[test]
fn a_pattern_fits_as_in_python() {
    let fits = [
        ("*", "light.a"),
        ("light.?", "light.a"),
        ("*.[ab]", "light.a"),
        ("*.[!b-z]", "light.a"),
        ("li*t.*a", "light.salon_a"),
        ("light.a*", "light.a"),
        ("[[]x", "[x"),
        ("[]x]", "x"),
        ("[x", "[x"),
    ];
    let fits_not = [
        ("", "light.a"),
        ("light", "light.a"),
        ("light.?", "light."),
        ("*.[!a]", "light.a"),
        ("*b", "light.a"),
        ("light.a.", "light.a"),
    ];
    for (glob, text) in fits {
        assert!(super::choice::fits(glob, text), "{glob} {text}");
    }
    for (glob, text) in fits_not {
        assert!(!super::choice::fits(glob, text), "{glob} {text}");
    }
    // One that could be tried in very many ways ends all the same.
    assert!(!super::choice::fits(&"*a".repeat(40), &"a".repeat(39)));
}

/// A meter that says kilowatt hours from now on has not used less, and a new
/// firmware is no jump of a line.
#[test]
fn a_number_goes_on_in_the_unit_it_had() -> Result<(), Box<dyn std::error::Error>> {
    let folder =
        std::env::temp_dir().join(format!("cave-home-history-units-{}", std::process::id()));
    let settings = crate::store::Settings {
        keep_free: 0,
        ..crate::store::Settings::default()
    };
    let steady = super::steady();
    let say = |inbox: &Inbox, id: &str, class: &str, before: i64, state: &str, unit: &str| {
        inbox.put(Report {
            steady: steady - before,
            description: Arc::new(Description {
                unit: Some(unit.into()),
                device_class: (!class.is_empty()).then(|| class.into()),
                state_class: Some("total_increasing".into()),
                ..Description::default()
            }),
            ..report(id, state)
        });
    };
    let (meter, plain, other) = ("sensor.meter", "sensor.plain", "sensor.other");
    let mut result = Ok(());
    // The second time it is after a start.
    for (first, says) in [
        (90, [("34000", "Wh"), ("34.2", "kWh")]),
        (50, [("34.5", "kWh"), ("34600", "Wh")]),
    ] {
        let history = Arc::new(History::open(&folder, &settings)?);
        let inbox = Arc::new(Inbox::new(100));
        let mut writer = Writer::new(history.clone(), inbox.clone(), Arc::default());
        writer.begin();
        for (number, (state, unit)) in (0..).zip(says) {
            let before = first - number * 10;
            say(&inbox, meter, "energy", before, state, unit);
            say(&inbox, plain, "", before, state, unit);
            result = result.and_then(|()| writer.write());
        }
        // These have nothing to do with each other.
        say(&inbox, other, "", 30, "5", "m³");
        say(&inbox, other, "", 20, "7", "kWh");
        result = result.and_then(|()| writer.write());
        history.break_off(i64::MAX / 2);
        result = result.and_then(|()| history.save());
    }
    let history = History::open(&folder, &settings)?;
    let numbers = |id: &str| -> Vec<String> {
        let states = history.states(&[id], 0, i64::MAX).remove(0).changes;
        let numbers = states.iter().filter(|state| state.value != Value::Nothing);
        numbers.map(|state| state.value.to_string()).collect()
    };
    let told = [meter, plain, other].map(numbers);
    let unit = history
        .described(meter, i64::MAX)
        .and_then(|known| known.unit.clone());
    std::fs::remove_dir_all(&folder)?;
    result?;
    for told in &told[..2] {
        assert_eq!(told, &["34000", "34200", "34500", "34600"]);
    }
    assert_eq!(told[2], ["5", "7", "5", "7"]);
    assert_eq!(unit.as_deref(), Some("Wh"));
    Ok(())
}
