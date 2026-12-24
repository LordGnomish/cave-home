// SPDX-License-Identifier: Apache-2.0
//! Templates give the answers they give in Home Assistant. Each answer here is
//! the one of release 2026.5.2, which was asked with the same states.

use std::time::Instant;

use cave_home_automation::Template;
use cave_home_automation::automation::{Condition, Trigger};
use serde_json::{Value, json};
use time::macros::datetime;

use crate::support::{Home, NOTHING, TestResult, call, rule};
use Answer::{Error, Met, NotMet};

/// What becomes of a condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Met,
    NotMet,
    /// Not met either, and the log says why.
    Error,
}

/// A cellar, a room, and sensors that are gone, new, or no number.
fn home() -> Result<Home, Box<dyn std::error::Error>> {
    let home = Home::with(&["notify.me"])?;
    home.set_with("sensor.cellar", "40", &[("limit", json!(65))])?;
    for (id, state) in [
        ("sensor.room", "20.5"),
        ("sensor.half", "2.5"),
        ("sensor.gone", "unavailable"),
        ("sensor.words", "idle"),
        ("sensor.time", "06:40"),
        ("sensor.spaces", " 7 "),
        ("binary_sensor.cellar_door", "on"),
        ("light.stairs", "on"),
    ] {
        home.set(id, state)?;
    }
    Ok(home)
}

/// Asks every template of `cases`, and shows all that answer something else.
fn check(cases: &[(&str, Answer)]) -> TestResult {
    let home = home()?;
    let mut others = Vec::new();
    for (inside, expected) in cases {
        let condition = Condition::Template {
            value_template: format!("{{{{ {inside} }}}}"),
        };
        let answer = match condition.evaluate(&home.states) {
            Ok(true) => Met,
            Ok(false) => NotMet,
            Err(_) => Error,
        };
        if answer != *expected {
            others.push(format!("{inside}: {answer:?}, not {expected:?}"));
        }
    }
    assert!(others.is_empty(), "{}", others.join("\n"));
    Ok(())
}

/// A state is a text, also when it looks like a number. In Python it is neither
/// above nor below a number: asking for it is an error, on either side, in a
/// chain and in a list.
#[test]
fn a_text_and_a_number_have_no_order() -> TestResult {
    check(&[
        ("states('sensor.cellar') > 65", Error),
        ("states('sensor.cellar') < 65", Error),
        ("states('sensor.gone') > 65", Error),
        ("65 < states('sensor.cellar')", Error),
        ("1 < states('sensor.cellar') < 65", Error),
        ("states('sensor.cellar') is gt 65", Error),
        ("[states('sensor.cellar'), 65] | max > 1", Error),
        (
            "[states('sensor.cellar'), 65] | sort | first == '40'",
            Error,
        ),
        ("states('sensor.cellar') == 40", NotMet),
        ("states('sensor.cellar') != 40", Met),
        ("states('sensor.cellar') == '40'", Met),
        ("states('sensor.time') > '05:50'", Met),
        ("states('sensor.cellar') | float(0) < 65", Met),
        ("40 in states('sensor.cellar')", Error),
        ("'4' in states('sensor.cellar')", Met),
        ("is_state('binary_sensor.cellar_door', 'on') > 0", Met),
    ])
}

/// The same when a list is long and has the other thing somewhere in it, a
/// thermometer that is gone say. `nan` is a number without an order: nobody
/// says where it comes, and it is no error.
#[test]
fn a_long_list_is_in_order_or_it_is_an_error() -> TestResult {
    let mixed_up = |other: &str| {
        let item = |n: u32| match n % 6 {
            4 => other.to_owned(),
            _ => (n * 37 % 101).to_string(),
        };
        (0..100).map(item).collect::<Vec<_>>().join(", ")
    };
    let (texts, nothing) = (mixed_up("'warm'"), mixed_up("none"));
    let (numbers, nan) = (mixed_up("7"), mixed_up("'nan' | float"));
    let sorted = |list: &str, rest: &str| format!("([{list}] | sort{rest}");
    let cases = [
        (sorted(&texts, " | length) == 100"), Error),
        (sorted(&nothing, " | length) == 100"), Error),
        (sorted(&nothing, "(reverse=true) | length) == 100"), Error),
        (sorted(&nan, " | length) == 100"), Met),
        (sorted(&numbers, "(reverse=true) | first) == 100"), Met),
        (sorted(&numbers, " | first) == 0"), Met),
    ];
    let cases: Vec<(&str, Answer)> = cases.iter().map(|(t, a)| (t.as_str(), *a)).collect();
    check(&cases)
}

/// A lamp without a brightness is not darker than another one.
#[test]
fn nothing_is_less_than_no_number() -> TestResult {
    check(&[
        ("state_attr('sensor.cellar', 'litres') < 100", Error),
        ("state_attr('sensor.nowhere', 'limit') < 100", Error),
        ("none < 100", Error),
        ("none == none", Met),
        ("state_attr('sensor.cellar', 'limit') > 60", Met),
        ("state_attr('sensor.cellar', 'litres') is none", Met),
    ])
}

/// A sensor that is gone has no value. It gets the one the template gives for
/// that case, as it is, or the condition ends in an error.
#[test]
fn a_missing_value_is_no_0() -> TestResult {
    check(&[
        ("states('sensor.gone') | float(none) < 3", Error),
        ("states('sensor.gone') | float(none) is none", Met),
        ("states('sensor.gone') | float('none') == 'none'", Met),
        ("states('sensor.cellar') | float('none') == 40", Met),
        ("states('sensor.gone') | float < 3", Error),
        ("states('sensor.gone') | float(0) < 3", Met),
        ("state_attr('sensor.gone', 'litres') | int < 40", Error),
        ("state_attr('sensor.gone', 'litres') | int(0) < 40", Met),
        ("states('sensor.gone') | int < 40", Error),
        ("states('sensor.room') | int == 20", Met),
        ("states('sensor.spaces') | float(0) == 7", Met),
        ("states('sensor.gone') | int(default=5) == 5", Met),
    ])
}

/// `round` reads a state by itself. From the middle it goes to the even side,
/// and without places it gives a whole number.
#[test]
fn a_number_is_rounded_to_the_even_side() -> TestResult {
    check(&[
        ("states('sensor.room') | round == 20", Met),
        ("states('sensor.half') | round == 2", Met),
        ("3.5 | round == 4", Met),
        ("states('sensor.cellar') | round > 30", Met),
        ("states('sensor.gone') | round > 30", Error),
        ("states('sensor.gone') | round(1, default=0) == 0", Met),
        ("2.675 | round(2) == 2.67", Met),
        ("20.25 | round(1) == 20.2", Met),
        ("states('sensor.room') | float(0) | round > 20", NotMet),
        ("20.21 | round(1, 'ceil') == 20.3", Met),
        ("20.29 | round(1, 'floor') == 20.2", Met),
        ("20.3 | round(1, 'half') == 20.5", Met),
        ("1250 | round(-2) == 1200", Met),
        ("4.0 | round is integer", Met),
    ])
}

/// A sensor that is gone counts as 0 here, and nothing can be divided by that.
/// What a division gives has the sign of the second number.
#[test]
fn what_is_divided_by_0_is_nothing() -> TestResult {
    check(&[
        ("5 / 0 > 1", Error),
        (
            "states('sensor.cellar') | float(0) / states('sensor.gone') | float(0) > 5",
            Error,
        ),
        ("5 // 0 > 1", Error),
        ("5 % 0 == 0", Error),
        ("-7 // 2 == -4", Met),
        ("-7 % 3 == 2", Met),
        ("7 / 2 == 3.5", Met),
        ("6 / 3 * 2 == 4", Met),
    ])
}

/// Two things that are both so are 2.
#[test]
fn yes_counts_as_1() -> TestResult {
    check(&[
        (
            "is_state('binary_sensor.cellar_door', 'on') + is_state('light.stairs', 'on') > 1",
            Met,
        ),
        ("-is_state('binary_sensor.cellar_door', 'on') == -1", Met),
        ("true == 1", Met),
        ("[true, 2] | sum == 3", Met),
    ])
}

/// A `-` stands in front of a value with its arguments, not of its name.
#[test]
fn a_sign_belongs_to_what_stands_behind_it() -> TestResult {
    check(&[
        ("-state_attr('sensor.cellar', 'limit') < 0", Met),
        ("-state_attr('sensor.cellar', 'limit') | abs == 65", Met),
        ("2 - -3 == 5", Met),
    ])
}

/// The functions for states work on every entity of a list.
#[test]
fn a_list_of_entities_can_be_asked() -> TestResult {
    check(&[
        (
            "['binary_sensor.cellar_door', 'light.stairs'] | select('is_state', 'on') | list | count == 2",
            Met,
        ),
        (
            "['sensor.cellar', 'sensor.room'] | map('states') | map('float', 0) | sum == 60.5",
            Met,
        ),
        (
            "['sensor.cellar', 'sensor.gone'] | map('states') | map('float') | sum > 1",
            Error,
        ),
        (
            "['sensor.cellar', 'sensor.gone'] | select('has_value') | list | count == 1",
            Met,
        ),
        (
            "['sensor.cellar'] | map('state_attr', 'limit') | first == 65",
            Met,
        ),
        ("is_state('sensor.words', ['idle', 'spinning'])", Met),
        ("has_value('sensor.gone')", NotMet),
        ("has_value('sensor.cellar')", Met),
        ("is_number(states('sensor.cellar'))", Met),
        ("states('sensor.gone') | is_number", NotMet),
        ("none | list | count == 0", Error),
        ("[] | max is defined", NotMet),
    ])
}

/// A trigger waits for its template to become true, so one that compares a
/// text with a number would wait for ever. The way to write it works.
#[tokio::test]
async fn a_trigger_starts_when_the_number_is_reached() -> TestResult {
    let mut home = home()?;
    for (id, template) in [
        ("never", "{{ states('sensor.cellar') > 65 }}"),
        ("wet", "{{ states('sensor.cellar') | float(0) > 65 }}"),
    ] {
        let trigger = Trigger::Template {
            value_template: template.into(),
        };
        home.add(rule(id, vec![trigger], vec![], vec![call("notify", "me")]))?;
    }
    home.set("sensor.cellar", "64")?;
    assert_eq!(home.called().await, NOTHING);
    home.set("sensor.cellar", "66")?;
    assert_eq!(home.called().await, ["notify.me"]);
    let wet = home.engine.get("wet").ok_or("the rule is there")?;
    assert_eq!(wet.run_count, 1);
    Ok(())
}

/// A text or a list can be repeated, and nothing is nothing however often.
#[test]
fn a_text_or_a_list_is_repeated() -> TestResult {
    check(&[
        ("2 * 'ab' == 'abab'", Met),
        ("[1, 2] * 2 == [1, 2, 1, 2]", Met),
        ("-1 * [1] == []", Met),
        ("2.0 * 'a' == 'aa'", Error),
        ("('' * 1000000000) == ''", Met),
        ("([] * 1000000000) | count == 0", Met),
    ])
}

/// The deepest template that is taken from a file is calculated as well, on
/// the stack of an ordinary thread.
#[test]
fn a_template_with_many_brackets_has_an_answer() -> TestResult {
    let inside = (0..10).fold("1".to_owned(), |inside, _| {
        format!("(2 if 0 else not 1 < 1 + 1 * 1 ** -{inside}|abs is number or 1)")
    });
    check(&[(&format!("{inside} == 1"), Met)])
}

/// For a trigger a number is one that is written the plain way.
#[tokio::test]
async fn a_text_that_looks_like_a_number_starts_nothing() -> TestResult {
    let mut home = home()?;
    let trigger = Trigger::Template {
        value_template: "{{ states('sensor.words') }}".into(),
    };
    home.add(rule("n", vec![trigger], vec![], vec![call("notify", "me")]))?;
    for (state, starts) in [("04", false), ("1e3", false), ("4", true), ("-0.5", true)] {
        home.set("sensor.words", "0")?;
        home.set("sensor.words", state)?;
        assert_eq!(home.called().await.len(), usize::from(starts), "{state}");
    }
    Ok(())
}

/// A pattern that would search for longer than anybody waits ends in an error,
/// and the home goes on.
#[test]
fn a_search_comes_to_an_end() -> TestResult {
    let home = Home::with(&[])?;
    let ask = |text: String| Template::new(text, home.states.clone()).render(&json!({}));
    let long = "a".repeat(60);
    assert_eq!(
        ask(format!("{{{{ '{long}' is match('(a+)+$') }}}}"))?,
        "True"
    );
    for test in ["match", "search"] {
        let is = |pattern| ask(format!("{{{{ '{long}!' is {test}('{pattern}') }}}}"));
        // fancy-regex 0.22 knows the answer to this one.
        assert_eq!(is("(?=a)(a+)+$")?, "False");
        let error = is(r"(?=a)(a+)+\\1$").err().ok_or("an answer")?;
        assert!(error.to_string().contains("given up"), "{error}");
    }
    Ok(())
}

/// What devices can say, and nobody expects.
const TEXTS: [&str; 34] = [
    "2026-01-14T07:05+1é2",
    "2026-12-24 18:00-Tür",
    "2026-12-24 18:00+€1",
    "2026-12-24 18:00+99:99",
    "0000-01-01",
    "0001-01-01T00:00:00+14:00",
    "9999-12-31T23:59:59-12:00",
    "9999-12-31 23:59:59.999999",
    "é026-01-14",
    "2026é01-14",
    "2026-é1-14",
    "202601é4",
    "18:é5",
    "PT9999999999999999999S",
    "P-999999999999D",
    "-9223372036854775808",
    "9223372036854775807",
    "-9223372036854775809",
    "18446744073709551615",
    "340282366920938463463374607431768211455",
    "-170141183460469231731687303715884105728",
    "1e308",
    "-1e308",
    "9.3e18",
    "-9.3e18",
    "nan",
    "inf",
    "-inf",
    "",
    "+",
    "-",
    "é",
    "0x€",
    "86399999999999",
];

/// What templates do with it.
const ASKED: [&str; 58] = [
    "x | as_datetime",
    "x | as_datetime | as_local",
    "as_local(as_datetime(x))",
    "as_datetime(x) + timedelta(days=1)",
    "as_datetime(x) - timedelta(days=1)",
    "as_datetime(x) - now()",
    "now() - as_datetime(x)",
    "as_datetime(x).isoformat()",
    "as_datetime(x).timestamp()",
    "as_datetime(x).date()",
    "as_datetime(x).isocalendar()",
    "as_datetime(x).strftime('%c %j %U %V %s %p %z')",
    "as_datetime(x) == now() or as_datetime(x) < now()",
    "x | as_timestamp(0)",
    "x | as_timestamp(0) | timestamp_local",
    "x | as_timestamp(0) | timestamp_utc",
    "x | as_timestamp(0) | timestamp_custom('%Y %c')",
    "x | float(0) | timestamp_custom('%Y', false)",
    "x | int(0) | timestamp_custom('%Y', true, 1)",
    "x | as_timedelta",
    "-(x | as_timedelta)",
    "(x | as_timedelta) * 2",
    "(x | as_timedelta) + (x | as_timedelta)",
    "(x | as_timedelta) | abs",
    "(x | as_timedelta).days",
    "(x | as_timedelta).total_seconds()",
    "timedelta(seconds=x | float(0))",
    "timedelta(days=x | float(0))",
    "-timedelta(seconds=x | float(0))",
    "timedelta(seconds=x | float(0)) * -3",
    "timedelta(seconds=x | float(0)) // 7",
    "now() + timedelta(seconds=x | float(0))",
    "now().date() + timedelta(seconds=x | float(0))",
    "today_at(x)",
    "strptime(x, '%Y-%m-%d %H:%M%z', 1)",
    "strptime(x, x, 1)",
    "now().strftime(x)",
    "relative_time(as_datetime(x))",
    "time_since(as_datetime(x), 9)",
    "time_until(as_datetime(x), 0)",
    "x | int(0)",
    "x | int(0, 16)",
    "x | int(0) + 1",
    "x | int(0) - 1",
    "x | int(0) * 3",
    "-(x | int(0))",
    "x | int(0) | abs",
    "(x | int(0)) // -1",
    "(x | int(0)) % -1",
    "2 ** (x | int(0))",
    "(x | int(0)) ** 2",
    "x | round(400, default=0)",
    "x | float(0) | round(-400)",
    "'%d %x' % (x | int(0), x | int(0))",
    "x | wrap(0, 10, 0) if x is number else x",
    "x[:1] ~ x[1:] ~ x[-1:]",
    "x | truncate(2) ~ x | center(5) ~ x.zfill(4)",
    "x | ordinal if x is number else x | title",
];

/// Whatever a device says, a template has an answer or an error: a text that
/// is no date is none, and a number that is too large is too large.
#[test]
fn no_text_is_too_strange_for_a_template() -> TestResult {
    let mut broken = Vec::new();
    for zone in ["UTC", "Pacific/Kiritimati", "Pacific/Pago_Pago"] {
        let home = Home::at(datetime!(2026-01-14 12:00 UTC), zone, &[])?;
        for asked in ASKED {
            let template = Template::new(format!("{{{{ {asked} }}}}"), home.states.clone());
            for text in TEXTS {
                let ask = || template.render(&json!({ "x": text })).is_ok();
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(ask)).is_err() {
                    broken.push(format!("{asked} with {text}, {zone}"));
                }
            }
        }
    }
    assert_eq!(broken, NOTHING);
    Ok(())
}

/// A template that would go on for hours ends with an error, and one with much
/// to do has its answer.
#[test]
fn a_template_has_an_end() -> TestResult {
    let home = Home::with(&[])?;
    for number in 0..2_000 {
        home.set(&format!("sensor.s{number}"), &number.to_string())?;
    }
    let ask = |text: &str| Template::new(text, home.states.clone()).render(&Value::Null);
    let endless = [
        "{% for a in range(100000) %}{% for b in range(100000) %}{% endfor %}{% endfor %}",
        "{% for a in range(100000) %}{% set b = range(100000) | sum %}{% endfor %}",
        "{% for a in range(100000) %}{% set b = range(100000) | list %}{% endfor %}",
        "{% set all = range(100000) | list %}{% for a in all %}{% set b = all | map('int') | list \
         %}{% endfor %}",
        "{% set all = range(100000) | list %}{% for a in all %}{% set b = all | sort | first \
         %}{% endfor %}",
        "{% for a in range(100000) %}{% set b = states.sensor | list %}{% endfor %}",
        "{% for a in range(100000) %}{% set b = states.sensor | map(attribute='state') | max \
         %}{% endfor %}",
        "{% for a in range(100000) %}{% set b = 5 in range(1, 100000) | groupby('x') %}{% endfor %}",
    ];
    for text in endless {
        let began = Instant::now();
        assert!(ask(text).is_err(), "{text}");
        assert!(began.elapsed().as_secs() < 30, "{text}");
    }
    for (text, answer) in [
        (
            "{% set n = namespace(sum=0) %}{% for a in range(50000) %}{% set n.sum = n.sum + a \
          %}{% endfor %}{{ n.sum }}",
            "1249975000",
        ),
        (
            "{% set n = namespace(sum=0) %}{% for s in states.sensor %}{% if s.state | int > 1000 and \
          is_state(s.entity_id, s.state) %}{% set n.sum = n.sum + 1 %}{% endif %}{% endfor %}{{ \
          n.sum }}",
            "999",
        ),
        (
            "{% set n = namespace(sum=0) %}{% for a in range(100) %}{% set n.sum = n.sum + \
          (states.sensor | map(attribute='state') | map('int') | sum) %}{% endfor %}{{ n.sum }}",
            "199900000",
        ),
    ] {
        assert_eq!(ask(text)?, answer);
    }
    Ok(())
}
