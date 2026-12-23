// SPDX-License-Identifier: Apache-2.0
//! Rules by the clock and states that last, as a person writes them: what is
//! taken, what a person is told otherwise, and what the home does then. Each
//! form stands with the page that describes it; the examples are our own.

use serde_json::{Value, json};
use time::OffsetDateTime;
use time::macros::datetime;

use crate::forms::{actions, conditions, read, triggers};
use crate::problems::{check, told_of_condition, told_of_step, told_of_trigger};
use crate::support::{Home, NOTHING, TestResult};

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;

fn at(time: &str) -> Value {
    json!({"platform": "time", "at": time})
}

fn weekly(time: &str, days: &[&str]) -> Value {
    json!({"platform": "weekly", "at": time, "weekday": days})
}

fn becomes(entity_id: &str, to: &str) -> Value {
    json!({"platform": "state", "entity_id": entity_id, "from": null, "to": to})
}

fn lasts(trigger: &Value, seconds: u64) -> Value {
    json!({"platform": "lasting", "trigger": trigger, "milliseconds": seconds * 1000})
}

/// The forms are described at <https://www.home-assistant.io/triggers/time/>.
///
/// Without quotes a time is the same time. YAML 1.1 makes a number of `17:05`,
/// which Home Assistant refuses then, but there is only one thing a person can
/// mean by it here.
#[test]
fn a_time_of_day() -> TestResult {
    for (text, time) in [
        ("\"05:40\"", "05:40"),
        ("'22:15:30'", "22:15:30"),
        ("05:40", "05:40"),
        ("17:05", "17:05"),
        ("22:15:30", "22:15:30"),
        ("\" 7:05 \"", "7:05"),
        ("[\"17:05\"]", "17:05"),
    ] {
        assert_eq!(
            triggers(&format!("- trigger: time\n  at: {text}\n"))?,
            json!([at(time)]),
            "{text}"
        );
    }
    // The fish are fed three times a day.
    assert_eq!(
        triggers(
            r#"
- trigger: time
  at:
    - "07:20"
    - "12:50:15"
    - 18:35
    - "07:20"
"#
        )?,
        json!([at("07:20"), at("12:50:15"), at("18:35")])
    );
    // The paper goes to the street on the evening before it is fetched.
    assert_eq!(
        triggers("- trigger: time\n  weekday: tue\n  at: \"19:45\"\n")?,
        json!([weekly("19:45", &["tue"])])
    );
    assert_eq!(
        triggers(
            r#"
- trigger: time
  at: ["06:10", "06:25"]
  weekday:
    - thu
    - mon
    - thu
"#
        )?,
        json!([
            weekly("06:10", &["thu", "mon"]),
            weekly("06:25", &["thu", "mon"])
        ])
    );
    Ok(())
}

/// The forms are described at
/// <https://www.home-assistant.io/triggers/time_pattern/>.
#[test]
fn a_pattern() -> TestResult {
    let nothing = || Value::Null;
    for (text, hours, minutes, seconds) in [
        ("minutes: \"/20\"", nothing(), json!("/20"), nothing()),
        ("minutes: /20", nothing(), json!("/20"), nothing()),
        ("minutes: 35", nothing(), json!("35"), nothing()),
        ("minutes: \"05\"", nothing(), json!("05"), nothing()),
        ("minutes: 05", nothing(), json!("05"), nothing()),
        ("seconds: \"*\"", nothing(), nothing(), json!("*")),
        ("hours: '/6'", json!("/6"), nothing(), nothing()),
        (
            "hours: 23\n  minutes: 59\n  seconds: 0",
            json!("23"),
            json!("59"),
            json!("0"),
        ),
    ] {
        assert_eq!(
            triggers(&format!("- trigger: time_pattern\n  {text}\n"))?,
            json!([{"platform": "time_pattern", "hours": hours, "minutes": minutes,
                    "seconds": seconds}]),
            "{text}"
        );
    }
    Ok(())
}

/// `for` of a trigger is described at
/// <https://www.home-assistant.io/triggers/state/>,
/// <https://www.home-assistant.io/triggers/numeric_state/> and
/// <https://www.home-assistant.io/triggers/template/>, and what can stand
/// behind it at <https://www.home-assistant.io/docs/automation/durations/>.
#[test]
fn a_state_that_has_to_last() -> TestResult {
    for (text, seconds) in [
        ("\"00:03:20\"", 200),
        ("\"01:15\"", 75 * MINUTE),
        ("45", 45),
        ("\n    minutes: 7", 7 * MINUTE),
        ("{ hours: 1, seconds: 1 }", HOUR + 1),
    ] {
        let hatch = becomes("cover.attic_hatch", "open");
        assert_eq!(
            triggers(&format!(
                "- trigger: state\n  entity_id: cover.attic_hatch\n  to: \"open\"\n  for: {text}\n"
            ))?,
            json!([lasts(&hatch, seconds)]),
            "{text}"
        );
    }
    // No time at all is the trigger alone.
    assert_eq!(
        triggers(
            "- trigger: state\n  entity_id: light.a\n  to: on\n  for: { minutes: 0, seconds: 0 }\n"
        )?,
        json!([becomes("light.a", "on")])
    );
    // Each of several has a time of its own.
    let pair = |entity_id: &str, to: &str| lasts(&becomes(entity_id, to), 90);
    assert_eq!(
        triggers(
            "- trigger: state\n  entity_id: [lock.a, lock.b]\n  to: [jammed, open]\n  for: 90\n"
        )?,
        json!([
            pair("lock.a", "jammed"),
            pair("lock.a", "open"),
            pair("lock.b", "jammed"),
            pair("lock.b", "open"),
        ])
    );
    let warm = json!({"platform": "numeric_state", "entity_id": "sensor.freezer",
                      "above": -15.0, "below": null});
    assert_eq!(
        triggers(
            "- trigger: numeric_state\n  entity_id: sensor.freezer\n  above: -15\n  for: \
             \"00:10:00\"\n"
        )?,
        json!([lasts(&warm, 10 * MINUTE)])
    );
    let draught = "{{ is_state('cover.skylight', 'open') }}";
    assert_eq!(
        triggers(&format!(
            "- trigger: template\n  value_template: \"{draught}\"\n  for: {{ minutes: 2 }}\n"
        ))?,
        json!([lasts(
            &json!({"platform": "template", "value_template": draught}),
            2 * MINUTE
        )])
    );
    Ok(())
}

/// The forms are described at <https://www.home-assistant.io/conditions/time/>.
#[test]
fn hours_and_days_of_a_condition() -> TestResult {
    let hours = |after: Value, before: Value| json!({"condition": "time", "after": after, "before": before});
    let days = |days: &[&str]| json!({"condition": "weekday", "weekday": days});
    for (text, expected) in [
        (
            "after: \"23:10\"\n  before: \"05:50:30\"",
            hours(json!("23:10"), json!("05:50:30")),
        ),
        ("after: 17:05", hours(json!("17:05"), Value::Null)),
        ("before: \"9:15\"", hours(Value::Null, json!("9:15"))),
        ("weekday: sun", days(&["sun"])),
        ("weekday: [sat, sun, sat]", days(&["sat", "sun"])),
        (
            "weekday:\n    - fri\n  before: \"16:40\"",
            json!({"condition": "and",
                   "conditions": [hours(Value::Null, json!("16:40")), days(&["fri"])]}),
        ),
    ] {
        assert_eq!(
            conditions(&format!("- condition: time\n  {text}\n"))?,
            json!([expected]),
            "{text}"
        );
    }
    // Neither the night nor a Sunday morning, and each of the two as a whole.
    assert_eq!(
        conditions(
            r#"
- not:
    - condition: time
      after: "22:20"
    - condition: time
      before: "11:00"
      weekday: sun
"#
        )?,
        json!([{"condition": "not", "conditions": [
            hours(json!("22:20"), Value::Null),
            {"condition": "and",
             "conditions": [hours(Value::Null, json!("11:00")), days(&["sun"])]},
        ]}])
    );
    Ok(())
}

/// `for` of a condition is described at
/// <https://www.home-assistant.io/conditions/state/>.
#[test]
fn a_condition_that_has_to_last() -> TestResult {
    let resting = |entity_id: &str, milliseconds: u64| {
        json!({"condition": "lasting", "entity_id": entity_id, "state": "docked",
               "milliseconds": milliseconds})
    };
    assert_eq!(
        conditions(
            "- condition: state\n  entity_id: vacuum.attic\n  state: docked\n  for:\n    hours: 3\n"
        )?,
        json!([resting("vacuum.attic", 10_800_000)])
    );
    assert_eq!(
        conditions(
            "- condition: state\n  entity_id: [vacuum.attic, vacuum.cellar]\n  match: any\n  \
             state: docked\n  for: 2.5\n"
        )?,
        json!([{"condition": "or",
                "conditions": [resting("vacuum.attic", 2_500), resting("vacuum.cellar", 2_500)]}])
    );
    assert_eq!(
        conditions(
            "- condition: state\n  entity_id: light.a\n  state: [on, dimmed]\n  for: \"00:00:09\"\n"
        )?,
        json!([{"condition": "lasting", "entity_id": "light.a", "state": ["on", "dimmed"],
                "milliseconds": 9_000}])
    );
    assert_eq!(
        conditions("- condition: state\n  entity_id: light.a\n  state: on\n  for: 0\n")?,
        json!([{"condition": "state", "entity_id": "light.a", "state": "on"}])
    );
    Ok(())
}

/// A step can wait for both (<https://www.home-assistant.io/docs/scripts/>).
#[test]
fn a_step_waits_for_a_time_or_a_state_that_lasts() -> TestResult {
    let waits = |trigger: &Value| json!([{"action": "wait_for_trigger", "trigger": trigger, "timeout_ms": null}]);
    assert_eq!(
        actions("- wait_for_trigger:\n    trigger: time\n    at: \"21:35\"\n")?,
        waits(&at("21:35"))
    );
    assert_eq!(
        actions(
            "- wait_for_trigger:\n    - trigger: state\n      entity_id: light.a\n      to: off\n      \
             for: 5\n"
        )?,
        waits(&lasts(&becomes("light.a", "off"), 5))
    );
    Ok(())
}

#[test]
fn times_that_are_wrong() {
    check(
        &[
            (
                "trigger: time",
                "line 4, rule \"A\": a `time` trigger needs `at`",
            ),
            (
                "trigger: time\nat:",
                "line 5, rule \"A\": there is nothing behind `at`; it needs a time of day such \
                 as `\"17:30\"`",
            ),
            (
                "trigger: time\nat: []\nweekday: []",
                "line 5, rule \"A\": there is nothing in `at`\n\
                 line 6, rule \"A\": there is nothing in `weekday`",
            ),
            (
                "trigger: time\nat: 7",
                "line 5, rule \"A\": `at` needs a time of day such as `\"17:30\"`, not `7`",
            ),
            (
                "trigger: time\nat: 17.30",
                "line 5, rule \"A\": `at` needs a time of day such as `\"17:30\"`, not `17.30`",
            ),
            (
                "trigger: time\nat:\n  - \"06:15\"\n  - noon\n  - \"24:00\"\n  - 7:30 pm\n  - \"06:60\"",
                "line 7, rule \"A\": `at` needs a time of day such as `\"17:30\"`, not `noon`\n\
                 line 8, rule \"A\": `at` needs a time of day such as `\"17:30\"`, not `24:00`\n\
                 line 9, rule \"A\": `at` needs a time of day such as `\"17:30\"`, not `7:30 pm`\n\
                 line 10, rule \"A\": `at` needs a time of day such as `\"17:30\"`, not `06:60`",
            ),
            (
                "trigger: time\nat: { hour: 7 }",
                "line 5, rule \"A\": `at` needs a time of day such as `\"17:30\"`, not a block \
                 of fields",
            ),
            (
                "trigger: time\nat: “07:30”",
                "line 5, rule \"A\": `“07:30”` stands in printed quotation marks, which belong \
                 to the text here; use the straight ones, as in `\"on\"`",
            ),
            (
                "trigger: time\nat: \"07:30\"\nweekday: monday",
                "line 6, rule \"A\": `weekday` cannot be `monday`; did you mean `mon`?",
            ),
            (
                "trigger: time\nat: \"07:30\"\nweekday: [Mon, tus, Thursday, wensday, cuma, 5]",
                "line 6, rule \"A\": `weekday` cannot be `Mon`; did you mean `mon`?\n\
                 line 6, rule \"A\": `weekday` cannot be `tus`; did you mean `tue`?\n\
                 line 6, rule \"A\": `weekday` cannot be `Thursday`; did you mean `thu`?\n\
                 line 6, rule \"A\": `weekday` cannot be `wensday`; did you mean `wed`?\n\
                 line 6, rule \"A\": `weekday` cannot be `cuma`; it can be `mon`, `tue`, `wed`, \
                 `thu`, `fri`, `sat` or `sun`\n\
                 line 6, rule \"A\": `weekday` cannot be `5`; it can be `mon`, `tue`, `wed`, \
                 `thu`, `fri`, `sat` or `sun`",
            ),
            (
                "trigger: time\nat: \"07:30\"\nweekday:",
                "line 6, rule \"A\": there is nothing behind `weekday`; it needs a day of the \
                 week such as `mon`",
            ),
            (
                "trigger: time\nat: \"07:30\"\nfor: 5",
                "line 6, rule \"A\": `for` is not a field of a `time` trigger",
            ),
        ],
        told_of_trigger,
    );
}

/// A pattern is no line of cron: every fifth minute is `/5` there, and there
/// are no lists.
#[test]
fn patterns_that_are_wrong() {
    check(
        &[
            (
                "trigger: time_pattern",
                "line 4, rule \"A\": a `time_pattern` trigger needs `hours`, `minutes` or \
                 `seconds`",
            ),
            (
                "trigger: time_pattern\nminuts: 5",
                "line 5, rule \"A\": `minuts` is not a field of a `time_pattern` trigger; did \
                 you mean `minutes`?",
            ),
            (
                "trigger: time_pattern\nhours: 24\nminutes: \"*/5\"\nseconds: [0, 30]",
                "line 5, rule \"A\": `hours` needs a number up to 23, `\"/5\"` for every fifth, \
                 or `\"*\"` for all, not `24`\n\
                 line 6, rule \"A\": `minutes` needs a number up to 59, `\"/5\"` for every \
                 fifth, or `\"*\"` for all, not `*/5`\n\
                 line 7, rule \"A\": `seconds` needs a number up to 59, `\"/5\"` for every \
                 fifth, or `\"*\"` for all, not a list",
            ),
            (
                "trigger: time_pattern\nhours: \"/0\"\nminutes: \"0,30\"\nseconds:",
                "line 5, rule \"A\": `hours` needs a number up to 23, `\"/5\"` for every fifth, \
                 or `\"*\"` for all, not `/0`\n\
                 line 6, rule \"A\": `minutes` needs a number up to 59, `\"/5\"` for every \
                 fifth, or `\"*\"` for all, not `0,30`\n\
                 line 7, rule \"A\": there is nothing behind `seconds`; it needs a number up to \
                 59, `\"/5\"` for every fifth, or `\"*\"` for all",
            ),
            (
                // Eight for one reader of YAML and ten for the next.
                "trigger: time_pattern\nminutes: 010",
                "line 5, rule \"A\": `010` without quotes is not read as the same number \
                 everywhere; put it in quotes if it is a text, such as a code",
            ),
            (
                "trigger: time_pattern\nminutes: *",
                "line 5, rule \"A\": a text that starts with `*` has to stand in quotes",
            ),
            (
                "trigger: time_pattern\nminutes: */5",
                "line 5, rule \"A\": a text that starts with `*` has to stand in quotes",
            ),
        ],
        told_of_trigger,
    );
}

#[test]
fn hours_of_a_condition_that_are_wrong() {
    check(
        &[
            (
                "condition: time",
                "line 6, rule \"A\": a `time` condition needs `after`, `before` or `weekday`",
            ),
            (
                "condition: time\naftr: \"22:00\"",
                "line 7, rule \"A\": `aftr` is not a field of a `time` condition; did you mean \
                 `after`?",
            ),
            (
                "condition: time\nafter: sunset\nbefore: \"25:00\"\nweekday: weekend",
                "line 7, rule \"A\": `after` needs a time of day such as `\"17:30\"`, not \
                 `sunset`\n\
                 line 8, rule \"A\": `before` needs a time of day such as `\"17:30\"`, not \
                 `25:00`\n\
                 line 9, rule \"A\": `weekday` cannot be `weekend`; it can be `mon`, `tue`, \
                 `wed`, `thu`, `fri`, `sat` or `sun`",
            ),
            (
                "condition: time\nafter: [\"22:00\"]",
                "line 7, rule \"A\": `after` needs a time of day such as `\"17:30\"`, not a list",
            ),
            (
                "condition: state\nentity_id: light.a\nstate: \"on\"\nfor: a while",
                "line 9, rule \"A\": `for` needs a duration such as `\"00:05:00\"` or `minutes: \
                 5`, not `a while`",
            ),
        ],
        told_of_condition,
    );
}

/// What a duration needs is told in the same way wherever one stands.
#[test]
fn times_to_last_that_are_wrong() {
    let state = "trigger: state\nentity_id: light.a\n";
    let cases = [
        (
            format!("{state}for:"),
            "line 6, rule \"A\": there is nothing behind `for`; it needs a duration such as \
             `\"00:05:00\"` or `minutes: 5`",
        ),
        (
            format!("{state}for: -5"),
            "line 6, rule \"A\": `for` needs a duration such as `\"00:05:00\"` or `minutes: 5`, \
             not `-5`",
        ),
        (
            format!("{state}for: 5:00"),
            "line 6, rule \"A\": `5:00` without quotes can be 5 hours or 5 minutes; write hours, \
             minutes and seconds, as in `\"00:05:00\"`",
        ),
        (
            format!("{state}for:\n  minuts: 5"),
            "line 7, rule \"A\": `minuts` is not a field of a duration; did you mean `minutes`?",
        ),
        (
            format!("{state}for: {{ days: 900 }}"),
            "line 6, rule \"A\": this is longer than a rule can wait, about two years",
        ),
        (
            "trigger: event\nevent_type: ring\nfor: 5".into(),
            "line 6, rule \"A\": `for` is not a field of an `event` trigger",
        ),
    ];
    let cases: Vec<(&str, &str)> = cases.iter().map(|(a, b)| (a.as_str(), *b)).collect();
    check(&cases, told_of_trigger);
}

/// The time an entity has, and one that a template works out.
#[test]
fn times_that_are_not_possible_yet() {
    let entity = |line: u8, field: &str| {
        format!(
            "line {line}, rule \"A\": taking the time from an entity (`{field}`) is not possible \
             yet; write a time of day such as `\"17:30\"`"
        )
    };
    for at in [
        "at: input_datetime.breakfast",
        "at: sensor.next_ferry",
        "at: [sensor.next_ferry]",
        "at: { entity_id: sensor.next_ferry, offset: \"-00:20:00\" }",
        "at: [{ entity_id: sensor.next_ferry }]",
    ] {
        assert_eq!(
            told_of_trigger(&format!("trigger: time\n{at}")),
            entity(5, "at"),
            "{at}"
        );
    }
    for field in ["after", "before"] {
        assert_eq!(
            told_of_condition(&format!("condition: time\n{field}: input_datetime.bedtime")),
            entity(7, field)
        );
    }
    check(
        &[
            (
                "trigger: time\nat: \"{{ states('sensor.next_ferry') }}\"",
                "line 5, rule \"A\": a template in `at` is not possible yet",
            ),
            (
                "trigger: time_pattern\nminutes: \"{{ 5 }}\"",
                "line 5, rule \"A\": a template in `minutes` is not possible yet",
            ),
            (
                "trigger: state\nentity_id: light.a\nfor: \"{{ states('input_number.a') | int }}\"",
                "line 6, rule \"A\": a template in `for` is not possible yet",
            ),
            (
                "trigger: state\nentity_id: light.a\nfor:\n  minutes: \"{{ 5 }}\"",
                "line 7, rule \"A\": a template in `minutes` is not possible yet",
            ),
            (
                "trigger: time\nat: \"06:15\"\nvariables: {}",
                "line 6, rule \"A\": variables are not possible yet",
            ),
        ],
        told_of_trigger,
    );
    // Two times are two triggers.
    assert_eq!(
        told_of_step("wait_for_trigger:\n  - trigger: time\n    at: [\"06:15\", \"06:20\"]"),
        "line 6, rule \"A\": waiting for more than one thing at a time is not possible yet"
    );
}

/// A home that runs the rules of `text`, with the action `test.go`, in which
/// it is `start`.
fn home_with(
    text: &str,
    start: OffsetDateTime,
    zone: &str,
) -> Result<Home, Box<dyn std::error::Error>> {
    let mut home = Home::at(start, zone, &["test.go", "test.end"])?;
    for rule in read(text)?.rules {
        home.add(rule.config)?;
    }
    Ok(home)
}

/// The oven of a small bakery goes on early on two days of the week, unless
/// it was on a short while ago.
#[tokio::test(start_paused = true)]
async fn the_oven_goes_on_at_a_time() -> TestResult {
    let text = r#"
- alias: "The oven for the morning bread"
  triggers:
    - trigger: time
      at: "04:35"
      weekday: [tue, sat]
  conditions:
    - condition: state
      entity_id: switch.oven
      state: "off"
      for:
        hours: 6
  actions:
    - action: test.go
"#;
    let monday = datetime!(2021-03-01 12:00:00 +3);
    let mut home = home_with(text, monday, "Europe/Istanbul")?;
    home.set("switch.oven", "off")?;
    assert_eq!(
        home.moments(7 * 24 * HOUR).await,
        ["2021-03-02 04:35:00 +03:00", "2021-03-06 04:35:00 +03:00"]
    );
    // On Monday evening somebody bakes a cake.
    home.wait(11 * HOUR).await;
    home.set("switch.oven", "on")?;
    home.set("switch.oven", "off")?;
    assert_eq!(
        home.moments(6 * 24 * HOUR).await,
        ["2021-03-13 04:35:00 +03:00"]
    );
    Ok(())
}

/// The filter of the pond, by a pattern and only in the night, on the day on
/// which the clocks in Berlin go from two to three.
#[tokio::test(start_paused = true)]
async fn the_filter_runs_by_a_pattern_in_the_night() -> TestResult {
    let text = r#"
- triggers:
    - trigger: time_pattern
      minutes: "/40"
  conditions:
    - condition: time
      after: "23:30"
      before: "03:30"
  actions:
    - action: test.go
"#;
    let evening = datetime!(2021-03-27 21:00:00 +1);
    let mut home = home_with(text, evening, "Europe/Berlin")?;
    assert_eq!(
        home.moments(24 * HOUR).await,
        [
            "2021-03-27 23:40:00 +01:00",
            "2021-03-28 00:00:00 +01:00",
            "2021-03-28 00:40:00 +01:00",
            "2021-03-28 01:00:00 +01:00",
            "2021-03-28 01:40:00 +01:00",
            "2021-03-28 03:00:00 +02:00",
        ]
    );
    Ok(())
}

/// The door of the freezer: open for a while, or too warm for longer.
#[tokio::test(start_paused = true)]
async fn the_freezer_says_so_when_it_lasts() -> TestResult {
    let text = r#"
- triggers:
    - trigger: state
      entity_id: binary_sensor.freezer_door
      to: "on"
      for: "00:01:30"
    - trigger: numeric_state
      entity_id: sensor.freezer
      above: -15
      for: { minutes: 20 }
    - trigger: template
      value_template: "{{ is_state('switch.freezer', 'off') }}"
      for: 30
  actions:
    - action: test.go
"#;
    let noon = datetime!(2021-06-01 12:00:00 +3);
    let mut home = home_with(text, noon, "Europe/Istanbul")?;
    let door = "binary_sensor.freezer_door";
    home.set("sensor.freezer", "-18")?;
    home.set("switch.freezer", "on")?;
    home.set(door, "off")?;
    home.set(door, "on")?;
    home.wait(MINUTE).await;
    home.set(door, "off")?;
    assert_eq!(home.moments(HOUR).await, NOTHING);
    home.set(door, "on")?;
    assert_eq!(home.moments(HOUR).await, ["2021-06-01 13:02:30 +03:00"]);
    home.set("sensor.freezer", "-14")?;
    assert_eq!(home.moments(HOUR).await, ["2021-06-01 14:21:00 +03:00"]);
    home.set("switch.freezer", "off")?;
    assert_eq!(home.moments(HOUR).await, ["2021-06-01 15:01:30 +03:00"]);
    Ok(())
}

/// The gate stays open until an hour, and then until nobody has passed for a
/// while.
#[tokio::test(start_paused = true)]
async fn the_gate_waits_for_the_evening() -> TestResult {
    let text = r"
- triggers:
    - trigger: event
      event_type: gate_opened
  actions:
    - wait_for_trigger:
        - trigger: time
          at: 21:35
    - action: test.go
    - wait_for_trigger:
        - trigger: state
          entity_id: binary_sensor.path
          to: off
          for: { minutes: 10 }
    - action: test.end
";
    let morning = datetime!(2021-06-01 09:00:00 +3);
    let mut home = home_with(text, morning, "Europe/Istanbul")?;
    home.send("gate_opened", json!({}));
    assert_eq!(home.moments(HOUR).await, NOTHING);
    assert_eq!(
        home.moments(12 * HOUR).await,
        ["2021-06-01 21:35:00 +03:00"]
    );
    home.set("binary_sensor.path", "on")?;
    home.set("binary_sensor.path", "off")?;
    home.wait(9 * MINUTE).await;
    home.set("binary_sensor.path", "on")?;
    home.set("binary_sensor.path", "off")?;
    assert_eq!(home.moments(10 * MINUTE - 1).await, NOTHING);
    assert_eq!(home.moments(1).await.len(), 1);
    Ok(())
}
