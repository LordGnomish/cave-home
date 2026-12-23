// SPDX-License-Identifier: Apache-2.0
//! The text as a tree of values that know their line.

use super::cut;
use super::problem::{ProblemKind, Unreadable};
use granit_parser::{ErrorKind, Event, Parser, ScanError};

/// How many blocks can stand inside one another. A `knx.yaml` has five.
const MAX_DEPTH: usize = 16;

/// A value and the line it starts in.
#[derive(Debug, Clone)]
pub struct Node {
    pub line: usize,
    pub value: Value,
}

#[derive(Debug, Clone)]
pub enum Value {
    Text(String),
    /// Nothing behind the colon, or `null`, or `~`.
    Nothing,
    List(Vec<Node>),
    Fields(Vec<Field>),
}

#[derive(Debug, Clone)]
pub struct Field {
    pub name: String,
    pub line: usize,
    pub value: Node,
}

type Broken = (usize, ProblemKind);

/// A list or a block of fields that is not complete.
struct Open {
    line: usize,
    content: Content,
}

enum Content {
    List(Vec<Node>),
    Fields {
        done: Vec<Field>,
        /// The name of the field whose value comes next.
        name: Option<(String, usize)>,
    },
}

/// Read `text`. An empty one is [`Value::Nothing`].
pub fn read(text: &str) -> Result<Node, Broken> {
    let mut open: Vec<Open> = Vec::new();
    let mut root = None;
    let options = granit_parser::options! { emit_unresolved_aliases: true };
    for event in Parser::new_from_str_with_options(text, options) {
        let (event, span) = event.map_err(|error| unreadable(text, &error))?;
        let line = span.start.line();
        let node = match event {
            Event::DocumentStart { .. } if root.is_some() => {
                return Err((line, ProblemKind::SecondText));
            }
            Event::Scalar {
                value,
                style,
                anchor_id,
                tag,
                ..
            } => {
                only_plain(line, anchor_id, tag.is_some())?;
                let is_nothing = matches!(style, granit_parser::ScalarStyle::Plain { .. })
                    && matches!(&*value, "" | "~" | "null" | "Null" | "NULL");
                let value = if is_nothing {
                    Value::Nothing
                } else {
                    Value::Text(value.into_owned())
                };
                Node { line, value }
            }
            Event::SequenceStart { anchor_id, tag, .. } => {
                only_plain(line, anchor_id, tag.is_some())?;
                begin(&mut open, line, Content::List(Vec::new()))?;
                continue;
            }
            Event::MappingStart { anchor_id, tag, .. } => {
                only_plain(line, anchor_id, tag.is_some())?;
                let done = Vec::new();
                begin(&mut open, line, Content::Fields { done, name: None })?;
                continue;
            }
            Event::SequenceEnd { .. } | Event::MappingEnd { .. } => {
                let Some(Open { line, content }) = open.pop() else {
                    continue;
                };
                let value = match content {
                    Content::List(items) => Value::List(items),
                    Content::Fields { done, .. } => Value::Fields(done),
                };
                Node { line, value }
            }
            Event::Alias { .. } | Event::UnresolvedAlias { .. } => {
                return Err((line, ProblemKind::Repeated));
            }
            _ => continue,
        };
        match open.last_mut() {
            Some(open) => place(&mut open.content, node)?,
            None => root = Some(node),
        }
    }
    Ok(root.unwrap_or(Node {
        line: 1,
        value: Value::Nothing,
    }))
}

/// Blocks that are repeated and other files are not possible here.
const fn only_plain(line: usize, mark: usize, has_tag: bool) -> Result<(), Broken> {
    if has_tag {
        Err((line, ProblemKind::Tag))
    } else if mark > 0 {
        Err((line, ProblemKind::Repeated))
    } else {
        Ok(())
    }
}

fn begin(open: &mut Vec<Open>, line: usize, content: Content) -> Result<(), Broken> {
    if open.len() == MAX_DEPTH {
        return Err((line, ProblemKind::TooDeep));
    }
    open.push(Open { line, content });
    Ok(())
}

/// Put `node` where it belongs, as the next item, name or value.
fn place(content: &mut Content, node: Node) -> Result<(), Broken> {
    let (done, name) = match content {
        Content::List(items) => {
            items.push(node);
            return Ok(());
        }
        Content::Fields { done, name } => (done, name),
    };
    if let Some((name, line)) = name.take() {
        done.push(Field {
            name,
            line,
            value: node,
        });
        return Ok(());
    }
    let Value::Text(text) = node.value else {
        return Err((node.line, ProblemKind::Unreadable(Unreadable::Other)));
    };
    if let Some(first) = done.iter().find(|field| field.name == text) {
        let kind = ProblemKind::FieldTwice {
            field: cut(&text),
            first_line: first.line,
        };
        return Err((node.line, kind));
    }
    *name = Some((text, node.line));
    Ok(())
}

/// Why the text cannot be read, for a person.
fn unreadable(text: &str, error: &ScanError) -> Broken {
    let line = error.marker().line();
    // The parser means the place where the text before a tab began.
    let tab = text
        .lines()
        .enumerate()
        .skip(line.saturating_sub(1))
        .find(|(_, line)| {
            let start = line.len() - line.trim_start().len();
            line[..start].contains('\t')
        });
    let why = match error.kind() {
        ErrorKind::RecursionLimitExceeded => return (line, ProblemKind::TooDeep),
        ErrorKind::TabNotAllowed
        | ErrorKind::TabInBlockIndentation
        | ErrorKind::TabInIndentation
        | ErrorKind::TabAtBlockScalarStart
        | ErrorKind::TabInPlainScalar => {
            let line = tab.map_or(line, |(index, _)| index + 1);
            return (line, ProblemKind::Unreadable(Unreadable::Tab));
        }
        ErrorKind::UnclosedQuotedScalar
        | ErrorKind::DocumentIndicatorInQuotedScalar
        | ErrorKind::InvalidTrailingDoubleQuotedScalar
        | ErrorKind::InvalidTrailingSingleQuotedScalar => Unreadable::Quote,
        ErrorKind::UnclosedFlowCollection { .. }
        | ErrorKind::UnexpectedEofFlowSequence
        | ErrorKind::UnexpectedEofFlowMapping
        | ErrorKind::UnexpectedEofImplicitFlowMapping
        | ErrorKind::MismatchedFlowCollectionEnd { .. }
        | ErrorKind::MisplacedFlowCollectionEnd => Unreadable::Bracket,
        ErrorKind::MappingValueNotAllowed
        | ErrorKind::InvalidColonPlacement
        | ErrorKind::SimpleKeyExpected
        | ErrorKind::InvalidSimpleKey
        | ErrorKind::InvalidIndentation
        | ErrorKind::ExpectedBlockSequenceEntry
        | ErrorKind::ExpectedBlockMappingKey
        | ErrorKind::BlockSequenceEntryNotAllowed => Unreadable::Indentation,
        _ => Unreadable::Other,
    };
    (line, ProblemKind::Unreadable(why))
}
