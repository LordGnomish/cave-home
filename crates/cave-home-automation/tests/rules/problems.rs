// SPDX-License-Identifier: Apache-2.0
//! What a person is told about a text that cannot be used: every kind of
//! problem, its rule, its line and its sentence.

use cave_home_automation::rules::{
    MAX_BYTES, NotYet, Part, Problem, ProblemKind, RuleName, Unreadable, from_text,
};

use crate::forms::read;
use crate::support::TestResult;

/// Everything that is said about `text`, a sentence a line.
fn told(text: &str) -> String {
    match from_text(text) {
        Ok(file) => format!("{} rules", file.rules.len()),
        Err(problems) => {
            let lines: Vec<String> = problems.iter().map(Problem::to_string).collect();
            lines.join("\n")
        }
    }
}

/// A rule in which `text` stands from line 4 on, as one of its triggers.
pub fn told_of_trigger(text: &str) -> String {
    let text = text.replace('\n', "\n      ");
    told(&format!(
        "- alias: A\n  triggers:\n    # line 3\n    - {text}\n  actions:\n    - action: \
         light.turn_on\n"
    ))
}

/// A rule in which `text` stands from line 6 on, as one of its conditions.
pub fn told_of_condition(text: &str) -> String {
    let text = text.replace('\n', "\n      ");
    told(&format!(
        "- alias: A\n  triggers:\n    - trigger: state\n      entity_id: light.a\n  \
         conditions:\n    - {text}\n  actions:\n    - action: light.turn_on\n"
    ))
}

/// A rule in which `text` stands from line 6 on, as one of its steps.
pub fn told_of_step(text: &str) -> String {
    let text = text.replace('\n', "\n      ");
    told(&format!(
        "- alias: A\n  triggers:\n    - trigger: state\n      entity_id: light.a\n  actions:\n    \
         - {text}\n"
    ))
}

/// Compares every sentence, and shows all that differ together.
#[track_caller]
pub fn check(cases: &[(&str, &str)], tell: fn(&str) -> String) {
    let mut differ = Vec::new();
    for (text, expected) in cases {
        let got = tell(text);
        if got != *expected {
            differ.push(format!("{text}\n  told:     {got}\n  expected: {expected}"));
        }
    }
    assert!(differ.is_empty(), "{}", differ.join("\n\n"));
}

/// The parts of a problem are data; the sentence is one way to say them.
#[test]
fn a_problem_has_its_parts_as_data() {
    let text = "- alias: Kitchen\n  trigers: []\n  actions: []\n- id: b\n";
    let kitchen = Some(RuleName {
        number: 1,
        alias: Some("Kitchen".into()),
    });
    let second = Some(RuleName {
        number: 2,
        alias: None,
    });
    let missing = |field| ProblemKind::Missing {
        field,
        part: Part::Rule,
    };
    assert_eq!(
        from_text(text).err(),
        Some(vec![
            Problem {
                line: 2,
                rule: kitchen.clone(),
                kind: ProblemKind::UnknownField {
                    field: "trigers".into(),
                    part: Part::Rule,
                    nearest: Some("triggers"),
                },
            },
            Problem {
                line: 3,
                rule: kitchen,
                kind: ProblemKind::Empty {
                    field: "actions".into(),
                },
            },
            Problem {
                line: 4,
                rule: second.clone(),
                kind: missing("triggers"),
            },
            Problem {
                line: 4,
                rule: second,
                kind: missing("actions"),
            },
        ])
    );
}

/// One mistake, and there are no rules at all; and all of the mistakes are
/// told at once, by line.
#[test]
fn everything_is_told_at_once_and_nothing_runs() {
    let text = r#"
- alias: Good
  triggers:
    - trigger: state
      entity_id: light.a
  actions:
    - action: light.turn_on
- alias: Bad
  mode: quued
  triggers:
    - trigger: state
      entity_id: Kitchen lamp
      form: "on"
    - trigger: webhook
      event: start
  actions:
    - action: turn_on
    - dely: 5
- triggers: []
  actions:
    - action: light.turn_on
      data:
        text: "{{ stats('sensor.a') }}"
"#;
    assert_eq!(
        told(text),
        "line 9, rule \"Bad\": `mode` cannot be `quued`; did you mean `queued`?\n\
         line 12, rule \"Bad\": `Kitchen lamp` is not the id of an entity; an id looks like \
         `light.stairs`\n\
         line 13, rule \"Bad\": `form` is not a field of a `state` trigger; did you mean `from`?\n\
         line 14, rule \"Bad\": a trigger of the kind `webhook` is not possible yet\n\
         line 17, rule \"Bad\": `turn_on` is not the name of an action; a name looks like \
         `light.turn_on`\n\
         line 18, rule \"Bad\": `dely` is not a field of a step; did you mean `delay`?\n\
         line 19, rule 3: there is nothing in `triggers`\n\
         line 23, rule 3: a template cannot use `stats` here yet; did you mean \
         `states`?"
    );
}

#[test]
fn a_text_that_is_no_list_of_rules() {
    let list = "line 1: the text has to be a list of rules, and every rule starts with a dash, \
                as in `- alias: Hallway`";
    check(
        &[
            ("alias: A\ntriggers: []\n", list),
            ("just words", list),
            (
                "# mine\nautomation:\n  - alias: A\n",
                "line 2: leave out the line `automation:`; the text has to be the list of rules \
                 alone, and every rule starts with a dash",
            ),
            (
                "automation kitchen:\n  - alias: A\n",
                "line 1: leave out the line `automation kitchen:`; the text has to be the list of \
                 rules alone, and every rule starts with a dash",
            ),
            (
                "[]\n---\n[]\n",
                "line 2: `---` starts a second text; all rules stand in one list",
            ),
            (
                "- id: a\n---\n- id: b\n",
                "line 1, rule 1: a rule needs `triggers`\n\
                 line 1, rule 1: a rule needs `actions`\n\
                 line 2, rule 1: `---` starts a second text; all rules stand in one list",
            ),
            (
                // Two files put together, each with its own mark.
                "\u{feff}[]\n\u{feff}[]\n",
                "line 2: this line has an invisible character in it, as copied texts have; type \
                 it again with ordinary spaces",
            ),
            (
                "- A\n",
                "line 1, rule 1: `A` stands where a rule is expected; it needs fields with a \
                 name and a colon",
            ),
        ],
        told,
    );
}

#[test]
fn a_text_that_is_no_yaml() {
    check(
        &[
            (
                "- alias: A\n\tmode: single\n",
                "line 2, rule 1: a tab stands at the beginning of the line; indent with \
                 spaces",
            ),
            (
                "- alias: 'A\n  mode: single\n",
                "line 1, rule 1: a quotation mark opens here and does not close",
            ),
            (
                "- alias: A\n  data: [1, 2\n",
                "line 2, rule \"A\": a bracket opens here and does not close",
            ),
            (
                "- alias: A\n  data: {a: 1]\n",
                "line 2, rule \"A\": the brackets in this line do not belong together",
            ),
            (
                "- alias: Hello: world\n",
                "line 1, rule \"Hello\": a second colon stands in this line; put the text in quotes if \
                 the colon belongs to it",
            ),
            (
                "- alias: A\n  mode single\n  id: a\n",
                "line 2, rule \"A\": the name of a field needs a colon and a space behind it, as \
                 in `to: \"on\"`",
            ),
            (
                "- alias: A\n  mode:\"single\"\n  id: a\n",
                "line 2, rule \"A\": the name of a field needs a colon and a space behind it, as \
                 in `to: \"on\"`",
            ),
            (
                "- alias: A\n  id: \"a\n  mode: \"single\"\n",
                "line 3, rule \"A\": something stands behind a text in quotes; a quotation mark \
                 is missing here or in a line above",
            ),
            (
                "- alias: A\n  id: a: b\n",
                "line 2, rule \"A\": a second colon stands in this line; put the text in quotes \
                 if the colon belongs to it",
            ),
            (
                // One space more than the line above.
                "- alias: A\n   mode: single\n",
                "line 2, rule 1: this line starts at another place than the lines it belongs to; \
                 check the spaces at its beginning",
            ),
            (
                "- triggers:\n   - trigger: state\n      entity_id: light.a\n",
                "line 3, rule 1: this line starts at another place than the lines it belongs to; \
                 check the spaces at its beginning",
            ),
            (
                "- alias: A\n  mode:\u{a0}single\n",
                "line 2, rule \"A\": this line has an invisible character in it, as copied texts \
                 have; type it again with ordinary spaces",
            ),
            (
                "- alias: A\n\u{a0} mode: single\n",
                "line 2, rule \"A\": this line has an invisible character in it, as copied texts \
                 have; type it again with ordinary spaces",
            ),
            (
                "- alias: A\n mode: single\n",
                "line 2, rule \"A\": this line starts at another place than the lines it belongs \
                 to; check the spaces at its beginning",
            ),
            (
                "- alias: A\n  mode: @home\n",
                "line 2, rule \"A\": a text that starts with `@` has to stand in quotes",
            ),
            (
                "- alias: A\n  triggers: *night\n  conditions: *night\n  actions: *day\n",
                "line 2, rule \"A\": `*night` repeats a block that is marked `&night`, and there \
                 is none above\n\
                 line 3, rule \"A\": `*night` repeats a block that is marked `&night`, and there \
                 is none above\n\
                 line 4, rule \"A\": `*day` repeats a block that is marked `&day`, and there is \
                 none above",
            ),
            (
                "- &a\n  alias: A\n  triggers: *a\n  actions: *a\n",
                "line 3, rule \"A\": this block would contain itself\n\
                 line 4, rule \"A\": this block would contain itself",
            ),
            (
                "- triggers: *a\n  actions: *a\n  [a, b]: c\n",
                "line 1, rule 1: `*a` repeats a block that is marked `&a`, and there is none \
                 above\n\
                 line 2, rule 1: `*a` repeats a block that is marked `&a`, and there is none \
                 above\n\
                 line 3, rule 1: the name of a field has to be a word",
            ),
        ],
        told,
    );
}

/// The line with the slip is told, and not the one that YAML cannot go on with.
#[test]
fn a_missing_space_is_told_where_it_is_missing() {
    let space = "line 3, rule \"A\": the name of a field needs a colon and a space behind it, as in \
                 `to: \"on\"`";
    let other = "line 3, rule \"A\": this line cannot be read; look for a bracket, a quotation \
                 mark or a colon that does not belong here";
    let place = "line 4, rule \"A\": this line starts at another place than the lines it belongs \
                 to; check the spaces at its beginning";
    for (lines, expected) in [
        ("- trigger:state\n      entity_id: light.a", space),
        (
            "- trigger:state\n\n      # the hall\n      entity_id: light.a",
            space,
        ),
        (
            "- trigger:state # the hall\n      entity_id: light.a",
            space,
        ),
        ("- the hall # below\n      entity_id: light.a", other),
        ("- http://192.0.2.1\n      entity_id: light.a", place),
        ("- 12:30\n      entity_id: light.a", place),
    ] {
        let text = format!("- alias: A\n  triggers:\n    {lines}\n");
        assert_eq!(told(&text), expected, "{lines}");
    }
    // In the first line of a rule it belongs to that rule.
    let space = "the name of a field needs a colon and a space behind it, as in `to: \"on\"`";
    let place = "this line starts at another place than the lines it belongs to; check the spaces \
                 at its beginning";
    for (text, expected) in [
        (
            "- alias:A\n  mode: single\n",
            format!("line 1, rule 1: {space}"),
        ),
        (
            "- alias: A\n  triggers: {trigger: state, entity_id: light.a}\n  actions: \
             {delay: 5}\n- alias:B\n  mode: single\n",
            format!("line 4, rule 2: {space}"),
        ),
        // A colon belongs to an address, and the line below it is wrong.
        (
            "- alias: A\n  id:\n    - a4:c1:38:11:22:33\n   mode: single\n",
            format!("line 4, rule \"A\": {place}"),
        ),
    ] {
        assert_eq!(told(text), expected, "{text}");
    }
}

/// The most common slip with templates: YAML takes `{{` for its own brackets.
#[test]
fn a_template_without_quotes() {
    for template in [
        "{{ is_state('light.a', 'on') }}",
        "{{ states('sensor.a') }} degrees",
        "{% if true %}on{% endif %}",
    ] {
        assert_eq!(
            told_of_trigger(&format!("trigger: template\nvalue_template: {template}")),
            "line 5, rule \"A\": a template has to stand in quotes, as in `\"{{ … }}\"`",
            "{template}"
        );
    }
}

/// Rules before a place that cannot be read are looked at as well.
#[test]
fn problems_above_a_line_that_cannot_be_read() {
    assert_eq!(
        told("- alias: A\n  trigers: []\n  action: []\n- alias: 'B\n"),
        "line 2, rule \"A\": `trigers` is not a field of a rule; did you mean `triggers`?\n\
         line 3, rule \"A\": there is nothing in `action`\n\
         line 4, rule 2: a quotation mark opens here and does not close"
    );
}

#[test]
fn fields_of_a_rule() {
    check(
        &[
            (
                "- id: a\n",
                "line 1, rule 1: a rule needs `triggers`\nline 1, rule 1: a rule needs `actions`",
            ),
            (
                "- alias: A\n  enabled: false\n  triggers: &t\n    - trigger: state\n      \
                 entity_id: light.a\n  actions: &a\n    - action: light.turn_on\n- alias: A\n  \
                 alias: B\n  triggers: *t\n  trigger: *t\n  actions: *a\n  Mode: single\n  \
                 zzz: 1\n",
                "line 2, rule \"A\": `enabled` is not a field of a rule; did you mean \
                 `initial_state`?\n\
                 line 9, rule \"A\": `alias` stands here a second time; the first one is in line \
                 8\n\
                 line 11, rule \"A\": `trigger` is the older name of `triggers`; keep one of the \
                 two\n\
                 line 13, rule \"A\": `Mode` is not a field of a rule; did you mean `mode`?\n\
                 line 14, rule \"A\": `zzz` is not a field of a rule",
            ),
            (
                "- id: a\n  triggers: &t\n    - trigger: state\n      entity_id: light.a\n  \
                 actions: &a\n    - action: light.turn_on\n- id: 'a'\n  triggers: *t\n  actions: \
                 *a\n",
                "line 7, rule 2: another rule has the id `a` already, in line 1",
            ),
            (
                "- id:\n  alias: [A]\n  mode: queued\n  initial_state: maybe\n  variables:\n    \
                 a: 1\n  triggers: light\n  conditions: 5\n  actions:\n",
                "line 1, rule 1: there is nothing behind `id`; it needs a text\n\
                 line 2, rule 1: `alias` needs a text, not a list\n\
                 line 4, rule 1: `initial_state` needs `true` or `false`, not `maybe`\n\
                 line 7, rule 1: `light` stands where a trigger is expected; it needs fields \
                 with a name and a colon\n\
                 line 8, rule 1: `5` stands where a condition is expected; it needs fields with \
                 a name and a colon\n\
                 line 9, rule 1: there is nothing in `actions`",
            ),
            (
                "- alias: A\n  use_blueprint:\n    path: stairs.yaml\n",
                "line 2, rule \"A\": a rule made from a blueprint is not possible yet",
            ),
            (
                "- alias: A\n  triggers: !input trigger\n  actions: !include actions.yaml\n",
                "line 2, rule \"A\": `!input` is not possible yet; write what it stands for\n\
                 line 3, rule \"A\": `!include` is not possible yet; write what it stands for",
            ),
            (
                "- &a\n  alias: A\n  triggers:\n    - trigger: state\n      entity_id: light.a\n  \
                 actions:\n    - action: light.turn_on\n- <<: *a\n  id: b\n  triggers: []\n  \
                 actions: []\n",
                "line 8, rule 2: taking over the fields of another block (`<<`) is not possible \
                 yet; write them out\n\
                 line 10, rule 2: there is nothing in `triggers`\n\
                 line 11, rule 2: there is nothing in `actions`",
            ),
        ],
        told,
    );
}

#[test]
fn triggers_that_are_wrong() {
    check(
        &[
            (
                "entity_id: light.a",
                "line 4, rule \"A\": a trigger needs `trigger`",
            ),
            (
                "triger: state\nentity_id: light.a",
                "line 4, rule \"A\": `triger` is not a field of a trigger; did you mean \
                 `trigger`?",
            ),
            (
                "trigger: stat\nentity_id: light.a",
                "line 4, rule \"A\": `trigger` cannot be `stat`; did you mean `state`?",
            ),
            (
                "trigger: xyz",
                "line 4, rule \"A\": `trigger` cannot be `xyz`; it can be `state`, \
                 `numeric_state`, `time`, `time_pattern`, `event`, `template`, `sun`, `zone`, \
                 `homeassistant` or `calendar`",
            ),
            (
                "trigger: state\nplatform: state\nentity_id: light.a",
                "line 5, rule \"A\": `platform` is the older name of `trigger`; keep one of the \
                 two",
            ),
            (
                "trigger: state\nabove: 5",
                "line 4, rule \"A\": a `state` trigger needs `entity_id`\n\
                 line 5, rule \"A\": `above` is not a field of a `state` trigger",
            ),
            (
                "trigger: state\nentity_id: []\nto: []",
                "line 5, rule \"A\": there is nothing in `entity_id`\n\
                 line 6, rule \"A\": there is nothing in `to`",
            ),
            (
                "trigger: state\nentity_id: [light.a, light]\nto: true",
                "line 5, rule \"A\": `light` is not the id of an entity; an id looks like \
                 `light.stairs`\n\
                 line 6, rule \"A\": `true` without quotes is not a state; write `on` or `off`, \
                 or put it in quotes if the state is really called that",
            ),
            (
                "trigger: state\nentity_id: “light.a”\nto: “on”",
                "line 5, rule \"A\": `“light.a”` stands in printed quotation marks, which belong \
                 to the text here; use the straight ones, as in `\"on\"`\n\
                 line 6, rule \"A\": `“on”` stands in printed quotation marks, which belong to \
                 the text here; use the straight ones, as in `\"on\"`",
            ),
            (
                // It cannot be seen, and nothing would ever be equal to it.
                "trigger: state\nentity_id: light.a\nto: on\u{a0}\nfrom: \"off\u{200b}\"",
                "line 6, rule \"A\": this line has an invisible character in it, as copied texts \
                 have; type it again with ordinary spaces\n\
                 line 7, rule \"A\": this line has an invisible character in it, as copied texts \
                 have; type it again with ordinary spaces",
            ),
            (
                "trigger: ‘event’\nevent_type: ring",
                "line 4, rule \"A\": `‘event’` stands in printed quotation marks, which belong \
                 to the text here; use the straight ones, as in `\"on\"`",
            ),
            (
                "trigger: numeric_state\nentity_id: sensor.a",
                "line 4, rule \"A\": a `numeric_state` trigger needs `above` or `below`",
            ),
            (
                "trigger: numeric_state\nentity_id: sensor.a\nabove: warm\nbelow: [1]",
                "line 6, rule \"A\": `above` needs a number, not `warm`\n\
                 line 7, rule \"A\": `below` needs a number, not a list",
            ),
            (
                "trigger: numeric_state\nentity_id: sensor.a\nabove: 25\nbelow: 17.5",
                "line 7, rule \"A\": no number is above 25 and below 17.5 at the same time",
            ),
            (
                "trigger: event\nevent_data: 5",
                "line 4, rule \"A\": an `event` trigger needs `event_type`\n\
                 line 5, rule \"A\": `event_data` needs fields with a name and a colon, not `5`",
            ),
            (
                "trigger: template\nvalue_template: is_state('light.a', 'on')",
                "line 5, rule \"A\": there is no template in `value_template`; a template looks \
                 like `\"{{ is_state('light.stairs', 'on') }}\"`",
            ),
        ],
        told_of_trigger,
    );
}

#[test]
fn conditions_that_are_wrong() {
    check(
        &[
            (
                "conditon: state\nentity_id: light.a",
                "line 6, rule \"A\": `conditon` is not a field of a condition; did you mean \
                 `condition`?",
            ),
            (
                "entity_id: light.a",
                "line 6, rule \"A\": a condition needs `condition`",
            ),
            (
                "condition: numeric-state\nentity_id: light.a",
                "line 6, rule \"A\": `condition` cannot be `numeric-state`; did you mean \
                 `numeric_state`?",
            ),
            (
                "condition: state\nentity_id: light.a",
                "line 6, rule \"A\": a `state` condition needs `state`",
            ),
            (
                "condition: state\nentity_id: light.a\nstate: on\nmatch: every",
                "line 9, rule \"A\": `match` cannot be `every`; it can be `all` or `any`",
            ),
            (
                "condition: state\nentity_id: light.a\nstate:",
                "line 8, rule \"A\": there is nothing behind `state`; it needs a state",
            ),
            (
                "condition: or\nconditions: []",
                "line 7, rule \"A\": there is nothing in `conditions`",
            ),
            ("and: []", "line 6, rule \"A\": there is nothing in `and`"),
            (
                "condition: numeric_state\nentity_id: sensor.a\nabove: 5\nbelow: 5",
                "line 9, rule \"A\": no number is above 5 and below 5 at the same time",
            ),
            (
                "is_state('light.a', 'on')",
                "line 6, rule \"A\": `is_state('light.a', 'on')` stands where a condition is \
                 expected; it needs fields with a name and a colon",
            ),
            (
                // Both are read, so that a slip in the second is told as well.
                "or:\n  - \"{{ is_state('light.a', 'on') }}\"\nnot:\n  - condition: state\n    \
                 entity_id: light\n    state: on",
                "line 8, rule \"A\": `not` starts a second condition next to `or`; put a dash in \
                 front of it\n\
                 line 10, rule \"A\": `light` is not the id of an entity; an id looks like \
                 `light.stairs`",
            ),
            (
                "not: \"{{ is_state('light.a', 'on') }}\"\nand: \"{{ is_state('light.b', 'on') \
                 }}\"\nor: \"{{ is_state('light.c', 'on') }}\"",
                "line 7, rule \"A\": `and` starts a second condition next to `not`; put a dash in \
                 front of it\n\
                 line 8, rule \"A\": `or` starts a second condition next to `not`; put a dash in \
                 front of it",
            ),
            (
                "condition: \"{{ is_state('light.a', 'on') }}\"\nor: \"{{ is_state('light.b', \
                 'on') }}\"",
                "line 7, rule \"A\": `or` starts a second condition next to `condition`; put a \
                 dash in front of it",
            ),
            (
                "condition: [\"{{ is_state('light.a', 'on') }}\"]\nnot: \"{{ is_state('light.b', \
                 'on') }}\"",
                "line 7, rule \"A\": `not` starts a second condition next to `condition`; put a \
                 dash in front of it",
            ),
        ],
        told_of_condition,
    );
}

/// For whom an action is: said twice, not at all, or with something else.
#[test]
fn targets_that_cannot_be_used() {
    check(
        &[
            (
                "action: light.turn_on\ntarget:\n  entity_id: light.a\ndata:\n  entity_id: light.b",
                "line 10, rule \"A\": `entity_id` stands here a second time; the first one is in \
                 line 8",
            ),
            (
                "action: light.turn_on\ntarget:\n  area_id: attic\ndata:\n  area_id: attic",
                "line 10, rule \"A\": `area_id` stands here a second time; the first one is in \
                 line 8",
            ),
            (
                "action: light.turn_on\ntarget:\n  area_id:\n  entity_id: []",
                "line 8, rule \"A\": there is nothing behind `area_id`; it needs a text\n\
                 line 9, rule \"A\": there is nothing in `entity_id`",
            ),
            (
                "action: light.turn_on\ntarget:\n  area_id: [\"{{ x }}\", { a: b }]",
                "line 8, rule \"A\": a template cannot use `x` here yet\n\
                 line 8, rule \"A\": `area_id` needs a text, not a block of fields",
            ),
        ],
        told_of_step,
    );
}

#[test]
fn steps_that_are_wrong() {
    check(
        &[
            (
                "alias: nothing",
                "line 6, rule \"A\": a step needs `action`",
            ),
            (
                "acton: light.turn_on",
                "line 6, rule \"A\": `acton` is not a field of a step; did you mean `action`?",
            ),
            (
                "action: light.turn_on\nservice: light.turn_on",
                "line 7, rule \"A\": `service` is the older name of `action`; keep one of the two",
            ),
            (
                "action: light.turn_on\ntarget:\n  entity_id: light\n  entity: light.a\ndta: {}",
                "line 8, rule \"A\": `light` is not the id of an entity; an id looks like \
                 `light.stairs`\n\
                 line 9, rule \"A\": `entity` is not a field of a target; did you mean \
                 `entity_id`?\n\
                 line 10, rule \"A\": `dta` is not a field of an `action` step; did you mean \
                 `data`?",
            ),
            (
                "action: light.turn_on\ndata:\n  flash: on\n  code: 0123\n  hex: 0x1F",
                "line 8, rule \"A\": `on` without quotes can be a word, or a yes; write `\"on\"` \
                 for the word, or `true`\n\
                 line 9, rule \"A\": `0123` without quotes is not read as the same number \
                 everywhere; put it in quotes if it is a text, such as a code\n\
                 line 10, rule \"A\": `0x1F` without quotes is not read as the same number \
                 everywhere; put it in quotes if it is a text, such as a code",
            ),
            (
                "delay: 5:00",
                "line 6, rule \"A\": `5:00` without quotes can be 5 hours or 5 minutes; write \
                 hours, minutes and seconds, as in `\"00:05:00\"`",
            ),
            (
                "action: timer.start\ndata:\n  duration: 5:00\n  start: 5:00",
                "line 8, rule \"A\": `5:00` without quotes can be 5 hours or 5 minutes; write \
                 hours, minutes and seconds, as in `\"00:05:00\"`",
            ),
            (
                "delay: soon",
                "line 6, rule \"A\": `delay` needs a duration such as `\"00:05:00\"` or \
                 `minutes: 5`, not `soon`",
            ),
            (
                "delay: -5",
                "line 6, rule \"A\": `delay` needs a duration such as `\"00:05:00\"` or \
                 `minutes: 5`, not `-5`",
            ),
            (
                "delay:\n  minute: 5",
                "line 7, rule \"A\": `minute` is not a field of a duration; did you mean \
                 `minutes`?",
            ),
            (
                "delay:\n  minutes: five",
                "line 7, rule \"A\": `minutes` needs a number, not `five`",
            ),
            (
                "delay:\n  days: 800",
                "line 6, rule \"A\": this is longer than a rule can wait, about two years",
            ),
            (
                "repeat:\n  count: 2.5\n  sequence: []",
                "line 7, rule \"A\": `count` needs a whole number, not `2.5`",
            ),
            (
                "repeat:\n  sequence: []",
                "line 7, rule \"A\": a `repeat` step needs `count`",
            ),
            (
                "choose:\n  - conditions: []\n    sequnce: []",
                "line 8, rule \"A\": `sequnce` is not a field of an option; did you mean \
                 `sequence`?",
            ),
            (
                "choose:\n  - sequence: []",
                "line 7, rule \"A\": an option needs `conditions`",
            ),
            (
                "if: []\nelse: []",
                "line 6, rule \"A\": there is nothing in `if`\n\
                 line 6, rule \"A\": an `if` step needs `then`",
            ),
            (
                "wait_for_trigger: []",
                "line 6, rule \"A\": there is nothing in `wait_for_trigger`",
            ),
            (
                "or: \"{{ is_state('light.a', 'on') }}\"\nnot: \"{{ is_state('light.b', 'on') }}\"",
                "line 7, rule \"A\": `not` starts a second condition next to `or`; put a dash in \
                 front of it",
            ),
        ],
        told_of_step,
    );
}

/// What Home Assistant can do and a home here cannot yet is refused, not
/// left out: a trigger that never comes would be a rule that seems to work.
#[test]
fn triggers_that_are_not_possible_yet() {
    for kind in [
        "mqtt",
        "webhook",
        "tag",
        "conversation",
        "geo_location",
        "persistent_notification",
        "device",
        "light.brightness_changed",
    ] {
        assert_eq!(
            told_of_trigger(&format!("trigger: {kind}\nat: \"06:45\"")),
            format!("line 4, rule \"A\": a trigger of the kind `{kind}` is not possible yet")
        );
    }
    let cases = [
        (
            "trigger: event\nevent_type: [ring, state_reported]",
            "line 5, rule \"A\": reacting to the event `state_reported` is not possible yet",
        ),
        (
            "trigger: event\nevent_type: homeassistant_started",
            "line 5, rule \"A\": reacting to the event `homeassistant_started` is not possible yet",
        ),
    ];
    check(&cases, told_of_trigger);
}

/// What was refused before and is a trigger now.
#[test]
fn triggers_that_have_become_possible() {
    let state = "trigger: state\nentity_id: light.a\n";
    let number = "trigger: numeric_state\nentity_id: sensor.a\nabove: 5\n";
    for good in [
        "trigger: homeassistant\nevent: start".to_owned(),
        "trigger: light.turned_on\ntarget:\n  entity_id: light.a".to_owned(),
        format!("{state}attribute: brightness\nfrom: true\nto: [[1], null]"),
        format!("{state}to: null"),
        format!("{state}from:"),
        format!("{state}not_from: unavailable"),
        format!("{state}variables:\n  a: 1"),
        format!("{state}enabled: \"{{{{ 1 > 0 }}}}\""),
        format!("{number}value_template: \"{{{{ state.state }}}}\""),
        format!("{number}below: sensor.outside"),
        "trigger: event\nevent_type: ring\ncontext:\n  user_id: a".to_owned(),
        "trigger: event\nevent_type: ring\nevent_data:\n  button: [1, 2]".to_owned(),
        "trigger: event\nevent_type: homeassistant_stop".to_owned(),
    ] {
        assert_eq!(told_of_trigger(&good), "1 rules", "{good}");
    }
}

#[test]
fn triggers_by_a_calendar() {
    let new = "trigger: calendar.event_ended\ntarget:\n  entity_id: calendar.a\n";
    for good in [
        "trigger: calendar\nentity_id: calendar.a".to_owned(),
        "trigger: calendar\nentity_id: calendar.a\nevent: end\noffset: \"-1:30:00\"".to_owned(),
        new.to_owned(),
        format!("{new}options:"),
        format!("{new}options:\n  offset:\n    days: 1\n  offset_type: after"),
        "trigger: calendar.event_started\ntarget:\n  area_id: hall".to_owned(),
    ] {
        assert_eq!(told_of_trigger(&good), "1 rules", "{good}");
    }
    check(
        &[
            (
                "trigger: calendar\nevent: start",
                "line 4, rule \"A\": a `calendar` trigger needs `entity_id`",
            ),
            (
                "trigger: calendar\nentity_id: light.a\nevent: begin",
                "line 5, rule \"A\": `entity_id` needs the id of a calendar, such as \
                 `calendar.family`, not `light.a`\n\
                 line 6, rule \"A\": `event` cannot be `begin`; it can be `start` or `end`",
            ),
            (
                "trigger: calendar\nentity_id: [calendar.a, calendar.b]",
                "line 5, rule \"A\": `entity_id` needs the id of a calendar, such as \
                 `calendar.family`, not a list",
            ),
            (
                "trigger: calendar\nentity_id: calendar.a\noffset: soon",
                "line 6, rule \"A\": `offset` needs a duration such as `\"00:05:00\"` or \
                 `minutes: 5`, with a minus in front for before, not `soon`",
            ),
            (
                "trigger: calendar\nentity_id: calendar.a\nfor: 5",
                "line 6, rule \"A\": `for` is not a field of a `calendar` trigger",
            ),
            (
                "trigger: calendar.event_started\ntarget:\n  entity_id: calendar.a\noptions:\n  \
                 offset: 5\n  offset_type: later",
                "line 9, rule \"A\": `offset_type` cannot be `later`; did you mean `after`?",
            ),
        ],
        told_of_trigger,
    );
}

/// Of the events that Home Assistant describes
/// (<https://www.home-assistant.io/docs/configuration/events/>) a home here
/// sends a few. A rule that waits for one of the others would wait for ever.
#[test]
fn events_that_nothing_sends() {
    for sent in [
        "state_changed",
        "call_service",
        "service_registered",
        "service_removed",
        "automation_triggered",
        "gate_opened",
        "homeassistant_stop",
    ] {
        let text = format!("trigger: event\nevent_type: {sent}");
        assert_eq!(told_of_trigger(&text), "1 rules");
    }
    for silent in [
        "area_registry_updated",
        "automation_reloaded",
        "category_registry_updated",
        "component_loaded",
        "core_config_updated",
        "data_entry_flow_progressed",
        "device_registry_updated",
        "entity_registry_updated",
        "floor_registry_updated",
        "homeassistant_close",
        "homeassistant_final_write",
        "homeassistant_start",
        "homeassistant_started",
        "label_registry_updated",
        "logbook_entry",
        "repairs_issue_registry_updated",
        "scene_reloaded",
        "script_started",
        "state_reported",
        "themes_updated",
        "user_added",
        "user_removed",
        "user_updated",
    ] {
        assert_eq!(
            told_of_trigger(&format!("trigger: event\nevent_type: {silent}")),
            format!("line 5, rule \"A\": reacting to the event `{silent}` is not possible yet")
        );
    }
}

#[test]
fn conditions_that_are_not_possible_yet() {
    for kind in ["device", "light.is_brightness"] {
        assert_eq!(
            told_of_condition(&format!("condition: {kind}\nafter: \"21:10\"")),
            format!("line 6, rule \"A\": a condition of the kind `{kind}` is not possible yet")
        );
    }
}

#[test]
fn steps_that_are_not_possible_yet() {
    for (step, field) in [
        ("device_id: abc\ndomain: light", "device_id"),
        ("set_conversation_response: x", "set_conversation_response"),
    ] {
        assert_eq!(
            told_of_step(step),
            format!("line 6, rule \"A\": the step `{field}` is not possible yet")
        );
    }
    check(
        &[
            (
                "action: light.turn_on\ntarget:\n  floor_id: attic\n  exclude: {}",
                "line 8, rule \"A\": choosing with `floor_id` is not possible yet; name the \
                 entities with `entity_id`\n\
                 line 9, rule \"A\": choosing with `exclude` is not possible yet; name the \
                 entities with `entity_id`",
            ),
            (
                "action: light.turn_on\ntarget:\n  device_id: abc",
                "line 8, rule \"A\": choosing with `device_id` is not possible yet; name the \
                 entities with `entity_id`",
            ),
            (
                "action: light.turn_on\ndata:\n  label_id: attic",
                "line 8, rule \"A\": choosing with `label_id` is not possible yet; name the \
                 entities with `entity_id`",
            ),
        ],
        told_of_step,
    );
}

/// What was refused before and is a step now.
#[test]
fn steps_that_have_become_possible() {
    for good in [
        "wait_template: \"{{ is_state('light.a', 'on') }}\"",
        "event: hens_counted",
        "scene: scene.evening",
        "variables:\n  a: 1",
        "stop: \"\"",
        "parallel:\n  - delay: 1",
        "repeat:\n  while:\n    - \"{{ repeat.index < 3 }}\"\n  sequence: []",
        "wait_for_trigger:\n  - trigger: state\n    entity_id: [light.a, light.b]",
        "wait_for_trigger:\n  - trigger: state\n    entity_id: light.a\ntimeout: 5",
        "action: light.turn_on\ncontinue_on_error: true\nresponse_variable: x",
        "action: light.turn_on\ntarget:\n  area_id: \"{{ area_id('light.a') }}\"",
        "action: light.turn_on\ntarget:\n  device_id: \"{{ device_id('light.a') }}\"",
        "action: light.turn_on\ndata:\n  area_id: attic",
        "action: \"{{ 'light.turn_on' }}\"\ntarget: \"{{ {} }}\"\ndata: \"{{ {} }}\"",
        "delay: \"{{ 5 }}\"",
        "action: light.turn_on\ndata:\n  a: { b: [\"{% if 1 %}2{% endif %}\"] }",
    ] {
        assert_eq!(told_of_step(good), "1 rules", "{good}");
    }
    assert_eq!(
        told_of_step("parallel: []"),
        "line 6, rule \"A\": there is nothing in `parallel`"
    );
}

/// What was refused before and is a condition now.
#[test]
fn conditions_that_have_become_possible() {
    for good in [
        // The value of an attribute may be a list, which is described at
        // <https://www.home-assistant.io/conditions/state/>.
        "condition: state\nentity_id: cover.awning\nattribute: notches\nstate:\n  - - 1\n    - 2\n    \
         - \"end\"",
        "condition: state\nentity_id: light.a\nstate: input_select.mode",
        "condition: numeric_state\nentity_id: sensor.a\nabove: input_number.limit",
        "condition: numeric_state\nentity_id: sensor.a\nbelow: 5\nvalue_template: \"{{ 4 }}\"",
        "condition: trigger\nid: motion",
        "condition: light.is_on\ntarget:\n  entity_id: light.a",
    ] {
        assert_eq!(told_of_condition(good), "1 rules", "{good}");
    }
}

/// What a template may use is what the engine knows, with what it means in
/// Home Assistant.
#[test]
fn templates_that_cannot_be_used() {
    let tell = |template: &str| {
        told_of_condition(&format!(
            "condition: template\nvalue_template: \"{template}\""
        ))
    };
    let unknown =
        |name: &str| format!("line 7, rule \"A\": a template cannot use `{name}` here yet");
    for good in [
        "{{ is_state('light.a', 'on') }}",
        "{{ states('sensor.a') | float(0) > 20 }}",
        "{{ states('sensor.a') | int > 20 }}",
        "{{ state_attr('climate.a', 'temperature') | float(18.5) | round(1) < 20 }}",
        "{% set warm = states('sensor.a') | float(0) > 20 %}{{ warm }}",
        "{{ states('sensor.a') in ['a | b', 'c'] and not states('light.a') is none }}",
        "{# now() #}{{ 'now() | nope' == states('sensor.a') }}",
        "{% for i in range(3) %}{{ i }}{% endfor %}",
        "{{ has_value('sensor.a') and is_number(states('sensor.a')) }}",
        "{{ states('sensor.a') | float > 20 and states('sensor.a') | int(0) < 30 }}",
        "{{ states('sensor.a') | float(default=0) | round(1, 'floor') > 20 }}",
        "{{ states('sensor.a') | round(default=none) is none }}",
        "{{ states('sensor.a') > '05:50' or state_attr('sensor.a', 'b') > 20 }}",
        "{{ is_state('light.a', ['on', 'off']) }}",
        "{{ ['light.a'] | select('is_state', 'on') | list | count > 0 }}",
        "{{ ['sensor.a'] | map('states') | map('float', 0) | sum > 5 }}",
        "{{ [{'a': 1}] | selectattr('a', 'eq', 1) | map(attribute='a') | list }}",
        // What is set in a branch is there behind it, and in a loop inside it.
        "{% if is_state('light.a', 'on') %}{% set most = 18 %}{% else %}{% set most = 21 %}{% endif \
         %}{{ states('sensor.a') | float(0) < most }}",
        "{% for i in [1, 2] %}{% if i > 1 %}{% set last = i %}{% endif %}{{ last }}{% endfor %}",
        // These were refused before.
        "{{ trigger.from_state.state == 'idle' }}",
        "{{ now().hour < 9 }}",
        "{{ states('sensor.a') > today_at('05:50') | string }}",
        "{{ states('light.a') | bool }}",
        "{{ states('sensor.a') is match('x') }}",
        "{{ states.cover.skylight.state == 'open' }}",
        "{{ states | list }}",
        "{{ states('sensor.a', with_unit=True) }}",
        "{{ states('sensor.a').split(',') }}",
        "{{ states('sensor.a') | int(0, 16) }}",
        "{{ [1] | sort(attribute='a') | list }}",
        "{{ ['a.b'] | map('states') | map('int', 0, 16) | list }}",
    ] {
        assert_eq!(tell(good), "1 rules", "{good}");
    }
    for (template, name) in [
        ("{{ states('sensor.a') | float(otherwise=0) }}", "otherwise"),
        ("{{ states('sensor.a') | float(0, 1) }}", "float(…)"),
        (
            "{{ states('sensor.a') | round(1, 'floor', 0, 1) }}",
            "round(…)",
        ),
        // What a list is asked with stands in quotes.
        ("{{ ['a.b'] | map('upside_down') | list }}", "upside_down"),
        ("{{ ['a.b'] | select('burns') | list }}", "burns"),
        (
            "{{ [{'a': 1}] | rejectattr('a', 'burns') | list }}",
            "burns",
        ),
        ("{{ ['a.b'] | map(5) | list }}", "map(…)"),
        // Only the engine has these.
        ("{{ 'a,b' | split(',') | list }}", "split"),
        ("{{ 5 is int }}", "int"),
        // Behind a loop nothing of it is left.
        (
            "{% for i in [1] %}{% set last = i %}{% endfor %}{{ last }}",
            "last",
        ),
        ("{% include 'x' %}", "include"),
        ("{%- import 'x' as y -%}", "import"),
        ("{%- filter nope -%}a{%- endfilter -%}", "nope"),
        ("{{- states('sensor.a')|nope -}}", "nope"),
    ] {
        assert_eq!(tell(template), unknown(name), "{template}");
    }
    assert_eq!(
        tell("{{ is_stat('light.a', 'on') }}"),
        format!("{}; did you mean `is_state`?", unknown("is_stat"))
    );
    assert_eq!(
        tell("{{ ['light.a'] | select('is_stat', 'on') | list }}"),
        format!("{}; did you mean `is_state`?", unknown("is_stat"))
    );
    for broken in ["{{ states('light.a' }}", "{{ }}", "{% if %}", "{{ 'a }}"] {
        assert_eq!(
            tell(broken),
            "line 7, rule \"A\": the template has a mistake in it; check its brackets, quotes \
             and commas",
            "{broken}"
        );
    }
}

/// A state is a text, and a text is never above, below or equal to a number.
/// It is the slip that is made most, so it has words of its own.
#[test]
fn a_text_that_is_compared_with_a_number() {
    let tell = |template: &str| {
        told_of_condition(&format!(
            "condition: template\nvalue_template: \"{template}\""
        ))
    };
    for (template, text) in [
        ("{{ states('sensor.a') > 65 }}", "states('sensor.a')"),
        ("{{ 65 <= states('sensor.a') }}", "states('sensor.a')"),
        ("{{ states('sensor.a') == 65 }}", "states('sensor.a')"),
        (
            "{% if not states('sensor.a') < -2.5 %}true{% endif %}",
            "states('sensor.a')",
        ),
        (
            "{{ 1 < states('sensor.a')|float(0) and (states('sensor.b') > 1) }}",
            "states('sensor.b')",
        ),
        (
            "{{ states('sensor.a') > states('sensor.b') | float(0) }}",
            "states('sensor.a')",
        ),
        (
            "{{ states('sensor.a') | default(0) > 5 }}",
            "states('sensor.a') | default(0)",
        ),
        ("{% set t = states('sensor.a') %}{{ t > 20 }}", "t"),
        (
            "{% set t = states('sensor.a') -%}{% set u = 5 %}{{ u + 1 != t }}",
            "t",
        ),
        ("{{ '5' > 3 }}", "'5'"),
    ] {
        assert_eq!(
            tell(template),
            format!(
                "line 7, rule \"A\": `{text}` is a text, also when it looks like a number; put \
                 `| float(0)` behind it to compare it with a number"
            ),
            "{template}"
        );
    }
    // Nobody knows before the template runs, or it is right.
    for template in [
        "{{ state_attr('climate.a', 'b') > 20 }}",
        "{{ states('sensor.a') > '20' }}",
        "{{ states('sensor.a') | float(none) == 5 }}",
        "{% set t = 5 %}{% if 1 > 0 %}{% set t = states('sensor.a') %}{% endif %}{{ t > 20 }}",
        "{% set t = states('sensor.a') | float(0) %}{{ t > 20 }}",
        "{{ 5 in [states('sensor.a')] }}",
        "{% for t in [states('sensor.a')] %}{{ t > 20 }}{% endfor %}",
        "{% set t = states('sensor.a') %}{% for t in [1, 2] %}{{ t > 1 }}{% endfor %}",
        "{% set t = states('sensor.a') %}{% with t = 2 %}{{ t > 1 }}{% endwith %}",
        "{% set t = states('sensor.a') %}{% macro f(t) %}{{ t > 1 }}{% endmacro %}{{ f(2) }}",
        "{{ -5 | string < '07:15' }}",
        "{{ 2 * 'ab' == 'abab' }}",
    ] {
        assert_eq!(tell(template), "1 rules", "{template}");
    }
}

/// The engine reads a template level by level, and each link of a chain is a
/// level of its own. A template that is too long is told, whatever it is made
/// of.
#[test]
fn a_template_that_is_too_long() {
    let tell = |template: &str| {
        told_of_condition(&format!(
            "condition: template\nvalue_template: \"{template}\""
        ))
    };
    let too_long = "line 7, rule \"A\": this template is too long; make it shorter, or several \
                    conditions of it";
    let is_on = "is_state('light.a', 'on')";
    let some = vec![is_on; 60].join(" and ");
    assert_eq!(tell(&format!("{{{{ {some} }}}}")), "1 rules");
    for (template, times) in [
        ("{{ 1 @ }}", "+1"),
        ("{{ 1 @ }}", " and 1"),
        ("{{ 1 @ }}", "|abs"),
        ("{{ @ 1 }}", "not "),
        ("{{ @ 1 }}", "- "),
        ("{{ 1@ }}", ".a"),
        ("{{ a@ }}", "[0]"),
        ("{{ 1 @ }}", " if 1 else 1"),
        ("{% if 0 %}@{% endif %}", "{% elif 0 %}a"),
        ("{{ 1 @ }}", "%}+1"),
        ("{# #}{{ 'it\\\\'s' @ }}", "~1"),
        ("{% raw %}{{{% endraw %}{{ 1 @ }}", "+1"),
        ("{% filter abs @ %}{% endfilter %}", "|abs"),
    ] {
        let template = template.replace('@', &times.repeat(20_000));
        assert_eq!(tell(&template), too_long, "{times}");
    }
    let calls = |n: usize| format!("{{{{ {}1{} }}}}", "states(".repeat(n), ")".repeat(n));
    assert_eq!(tell(&calls(16)), "1 rules");
    for n in [17, 100, 10_000] {
        assert_eq!(tell(&calls(n)), too_long, "{n}");
    }
    // Every operator is a level for the engine as well.
    let nested = |n: usize| {
        let inside = (0..n).fold("1".to_owned(), |inside, _| {
            format!("(1 < 1 + 1 * 1 ** -{inside})")
        });
        format!("{{{{ {inside} }}}}")
    };
    assert_eq!(tell(&nested(10)), "1 rules");
    assert_eq!(tell(&nested(11)), too_long);
}

/// Fields that Home Assistant has and that change nothing here are taken, and
/// a note says so. The list is complete.
#[test]
fn fields_without_an_effect_are_noted() -> TestResult {
    let file = read(
        r#"
- alias: A
  mode: single
  max: 4
  max_exceeded: silent
  trace: { stored_traces: 3 }
  hide_entity: true
  triggers:
    - trigger: state
      id: motion
      alias: Someone moves
      entity_id: light.a
  conditions:
    - condition: state
      alias: It is dark
      entity_id: light.a
      state: "off"
  actions:
    - alias: Light
      action: light.turn_on
      metadata: {}
    - alias: Pause
      delay: 4
      continue_on_error: false
    - choose:
        - alias: Never
          conditions: []
          sequence:
            - alias: Group
              metadata: {}
              sequence: []
    - wait_for_trigger:
        trigger: state
        entity_id: light.a
      continue_on_timeout: true
"#,
    )?;
    let notes: Vec<String> = file.notes.iter().map(ToString::to_string).collect();
    assert_eq!(
        notes,
        [
            "`hide_entity` of a rule has no effect here (line 7)",
            "`max` of a rule has no effect here (line 4)",
            "`trace` of a rule has no effect here (line 6)",
            "`alias` of a condition has no effect here (line 15)",
            "`alias` of a step has no effect here (lines 19, 22, 29)",
            "`continue_on_timeout` of a step has no effect here (line 35)",
            "`metadata` of a step has no effect here (lines 21, 30)",
            "`alias` of an option has no effect here (line 26)",
        ]
    );
    Ok(())
}

/// A text has an end, a depth and, with everything it repeats written out, a
/// size.
#[test]
fn a_text_that_is_too_much() {
    let long = "# x\n".repeat(MAX_BYTES / 4 + 1);
    assert_eq!(
        told(&long),
        "line 1: this is too much text; up to 1048576 bytes are read"
    );
    let deep = format!("- {}{}\n", "[".repeat(100), "]".repeat(100));
    let nested = "- ".repeat(100);
    let steps = format!(
        "- triggers:\n    - trigger: state\n      entity_id: light.a\n  actions:\n{}",
        "    - condition: state\n      entity_id: light.a\n      state: \"on\"\n".repeat(100)
    );
    // Conditions one after the other are not inside one another.
    assert_eq!(told(&steps), "1 rules");
    for text in [deep, nested] {
        let told = told(&text);
        assert!(
            told.contains("too many blocks stand inside one another here; up to 64 are read"),
            "{told}"
        );
    }
    // Ten times ten times ten … of the same.
    let mut wide = vec!["- &a0 [x, x, x, x, x, x, x, x, x, x]\n".to_owned()];
    for n in 1..12 {
        let repeated = format!("*a{}, ", n - 1).repeat(10);
        wide.push(format!("- &a{n} [{repeated}]\n"));
    }
    let wide = wide.concat();
    let one_large = format!(
        "- &a \"{}\"\n{}",
        "x".repeat(500_000),
        "- *a\n".repeat(50_000)
    );
    // Every pair of states is a trigger of its own.
    let states: Vec<String> = (0..2_000).map(|n| format!("s{n}")).collect();
    let states = states.join(", ");
    let pairs = format!(
        "- triggers:\n    - trigger: state\n      entity_id: light.a\n      from: [{states}]\n      \
         to: [{states}]\n  actions:\n    - action: light.turn_on\n"
    );
    for text in [wide, one_large, pairs] {
        let told = told(&text);
        assert!(
            told.contains("with everything it repeats written out, this is too much to read"),
            "{}",
            told.chars().take(300).collect::<String>()
        );
    }
}

/// The Portal says these sentences in its own languages: it gets the parts.
#[test]
fn kinds_can_be_told_apart_without_the_sentence() {
    for (text, kind) in [
        ("- alias: 'A\n", ProblemKind::Unreadable(Unreadable::Quote)),
        (
            "- alias: A\n  use_blueprint: {}\n",
            ProblemKind::NotYet(NotYet::Blueprint),
        ),
        (
            "- alias: A\n  mode: 5\n",
            ProblemKind::WrongWord {
                field: "mode",
                word: "5".into(),
                words: &["single", "restart", "queued", "parallel"],
                nearest: None,
            },
        ),
    ] {
        let problems = from_text(text).err().unwrap_or_default();
        assert!(
            problems.iter().any(|problem| problem.kind == kind),
            "{problems:?}"
        );
    }
}

/// A trigger asks some things once, when the rule begins to look: nothing has
/// started it then.
#[test]
fn what_is_asked_before_anything_happens() {
    let rule = |more: &str| {
        format!(
            "- alias: A\n  trigger_variables:\n    {more}\n  triggers:\n    - trigger: event\n      \
             event_type: go\n  actions:\n    - delay: 1\n"
        )
    };
    assert_eq!(told(&rule("a: \"{{ 1 + 1 }}\"")), "1 rules");
    let line = |line: u8, name: &str| {
        format!(
            "line {line}, rule \"A\": this template is asked once, when your home begins to follow \
             the rule, and cannot use `{name}`"
        )
    };
    assert_eq!(told(&rule("a: \"{{ trigger.id }}\"")), line(3, "trigger"));
    assert_eq!(
        told(&rule("a: \"{{ states('light.a') }}\"")),
        line(3, "states")
    );
    assert_eq!(
        told_of_trigger("trigger: event\nevent_type: \"{{ trigger.id }}\""),
        line(5, "trigger")
    );
    // A step that waits knows what has started the rule.
    assert_eq!(
        told_of_step(
            "wait_for_trigger:\n  trigger: event\n  event_type: \"{{ trigger.id }}_done\""
        ),
        "1 rules"
    );
}

/// What Home Assistant refuses since release 2026.12, and what it does not take
/// any more and a home here does.
#[test]
fn since_release_2026_12() {
    let since = "`for` does not go together with a state that another entity says; leave out `for`, \
                 or write the state itself";
    let since = format!("line 9, rule \"A\": {since}");
    check(
        &[
            (
                "condition: state\nentity_id: climate.a\nattribute: hvac_action\nstate: idle\nfor: 5",
                "line 10, rule \"A\": `attribute` and `for` do not go together; keep one of the two",
            ),
            (
                "condition: state\nentity_id: light.a\nstate: input_text.a\nfor: 5",
                &since,
            ),
            (
                "condition: state\nentity_id: light.a\nstate: input.a\nfor: 5",
                "1 rules",
            ),
        ],
        told_of_condition,
    );
    check(
        &[(
            "stop: a\nerror: true\nresponse_variable: b",
            "line 8, rule \"A\": `error` and `response_variable` do not go together; keep one of \
             the two",
        )],
        told_of_step,
    );
    let older = [
        "battery.low",
        "battery.not_low",
        "lawn_mower.docked",
        "schedule.turned_off",
        "update.update_became_available",
        "vacuum.docked",
    ];
    for name in older {
        let text = format!("trigger: {name}\ntarget: {{ entity_id: light.a }}");
        assert_eq!(told_of_trigger(&text), "1 rules", "{name}");
    }
}
