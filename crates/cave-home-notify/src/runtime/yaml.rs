// SPDX-License-Identifier: Apache-2.0
//! A YAML text as a tree that knows the line of everything in it.

use super::settings::Problem;
use granit_parser::{Event, Parser};

/// How many lists and blocks can stand inside one another. The deepest there
/// is takes five.
const DEEPEST: usize = 16;

/// A value, and the line it stands in, counted from 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub line: usize,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Text(String),
    /// Nothing behind the colon or the dash.
    Nothing,
    List(Vec<Node>),
    Fields(Vec<(String, usize, Node)>),
}

/// A list or a block that has not come to its end.
enum Open {
    List(usize, Vec<Node>),
    Fields {
        line: usize,
        done: Vec<(String, usize, Node)>,
        name: Option<(String, usize)>,
    },
}

/// What `text` says, `None` if it is empty.
///
/// # Errors
/// The first thing in it that cannot be read.
pub fn read(text: &str) -> Result<Option<Node>, Problem> {
    let mut open: Vec<Open> = Vec::new();
    let mut root = None;
    for event in Parser::new_from_str(text) {
        let (event, span) = event.map_err(|error| {
            Problem::new(
                error.marker().line(),
                "this cannot be read as YAML — look at the quotes, the brackets, and how far \
                 this line and the one above are moved in",
            )
        })?;
        let line = span.start.line();
        let node = match event {
            Event::Scalar { value, style, .. } => {
                let is_plain = matches!(style, granit_parser::ScalarStyle::Plain { .. });
                let value = if is_plain && matches!(&*value, "" | "~" | "null") {
                    Value::Nothing
                } else {
                    Value::Text(value.into_owned())
                };
                Node { line, value }
            }
            Event::SequenceStart { .. } | Event::MappingStart { .. } if open.len() == DEEPEST => {
                return Err(Problem::new(line, "there are too many levels here"));
            }
            Event::SequenceStart { .. } => {
                open.push(Open::List(line, Vec::new()));
                continue;
            }
            Event::MappingStart { .. } => {
                open.push(Open::Fields {
                    line,
                    done: Vec::new(),
                    name: None,
                });
                continue;
            }
            Event::SequenceEnd { .. } | Event::MappingEnd { .. } => match open.pop() {
                Some(Open::List(line, items)) => Node {
                    line,
                    value: Value::List(items),
                },
                Some(Open::Fields { line, done, .. }) => Node {
                    line,
                    value: Value::Fields(done),
                },
                None => continue,
            },
            Event::Alias { .. } => {
                return Err(Problem::new(
                    line,
                    "`*` cannot stand here — write out what is meant, or put it in quotes",
                ));
            }
            Event::DocumentStart { .. } if root.is_some() => {
                return Err(Problem::new(line, "a second text begins here"));
            }
            _ => continue,
        };
        match open.last_mut() {
            None => root = Some(node),
            Some(Open::List(_, items)) => items.push(node),
            Some(Open::Fields { done, name, .. }) => match name.take() {
                Some((name, line)) => done.push((name, line, node)),
                None => *name = Some(new_name(node, done)?),
            },
        }
    }
    Ok(root.filter(|node| node.value != Value::Nothing))
}

/// The name of a field that `done` does not have yet.
fn new_name(node: Node, done: &[(String, usize, Node)]) -> Result<(String, usize), Problem> {
    let Value::Text(name) = node.value else {
        return Err(Problem::new(node.line, "there is no name before the colon"));
    };
    match done.iter().find(|(other, ..)| *other == name) {
        None => Ok((name, node.line)),
        Some((_, first, _)) => Err(Problem::new(
            node.line,
            format!("`{name}` stands in line {first} already"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Problem>;

    fn text(line: usize, text: &str) -> Node {
        Node {
            line,
            value: Value::Text(text.to_owned()),
        }
    }

    #[test]
    fn everything_has_a_line() -> TestResult {
        let read = read("# a home\na: 1\nb:\n  - 'x'\n  - c: ~\n")?;
        let c = Node {
            line: 5,
            value: Value::Fields(vec![(
                "c".to_owned(),
                5,
                Node {
                    line: 5,
                    value: Value::Nothing,
                },
            )]),
        };
        let list = Node {
            line: 4,
            value: Value::List(vec![text(4, "x"), c]),
        };
        let fields = vec![("a".to_owned(), 2, text(2, "1")), ("b".to_owned(), 3, list)];
        assert_eq!(read.map(|node| node.value), Some(Value::Fields(fields)));
        Ok(())
    }

    #[test]
    fn an_empty_text_is_nothing() -> TestResult {
        for text in ["", "# only a remark\n", "~", "---\n"] {
            assert_eq!(read(text)?, None, "{text}");
        }
        Ok(())
    }

    #[test]
    fn what_cannot_be_read_has_a_line() {
        let wrong = [
            ("a: 1\nb: [1, 2\nc: 3\n", 2..=4),
            ("a: 1\na: 2\n", 2..=2),
            ("a: 1\n? [1]\n: 2\n", 2..=2),
            ("a: &x 1\nb: *x\n", 2..=2),
            ("a: 1\n---\nb: 1\n", 2..=2),
        ];
        for (text, lines) in wrong {
            let line = read(text).err().map_or(0, |problem| problem.line);
            assert!(lines.contains(&line), "{text}: {line}");
        }
        let deep = "[".repeat(100_000);
        assert!(read(&deep).is_err());
    }
}
