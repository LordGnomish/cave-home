// SPDX-License-Identifier: Apache-2.0
//! The text of a file as a tree of values, with everything it asks for from
//! other files in its place.
//!
//! The parser gives events, and the tree is built of them without recursion.
//! Nothing here depends on the size of a text by itself: blocks inside one
//! another are counted against [`MAX_DEPTH`], and everything against
//! [`MAX_SIZE`], with what `*name` and `!include` repeat written out.
//!
//! What the tags mean is told in `include.rs`.

use crate::files::{Files, MAX_DEPTH};
use crate::node::{Field, Node, VALUE, Value};
use crate::packages::{HOME, PACKAGES};
use crate::problem::{FileName, MOST, Place, Problem, each_once, shown};
use crate::{Section, WholeFile};
use granit_parser::{ErrorKind, Event, Marker, Parser, ScalarStyle, ScanError, Span, Tag};
use std::collections::HashMap;
use std::fmt::{self, Display, Formatter};
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::Arc;

/// The largest home, in bytes: its files, and what is in them, where a value
/// counts [`VALUE`] beside its text. A file of a megabyte that repeats nothing
/// is about half of this. The limit is what a few lines can make of `*name`.
const MAX_SIZE: usize = 16 * 1024 * 1024;

/// What a file is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `configuration.yaml`: every field is a section, and a mistake is one of
    /// its section alone.
    Home,
    /// A file that is included.
    Part,
    /// `secrets.yaml`: no message says anything of what is in it.
    Secrets,
}

/// What was read of a text.
pub struct Read {
    /// Nothing for [`Kind::Home`], or if there is a problem.
    pub node: Option<Node>,
    /// Those of [`Kind::Home`].
    pub sections: Vec<Section>,
    /// For [`Kind::Home`] these are about the file as a whole, and there are no
    /// sections then.
    pub problems: Vec<Problem>,
    pub is_plain: bool,
}

impl Read {
    pub fn failed(problem: Problem) -> Self {
        Self {
            node: None,
            sections: Vec::new(),
            problems: vec![problem],
            is_plain: true,
        }
    }
}

/// A mistake in the text itself.
#[derive(Debug)]
pub enum Wrong {
    Tab,
    Invisible,
    Quote,
    BehindQuote,
    Bracket,
    /// It is closed by one of another kind.
    OtherBracket,
    Colon,
    NoColon,
    Indentation,
    /// A text without quotes begins with this.
    Character(char),
    TemplateWithoutQuotes,
    /// `*name` without `&name`.
    UnknownBlock,
    BlockInItself,
    /// The name of a field is no text.
    FieldName,
    /// A field, and the line in which it stands first.
    Twice(String, usize),
    /// There is no block behind `<<`.
    NothingToTakeOver,
    SecondText,
    NoSections,
    TooDeep,
    TooMuch,
    Other,
}

/// A list or a block of fields that is not complete.
struct Open {
    place: Place,
    /// The number of its `&name`, or 0.
    mark: usize,
    /// How many problems there were before it.
    told: usize,
    size: usize,
    depth: usize,
    content: Content,
}

enum Content {
    List(Vec<Node>),
    Fields {
        done: Vec<Field>,
        lines: HashMap<String, usize>,
        /// What `<<` takes over.
        taken: Vec<Field>,
        name: Option<Name>,
    },
}

/// The name of the field whose value comes next.
enum Name {
    Of(String, Place),
    /// `<<`.
    TakeOver(Place),
    /// The value is read and left out: the name cannot be used.
    Unusable,
}

/// A block with a mark (`&name`), which can be repeated.
struct Marked {
    node: Option<Node>,
    /// What is wrong in it is wrong wherever it is repeated.
    problems: Vec<Problem>,
}

/// Where a section began.
#[derive(Default, Clone, Copy)]
struct Before {
    size: usize,
    marked: usize,
}

pub struct Builder<'t, 'f> {
    text: &'t str,
    pub(crate) files: &'f mut Files,
    file: &'t Arc<FileName>,
    pub(crate) path: &'t Path,
    pub(crate) kind: Kind,
    open: Vec<Open>,
    marked: HashMap<usize, Marked>,
    /// What everything in `marked` counts.
    marked_size: usize,
    root: Option<Node>,
    documents: usize,
    /// How many blocks are open of a value that is left out.
    skipping: usize,
    problems: Vec<Problem>,
    /// The line of a template without quotes.
    template: Option<usize>,
    is_plain: bool,
    sections: Vec<Section>,
    before: Before,
    /// The file whose name stands behind the name of the section.
    pub(crate) whole: Option<WholeFile>,
    /// Whether there is a field in the section that can have packages.
    has_packages: bool,
}

/// Reads the `text` of the file at `path`.
pub fn read(files: &mut Files, file: &Arc<FileName>, path: &Path, text: &str, kind: Kind) -> Read {
    let options = granit_parser::options! { emit_unresolved_aliases: true };
    let mut builder = Builder {
        text,
        file,
        path,
        kind,
        before: Before {
            size: files.size,
            marked: 0,
        },
        files,
        open: Vec::new(),
        marked: HashMap::new(),
        marked_size: 0,
        root: None,
        documents: 0,
        skipping: 0,
        problems: Vec::new(),
        template: None,
        is_plain: true,
        sections: Vec::new(),
        whole: None,
        has_packages: false,
    };
    let mut is_readable = true;
    for event in Parser::new_from_str_with_options(text, options) {
        let next = match event {
            Ok((event, span)) => builder.event(event, &span),
            Err(error) => {
                builder.unreadable(&error);
                ControlFlow::Break(())
            }
        };
        if next.is_break() {
            is_readable = false;
            break;
        }
    }
    builder.finish(is_readable)
}

impl Builder<'_, '_> {
    fn place_of(&self, marker: &Marker) -> Place {
        Place {
            file: self.file.clone(),
            line: marker.line(),
            column: marker.col(),
        }
    }

    pub(crate) fn tell(&mut self, place: &Place, what: impl Into<String>) {
        // Of a section with so many nobody misses one.
        if self.problems.len() < MOST {
            self.problems.push(Problem::new(place, what));
        }
    }

    pub(crate) fn tell_all(&mut self, problems: &[Problem]) {
        let room = MOST.saturating_sub(self.problems.len());
        self.problems.extend(problems.iter().take(room).cloned());
    }

    pub(crate) fn wrong(&mut self, place: &Place, why: &Wrong) {
        let what = if self.kind == Kind::Secrets {
            why.among_secrets()
        } else {
            why.to_string()
        };
        self.tell(place, what);
    }

    fn event(&mut self, event: Event<'_>, span: &Span) -> ControlFlow<()> {
        let place = self.place_of(&span.start);
        if self.skipping > 0 {
            match event {
                Event::SequenceStart { .. } | Event::MappingStart { .. } => self.skipping += 1,
                Event::SequenceEnd { .. } | Event::MappingEnd { .. } => {
                    self.skipping -= 1;
                    if self.skipping == 0 {
                        self.place(None);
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
                    self.wrong(&place, &Wrong::SecondText);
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
                let told = self.problems.len();
                let is_plain = matches!(style, ScalarStyle::Plain { .. });
                let node = self.scalar(&place, &value, is_plain, tag.as_deref());
                self.spend(&place, node.as_ref().map_or(VALUE, |node| node.size))?;
                self.mark(&place, anchor_id, node.as_ref(), told)?;
                self.place(node);
            }
            Event::SequenceStart { anchor_id, tag, .. } => {
                let content = Content::List(Vec::new());
                self.start(place, anchor_id, tag.as_deref(), content)?;
            }
            Event::MappingStart { anchor_id, tag, .. } => {
                let opens = span
                    .byte_range()
                    .and_then(|range| self.text.get(range.start..))
                    .unwrap_or_default();
                if opens.starts_with("{{") || opens.starts_with("{%") {
                    let told = self.problems.len();
                    self.wrong(&place, &Wrong::TemplateWithoutQuotes);
                    self.template = Some(place.line);
                    return self.leave_out(&place, anchor_id, told);
                }
                let content = Content::Fields {
                    done: Vec::new(),
                    lines: HashMap::new(),
                    taken: Vec::new(),
                    name: None,
                };
                self.start(place, anchor_id, tag.as_deref(), content)?;
            }
            Event::SequenceEnd { .. } | Event::MappingEnd { .. } => return self.end(),
            Event::Alias { anchor_id, .. } => return self.repeat(&place, anchor_id),
            Event::UnresolvedAlias { name, .. } => {
                let is_name = name.starts_with(|c: char| c.is_alphanumeric() || c == '_');
                let why = if is_name {
                    Wrong::UnknownBlock
                } else {
                    // `*/5`, which is no name but a text of its own.
                    Wrong::Character('*')
                };
                self.wrong(&place, &why);
                self.place(None);
            }
            _ => {}
        }
        ControlFlow::Continue(())
    }

    fn scalar(
        &mut self,
        place: &Place,
        text: &str,
        is_plain: bool,
        tag: Option<&Tag>,
    ) -> Option<Node> {
        let mut is_plain = is_plain;
        if let Some(tag) = tag {
            match tag.core_suffix() {
                Some("str") => is_plain = false,
                Some(_) => {}
                None => {
                    self.is_plain = false;
                    return self.asked_for(place, &tag.original(), Some(text));
                }
            }
        }
        let value = if is_plain && matches!(text, "" | "~" | "null" | "Null" | "NULL") {
            Value::Nothing
        } else {
            Value::Text {
                text: text.to_owned(),
                plain: is_plain,
            }
        };
        Some(Node::new(place.clone(), value))
    }

    /// Whether the value that comes next is a whole section.
    pub(crate) fn is_a_section(&self) -> bool {
        self.kind == Kind::Home && self.open.len() == 1
    }

    /// Something more is kept.
    fn spend(&mut self, place: &Place, size: usize) -> ControlFlow<()> {
        self.files.size += size;
        if self.files.size > MAX_SIZE {
            self.wrong(place, &Wrong::TooMuch);
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    }

    /// A complete value that carries a mark can be repeated from here on. It is
    /// kept a second time for that.
    fn mark(
        &mut self,
        place: &Place,
        mark: usize,
        node: Option<&Node>,
        told: usize,
    ) -> ControlFlow<()> {
        if mark == 0 {
            return ControlFlow::Continue(());
        }
        let size = node.map_or(0, |node| node.size);
        self.spend(place, size)?;
        self.marked_size += size;
        let marked = Marked {
            node: node.cloned(),
            problems: self.problems.get(told..).unwrap_or_default().to_vec(),
        };
        self.marked.insert(mark, marked);
        ControlFlow::Continue(())
    }

    fn repeat(&mut self, place: &Place, mark: usize) -> ControlFlow<()> {
        let Some(marked) = self.marked.get(&mark) else {
            self.wrong(place, &Wrong::BlockInItself);
            self.place(None);
            return ControlFlow::Continue(());
        };
        let size = marked.node.as_ref().map_or(0, |node| node.size);
        self.spend(place, size)?;
        if let Some(marked) = self.marked.get(&mark) {
            let node = marked.node.clone();
            let problems = marked.problems.clone();
            self.tell_all(&problems);
            self.place(node);
        }
        ControlFlow::Continue(())
    }

    fn start(
        &mut self,
        place: Place,
        mark: usize,
        tag: Option<&Tag>,
        content: Content,
    ) -> ControlFlow<()> {
        let told = self.problems.len();
        if let Some(tag) = tag.filter(|tag| tag.core_suffix().is_none()) {
            self.is_plain = false;
            let _ = self.asked_for(&place, &tag.original(), None);
            return self.leave_out(&place, mark, told);
        }
        if self.open.len() == MAX_DEPTH {
            self.wrong(&place, &Wrong::TooDeep);
            return self.leave_out(&place, mark, told);
        }
        self.spend(&place, VALUE)?;
        self.open.push(Open {
            place,
            mark,
            told,
            size: VALUE,
            depth: 0,
            content,
        });
        ControlFlow::Continue(())
    }

    /// The list or block that begins here cannot be used, and that has been
    /// told: the last problems, from the number `told` on.
    fn leave_out(&mut self, place: &Place, mark: usize, told: usize) -> ControlFlow<()> {
        self.skipping = 1;
        self.mark(place, mark, None, told)
    }

    fn end(&mut self) -> ControlFlow<()> {
        let Some(open) = self.open.pop() else {
            return ControlFlow::Break(());
        };
        let value = match open.content {
            Content::List(items) => Value::List(items),
            Content::Fields {
                mut done, taken, ..
            } => {
                for field in taken {
                    if !done.iter().any(|own| own.name == field.name) {
                        done.push(field);
                    }
                }
                Value::Fields(done)
            }
        };
        let node = Node {
            place: open.place,
            value,
            origin: None,
            size: open.size,
            depth: open.depth + 1,
        };
        let place = node.place.clone();
        self.mark(&place, open.mark, Some(&node), open.told)?;
        self.place(Some(node));
        ControlFlow::Continue(())
    }

    /// Puts a complete value where it belongs: into the list or the block that
    /// is open, as its next item, name or value. `None` is one that cannot be
    /// used, and a problem says why already.
    fn place(&mut self, node: Option<Node>) {
        let node = node.filter(|node| {
            let fits = self.open.len() + node.depth <= MAX_DEPTH;
            if !fits {
                self.wrong(&node.place, &Wrong::TooDeep);
            }
            fits
        });
        let is_a_section = self.is_a_section();
        let Some(open) = self.open.last_mut() else {
            self.root = node;
            return;
        };
        if let Some(node) = &node {
            open.size += node.size;
            open.depth = open.depth.max(node.depth);
        }
        let name = match &mut open.content {
            Content::List(items) => {
                items.extend(node);
                return;
            }
            Content::Fields { name, .. } => name.take(),
        };
        match name {
            None => {
                let name = self.name(node);
                if let Some(Open {
                    content: Content::Fields { name: next, .. },
                    ..
                }) = self.open.last_mut()
                {
                    *next = Some(name);
                }
            }
            Some(Name::Of(name, place)) if is_a_section => self.section(&name, place, node),
            Some(Name::Of(name, place)) => {
                if let (Some(value), Some(done)) = (node, self.done()) {
                    done.push(Field { name, place, value });
                }
            }
            Some(Name::TakeOver(place)) => self.take_over(&place, node),
            Some(Name::Unusable) => {
                if is_a_section {
                    // It may be a second one about the home, with packages.
                    let mut home = self.sections.iter_mut().filter(|one| one.name == HOME);
                    let home = home.find(|one| one.label.is_none());
                    if let Some(home) = home {
                        home.may_have_packages |= self.has_packages;
                    }
                    // The problem about its name is enough.
                    self.problems.clear();
                    self.forget_the_section();
                    self.begin_a_section();
                }
            }
        }
    }

    /// The fields of the block that is open.
    fn done(&mut self) -> Option<&mut Vec<Field>> {
        match self.open.last_mut().map(|open| &mut open.content) {
            Some(Content::Fields { done, .. }) => Some(done),
            _ => None,
        }
    }

    /// The name of a field, unless it has been there already.
    fn name(&mut self, node: Option<Node>) -> Name {
        let Some(node) = node else {
            return Name::Unusable;
        };
        let place = node.place;
        let (Value::Text { text, plain }, None) = (node.value, node.origin) else {
            self.wrong(&place, &Wrong::FieldName);
            return self.unusable_name("?", place);
        };
        if plain && has_invisible(&text) {
            self.wrong(&place, &Wrong::Invisible);
            return self.unusable_name(&text, place);
        }
        let Some(Open {
            content: Content::Fields { lines, .. },
            ..
        }) = self.open.last_mut()
        else {
            return Name::Unusable;
        };
        if let Some(&first) = lines.get(&text) {
            self.wrong(&place, &Wrong::Twice(shown(&text), first));
            return self.unusable_name(&text, place);
        }
        lines.insert(text.clone(), place.line);
        self.has_packages |= text == PACKAGES && self.open.len() == 2;
        if text == "<<" && plain {
            self.is_plain = false;
            return Name::TakeOver(place);
        }
        Name::Of(text, place)
    }

    /// The problem about a name has been told. If it is that of a section, it
    /// belongs to the section.
    fn unusable_name(&mut self, name: &str, place: Place) -> Name {
        if self.is_a_section() {
            let problems = std::mem::take(&mut self.problems);
            match self.sections.iter_mut().find(|one| one.is_called(name)) {
                // Nobody can say which of the two counts.
                Some(section) => {
                    section.content = Err(problems);
                    section.file = None;
                }
                None => self.sections.push(Section::new(name, place, Err(problems))),
            }
            self.begin_a_section();
        }
        Name::Unusable
    }

    /// The fields of the block or the blocks behind `<<`. What is there already
    /// counts more, and an earlier block more than a later one.
    fn take_over(&mut self, place: &Place, node: Option<Node>) {
        let fields = |node: Node| match node.value {
            // A part of a secret has no name by which the home could ask for it
            // again.
            Value::Fields(fields) if node.origin.is_none() => Some(fields),
            _ => None,
        };
        let blocks: Option<Vec<_>> = match node {
            None => Some(Vec::new()),
            Some(Node {
                value: Value::List(items),
                ..
            }) => items.into_iter().map(fields).collect(),
            Some(node) => fields(node).map(|fields| vec![fields]),
        };
        let blocks = blocks.unwrap_or_else(|| {
            self.wrong(place, &Wrong::NothingToTakeOver);
            Vec::new()
        });
        if self.is_a_section() && !self.problems.is_empty() {
            let problems = std::mem::take(&mut self.problems);
            let section = Section::new("<<", place.clone(), Err(each_once(problems)));
            self.sections.push(section);
        }
        if let Some(Open {
            content: Content::Fields { taken, .. },
            ..
        }) = self.open.last_mut()
        {
            taken.extend(blocks.into_iter().flatten());
        }
        if self.is_a_section() {
            self.begin_a_section();
        }
    }

    fn begin_a_section(&mut self) {
        self.whole = None;
        self.has_packages = false;
        self.before = Before {
            size: self.files.size,
            marked: self.marked_size,
        };
    }

    /// Nothing of the section is kept but what is marked in it.
    const fn forget_the_section(&mut self) {
        let marked = self.marked_size - self.before.marked;
        self.files.size = self.before.size + marked;
    }

    /// The value of the section `name` is complete, or there is none.
    fn section(&mut self, name: &str, place: Place, node: Option<Node>) {
        let problems = each_once(std::mem::take(&mut self.problems));
        let content = match node {
            Some(node) if problems.is_empty() => Ok(node),
            _ => {
                self.forget_the_section();
                Err(problems)
            }
        };
        let mut section = Section::new(name, place, content);
        section.file = self.whole.take();
        let in_the_file = section.file.as_ref();
        let in_the_file = in_the_file.is_some_and(|file| file.text.contains(PACKAGES));
        section.may_have_packages = self.has_packages || in_the_file;
        self.sections.push(section);
        self.begin_a_section();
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

    /// Why the line at `place` does not belong to those above it. If a space is
    /// missing there, they are one text, which nothing can go on with, and that is
    /// the place.
    fn indentation(&self, place: &mut Place) -> Wrong {
        let Some((first, _)) = self.without_space_above(place.line) else {
            return Wrong::Indentation;
        };
        place.line = first;
        Wrong::NoColon
    }

    /// The same for a line that is indented as nothing above it. Only one that
    /// begins below the name in question goes on there; behind another one the
    /// colon belongs to an address, `a4:c1` say.
    fn other_indentation(&self, place: &mut Place) -> Wrong {
        let line = self.text.lines().nth(place.line.saturating_sub(1));
        let line = line.unwrap_or_default();
        let column = line.len() - line.trim_start().len();
        match self.without_space_above(place.line) {
            Some((first, of_name)) if of_name == column => {
                place.line = first;
                Wrong::NoColon
            }
            _ => Wrong::Indentation,
        }
    }

    /// The text cannot be read from here on: why, for a person.
    fn unreadable(&mut self, error: &ScanError) {
        let mut place = self.place_of(error.marker());
        // The brackets of a template without quotes confuse what follows.
        if self.skipping > 0 || self.template == Some(place.line) {
            return;
        }
        let line = self.text.lines().nth(place.line.saturating_sub(1));
        let line = line.unwrap_or_default();
        let why = match error.kind() {
            _ if has_invisible(line.trim_start_matches('\u{feff}')) => Wrong::Invisible,
            ErrorKind::BomInsideDocument => Wrong::Invisible,
            ErrorKind::RecursionLimitExceeded => Wrong::TooDeep,
            ErrorKind::TabNotAllowed
            | ErrorKind::TabInBlockIndentation
            | ErrorKind::TabInIndentation
            | ErrorKind::TabAtBlockScalarStart
            | ErrorKind::TabInPlainScalar => {
                // The error stands where the text before the tab began.
                let lines = self.text.lines().enumerate();
                let tab = lines.skip(place.line.saturating_sub(1)).find(|(_, line)| {
                    let start = line.len() - line.trim_start().len();
                    line[..start].contains('\t')
                });
                if let Some((index, _)) = tab {
                    place.line = index + 1;
                }
                Wrong::Tab
            }
            ErrorKind::UnclosedQuotedScalar | ErrorKind::DocumentIndicatorInQuotedScalar => {
                Wrong::Quote
            }
            ErrorKind::UnclosedFlowCollection { .. }
            | ErrorKind::UnexpectedEofFlowSequence
            | ErrorKind::UnexpectedEofFlowMapping
            | ErrorKind::UnexpectedEofImplicitFlowMapping => Wrong::Bracket,
            ErrorKind::MismatchedFlowCollectionEnd { .. }
            | ErrorKind::MisplacedFlowCollectionEnd => Wrong::OtherBracket,
            ErrorKind::InvalidTrailingDoubleQuotedScalar
            | ErrorKind::InvalidTrailingSingleQuotedScalar => Wrong::BehindQuote,
            ErrorKind::MappingValueNotAllowed | ErrorKind::InvalidColonPlacement => {
                // A line that is further in than it should be goes on with the
                // text above it, and its only colon is one too many.
                let before = line.char_indices().nth(place.column);
                let before = before.map_or(line, |(end, _)| &line[..end]);
                if before.contains(": ") {
                    Wrong::Colon
                } else {
                    self.indentation(&mut place)
                }
            }
            ErrorKind::SimpleKeyExpected | ErrorKind::InvalidSimpleKey => Wrong::NoColon,
            ErrorKind::InvalidIndentation
            | ErrorKind::ExpectedBlockSequenceEntry
            | ErrorKind::ExpectedBlockMappingKey
            | ErrorKind::BlockSequenceEntryNotAllowed
            | ErrorKind::InvalidBlockScalarIndent
            | ErrorKind::InvalidQuotedScalarIndent
            | ErrorKind::InvalidFlowScalarIndent => self.other_indentation(&mut place),
            ErrorKind::CommentInterceptedScalar if lacks_space(line) => Wrong::NoColon,
            ErrorKind::UnexpectedCharacter { character } => Wrong::Character(*character),
            // `*` or `&` alone.
            ErrorKind::MissingAnchorOrAliasName => {
                let character = line.chars().nth(place.column);
                character.map_or(Wrong::Other, Wrong::Character)
            }
            _ => Wrong::Other,
        };
        self.wrong(&place, &why);
    }

    fn finish(mut self, is_readable: bool) -> Read {
        let mut read = Read {
            node: None,
            sections: Vec::new(),
            problems: Vec::new(),
            is_plain: self.is_plain,
        };
        if self.kind != Kind::Home {
            read.problems = each_once(self.problems);
            read.node = self.root.or_else(|| {
                // There is nothing in the text.
                let place = Place {
                    file: self.file.clone(),
                    line: 1,
                    column: 0,
                };
                Some(Node::new(place, Value::Nothing))
            });
            return read;
        }
        if is_readable {
            match self.root.take().map(|root| (root.place, root.value)) {
                None | Some((_, Value::Nothing)) => {}
                // The fields are what has been taken over from other blocks.
                Some((_, Value::Fields(taken))) => {
                    for field in taken {
                        if !self.sections.iter().any(|one| one.is_called(&field.name)) {
                            let section = Section::new(&field.name, field.place, Ok(field.value));
                            self.sections.push(section);
                        }
                    }
                }
                Some((place, _)) => self.wrong(&place, &Wrong::NoSections),
            }
            if self.problems.is_empty() {
                read.sections = self.sections;
                return read;
            }
        }
        let of_sections = self.sections.into_iter();
        let mut problems: Vec<Problem> = of_sections
            .filter_map(|section| section.content.err())
            .flatten()
            .collect();
        problems.append(&mut self.problems);
        read.problems = each_once(problems);
        read
    }
}

impl Wrong {
    /// The sentence for a file with secrets, which has nothing of them.
    fn among_secrets(&self) -> String {
        match self {
            Self::Twice(_, first) => format!(
                "the name in this line stands here a second time; the first one is in line {first}"
            ),
            Self::Tab
            | Self::Invisible
            | Self::Quote
            | Self::BehindQuote
            | Self::Bracket
            | Self::OtherBracket
            | Self::Indentation
            | Self::SecondText
            | Self::TooDeep
            | Self::TooMuch => self.to_string(),
            _ => "this line cannot be read; put what is behind the colon in quotes, as in \
                  `name: \"…\"`"
                .to_owned(),
        }
    }
}

/// The sentences are those of the reader of rules (cave-home-automation,
/// `rules/problem.rs`): a person meets them in both places.
impl Display for Wrong {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tab => {
                f.write_str("a tab stands at the beginning of the line; indent with spaces")
            }
            Self::Invisible => f.write_str(
                "this line has an invisible character in it, as copied texts have; type it again \
                 with ordinary spaces",
            ),
            Self::Quote => f.write_str("a quotation mark opens here and does not close"),
            Self::BehindQuote => f.write_str(
                "something stands behind a text in quotes; a quotation mark is missing here or in \
                 a line above",
            ),
            Self::Bracket => f.write_str("a bracket opens here and does not close"),
            Self::OtherBracket => f.write_str("the brackets in this line do not belong together"),
            Self::Colon => f.write_str(
                "a second colon stands in this line; put the text in quotes if the colon belongs \
                 to it",
            ),
            Self::NoColon => f.write_str(
                "the name of a field needs a colon and a space behind it, as in `host: 192.0.2.1`",
            ),
            Self::Indentation => f.write_str(
                "this line starts at another place than the lines it belongs to; check the spaces \
                 at its beginning",
            ),
            Self::Character(character) => write!(
                f,
                "a text that starts with `{character}` has to stand in quotes"
            ),
            Self::TemplateWithoutQuotes => {
                f.write_str("a template has to stand in quotes, as in `\"{{ … }}\"`")
            }
            // Without its name, which can be a password that begins with `*`.
            Self::UnknownBlock => f.write_str(
                "`*` repeats a block that is marked `&` with the same name, and there is none \
                 above; a text that starts with `*` has to stand in quotes",
            ),
            Self::BlockInItself => f.write_str("this block would contain itself"),
            Self::FieldName => f.write_str("the name of a field has to be a word"),
            Self::Twice(name, first) => {
                write!(
                    f,
                    "`{name}` stands here a second time; the first one is in line {first}"
                )?;
                if name == "<<" {
                    f.write_str("; several blocks stand in one list, as in `<<: [*one, *two]`")?;
                }
                Ok(())
            }
            Self::NothingToTakeOver => f.write_str(
                "`<<` takes over the fields of another block, as in `<<: *name`, and here is none",
            ),
            Self::SecondText => {
                f.write_str("`---` starts a second text; everything in this file belongs into one")
            }
            Self::NoSections => f.write_str(
                "this file has to have sections, each with its name and a colon, as in \
                 `automation: !include automations.yaml`",
            ),
            Self::TooDeep => write!(
                f,
                "too many blocks stand inside one another here; up to {MAX_DEPTH} are read"
            ),
            Self::TooMuch => f.write_str(
                "with everything it repeats written out, this is too much to read; include or \
                 repeat less",
            ),
            Self::Other => f.write_str(
                "this line cannot be read; look for a bracket, a quotation mark or a colon that \
                 does not belong here",
            ),
        }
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

/// Whether `text` has a character in it that cannot be seen or looks like an
/// ordinary space.
fn has_invisible(text: &str) -> bool {
    text.chars().any(|c| {
        (c.is_whitespace() && !c.is_ascii())
            || matches!(
                c,
                '\u{ad}'
                    | '\u{200b}'
                    | '\u{200e}'
                    | '\u{200f}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{2060}'..='\u{2069}'
                    | '\u{feff}'
            )
    })
}
