// SPDX-License-Identifier: Apache-2.0

use super::*;
use serde::Deserialize;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// What Home Assistant makes of a template: a text, no answer because
/// something is not there (it takes the message itself then, or leaves the
/// message out where that is said), or an error.
#[derive(Debug, Deserialize)]
struct Asked {
    template: String,
    payload: String,
    plain: Answer,
    optional: Option<Answer>,
}

#[derive(Debug, Deserialize)]
struct Answer {
    text: Option<String>,
    #[serde(default)]
    nothing: bool,
    error: Option<String>,
    #[serde(default)]
    invalid: bool,
}

/// Templates that Home Assistant can use and this hub cannot. The device is
/// then left out as a whole.
const NOT_HERE: [&str; 12] = [
    // Two calls would not say that.
    "{{ 1 < 2 < 3 }}",
    "{{ 1 == 1 < 2 }}",
    "{% set a = 1 == 1 < 2 %}{{ a }}",
    "{{ value_json.nonsense() }}",
    "{{ '%0.2f' % value_json.t }}",
    "{{ value_json.w | regex_replace('a', 'b') }}",
    "{{ value_json.w | regex_findall_index('a(.)') }}",
    "{{ value_json.w | regex_match('wa') }}",
    "{{ value_json.n | bitwise_and(4) }}",
    "{{ value_json.big | timestamp_custom('%Y') }}",
    "{{ nonsense }}",
    "{{ nonsense(1) }}",
];

/// Templates with another answer, and the one here.
const OTHERWISE: [(&str, &str, &str); 3] = [
    // A pair is a list.
    ("{{ (1, 2) }}", "", "[1, 2]"),
    // An error there. A sensor for numbers takes no `inf`.
    ("{{ value_json.n / 0 }}", "", "inf"),
    ("{{ value_json }}", "-0", "-0.0"),
];

#[test]
fn templates_answer_as_those_of_home_assistant() -> TestResult {
    let asked: Vec<Asked> = serde_json::from_str(include_str!("../../tests/data/templates.json"))?;
    let mut wrong = Vec::new();
    for Asked {
        template,
        payload,
        plain,
        optional,
    } in &asked
    {
        let read = Template::new(template, &[]);
        let expected = if plain.invalid || NOT_HERE.contains(&&**template) {
            None
        } else if optional.as_ref().is_some_and(|answer| answer.nothing) {
            Some(Err(NoResult::Missing))
        } else if plain.error.is_some() {
            Some(Err(NoResult::Failed))
        } else {
            Some(Ok(plain.text.clone().unwrap_or_default()))
        };
        let said = Said::new(payload, false);
        let answer = read
            .as_ref()
            .ok()
            .map(|template| template.read(&said, Variables::new()));
        let is_known = OTHERWISE.iter().any(|(known, message, answer_here)| {
            known == template
                && (message.is_empty() || message == payload)
                && answer == Some(Ok((*answer_here).to_owned()))
        });
        if answer != expected && !is_known {
            wrong.push(format!(
                "{template} with {payload:.20}: {answer:?} and not {expected:?} {:?}",
                read.err()
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{}\n{} are wrong",
        wrong.join("\n"),
        wrong.len()
    );
    assert!(asked.len() > 300);
    Ok(())
}
/// `template` with a message, or the words for what is wrong.
fn read(template: &str, payload: &str) -> String {
    match Template::new(template, &["mode"]) {
        Ok(template) => template
            .read(&Said::new(payload, false), Variables::new())
            .unwrap_or_else(|error| format!("{error:?}")),
        Err(fault) => format!("{fault:?}"),
    }
}

#[test]
fn comparisons_and_opposites_end_where_they_end_in_jinja() {
    let payload = r#"{"a": 1, "b": {"c": [2, 30]}, "t": "x"}"#;
    let answers = [
        ("{{ value_json.a + 1 < value_json.b.c[1] }}", "True"),
        (
            "{{ 'y' if value_json.a >= 1 and not value_json.b.c[0] > 2 else 'n' }}",
            "y",
        ),
        ("{% if value_json.a|float > 0.5 %}y{% endif %}", "y"),
        ("{% set big = value_json.b.c[1] > 5 %}{{ big }}", "True"),
        ("{{ [value_json.a < 2, value_json.a<=0] }}", "[True, False]"),
        ("{{ iif(value_json.a > 0, 'y', 'n') }}", "y"),
        ("{{ (value_json.a > 0) and 'y' }}", "y"),
        ("{{ (value_json.a < 2) == true }}", "True"),
        ("{{ value_json.t < 'y' }}", "True"),
        ("{{ -value_json.b.c[0] - 1 }}", "-3"),
        ("{{ 5 -value_json.a }}", "4"),
        ("{{ -value_json.a > -2 }}", "True"),
        ("{{ -float(value_json.a) }}", "-1.0"),
        // Not what two calls would say.
        ("{{ 0 < value_json.a < 2 }}", "Unknown"),
        ("{{ 1 == value_json.a < 2 }}", "Unknown"),
        ("{{ < 2 }}", "Broken"),
    ];
    for (template, answer) in answers {
        assert_eq!(read(template, payload), answer, "{template}");
    }
}

#[test]
fn a_template_that_asks_for_more_than_there_is_is_not_used() {
    let unknown = [
        "{{ states('light.hall') }}",
        "{{ now() }}",
        "{{ this.state }}",
        "{{ value | md5 }}",
        "{{ value is odious }}",
        "{{ value is not odious }}",
        "{{ value.encode() }}",
        "{% macro twice(x) %}{{ x }}{{ x }}{% endmacro %}{{ twice(value) }}",
        "{% set x %}{{ value }}{% endset %}{{ x }}",
        "{% include 'a' %}",
        "{% filter upper %}a{% endfilter %}",
        "{% for x in [1] recursive %}{{ loop([1]) }}{% endfor %}",
        "{{ namespace(a=1) }}",
        "{{ _less(1, 2) }}",
        "{{ _times(1, 2) }}",
        "{{ 1 | _less(2) }}",
        "{{ range(5) }}",
        "{{ value[::-1] }}",
        "{{ value[5:1:-1] }}",
        "{{ value[::0] }}",
        "{{ value[::value_json] }}",
        "{{ [1] | select('large') | list }}",
        "{{ [1] | map('md5') | list }}",
    ];
    for template in unknown {
        assert_eq!(read(template, "1"), "Unknown", "{template}");
    }
    for template in [
        "{{ value",
        "{{ }}",
        "{% if value %}",
        "{{ value | }}",
        "{{ (value }}",
    ] {
        assert_eq!(read(template, "1"), "Broken", "{template}");
    }
    assert_eq!(read("{{ mode }}{{ value }}", "1"), "1");
}

/// The condition of a loop knows the name that the loop gives.
#[test]
fn a_loop_can_have_a_condition() {
    let says = r#"{"l": [{"on": true, "n": 1}, {"on": false, "n": 2}, {"on": true, "n": 3}]}"#;
    for (template, made) in [
        (
            "{% for d in value_json.l if d.on %}{{ d.n }}{% endfor %}",
            "13",
        ),
        (
            "{% for d in value_json.l if not d.on %}{{ d.n }}{% endfor %}",
            "2",
        ),
        (
            "{% for d in value_json.l if d.n > 1 %}{{ d.n }}{% endfor %}",
            "23",
        ),
        (
            "{% for k, v in value_json.l[0].items() if v is boolean %}{{ k }}{% endfor %}",
            "on",
        ),
        (
            "{% for d in (value_json.l if value else []) %}{{ d.n }}{% endfor %}",
            "123",
        ),
        (
            "{% for d in value_json.l if e.on %}{{ d.n }}{% endfor %}",
            "Unknown",
        ),
        ("{% for d in d if d.on %}{{ d.n }}{% endfor %}", "Unknown"),
        (
            "{% for d in value_json.l if d.on and states(d) %}{% endfor %}",
            "Unknown",
        ),
    ] {
        assert_eq!(read(template, says), made, "{template}");
    }
}

#[test]
fn a_template_has_an_end_and_a_size() {
    let long = format!("{{{{ value }}}}{}", " ".repeat(MAX_LENGTH));
    // Only spaces, which do not count.
    assert_eq!(read(&long, "1"), "1");
    let long = format!("{{{{ value }}}}{}", "x".repeat(MAX_LENGTH));
    assert_eq!(read(&long, "1"), "Large");
    assert_eq!(
        read(&format!("{{{{ 1{} }}}}", " + 1".repeat(400)), ""),
        "Large"
    );
    let deep = format!("{{{{ {}1{} }}}}", "(".repeat(20), ")".repeat(20));
    assert_eq!(read(&deep, ""), "Large");
    // Each line twice as long as the one before.
    let doubled = format!(
        "{}{{{{ value }}}}",
        "{% set value = value ~ value %}".repeat(40)
    );
    assert_eq!(read(&doubled, "x"), "Large");
    let nested = format!(
        "{}{{{{ value }}}}",
        "{% set value = [value, value] %}".repeat(40)
    );
    assert_eq!(read(&nested, "x"), "Large");
    // A product is one of numbers, or of a short text and a number.
    let product = "{{ value_json.t * value_json.n }}";
    assert_eq!(read(product, r#"{"t": 1.5, "n": 3}"#), "4.5");
    assert_eq!(read(product, r#"{"t": "ab", "n": 3}"#), "ababab");
    assert_eq!(read(product, r#"{"t": 3, "n": "ab"}"#), "ababab");
    assert_eq!(read(product, r#"{"t": "ab", "n": -3}"#), "");
    assert_eq!(read(product, r#"{"t": "ab", "n": 512}"#).len(), MAX_PRODUCT);
    assert_eq!(read(product, r#"{"t": "ab", "n": 513}"#), "Failed");
    assert_eq!(read(product, r#"{"t": "ab", "n": 1.0}"#), "Failed");
    assert_eq!(read(product, r#"{"t": "ab", "n": "2"}"#), "Failed");
    assert_eq!(read(product, r#"{"t": 3, "n": [1]}"#), "Failed");
    let again = "{{ (value * 1000 * 1000 * 1000) | length }}";
    assert_eq!(read(again, "a"), "Failed");
    let large = "{{ value_json.n * 1000000000 * 1000000000000 }}";
    assert_eq!(read(large, r#"{"n": 5}"#), "5000000000000000000000");
    assert_eq!(read("{{ value is string * value }}", "1"), "Unknown");
    assert_eq!(read("{{ value * value is string }}", "1"), "Unknown");
    let chain = format!("{{{{ 1{} }}}}", " * 1".repeat(64));
    assert_eq!(read(&chain, ""), "1");
    let chain = format!("{{{{ 1{} }}}}", " * 1".repeat(65));
    assert_eq!(read(&chain, ""), "Large");
    // What each step has to look at counts, too.
    let each =
        "{% for a in value_json %}{% if value_json | to_json == 'a' %}{% endif %}{% endfor %}1";
    assert_eq!(read(each, "[1, 2, 3]"), "1");
    assert_eq!(read(each, &format!("[{}1]", "1,".repeat(60_000))), "Failed");
    assert_eq!(
        read(
            "{{ value_json | length }}",
            &format!("[{}1]", "1,".repeat(60_000))
        ),
        "60001"
    );
    // Steps.
    let list = format!("[{}1]", "1,".repeat(3000));
    let loops = "{% for a in value_json %}{% for b in value_json %}{{ b }}{% endfor %}{% endfor %}";
    assert_eq!(read(loops, "[1, 2]"), "1212");
    assert_eq!(read(loops, &list), "Failed");
    // What a filter makes.
    assert_eq!(read("{{ '%9999d' | format(1) }}", ""), "Failed");
    let commas = ",".repeat(5000);
    assert_eq!(
        read("{{ value | replace(',', value) | length }}", &commas),
        "Failed"
    );
    assert_eq!(read("{{ value | list | length }}", &commas), "5000");
    assert_eq!(
        read("{{ value | list | join(value) | length }}", &commas),
        "Failed"
    );
    assert_eq!(read("{{ value }}", &"x".repeat(MAX_RESULT + 1)), "Failed");
}

/// `template`, with `more` in front of its last line so many `times`.
fn again_and_again(more: &str, times: usize) -> String {
    format!(
        "{{% set x = value %}}{}{{{{ x | length }}}}",
        more.repeat(times)
    )
}

/// The work a template can cause has an end, whatever it makes out of a
/// message.
#[test]
fn what_a_template_makes_on_its_way_has_a_size() {
    // Once is what a device may need, and it is as in Home Assistant.
    for (more, says, once) in [
        ("{% set x = [x] | string %}", "\"'", "7"),
        ("{% set x = x | to_json %}", "\"", "4"),
        ("{% set x = x | replace('a', 'aa') %}", "aaa", "6"),
        ("{% set x = x | list | join('--') %}", "aaa", "7"),
        ("{% set x = '%s%9d' | format(x, 1) %}", "a", "10"),
    ] {
        assert_eq!(read(&again_and_again(more, 1), says), once, "{more}");
        let often = read(&again_and_again(more, 60), says);
        assert!(["Failed", "Large"].contains(&&*often), "{more}: {often}");
    }
    // A list joined to a text is written out by the engine itself.
    let lists = [
        "{% set x = [x] ~ '' %}",
        "{% set x = x | list ~ '' %}",
        "{% set x = {'a': x} ~ '' %}",
        "{% set x = x.split('a') ~ '' %}",
        "{% set x = ([x] ~ '') %}",
        "{% set y = [x] %}{% set x = y ~ '' %}",
    ];
    for more in lists {
        assert_eq!(read(&again_and_again(more, 30), "\""), "Large", "{more}");
    }
    // What many use has nothing of that.
    let colors = "{{ value.split(',')[0] ~ ',' ~ value.split(',')[1] ~ ',' ~ \
                  value.split(',')[2] ~ ',' ~ value.split(',')[3] }}";
    assert_eq!(read(colors, "1,2,3,4"), "1,2,3,4");
    // One step for a whole list.
    let list = r#"{"l": [0, "", 7], "t": "ab"}"#;
    assert_eq!(
        read(
            "{{ value_json.l | map('default', '-', true) | join }}",
            list
        ),
        "--7"
    );
    for one_step in [
        "{{ value_json.l | map('default', value_json.t, true) | join }}",
        "{{ value_json.l | map('d', 'as long as somebody likes', true) | join }}",
        "{{ value_json.l | map('iif', value_json.t) | join }}",
        "{{ value_json.l | map(attribute='a', default=value_json.t) | join }}",
        "{{ value_json.l | map(value_json.t) | join }}",
        "{{ value_json.t | list | select('in', value_json.t) | join }}",
        "{{ value_json.t | list | reject(value_json.t) | join }}",
    ] {
        assert_eq!(read(one_step, list), "Unknown", "{one_step}");
    }
    assert_eq!(
        read(
            "{{ value | list | select('in', ['a', 'b']) | join }}",
            "abc"
        ),
        "ab"
    );
    assert_eq!(read("{{ value | trim(value) }}", "abc"), "");
}

/// `{{ value`, `more` so many `times`, and `end` behind it.
fn chain(more: &str, times: usize, end: &str) -> String {
    format!("{{{{ value{}{end} }}}}", more.repeat(times))
}

#[test]
fn what_is_put_in_the_place_of_many_items_has_a_size() {
    let put = "|map('iif','abcdefghijklmnop')|join";
    assert_eq!(read(&chain(put, 1, "|length"), "ab"), "32");
    assert_eq!(read(&chain(put, 2, "|length"), "a"), "256");
    for more in [
        put,
        "|map('float','abcdefghijklmnop')|join",
        "|map('round',0,'x','abcdefghijklmnop')|join",
        "|map(attribute='x',default='abcdefghijklmnop')|join",
        "|map('list')|map('map','iif','abcdefghijklmnop')|map('join')|join",
    ] {
        assert_eq!(read(&chain(more, 5, "|length"), "a"), "Failed", "{more}");
    }
    // Without a text of all of them as well.
    let put = "{{ value|map('iif','abcdefghijklmnop')|list|length }}";
    assert_eq!(read(put, &"x".repeat(256)), "256");
    assert_eq!(read(put, &"x".repeat(300)), "Failed");
    let nested = "{{ value_json|map('map','iif','abcdefghijklmnop')|list|length }}";
    let lists = |count: usize| format!("[{}[1,1]]", "[1,1],".repeat(count - 1));
    assert_eq!(read(nested, &lists(10)), "10");
    assert_eq!(read(nested, &lists(1000)), "Failed");
    // What goes to every item is short, wherever it comes from.
    let long = "x".repeat(300);
    for (given, is_short) in [
        ("value", false),
        ("value ~ ''", false),
        ("[value]", false),
        ("value[:255]", true),
        ("[value[:9], 1, true, none]", true),
        ("value|list", false),
        ("(value|list)[:32]", true),
        ("(value|list)[:33]", false),
        ("{'a': 1}", false),
        ("7", true),
    ] {
        let template = format!("{{{{ [1]|map('int', {given})|list|length }}}}");
        let expected = if is_short { "1" } else { "Failed" };
        assert_eq!(read(&template, &long), expected, "{given}");
    }
    for template in [
        "{{ value|map('trim', value)|list|length }}",
        "{{ value|select('eq', value)|list|length }}",
        "{{ value|reject('eq', value)|list|length }}",
    ] {
        assert_eq!(read(template, &long), "Failed", "{template}");
        assert_ne!(read(template, "abc"), "Failed", "{template}");
    }
    // Numbers are short, and not when they are written one behind the other.
    let digits = "{{ value|map('int')|join|length }}";
    assert_eq!(read(digits, "123"), "3");
    let numbers = format!("[{}1e300]", "1e300,".repeat(2000));
    assert_eq!(
        read("{{ value_json|map('float')|list|length }}", &numbers),
        "2001"
    );
    let written = "{{ value|map('float', 1e300)|join|length }}";
    assert_eq!(read(written, "xx"), "12");
    assert_eq!(read(written, &"x".repeat(3000)), "Failed");
}

/// However a template is made, it looks at so many items and no more.
#[test]
fn all_that_a_template_looks_at_has_an_end() {
    let list =
        |item: &str, count: usize| format!("[{}{item}]", format!("{item},").repeat(count - 1));
    let text = "ab ".repeat(1000);
    for (more, times) in [
        ("|map('upper')", 8),
        ("|map('max')", 8),
        ("|select('string')", 8),
        ("|reject('number')", 8),
        ("|sort", 8),
        ("|list", 120),
        ("|list|reverse", 60),
        ("|upper", 500),
        ("|title", 500),
        ("|trim", 500),
        (".lower()", 200),
        (".split('x')[0]", 100),
        ("|list|join", 8),
    ] {
        let once = read(&chain(more, 1, "|length"), &text);
        let expected = if more == "|trim" { "2999" } else { "3000" };
        assert_eq!(once, expected, "{more}");
        let often = read(&chain(more, times, "|length"), &text);
        assert!(["Failed", "Large"].contains(&&*often), "{more}: {often}");
    }
    let numbers = list("1.5", 3000);
    for one in ["sum", "average", "max", "min"] {
        let once = format!("{{{{ value_json|{one} }}}}");
        assert!(read(&once, &numbers).parse::<f64>().is_ok(), "{one}");
        let often = format!(
            "{{{{ [{}]|length }}}}",
            format!("value_json|{one},").repeat(120)
        );
        assert_eq!(read(&often, &numbers), "Failed", "{one}");
    }
    let long = "a".repeat(100_000);
    assert_eq!(read(&chain("|upper", 12, "|length"), &long), "100000");
    assert_eq!(read(&chain("|upper", 13, "|length"), &long), "Failed");
    // Sorted by four names, and not by more.
    let things = list(r#"{"a":1,"b":2}"#, 3);
    let by = |names: &str| {
        read(
            &format!("{{{{ value_json|sort(attribute='{names}')|length }}}}"),
            &things,
        )
    };
    assert_eq!(by("a,b,a,b"), "3");
    assert_eq!(by("a,b,a,b,a"), "Failed");
    assert_eq!(by(&"a".repeat(255)), "3");
    assert_eq!(by(&"a".repeat(256)), "Failed");
    let path = |count: usize| {
        format!(
            "{{{{ value_json|sum(attribute='{}a') }}}}",
            " ".repeat(count)
        )
    };
    assert_eq!(read(&path(255), &things), "Failed");
    // Each part of a list is one more of it.
    let parts = |times: usize| format!("{{{{ value_json{}|length }}}}", "[0:]".repeat(times));
    assert_eq!(read(&parts(3), &list("1", 3000)), "3000");
    assert_eq!(read(&parts(120), &list("1", 30_000)), "Failed");
    assert_eq!(read("{{ {'a': value[0:2]}['a'] }}", "abc"), "ab");
    let copies = |template: &str| {
        let checked = check(template, &[]);
        checked.map(|checked| checked.total.bytes(1_000_000) / 1_000_000)
    };
    for (template, count) in [
        ("{{ value }}", 1),
        ("{{ value[1] }}", 1),
        ("{{ value[1:] }}", 2),
        ("{{ value[1:][:2] }}", 3),
        ("{{ {'a': value}['a'] }}", 1),
        ("{{ value[{'a': 1}['a']] }}", 1),
        ("{{ (value ~ 'a') }}", 1),
        ("{{ [value] ~ 'a' }}", 10),
    ] {
        assert_eq!(copies(template), Ok(count), "{template}");
    }
}

/// The more there is to look at in one step, the fewer steps there are.
#[test]
fn a_template_with_more_to_do_has_fewer_steps() -> TestResult {
    let loops = |more: &str| {
        format!("{{% for a in value_json.l %}}{{% if a > 1 %}}{{% endif %}}{{% endfor %}}{more}1")
    };
    let says = |length: usize| {
        let list = format!("[{}1]", "1,".repeat(100));
        format!(r#"{{"l": {list}, "t": "{}"}}"#, "x".repeat(length))
    };
    assert_eq!(read(&loops(""), &says(10)), "1");
    // By the length of the message,
    assert_eq!(read(&loops(""), &says(200_000)), "Failed");
    // of what stands in the template,
    let joined = format!("{{% set t = {} %}}", ["value_json.t"; 20].join(" ~ "));
    assert_eq!(read(&loops(&joined), &says(10)), "1");
    assert_eq!(read(&loops(&joined), &says(20_000)), "Failed");
    let long = format!("{{% set a = '{}' %}}", "x".repeat(2000));
    let doubled = "{% set a = a ~ a %}".repeat(8);
    assert_eq!(read(&loops(&long), &says(10)), "1");
    assert_eq!(
        read(&loops(&format!("{long}{doubled}")), &says(10)),
        "Failed"
    );
    // of what a filter can add,
    let grown = |filter: &str| {
        let more = "x | FILTER, ".repeat(30).replace("FILTER", filter);
        format!(
            "{{% set x = 'a' %}}{{% set t = [{more}] %}}{{% set u = [{}] %}}",
            "t, ".repeat(20)
        )
    };
    assert_eq!(read(&loops(&grown("upper")), &says(10)), "1");
    assert_eq!(read(&loops(&grown("string")), &says(10)), "Failed");
    // of all of it together, however few steps there are,
    let six = format!("{{% set a = [{}] %}}1", ["value"; 6].join(", "));
    assert_eq!(read(&six, &"a".repeat(100_000)), "1");
    assert_eq!(read(&six, &"a".repeat(800_000)), "Failed");
    // how often a list is looked at to sort it,
    let sorted = "{% for a in value_json.l | sort %}{% if a > 1 %}{% endif %}{% endfor %}1";
    assert_eq!(read(sorted, &says(10)), "1");
    assert_eq!(read(sorted, &says(8_000)), "Failed");
    assert_eq!(read(&loops(""), &says(8_000)), "1");
    // and of what a command is given.
    let command = "{% for a in list %}{% if a > 1 %}{% endif %}{% endfor %}{{ value | length }}";
    let command = Template::new(command, &["list"]).map_err(|fault| format!("{fault:?}"))?;
    let write = |length: usize| {
        let list = Variables::from([("list", Value::from(vec![1; 100]))]);
        command.write(Value::from("x".repeat(length)), list)
    };
    assert_eq!(write(10).as_deref(), Ok("10"));
    assert_eq!(write(200_000), Err(NoResult::Failed));
    assert_eq!(write(5_000_000), Err(NoResult::Failed));
    Ok(())
}

#[test]
fn a_command_is_put_together_from_the_value_and_its_names() -> TestResult {
    let template = Template::new(r#"{"m": {{ value }}, "of": "{{ mode }}"}"#, &["mode"])
        .map_err(|fault| format!("{fault:?}"))?;
    let names = || Variables::from([("mode", Value::from("eco"))]);
    let written = template.write(Value::from(5), names());
    assert_eq!(written.as_deref(), Ok(r#"{"m": 5, "of": "eco"}"#));
    let written = template.write(Value::from(21.0), names());
    assert_eq!(written.as_deref(), Ok(r#"{"m": 21.0, "of": "eco"}"#));
    let plain = Template::new("GO", &[]).map_err(|fault| format!("{fault:?}"))?;
    assert_eq!(plain.write(Value::from(5), names()).as_deref(), Ok("GO"));
    Ok(())
}
