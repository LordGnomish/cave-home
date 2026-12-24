// SPDX-License-Identifier: Apache-2.0
//! Rules by the sun: when they start, for how long a condition holds, and
//! what a home that does not know where it is says about them.
//!
//! The moments are those of `astral` 2.2, the answers of the conditions those
//! of `homeassistant.components.sun.condition.sun`.

use crate::support::{Home, NOTHING, TestResult};
use cave_home_automation::automation::Condition;
use cave_home_automation::clock::{Clock, TestClock};
use cave_home_automation::place::Place;
use cave_home_automation::rules::from_text;
use time::OffsetDateTime;
use time::macros::datetime;

const HOUR: u64 = 60 * 60;
const DAY: u64 = 24 * HOUR;

/// A clock on Sultanahmet Square in Istanbul.
fn in_istanbul(start: OffsetDateTime) -> Result<(TestClock, Clock), Box<dyn std::error::Error>> {
    let hands = TestClock::at(start);
    let clock = hands.clock().in_zone("Europe/Istanbul")?;
    clock.set_place(Some(Place::new(41.01, 28.98, 40.0)?));
    Ok((hands, clock))
}

/// A home by `clock` with the rules in `text`, whose actions are `test.go`.
fn home_by(clock: Clock, text: &str) -> Result<Home, Box<dyn std::error::Error>> {
    let mut home = Home::by(clock, &["test.go"])?;
    for rule in from_text(text).map_err(|found| format!("{found:?}"))?.rules {
        home.add(rule.config)?;
    }
    Ok(home)
}

/// The text of a rule with one trigger, or one more thing in front of it.
fn rule_with(trigger: &str) -> String {
    format!("- alias: A\n  triggers:\n    - {trigger}\n  actions:\n    - action: test.go\n")
}

#[tokio::test(start_paused = true)]
async fn a_rule_starts_with_the_sun() -> TestResult {
    for (trigger, expected) in [
        (
            "{ trigger: sun, event: sunset }",
            "2021-06-01 20:31:15 +03:00",
        ),
        (
            "{ platform: sun, event: Sunset }",
            "2021-06-01 20:31:15 +03:00",
        ),
        (
            "{ trigger: sun, event: sunrise }",
            "2021-06-01 05:33:02 +03:00",
        ),
        (
            "{ trigger: sun, event: sunset, offset: \"+00:30:00\" }",
            "2021-06-01 21:01:15 +03:00",
        ),
        (
            "{ trigger: sun, event: sunset, offset: \"-00:45\" }",
            "2021-06-01 19:46:15 +03:00",
        ),
        (
            "{ trigger: sun, event: sunset, offset: -90 }",
            "2021-06-01 20:29:45 +03:00",
        ),
        (
            "{ trigger: sun, event: sunset, offset: { hours: -1, minutes: 30 } }",
            "2021-06-01 20:01:15 +03:00",
        ),
        // The sunset of the day before, and that of the day after.
        (
            "{ trigger: sun, event: sunset, offset: \"08:00:00\" }",
            "2021-06-01 04:30:31 +03:00",
        ),
        (
            "{ trigger: sun, event: sunset, offset: \"-20:00:00\" }",
            "2021-06-01 00:31:15 +03:00",
        ),
    ] {
        let (_, clock) = in_istanbul(datetime!(2021-06-01 0:00 +3))?;
        let mut home = home_by(clock, &rule_with(trigger))?;
        assert_eq!(home.moments(DAY).await, [expected], "{trigger}");
    }
    Ok(())
}

/// The night in which the clocks go back, and the one in which they go
/// forward: the sun takes no notice.
#[tokio::test(start_paused = true)]
async fn the_sun_does_not_follow_summer_time() -> TestResult {
    for (start, expected) in [
        (
            datetime!(2021-10-30 12:00 +2),
            ["2021-10-31 06:59:47 +01:00", "2021-11-01 07:01:37 +01:00"],
        ),
        (
            datetime!(2021-03-27 12:00 +1),
            ["2021-03-28 06:48:46 +02:00", "2021-03-29 06:46:25 +02:00"],
        ),
    ] {
        let clock = TestClock::at(start).clock().in_zone("Europe/Berlin")?;
        clock.set_place(Some(Place::new(52.52, 13.4, 34.0)?));
        let mut home = home_by(clock, &rule_with("{ trigger: sun, event: sunrise }"))?;
        assert_eq!(home.moments(2 * DAY).await, expected);
    }
    Ok(())
}

/// A home that starts a minute after sunset waits for the next one. One that
/// starts in the second of the sunset, or a moment before, does not miss it.
#[tokio::test(start_paused = true)]
async fn a_start_around_sunset() -> TestResult {
    for (start, expected) in [
        (
            datetime!(2021-06-01 20:31:14 +3),
            "2021-06-01 20:31:15 +03:00",
        ),
        (
            datetime!(2021-06-01 20:31:15 +3),
            "2021-06-01 20:31:15 +03:00",
        ),
        (
            datetime!(2021-06-01 20:31:16 +3),
            "2021-06-02 20:31:59 +03:00",
        ),
        (
            datetime!(2021-06-01 20:32:15 +3),
            "2021-06-02 20:31:59 +03:00",
        ),
    ] {
        let (_, clock) = in_istanbul(start)?;
        let mut home = home_by(clock, &rule_with("{ trigger: sun, event: sunset }"))?;
        let moments = home.moments(DAY + HOUR / 2).await;
        assert_eq!(moments.first().map(String::as_str), Some(expected));
    }
    Ok(())
}

/// The clock is set back over a sunset that has been, and then forward over
/// one that is still to come.
#[tokio::test(start_paused = true)]
async fn a_clock_that_is_set_around_sunset() -> TestResult {
    let (hands, clock) = in_istanbul(datetime!(2021-06-01 20:00 +3))?;
    let mut home = home_by(clock, &rule_with("{ trigger: sun, event: sunset }"))?;
    assert_eq!(home.moments(HOUR).await.len(), 1);
    hands.set(datetime!(2021-06-01 20:10 +3));
    assert_eq!(home.moments(HOUR).await, NOTHING, "it has been today");
    hands.set(datetime!(2021-06-02 22:00 +3));
    assert_eq!(home.moments(HOUR).await, NOTHING, "it is not made up for");
    assert_eq!(
        home.moments(DAY).await,
        ["2021-06-03 20:32:41 +03:00"],
        "and the next one comes"
    );
    Ok(())
}

/// A family that moves tells its home, and the rules go by the new sun.
#[tokio::test(start_paused = true)]
async fn a_home_that_moves() -> TestResult {
    let (_, clock) = in_istanbul(datetime!(2021-06-01 12:00 +3))?;
    let mut home = home_by(clock.clone(), &rule_with("{ trigger: sun, event: sunset }"))?;
    clock.set_place(Some(Place::new(38.42, 27.14, 5.0)?));
    assert_eq!(home.moments(DAY).await, ["2021-06-01 20:29:50 +03:00"]);
    clock.set_place(None);
    assert_eq!(home.moments(2 * DAY).await, NOTHING);
    clock.set_place(Some(Place::new(41.01, 28.98, 40.0)?));
    assert_eq!(home.moments(DAY).await, ["2021-06-04 20:33:22 +03:00"]);
    Ok(())
}

/// A clock keeps its place when it goes by another time zone.
#[tokio::test(start_paused = true)]
async fn another_time_zone_is_the_same_place() -> TestResult {
    let (_, clock) = in_istanbul(datetime!(2021-06-01 12:00 +3))?;
    let clock = clock.in_zone("UTC")?;
    let mut home = home_by(clock, &rule_with("{ trigger: sun, event: sunset }"))?;
    assert_eq!(home.moments(DAY).await, ["2021-06-01 17:31:15 +00:00"]);
    Ok(())
}

/// In June the sun does not set in Tromsø. The rule waits for July.
#[tokio::test(start_paused = true)]
async fn a_summer_without_a_sunset() -> TestResult {
    let clock = TestClock::at(datetime!(2021-06-01 12:00 +2));
    let clock = clock.clock().in_zone("Europe/Oslo")?;
    clock.set_place(Some(Place::new(69.65, 18.96, 10.0)?));
    let mut home = home_by(clock, &rule_with("{ trigger: sun, event: sunset }"))?;
    assert_eq!(home.moments(49 * DAY).await, NOTHING);
    let moments = home.moments(10 * DAY).await;
    assert!(moments.len() > 3, "{moments:?}");
    assert!(moments[0].starts_with("2021-07-2"), "{moments:?}");
    Ok(())
}

/// A rule that needs the sun is refused by a home without a place, wherever
/// the sun is named in it.
#[tokio::test(start_paused = true)]
async fn a_home_that_does_not_know_where_it_is() -> TestResult {
    let texts = [
        rule_with("{ trigger: sun, event: sunset }"),
        rule_with("{ trigger: event, event_type: bell }")
            + "  conditions:\n    - not: [{ or: [{ condition: sun, after: sunset }] }]\n",
        rule_with("{ trigger: zone, zone: zone.home, entity_id: person.a }"),
        rule_with("{ trigger: event, event_type: bell }")
            + "  conditions: { condition: zone, zone: zone.home, entity_id: person.a }\n",
        rule_with("{ trigger: event, event_type: bell }")
            + "    - { condition: sun, after: sunset }\n",
        rule_with("{ trigger: event, event_type: bell }")
            + "    - { wait_for_trigger: { trigger: sun, event: sunset } }\n",
        rule_with("{ trigger: event, event_type: bell }")
            + "    - { if: { condition: sun, after: sunset }, then: { action: test.go } }\n",
        rule_with("{ trigger: event, event_type: bell }")
            + "    - if: { condition: state, entity_id: a.b, state: c }\n"
            + "      then: { condition: sun, after: sunset }\n",
        rule_with("{ trigger: event, event_type: bell }")
            + "    - if: { condition: state, entity_id: a.b, state: c }\n"
            + "      then: { action: test.go }\n"
            + "      else: { condition: sun, after: sunset }\n",
        rule_with("{ trigger: event, event_type: bell }")
            + "    - choose:\n"
            + "        - conditions: { condition: sun, after: sunset }\n"
            + "          sequence: { action: test.go }\n",
        rule_with("{ trigger: event, event_type: bell }")
            + "    - choose:\n"
            + "        - conditions: { condition: state, entity_id: a.b, state: c }\n"
            + "          sequence: { condition: sun, after: sunset }\n",
        rule_with("{ trigger: event, event_type: bell }")
            + "    - choose:\n"
            + "        - conditions: { condition: state, entity_id: a.b, state: c }\n"
            + "          sequence: { action: test.go }\n"
            + "      default: { condition: sun, after: sunset }\n",
        rule_with("{ trigger: event, event_type: bell }")
            + "    - repeat: { count: 2, sequence: { condition: sun, after: sunset } }\n",
        rule_with("{ trigger: event, event_type: bell }")
            + "    - parallel:\n"
            + "        - { action: test.go }\n"
            + "        - sequence: [{ condition: sun, after: sunset }, { action: test.go }]\n",
        rule_with("{ trigger: event, event_type: bell }")
            + "    - sequence: [{ delay: 1 }, { condition: sun, before: sunrise }]\n",
        rule_with("{ trigger: event, event_type: bell }")
            + "    - repeat:\n"
            + "        while: { condition: sun, after: sunset }\n"
            + "        sequence: { action: test.go }\n",
        rule_with("{ trigger: event, event_type: bell }")
            + "    - repeat:\n"
            + "        until: [{ or: [{ condition: zone, zone: zone.home, entity_id: person.a }] }]\n"
            + "        sequence: { action: test.go }\n",
        rule_with("{ trigger: event, event_type: bell }")
            + "    - repeat:\n"
            + "        for_each: [1, 2]\n"
            + "        sequence: { condition: sun, after: sunset }\n",
        rule_with("{ trigger: event, event_type: bell }")
            + "    - wait_for_trigger:\n"
            + "        - { trigger: event, event_type: bell }\n"
            + "        - { trigger: zone, zone: zone.home, entity_id: person.a }\n",
        // Something else in the rule that only a plan has a word for.
        rule_with("{ trigger: sun, event: sunset, variables: { a: 1 } }"),
        rule_with("{ trigger: zone, zone: zone.home, entity_id: person.a, id: a }"),
        rule_with("{ trigger: event, event_type: bell }")
            + "  conditions:\n"
            + "    - { condition: sun, after: sunset, enabled: \"{{ 1 == 1 }}\" }\n",
    ];
    for text in texts {
        let clock = TestClock::at(datetime!(2021-06-01 12:00 +3)).clock();
        let refused = home_by(clock, &text).err().ok_or("it was taken")?;
        assert_eq!(
            refused.to_string(),
            "this rule needs to know where your home is, and your home does not know that — give \
             it its latitude and longitude",
            "{text}"
        );
    }
    // Everything else works.
    let clock = TestClock::at(datetime!(2021-06-01 12:00 UTC)).clock();
    let mut home = home_by(clock, &rule_with("{ trigger: time, at: \"13:00\" }"))?;
    assert_eq!(home.moments(DAY).await.len(), 1);
    Ok(())
}

/// The bounds of a condition: nothing, sunrise or sunset, `after` first, and
/// each of them alone, with 45 minutes added and 90 taken away, and the other
/// way round.
const BOUNDS: [(&str, &str); 8] = [
    ("", "sunrise"),
    ("", "sunset"),
    ("sunrise", ""),
    ("sunset", ""),
    ("sunrise", "sunset"),
    ("sunset", "sunrise"),
    ("sunrise", "sunrise"),
    ("sunset", "sunset"),
];

/// `condition: sun` with these bounds and offsets.
fn sun_condition((after, before): (&str, &str), offsets: (&str, &str)) -> String {
    let mut text = "{ condition: sun".to_owned();
    for (name, event, offset) in [("after", after, offsets.0), ("before", before, offsets.1)] {
        if !event.is_empty() {
            text = format!("{text}, {name}: {event}");
            if !offset.is_empty() {
                text = format!("{text}, {name}_offset: \"{offset}\"");
            }
        }
    }
    text + " }"
}

fn read(condition: &str) -> Result<Condition, Box<dyn std::error::Error>> {
    let text = rule_with("{ trigger: event, event_type: bell }")
        + &format!("  conditions:\n    - {condition}\n");
    let file = from_text(&text).map_err(|found| format!("{condition}: {found:?}"))?;
    Ok(file.rules[0].config.conditions[0].clone())
}

/// What a home by `clock` says to `condition` at this moment.
fn answer(clock: &Clock, condition: &str) -> Result<bool, Box<dyn std::error::Error>> {
    let home = Home::by(clock.clone(), &[])?;
    Ok(read(condition)?.evaluate(&home.states)?)
}

/// `sun_conditions.txt` has moments of 2021 in six places, two of them
/// with clocks that go by UTC as well, each with the
/// answers of Home Assistant to all [`BOUNDS`]. The last place, `Polar`, has days
/// on which the sun does not rise or not set. What is night there is another
/// answer here ([`days_without_a_sunrise`]), and is left out.
#[test]
fn conditions_have_the_answers_of_home_assistant() -> TestResult {
    let mut conditions = Vec::new();
    for bounds in BOUNDS {
        for offsets in [("", ""), ("00:45", "-01:30"), ("-01:30", "00:45")] {
            let text = sun_condition(bounds, offsets);
            conditions.push((read(&text)?, text));
        }
    }
    let hands = TestClock::at(datetime!(2021-01-01 0:00 UTC));
    let mut home = Home::by(hands.clock(), &[])?;
    let mut asked = 0;
    let mut is_polar = false;
    for line in include_str!("sun_conditions.txt").lines() {
        let parts: Vec<&str> = line.split(' ').collect();
        if let ["#", name, latitude, longitude, height, zone] = parts.as_slice() {
            is_polar = *name == "Polar";
            let clock = hands.clock().in_zone(zone)?;
            let place = Place::new(latitude.parse()?, longitude.parse()?, height.parse()?)?;
            clock.set_place(Some(place));
            home = Home::by(clock, &[])?;
            continue;
        }
        hands.set(OffsetDateTime::from_unix_timestamp(parts[0].parse()?)?);
        assert_eq!(parts[1].len(), conditions.len());
        for ((condition, text), expected) in conditions.iter().zip(parts[1].chars()) {
            if is_polar && text.contains("after: sunset") && text.contains("before: sunrise") {
                continue;
            }
            assert_eq!(
                condition.evaluate(&home.states)?,
                expected == '1',
                "{line}: {text}"
            );
            asked += 1;
        }
    }
    assert!(asked > 10_000, "{asked}");
    Ok(())
}

/// The clocks in the middle of the Pacific are a day ahead of the sun there.
/// Today's sunset is the one that can be seen today.
#[test]
fn a_place_whose_clocks_are_a_day_ahead() -> TestResult {
    let hands = TestClock::at(datetime!(2021-06-01 9:00 +14));
    let clock = hands.clock().in_zone("Pacific/Kiritimati")?;
    clock.set_place(Some(Place::new(1.87, -157.4, 3.0)?));
    for (moment, is_day) in [
        (datetime!(2021-06-01 3:00 +14), false),
        (datetime!(2021-06-01 9:00 +14), true),
        (datetime!(2021-06-01 17:00 +14), true),
        (datetime!(2021-06-01 21:00 +14), false),
    ] {
        hands.set(moment);
        let day = answer(&clock, "{ condition: sun, after: sunrise, before: sunset }")?;
        let night = answer(&clock, "{ condition: sun, after: sunset, before: sunrise }")?;
        assert_eq!((day, night), (is_day, !is_day), "{moment}");
    }
    Ok(())
}

/// In the polar night it is after sunset and before sunrise all day, and in
/// the summer never. Where only one of the two is named there is none today,
/// and the condition is not met.
#[test]
fn days_without_a_sunrise() -> TestResult {
    let hands = TestClock::at(datetime!(2021-12-24 12:00 +1));
    let clock = hands.clock().in_zone("Europe/Oslo")?;
    clock.set_place(Some(Place::new(69.65, 18.96, 10.0)?));
    let night = "{ condition: sun, after: sunset, before: sunrise }";
    let day = "{ condition: sun, after: sunrise, before: sunset }";
    for (moment, is_night) in [
        (datetime!(2021-12-24 12:00 +1), true),
        (datetime!(2021-12-24 1:00 +1), true),
        // The air lifts the sun a little, but not above the horizon.
        (datetime!(2021-01-14 11:52 +1), true),
        (datetime!(2021-01-14 1:00 +1), true),
        (datetime!(2021-06-21 1:00 +2), false),
        (datetime!(2021-06-21 12:00 +2), false),
        // The last sunset was at 0:12. The sun rises at 1:05 and stays.
        (datetime!(2021-05-17 0:30 +2), true),
    ] {
        hands.set(moment);
        assert_eq!(answer(&clock, night)?, is_night, "{moment}");
        assert!(!answer(&clock, day)?, "{moment}");
        assert!(!answer(&clock, "{ condition: sun, before: sunset }")?);
        assert!(!answer(&clock, "{ condition: sun, after: sunrise }")?);
    }
    Ok(())
}

/// What a person is told about a rule by the sun that cannot be read.
#[test]
fn slips() {
    for (trigger, expected) in [
        (
            "{ trigger: sun }",
            "line 3, rule \"A\": a `sun` trigger needs `event`",
        ),
        (
            "{ trigger: sun, event: sunst }",
            "line 3, rule \"A\": `event` cannot be `sunst`; did you mean `sunset`?",
        ),
        (
            "{ trigger: sun, event: noon }",
            "line 3, rule \"A\": `event` cannot be `noon`; it can be `sunrise` or `sunset`",
        ),
        (
            "{ trigger: sun, event: sunset, offset: soon }",
            "line 3, rule \"A\": `offset` needs a duration such as `\"00:05:00\"` or `minutes: \
             5`, with a minus in front for before, not `soon`",
        ),
        (
            "{ trigger: sun, event: sunset, offset: -1:30 }",
            "line 3, rule \"A\": `-1:30` without quotes can be -1 hours or -1 minutes; write \
             hours, minutes and seconds, as in `\"00:05:00\"`",
        ),
        (
            "{ trigger: sun, event: sunset, ofset: 5 }",
            "line 3, rule \"A\": `ofset` is not a field of a `sun` trigger; did you mean \
             `offset`?",
        ),
        (
            "{ trigger: zone, entity_id: person.a, zone: work }",
            "line 3, rule \"A\": `zone` needs the id of a zone, such as `zone.home`, not `work`",
        ),
        (
            "{ trigger: zone, entity_id: person.a, zone: light.work }",
            "line 3, rule \"A\": `zone` needs the id of a zone, such as `zone.home`, not \
             `light.work`",
        ),
        (
            "{ trigger: zone, entity_id: person.a, zone: zone.work, event: arrive }",
            "line 3, rule \"A\": `event` cannot be `arrive`; it can be `enter` or `leave`",
        ),
        (
            "{ trigger: zone, zone: zone.work }",
            "line 3, rule \"A\": a `zone` trigger needs `entity_id`",
        ),
    ] {
        assert_eq!(told(&rule_with(trigger)), expected);
    }
    for (condition, expected) in [
        (
            "{ condition: sun }",
            "line 7, rule \"A\": a `sun` condition needs `after` or `before`",
        ),
        (
            "{ condition: sun, after: sunset, before_offset: 5 }",
            "line 7, rule \"A\": a `sun` condition needs `before`",
        ),
        (
            "{ condition: sun, after: \"21:10\" }",
            "line 7, rule \"A\": `after` cannot be `21:10`; it can be `sunrise` or `sunset`",
        ),
        (
            "{ condition: zone, entity_id: person.a }",
            "line 7, rule \"A\": a `zone` condition needs `zone`",
        ),
    ] {
        let text = rule_with("{ trigger: event, event_type: bell }")
            + &format!("  conditions:\n    - {condition}\n");
        assert_eq!(told(&text), expected);
    }
}

fn told(text: &str) -> String {
    let problems = from_text(text).err().unwrap_or_default();
    let problems: Vec<String> = problems.iter().map(ToString::to_string).collect();
    problems.join("\n")
}
