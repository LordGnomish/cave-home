// SPDX-License-Identifier: Apache-2.0
//! The steps of a script, read by those who read the steps of rules.
//!
//! [`cave_home_automation::rules`] reads the text of an `automations.yaml`, and
//! what stands in a script is the same as what stands in a rule. So the steps
//! are written into a rule, every value in the line it has in the file, and
//! what that reader says about it is said with the right line. A step that a
//! rule can do and a script cannot yet is told as well.

use crate::problem::Findings;
use crate::reader::tagged;
use crate::yaml::{Field, Node, Value};
use cave_home_automation::automation::{Action, AutomationConfig};
use cave_home_automation::rules;
use serde_json::json;

/// The steps in `node`. What is wrong with them is told.
pub fn read(node: &Node, found: &mut Findings) -> Option<Vec<Action>> {
    // A rule has to do something, and a script does not.
    if matches!(&node.value, Value::Nothing) || node.value == Value::List(Vec::new()) {
        return Some(Vec::new());
    }
    let before = found.problems.len();
    let config = rule_with(node, found)?;
    let Some(plan) = &config.plan else {
        return Some(config.actions);
    };
    let steps = plan.whole_steps();
    if steps.is_none() {
        // The one that says more is told, or the place where they begin.
        if let Value::List(items) = &node.value {
            for item in items {
                let of_one = rule_with(item, found).and_then(|config| config.plan);
                if of_one.is_some_and(|plan| plan.whole_steps().is_none()) {
                    found.tell(item.line, MORE);
                }
            }
        }
        if found.problems.len() == before {
            found.tell(node.line, MORE);
        }
    }
    steps
}

/// Said of a step that a rule can do and a script cannot.
const MORE: &str = "a rule in `automations.yaml` can do this step, and a script cannot yet";

/// A rule with the steps in `node`. What is wrong with them is told.
fn rule_with(node: &Node, found: &mut Findings) -> Option<AutomationConfig> {
    let before = found.problems.len();
    let mut rule = Rule {
        text: String::new(),
        line: 1,
    };
    rule.write(r#"[{"alias": "a", "triggers": {"trigger": "event", "event_type": "a"}, "#);
    rule.write(r#""actions": "#);
    rule.value(node, found);
    rule.write("}]\n");
    if found.problems.len() > before {
        return None;
    }
    match rules::from_text(&rule.text) {
        Ok(read) => read.rules.into_iter().next().map(|rule| rule.config),
        Err(problems) => {
            for problem in problems {
                found.tell(problem.line.max(node.line), problem.kind.to_string());
            }
            None
        }
    }
}

/// The text of a rule, as far as it is written.
struct Rule {
    text: String,
    /// The line it is in.
    line: usize,
}

impl Rule {
    fn write(&mut self, text: &str) {
        self.text.push_str(text);
    }

    /// Go on in `line`, unless that is behind us: what `*name` repeats stands
    /// where it is repeated.
    fn go_to(&mut self, line: usize) {
        while self.line < line {
            self.text.push('\n');
            self.line += 1;
        }
    }

    fn quoted(&mut self, text: &str) {
        self.write(&json!(text).to_string());
    }

    fn value(&mut self, node: &Node, found: &mut Findings) {
        self.go_to(node.line);
        match &node.value {
            Value::Nothing => self.write("null"),
            Value::Text { text, plain: true } if is_plain(text) => self.write(text),
            Value::Text { text, .. } => self.quoted(text),
            Value::List(items) => {
                self.write("[");
                for item in items {
                    self.value(item, found);
                    self.write(", ");
                }
                self.write("]");
            }
            Value::Fields(fields) => {
                self.write("{");
                for Field { name, line, value } in fields {
                    self.go_to(*line);
                    self.quoted(name);
                    self.write(": ");
                    self.value(value, found);
                    self.write(", ");
                }
                self.write("}");
            }
            Value::Tagged { tag, .. } => found.tell(node.line, tagged(tag)),
        }
    }
}

/// Whether `text` means the same without quotes between brackets: a word, a
/// number or a time. Anything else is a text with quotes and without.
fn is_plain(text: &str) -> bool {
    let is_part = |c: char| c.is_ascii_alphanumeric() || "_.:+-".contains(c);
    let begins = text.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '.' || c == '+')
        || (text.starts_with('-') && text[1..].starts_with(|c: char| c.is_ascii_digit()));
    begins && text.chars().all(is_part) && !text.ends_with(':')
}

#[cfg(test)]
mod tests {
    use super::{is_plain, read};
    use crate::problem::Findings;
    use crate::yaml;

    fn told(text: &str) -> Result<Vec<(usize, String)>, String> {
        let node = yaml::read(text).map_err(|(line, why)| format!("{line}: {why}"))?;
        let mut found = Findings::new("scripts.yaml");
        read(&node.ok_or("nothing")?, &mut found);
        let problems = found.problems.into_iter();
        Ok(problems
            .map(|problem| (problem.line, problem.what))
            .collect())
    }

    #[test]
    fn a_problem_has_the_line_of_the_file() -> Result<(), String> {
        let text = "\n\n- action: light.turn_on\n  target:\n    entity_id: light.a\n- delay: 5:00\n\
                    # a remark\n- choose:\n    - conditions: \"{{ true }}\"\n      sequenc:\n        \
                    - delay: 5\n";
        let lines: Vec<usize> = told(text)?.into_iter().map(|(line, _)| line).collect();
        assert_eq!(lines, [6, 10]);
        assert!(told(text)?[1].1.contains("`sequence`"));
        // The items of a list have lines of their own.
        let text =
            "- action: light.turn_on\n  target:\n    entity_id:\n      - light.a\n      - lamp\n";
        let lines: Vec<usize> = told(text)?.into_iter().map(|(line, _)| line).collect();
        assert_eq!(lines, [5]);
        Ok(())
    }

    #[test]
    fn steps_of_every_form_are_read() -> Result<(), String> {
        for text in [
            "[]",
            "- {action: light.turn_on, target: {entity_id: [light.a, light.b]}, data: {brightness: 5}}",
            "- if:\n    - condition: state\n      entity_id: light.a\n      state: on\n  then:\n    \
             - delay: \"00:00:05\"\n",
            "- wait_for_trigger:\n    trigger: state\n    entity_id: light.a\n    to: \"on\"\n",
            "- delay: {seconds: 5}\n",
            "- action: notify.all\n  data:\n    message: 'Quotes \" and , brackets ] { : #'\n    \
             more: |\n      Two\n      lines\n",
            "- &step {delay: 5}\n- *step\n",
            "action: light.turn_on\n",
        ] {
            assert_eq!(told(text)?, [], "{text}");
        }
        Ok(())
    }

    /// A step that a script would do without its condition, or once instead of
    /// again and again, is told. Those that say all of it are not.
    #[test]
    fn a_step_that_says_more_than_a_script_does_is_told() -> Result<(), String> {
        let unlock = "- {action: lock.unlock, target: {entity_id: lock.a}}\n";
        for (step, is_told) in [
            (
                "- {condition: state, entity_id: lock.b, state: locked}\n",
                false,
            ),
            (
                "- {condition: numeric_state, entity_id: sensor.a, above: 5}\n",
                false,
            ),
            (
                "- condition: template\n  value_template: \"{{ true }}\"\n",
                false,
            ),
            ("- {repeat: {count: 2, sequence: [{delay: 1}]}}\n", false),
            (
                "- {condition: state, entity_id: lock.b, attribute: door, state: shut}\n",
                true,
            ),
            (
                "- {if: [{condition: state, entity_id: lock.b, attribute: door, state: shut}], then: [{delay: 1}]}\n",
                true,
            ),
            (
                "- choose: [{conditions: [{condition: trigger, id: a}], sequence: [{delay: 1}]}]\n",
                true,
            ),
            (
                "- {repeat: {while: [{condition: state, entity_id: lock.b, state: locked}], sequence: [{delay: 1}]}}\n",
                true,
            ),
            (
                "- {wait_for_trigger: [{trigger: state, entity_id: lock.b}], timeout: 5}\n",
                true,
            ),
            (
                "- {wait_for_trigger: [{trigger: state, entity_id: lock.b}], timeout: 5, continue_on_timeout: false}\n",
                false,
            ),
            (
                "- {wait_for_trigger: [{trigger: state, entity_id: [lock.b, lock.c]}]}\n",
                true,
            ),
            ("- {parallel: [{delay: 1}]}\n", true),
            ("- {stop: enough}\n", true),
            ("- {variables: {a: 1}}\n", true),
            ("- {delay: 1, enabled: \"{{ 1 > 2 }}\"}\n", true),
            ("- {action: light.turn_on, continue_on_error: true}\n", true),
            ("- sequence: [{delay: 1}, {stop: enough}]\n", true),
        ] {
            let text = format!("- delay: 1\n{step}{unlock}");
            let lines: Vec<usize> = told(&text)?.into_iter().map(|(line, _)| line).collect();
            assert_eq!(lines, if is_told { vec![2] } else { vec![] }, "{step}");
        }
        Ok(())
    }

    #[test]
    fn a_text_that_could_mean_something_else_gets_quotes() {
        for text in ["on", "5:00", "-1", "0.5", "light.turn_on", "mdi:lamp"] {
            assert!(is_plain(text), "{text}");
        }
        for text in ["", "-", "a,b", "a: b", "a:", "[a]", "a b", "*a", "ü", "-a"] {
            assert!(!is_plain(text), "{text}");
        }
    }
}
