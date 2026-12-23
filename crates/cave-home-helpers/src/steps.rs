// SPDX-License-Identifier: Apache-2.0
//! The steps of a script, read by those who read the steps of rules.
//!
//! [`cave_home_automation::rules`] reads the text of an `automations.yaml`, and
//! what stands in a script is the same as what stands in a rule. So the steps
//! are written into a rule, every value in the line it has in the file, and
//! what that reader says about it is said with the right line. Whatever it
//! learns to read, scripts can do as well.

use crate::problem::Findings;
use crate::reader::tagged;
use crate::yaml::{Field, Node, Value};
use cave_home_automation::automation::Action;
use cave_home_automation::rules;
use serde_json::json;

/// The steps in `node`. What is wrong with them is told.
pub fn read(node: &Node, found: &mut Findings) -> Option<Vec<Action>> {
    // A rule has to do something, and a script does not.
    if matches!(&node.value, Value::Nothing) || node.value == Value::List(Vec::new()) {
        return Some(Vec::new());
    }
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
        Ok(read) => read
            .rules
            .into_iter()
            .next()
            .map(|rule| rule.config.actions),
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
