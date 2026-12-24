// SPDX-License-Identifier: Apache-2.0
//! The text as a tree of values that know where they stand.
//!
//! The parser gives events; what is kept of them is what a rule needs: texts
//! with or without quotes, lists, fields, and the place of each. Nothing
//! here depends on the size of a text by itself: blocks inside one another
//! are counted against [`MAX_DEPTH`], and everything, with what `*name`
//! repeats written out, against [`MAX_SIZE`]. The tree is built without
//! recursion.

use std::collections::HashMap;
use std::ops::ControlFlow;

use granit_parser::{ErrorKind, Event, Marker, Parser, ScalarStyle, ScanError, Span, Tag};

use super::findings::{Findings, Place};
use super::problem::{NotYet, ProblemKind, Unreadable};
use super::values::has_invisible;
use super::{MAX_DEPTH, cut};

/// The largest tree: each value counts [`VALUE`] and the bytes of its text.
/// A text of a megabyte that repeats nothing is about two of these; the
/// limit is what `*name` can make of it.
const MAX_SIZE: usize = 8 * 1024 * 1024;

/// What a value counts beside its text.
const VALUE: usize = 16;

/// A value and where it stands.
#[derive(Debug, Clone)]
pub(super) struct Node {
    pub at: Place,
    pub value: Value,
    size: usize,
    depth: usize,
}

#[derive(Debug, Clone)]
pub(super) enum Value {
    /// `plain` is a text without quotes.
    Text {
        text: String,
        plain: bool,
    },
    /// Nothing behind the colon or the dash, or `null`, or `~`.
    Nothing,
    List(Vec<Node>),
    Fields(Vec<Field>),
    /// It cannot be used, and a problem says why already.
    Unusable,
}

#[derive(Debug, Clone)]
pub(super) struct Field {
    pub name: String,
    pub at: Place,
    pub value: Node,
}

/// What was read of a text.
pub(super) struct Document {
    /// `None` when there is nothing in it. When the text could not be read to
    /// its end, the items of the list that were complete by then.
    pub root: Option<Node>,
    /// Where each item of the list starts, the last one perhaps unfinished,
    /// and its `alias`.
    pub items: Vec<(Place, Option<String>)>,
}

/// A list or a block of fields that is not complete.
struct Open {
    at: Place,
    mark: usize,
    size: usize,
    depth: usize,
    content: Content,
}

enum Content {
    List(Vec<Node>),
    Fields {
        done: Vec<Field>,
        lines: HashMap<String, usize>,
        name: Option<Name>,
    },
}

/// The name of the field whose value comes next.
enum Name {
    Of(String, Place),
    /// The value is read and left out: the name cannot be used.
    Unusable,
}

struct Builder<'t, 'f> {
    text: &'t str,
    found: &'f mut Findings,
    open: Vec<Open>,
    /// The blocks that carry a mark (`&name`), as far as they are complete.
    marked: HashMap<usize, Node>,
    size: usize,
    root: Option<Node>,
    documents: usize,
    starts: Vec<Place>,
    /// How many blocks are open of a value that is left out.
    skipping: usize,
    /// Where the last text starts, and the line it ends in.
    last: Option<(Place, usize)>,
}

/// Reads `text`; what cannot be read goes to `found`.
pub(super) fn read(text: &str, found: &mut Findings) -> Document {
    let options = granit_parser::options! { emit_unresolved_aliases: true };
    let mut builder = Builder {
        text,
        found,
        open: Vec::new(),
        marked: HashMap::new(),
        size: 0,
        root: None,
        documents: 0,
        starts: Vec::new(),
        skipping: 0,
        last: None,
    };
    let mut readable = true;
    for event in Parser::new_from_str_with_options(text, options) {
        let next = match event {
            Ok((event, span)) => builder.event(event, &span),
            Err(error) => {
                readable = false;
                builder.unreadable(&error);
                ControlFlow::Break(())
            }
        };
        if next.is_break() {
            break;
        }
    }
    builder.finish(readable)
}

impl Place {
    fn of(marker: &Marker) -> Self {
        Self {
            line: marker.line(),
            column: marker.col(),
        }
    }
}

impl Node {
    fn new(at: Place, value: Value) -> Self {
        let text = match &value {
            Value::Text { text, .. } => text.len(),
            _ => 0,
        };
        Self {
            at,
            value,
            size: VALUE + text,
            depth: 0,
        }
    }

    /// This block with the fields of its field `options` in the place of that,
    /// if there is one and all the others are among `base`.
    pub(super) fn without_options(&self, base: &[&str]) -> Option<Self> {
        let (Value::Fields(fields), Value::Fields(options)) =
            (&self.value, &self.field("options")?.value.value)
        else {
            return None;
        };
        let others = fields.iter().filter(|field| field.name != "options");
        if !others
            .clone()
            .all(|field| base.contains(&field.name.as_str()))
        {
            return None;
        }
        let mut node = self.clone();
        node.value = Value::Fields(others.chain(options).cloned().collect());
        Some(node)
    }

    /// The value of the field `name`, if this is a block that has it.
    pub(super) fn field(&self, name: &str) -> Option<&Field> {
        match &self.value {
            Value::Fields(fields) => fields.iter().find(|field| field.name == name),
            _ => None,
        }
    }
}

impl Builder<'_, '_> {
    fn event(&mut self, event: Event<'_>, span: &Span) -> ControlFlow<()> {
        let at = Place::of(&span.start);
        if self.skipping > 0 {
            match event {
                Event::SequenceStart { .. } | Event::MappingStart { .. } => self.skipping += 1,
                Event::SequenceEnd { .. } | Event::MappingEnd { .. } => {
                    self.skipping -= 1;
                    if self.skipping == 0 {
                        return self.place(Node::new(at, Value::Unusable));
                    }
                }
                _ => {}
            }
            return ControlFlow::Continue(());
        }
        match event {
            Event::DocumentStart { .. } => {
                self.documents += 1;
                if self.documents > 1 {
                    self.found.tell(at, ProblemKind::SecondText);
                    return ControlFlow::Break(());
                }
            }
            Event::Scalar {
                value,
                style,
                anchor_id,
                tag,
                ..
            } => {
                self.begin(at);
                self.last = Some((at, span.end.line()));
                let plain = matches!(style, ScalarStyle::Plain { .. });
                let node = Node::new(at, self.scalar(at, &value, plain, tag.as_deref()));
                self.mark(anchor_id, &node)?;
                return self.place(node);
            }
            Event::SequenceStart { anchor_id, tag, .. } => {
                let content = Content::List(Vec::new());
                return self.start(at, anchor_id, tag.as_deref(), content);
            }
            Event::MappingStart { anchor_id, tag, .. } => {
                let opens = span
                    .byte_range()
                    .and_then(|range| self.text.get(range.start..))
                    .unwrap_or_default();
                if opens.starts_with("{{") || opens.starts_with("{%") {
                    let why = Unreadable::TemplateWithoutQuotes;
                    self.found.tell(at, ProblemKind::Unreadable(why));
                    self.begin(at);
                    self.skipping = 1;
                    return ControlFlow::Continue(());
                }
                let content = Content::Fields {
                    done: Vec::new(),
                    lines: HashMap::new(),
                    name: None,
                };
                return self.start(at, anchor_id, tag.as_deref(), content);
            }
            Event::SequenceEnd { .. } | Event::MappingEnd { .. } => return self.end(),
            Event::Alias { anchor_id, .. } => {
                self.begin(at);
                let node = self.marked.get(&anchor_id).cloned();
                let node = node.unwrap_or_else(|| {
                    let why = Unreadable::BlockInItself;
                    self.found.tell(at, ProblemKind::Unreadable(why));
                    Node::new(at, Value::Unusable)
                });
                return self.place(node);
            }
            Event::UnresolvedAlias { name, .. } => {
                self.begin(at);
                let why = if name.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
                    Unreadable::UnknownBlock(cut(&name))
                } else {
                    // `*/5`, which is no name but a text of its own.
                    Unreadable::Character('*')
                };
                self.found.tell(at, ProblemKind::Unreadable(why));
                return self.place(Node::new(at, Value::Unusable));
            }
            _ => {}
        }
        ControlFlow::Continue(())
    }

    /// Notes where an item of the list of rules starts.
    fn begin(&mut self, at: Place) {
        if let [
            Open {
                content: Content::List(_),
                ..
            },
        ] = self.open.as_slice()
        {
            self.starts.push(at);
        }
    }

    fn scalar(&mut self, at: Place, text: &str, plain: bool, tag: Option<&Tag>) -> Value {
        let mut plain = plain;
        if let Some(tag) = tag {
            match tag.core_suffix() {
                Some("str") => plain = false,
                Some(_) => {}
                None => return self.tag(at, tag),
            }
        }
        if plain && matches!(text, "" | "~" | "null" | "Null" | "NULL") {
            return Value::Nothing;
        }
        Value::Text {
            text: text.to_owned(),
            plain,
        }
    }

    fn tag(&mut self, at: Place, tag: &Tag) -> Value {
        let tag = NotYet::Tag(cut(&tag.original()));
        self.found.tell(at, ProblemKind::NotYet(tag));
        Value::Unusable
    }

    /// A complete value that carries a mark can be repeated from here on. It
    /// is kept a second time for that, and counts a second time.
    fn mark(&mut self, mark: usize, node: &Node) -> ControlFlow<()> {
        if mark == 0 {
            return ControlFlow::Continue(());
        }
        self.count(node)?;
        self.marked.insert(mark, node.clone());
        ControlFlow::Continue(())
    }

    fn count(&mut self, node: &Node) -> ControlFlow<()> {
        self.size += node.size;
        if self.size > MAX_SIZE {
            self.found.tell(node.at, ProblemKind::TooMuch);
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    }

    fn start(
        &mut self,
        at: Place,
        mark: usize,
        tag: Option<&Tag>,
        content: Content,
    ) -> ControlFlow<()> {
        self.begin(at);
        if let Some(tag) = tag.filter(|tag| tag.core_suffix().is_none()) {
            self.tag(at, tag);
            self.skipping = 1;
            return ControlFlow::Continue(());
        }
        if self.open.len() == MAX_DEPTH {
            self.found.tell(at, ProblemKind::TooDeep);
            return ControlFlow::Break(());
        }
        self.open.push(Open {
            at,
            mark,
            size: VALUE,
            depth: 0,
            content,
        });
        ControlFlow::Continue(())
    }

    fn end(&mut self) -> ControlFlow<()> {
        let Some(open) = self.open.pop() else {
            return ControlFlow::Break(());
        };
        let value = match open.content {
            Content::List(items) => Value::List(items),
            Content::Fields { done, .. } => Value::Fields(done),
        };
        let node = Node {
            at: open.at,
            value,
            size: open.size,
            depth: open.depth + 1,
        };
        // `place` counts it with its content, which has been counted already.
        self.size -= open.size - VALUE;
        self.mark(open.mark, &node)?;
        self.place(node)
    }

    /// Puts a complete value where it belongs: into the list or the block
    /// that is open, as its next item, name or value.
    fn place(&mut self, node: Node) -> ControlFlow<()> {
        self.count(&node)?;
        if self.open.len() + node.depth > MAX_DEPTH {
            self.found.tell(node.at, ProblemKind::TooDeep);
            return ControlFlow::Break(());
        }
        let Some(open) = self.open.last_mut() else {
            self.root = Some(node);
            return ControlFlow::Continue(());
        };
        open.size += node.size;
        open.depth = open.depth.max(node.depth);
        let (done, lines, name) = match &mut open.content {
            Content::List(items) => {
                items.push(node);
                return ControlFlow::Continue(());
            }
            Content::Fields { done, lines, name } => (done, lines, name),
        };
        match name.take() {
            Some(Name::Of(name, at)) => done.push(Field {
                name,
                at,
                value: node,
            }),
            Some(Name::Unusable) => {}
            None => *name = Some(Self::name(self.found, lines, node)),
        }
        ControlFlow::Continue(())
    }

    /// The name of a field, unless it has been there already.
    fn name(found: &mut Findings, lines: &mut HashMap<String, usize>, node: Node) -> Name {
        let at = node.at;
        let problem = match node.value {
            Value::Text { text, plain: true } if text == "<<" => ProblemKind::NotYet(NotYet::Merge),
            Value::Text { text, .. } if has_invisible(&text) => {
                ProblemKind::Unreadable(Unreadable::Invisible)
            }
            Value::Text { text, .. } => match lines.get(&text) {
                None => {
                    lines.insert(text.clone(), at.line);
                    return Name::Of(text, at);
                }
                Some(&first_line) => ProblemKind::FieldTwice {
                    field: cut(&text),
                    first_line,
                },
            },
            Value::Unusable => return Name::Unusable,
            _ => ProblemKind::Unreadable(Unreadable::FieldName),
        };
        found.tell(at, problem);
        Name::Unusable
    }

    /// The first of the lines above `line` that all have a name and a colon
    /// without a space behind it, and the column of that name. Empty lines and
    /// comments can stand in between.
    fn without_space_above(&self, line: usize) -> Option<(usize, usize)> {
        let mut first = None;
        let above = self.text.lines().enumerate().take(line.saturating_sub(1));
        for (index, line) in above.collect::<Vec<_>>().into_iter().rev() {
            if lacks_space(line) {
                let name = behind_the_dash(line);
                first = Some((index + 1, line.len() - name.len()));
            } else if !line.trim_start().is_empty() && !line.trim_start().starts_with('#') {
                break;
            }
        }
        first
    }

    /// Why the line `at` this place does not belong to those above it. If a space
    /// is missing there, they are one text, which nothing can go on with, and that
    /// is the place.
    fn indentation(&self, at: &mut Place) -> Unreadable {
        let Some((line, _)) = self.without_space_above(at.line) else {
            return Unreadable::Indentation;
        };
        *at = in_the_rule_of(line);
        Unreadable::NoColon
    }

    /// The same for a line that is indented as nothing above it. Only one that
    /// begins below the name in question goes on there; behind another one the
    /// colon belongs to an address, `a4:c1` say.
    fn other_indentation(&self, at: &mut Place) -> Unreadable {
        let line = self.text.lines().nth(at.line.saturating_sub(1));
        let line = line.unwrap_or_default();
        let column = line.len() - line.trim_start().len();
        match self.without_space_above(at.line) {
            Some((line, of_name)) if of_name == column => {
                *at = in_the_rule_of(line);
                Unreadable::NoColon
            }
            _ => Unreadable::Indentation,
        }
    }

    /// The text cannot be read from here on: why, for a person.
    fn unreadable(&mut self, error: &ScanError) {
        let mut at = Place::of(error.marker());
        // The brackets of a template without quotes confuse what follows.
        if self.skipping > 0 || self.found.has_template_without_quotes(at.line) {
            return;
        }
        let line = self
            .text
            .lines()
            .nth(at.line.saturating_sub(1))
            .unwrap_or_default();
        let why = match error.kind() {
            _ if has_invisible(line.trim_start_matches('\u{feff}')) => Unreadable::Invisible,
            ErrorKind::BomInsideDocument => Unreadable::Invisible,
            ErrorKind::RecursionLimitExceeded => {
                self.found.tell(at, ProblemKind::TooDeep);
                return;
            }
            ErrorKind::TabNotAllowed
            | ErrorKind::TabInBlockIndentation
            | ErrorKind::TabInIndentation
            | ErrorKind::TabAtBlockScalarStart
            | ErrorKind::TabInPlainScalar => {
                // The error stands where the text before the tab began.
                let tab = self
                    .text
                    .lines()
                    .enumerate()
                    .skip(at.line.saturating_sub(1))
                    .find(|(_, line)| {
                        let start = line.len() - line.trim_start().len();
                        line[..start].contains('\t')
                    });
                if let Some((index, _)) = tab {
                    at = Place {
                        line: index + 1,
                        column: 0,
                    };
                }
                Unreadable::Tab
            }
            ErrorKind::UnclosedQuotedScalar | ErrorKind::DocumentIndicatorInQuotedScalar => {
                Unreadable::Quote
            }
            ErrorKind::UnclosedFlowCollection { .. }
            | ErrorKind::UnexpectedEofFlowSequence
            | ErrorKind::UnexpectedEofFlowMapping
            | ErrorKind::UnexpectedEofImplicitFlowMapping => Unreadable::Bracket,
            ErrorKind::MismatchedFlowCollectionEnd { .. }
            | ErrorKind::MisplacedFlowCollectionEnd => Unreadable::WrongBracket,
            ErrorKind::InvalidTrailingDoubleQuotedScalar
            | ErrorKind::InvalidTrailingSingleQuotedScalar => Unreadable::BehindQuote,
            ErrorKind::MappingValueNotAllowed | ErrorKind::InvalidColonPlacement => {
                // A line that is further in than it should be goes on with the
                // text above it, and its only colon is one too many.
                let before = line.char_indices().nth(at.column);
                let before = before.map_or(line, |(end, _)| &line[..end]);
                if before.contains(": ") {
                    Unreadable::Colon
                } else {
                    self.indentation(&mut at)
                }
            }
            ErrorKind::SimpleKeyExpected | ErrorKind::InvalidSimpleKey => Unreadable::NoColon,
            ErrorKind::InvalidIndentation
            | ErrorKind::ExpectedBlockSequenceEntry
            | ErrorKind::ExpectedBlockMappingKey
            | ErrorKind::BlockSequenceEntryNotAllowed
            | ErrorKind::InvalidBlockScalarIndent
            | ErrorKind::InvalidQuotedScalarIndent
            | ErrorKind::InvalidFlowScalarIndent => self.other_indentation(&mut at),
            ErrorKind::CommentInterceptedScalar if lacks_space(line) => Unreadable::NoColon,
            ErrorKind::UnexpectedCharacter { character } => Unreadable::Character(*character),
            // `*` or `&` alone.
            ErrorKind::MissingAnchorOrAliasName => {
                let character = line.chars().nth(at.column);
                character.map_or(Unreadable::Other, Unreadable::Character)
            }
            _ => Unreadable::Other,
        };
        self.found.tell(at, ProblemKind::Unreadable(why));
    }

    fn finish(mut self, readable: bool) -> Document {
        let unfinished = self.open.get(1).and_then(|open| match &open.content {
            Content::Fields { done, .. } => done.iter().find(|field| field.name == "alias"),
            Content::List(_) => None,
        });
        let unfinished = unfinished.and_then(|field| {
            // An alias that goes on in the next line has swallowed a field.
            let (at, end) = self.last?;
            let is_whole = field.value.at != at || end == at.line;
            is_whole.then(|| alias(&field.value)).flatten()
        });
        if !self.open.is_empty() {
            let first = self.open.swap_remove(0);
            if let Content::List(items) = first.content {
                self.root = Some(Node::new(first.at, Value::List(items)));
            }
        }
        let mut none = Vec::new();
        let items = match self.root.as_mut().map(|root| &mut root.value) {
            Some(Value::List(items)) => items,
            _ => &mut none,
        };
        let aliases: Vec<Option<String>> = items
            .iter()
            .map(|item| item.field("alias").and_then(|field| alias(&field.value)))
            .chain([unfinished])
            .collect();
        // A line in the wrong place ends the item above it, which then lacks
        // what follows: it is as unfinished as one that is still open.
        if !readable && self.starts.len() == items.len() {
            items.pop();
        }
        Document {
            items: self.starts.into_iter().zip(aliases).collect(),
            root: self.root,
        }
    }
}

/// The end of `line`: if a rule begins there, it is a place in that rule.
const fn in_the_rule_of(line: usize) -> Place {
    Place {
        line,
        column: usize::MAX,
    }
}

/// `line` without the spaces and the dash in front of it.
fn behind_the_dash(line: &str) -> &str {
    let line = line.trim_start();
    line.strip_prefix("- ").unwrap_or(line).trim_start()
}

/// Whether `line` has a name and a colon, and no space behind that: `host:a`. An
/// address with `://` in it is none.
fn lacks_space(line: &str) -> bool {
    let Some((name, value)) = behind_the_dash(line).split_once(':') else {
        return false;
    };
    let is_name = name.starts_with(|first: char| first.is_alphabetic())
        && name
            .chars()
            .all(|letter| letter.is_alphanumeric() || matches!(letter, '_' | '-'));
    is_name
        && !value.starts_with(char::is_whitespace)
        && !value.is_empty()
        && !value.starts_with("//")
}

/// The alias of a rule as its name in a message.
fn alias(node: &Node) -> Option<String> {
    match &node.value {
        Value::Text { text, .. } if !text.trim().is_empty() => Some(cut(text.trim())),
        _ => None,
    }
}
