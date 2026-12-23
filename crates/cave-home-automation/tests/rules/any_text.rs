// SPDX-License-Identifier: Apache-2.0
//! What holds for any text at all: it ends in rules or in problems, never in
//! a panic, and nothing a person wrote is left out without a word.

use cave_home_automation::automation::Trigger;
use cave_home_automation::rules::from_text;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;
use serde_json::{Value, json};
use tokio::runtime::Builder;

use crate::forms::{further_in, read};
use crate::support::{Home, TestResult, rule};

/// A file with nearly everything a rule can have.
const WHOLE: &str = r#"
- id: whole
  alias: "Everything"
  description: Nearly everything a rule can have
  mode: single
  max_exceeded: silent
  initial_state: true
  triggers:
    - trigger: state
      entity_id: [light.a, light.b]
      from: "off"
      to: "on"
      for: "00:00:30"
    - trigger: numeric_state
      entity_id: sensor.a
      above: 5
      below: 10.5
      for:
        seconds: 9
    - trigger: event
      event_type: ring
      event_data: { button: 1 }
    - trigger: template
      value_template: "{{ is_state('light.a', 'on') }}"
      for: 5
      enabled: true
    - trigger: time
      at: ["06:20", "18:45"]
      weekday: [mon, sun]
    - trigger: time_pattern
      hours: "/2"
      minutes: 5
      seconds: "*"
  conditions:
    - condition: state
      entity_id: light.a
      match: any
      state: [idle, "on"]
      for:
        minutes: 3
    - condition: time
      after: "21:50"
      before: "05:30"
      weekday: fri
    - condition: not
      conditions:
        - condition: numeric_state
          entity_id: sensor.a
          above: 5
    - or:
        - "{{ is_state('light.a', 'on') }}"
  actions:
    - action: light.turn_on
      target:
        entity_id: light.a
      data:
        brightness: 35
    - delay:
        minutes: 12
    - condition: state
      entity_id: light.a
      state: "on"
    - if:
        - condition: template
          value_template: "{{ is_state('light.a', 'on') }}"
      then:
        - action: light.turn_off
      else:
        - delay: 9
    - choose:
        - conditions:
            - condition: state
              entity_id: light.a
              state: "on"
          sequence:
            - action: light.turn_off
      default:
        - repeat:
            count: 3
            sequence:
              - action: light.toggle
    - wait_for_trigger:
        - trigger: event
          event_type: ring
      timeout: "00:02:30"
      continue_on_timeout: false
    - sequence:
        - action: light.toggle
"#;

/// What holds for the answer to every text.
fn has_an_answer(text: &str) -> Result<(), TestCaseError> {
    match from_text(text) {
        Ok(file) => {
            for rule in &file.rules {
                prop_assert!(!rule.config.id.is_empty());
            }
        }
        Err(problems) => {
            prop_assert!(!problems.is_empty(), "no rules and no reason");
            let lines = text.matches(['\n', '\r']).count() + 1;
            let mut last = 0;
            for problem in &problems {
                prop_assert!(
                    (1..=lines).contains(&problem.line),
                    "line {} of {lines}",
                    problem.line
                );
                prop_assert!(problem.line >= last, "the lines are in order");
                last = problem.line;
                prop_assert!(problem.to_string().chars().count() < 600, "{problem}");
            }
        }
    }
    Ok(())
}

/// Pieces a YAML text is made of, and pieces that do not fit.
const PIECES: &[&str] = &[
    "- ",
    "alias: ",
    "triggers:",
    "actions:",
    "conditions:",
    "trigger: state",
    "trigger: time",
    "trigger: time_pattern",
    "condition: time",
    "at: ",
    "after: ",
    "weekday: ",
    "minutes: ",
    "for: ",
    "17:30",
    "mon",
    "/5",
    "entity_id: ",
    "light.a",
    "to: ",
    "on",
    "action: light.turn_on",
    "choose:",
    "sequence:",
    "if:",
    "then:",
    "delay: ",
    "5:00",
    "data:",
    "enabled: false",
    "\n",
    "\n  ",
    "\n    ",
    "\n      ",
    ": ",
    ", ",
    "[",
    "]",
    "{",
    "}",
    "{{ ",
    " }}",
    "{% ",
    "'",
    "\"",
    "|",
    ">",
    "&a ",
    "*a",
    "<<: *a",
    "!input ",
    "!!str ",
    "#",
    "~",
    "---\n",
    "...",
    "%",
    "@",
    "\t",
    "\r\n",
    "\u{feff}",
    "ş",
    "\u{85}",
    "? ",
    "-",
    " ",
    "\\",
    "\u{0}",
];

fn word() -> impl Strategy<Value = String> {
    "[a-z][a-z0-9_]{0,8}"
}

fn entity() -> impl Strategy<Value = String> {
    (word(), word()).prop_map(|(domain, name)| format!("{domain}.{name}"))
}

/// A state, and one way to write it.
fn state() -> impl Strategy<Value = (String, String)> {
    prop_oneof![
        Just(("on".to_owned(), "on".to_owned())),
        Just(("off".to_owned(), "\"off\"".to_owned())),
        (0_u32..5_000).prop_map(|n| (n.to_string(), n.to_string())),
        "s[a-z ]{0,8}[a-z]".prop_map(|s| (s.clone(), s)),
        "[ -~ğüşİ]{1,12}".prop_filter_map("a template", |s| {
            (!s.contains("{{") && !s.contains("{%") && !s.contains("{#"))
                .then(|| (s.clone(), format!("'{}'", s.replace('\'', "''"))))
        }),
    ]
}

/// A step in the form of the engine, and one way to write it.
fn step() -> impl Strategy<Value = (Value, String)> {
    let call = (entity(), entity(), any::<i64>(), any::<bool>()).prop_map(
        |(action, target, number, older)| {
            let (domain, service) = action.split_once('.').unwrap_or_default();
            let name = if older { "service" } else { "action" };
            (
                json!({"action": "service", "domain": domain, "service": service,
                       "data": {"entity_id": [target], "value": number}}),
                format!(
                    "{name}: {action}\ntarget:\n  entity_id: {target}\ndata:\n  value: {number}"
                ),
            )
        },
    );
    let delay = (0_u32..100, 0_u32..60, 0_u32..60, any::<bool>()).prop_map(|(h, m, s, map)| {
        let milliseconds = (u64::from(h) * 3600 + u64::from(m) * 60 + u64::from(s)) * 1000;
        (
            json!({"action": "delay", "milliseconds": milliseconds}),
            if map {
                format!("delay:\n  hours: {h}\n  minutes: {m}\n  seconds: {s}")
            } else {
                format!("delay: \"{h:02}:{m:02}:{s:02}\"")
            },
        )
    });
    prop_oneof![call, delay].prop_recursive(3, 12, 3, |inner| {
        (vec(inner, 1..3), 0_u32..9, entity(), state(), any::<bool>()).prop_map(
            |(steps, count, entity_id, (state, written), repeat)| {
                let (engine, texts): (Vec<Value>, Vec<String>) = steps.into_iter().unzip();
                let list = further_in(&as_list(&texts), 4);
                if repeat {
                    (
                        json!({"action": "repeat", "count": count, "sequence": engine}),
                        format!("repeat:\n  count: {count}\n  sequence:\n{list}"),
                    )
                } else {
                    (
                        json!({"action": "if", "then": engine, "otherwise": [], "if":
                            {"condition": "state", "entity_id": entity_id, "state": state}}),
                        format!(
                            "if:\n  condition: state\n  entity_id: {entity_id}\n  state: \
                             {written}\nthen:\n{list}"
                        ),
                    )
                }
            },
        )
    })
}

/// `texts` as the items of a list.
fn as_list(texts: &[String]) -> String {
    let items: Vec<String> = texts
        .iter()
        .map(|text| format!("- {}\n", text.replace('\n', "\n  ")))
        .collect();
    items.concat()
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn any_text_has_an_answer(text in "\\PC{0,200}") {
        has_an_answer(&text)?;
    }

    #[test]
    fn any_bytes_that_are_text_have_an_answer(text in any::<String>()) {
        has_an_answer(&text)?;
    }

    #[test]
    fn any_pieces_of_a_file_have_an_answer(pieces in vec(select(PIECES), 0..60)) {
        has_an_answer(&pieces.concat())?;
    }

    /// A file somebody is in the middle of changing.
    #[test]
    fn a_file_with_a_change_has_an_answer(
        at in 0..WHOLE.len(),
        take in 0_usize..30,
        put in vec(select(PIECES), 0..4),
    ) {
        let end = (at + take).min(WHOLE.len());
        if let (Some(before), Some(after)) = (WHOLE.get(..at), WHOLE.get(end..)) {
            has_an_answer(&format!("{before}{}{after}", put.concat()))?;
        }
    }

    #[test]
    fn a_state_arrives_as_it_was_meant(
        entity_id in entity(),
        (from, from_written) in state(),
        (to, to_written) in state(),
    ) {
        let text = format!(
            "- triggers:\n    - trigger: state\n      entity_id: {entity_id}\n      from: \
             {from_written}\n      to: {to_written}\n  actions: [action: light.toggle]\n"
        );
        let file = read(&text).map_err(TestCaseError::fail)?;
        let triggers: Vec<Value> = file.rules.iter()
            .flat_map(|rule| &rule.config.triggers)
            .filter_map(|trigger| serde_json::to_value(trigger).ok())
            .collect();
        prop_assert_eq!(
            triggers,
            [json!({"platform": "state", "entity_id": entity_id, "from": from, "to": to})]
        );
    }

    #[test]
    fn steps_arrive_as_they_were_written(steps in vec(step(), 1..5)) {
        let (engine, texts): (Vec<Value>, Vec<String>) = steps.into_iter().unzip();
        let text = format!(
            "- triggers:\n    - trigger: event\n      event_type: go\n  actions:\n{}",
            further_in(&as_list(&texts), 4)
        );
        let file = read(&text).map_err(TestCaseError::fail)?;
        let actions: Vec<Value> = file.rules.iter()
            .flat_map(|rule| &rule.config.actions)
            .filter_map(|action| serde_json::to_value(action).ok())
            .collect();
        prop_assert_eq!(actions, engine, "{}", text);
    }

    /// The engine can use every time that is taken, and no other.
    #[test]
    fn a_time_that_is_taken_is_a_time(at in "[0-9]{0,2}:?[0-9]{0,2}(:[0-9]{1,2}){0,2}") {
        let text = with_trigger(&format!("trigger: time, at: '{at}'"));
        let known = Trigger::Time { at: at.clone() };
        prop_assert_eq!(from_text(&text).is_ok(), can_be_used(known)?, "{}", at);
    }

    /// The same for a pattern. The engine takes the `*/5` of cron as well.
    #[test]
    fn a_pattern_that_is_taken_is_a_pattern(
        unit in select(&["hours", "minutes", "seconds"][..]),
        pattern in "\\*|/?[0-9]{0,3}|\\*/[0-9]{1,2}",
    ) {
        let text = with_trigger(&format!("trigger: time_pattern, {unit}: '{pattern}'"));
        let only = |name| (name == unit).then(|| pattern.clone());
        let known = Trigger::TimePattern {
            hours: only("hours"),
            minutes: only("minutes"),
            seconds: only("seconds"),
        };
        let expected = can_be_used(known)? && !pattern.starts_with("*/");
        prop_assert_eq!(from_text(&text).is_ok(), expected, "{}: {}", unit, pattern);
    }
}

/// A rule whose trigger has these fields.
fn with_trigger(fields: &str) -> String {
    format!("- triggers: [{{ {fields} }}]\n  actions: [{{ action: light.toggle }}]\n")
}

/// Whether the engine takes a rule with `trigger`.
fn can_be_used(trigger: Trigger) -> Result<bool, TestCaseError> {
    let fail = |error: &dyn std::fmt::Display| TestCaseError::fail(error.to_string());
    let runtime = Builder::new_current_thread()
        .enable_time()
        .build()
        .map_err(|error| fail(&error))?;
    let _entered = runtime.enter();
    let home = Home::with(&[]).map_err(|error| fail(&error))?;
    let handle = home
        .engine
        .register(rule("rule", vec![trigger], vec![], vec![]));
    Ok(handle.is_ok())
}

/// A slip in the name of a field is never taken without a word: every letter
/// of every field of [`WHOLE`] is left out once.
#[test]
fn a_misspelt_field_is_never_left_out_silently() -> TestResult {
    read(WHOLE)?;
    let mut tried = 0;
    for (number, line) in WHOLE.lines().enumerate() {
        let name_starts = line.len() - line.trim_start_matches([' ', '-']).len();
        let Some(name) = line[name_starts..].split(':').next() else {
            continue;
        };
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
            continue;
        }
        // What `data` holds is the business of the action.
        if name == "brightness" {
            continue;
        }
        for letter in 0..name.len() {
            let mut slip = name.to_owned();
            slip.remove(letter);
            // `triggers` without its last letter is its older name.
            if name_starts == 2 && ["trigger", "condition", "action"].contains(&slip.as_str()) {
                continue;
            }
            let lines: Vec<String> = WHOLE
                .lines()
                .enumerate()
                .map(|(n, text)| {
                    if n == number {
                        text.replacen(name, &slip, 1)
                    } else {
                        text.to_owned()
                    }
                })
                .collect();
            tried += 1;
            let Err(problems) = from_text(&lines.join("\n")) else {
                return Err(format!("line {}: `{slip}` was taken", number + 1).into());
            };
            assert!(
                problems.iter().any(|problem| problem.line == number + 1),
                "`{slip}` in line {}: {problems:?}",
                number + 1
            );
        }
    }
    assert!(tried > 300, "{tried}");
    Ok(())
}
