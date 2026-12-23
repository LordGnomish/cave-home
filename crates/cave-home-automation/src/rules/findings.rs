// SPDX-License-Identifier: Apache-2.0
//! What was found while a text is read, in the order it was found.

use std::collections::{BTreeMap, BTreeSet};

use super::problem::{Note, Part, Problem, ProblemKind, RuleName, Unreadable};

/// The most problems that are told. More than these is not a list somebody
/// works through.
const MAX_PROBLEMS: usize = 1000;

/// A place in the text; both count from the start, the line from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Place {
    pub line: usize,
    pub column: usize,
}

/// There is no value, and a problem says why: only [`Findings::tell`] and
/// what has been told already make one.
#[derive(Debug, Clone, Copy)]
pub(super) struct Told(());

/// A value, or a problem that has been told.
pub(super) type Read<T> = Result<T, Told>;

#[derive(Debug, Default)]
pub(super) struct Findings {
    problems: Vec<(Place, ProblemKind)>,
    notes: BTreeMap<(Part, &'static str), BTreeSet<usize>>,
}

impl Findings {
    pub(super) fn tell(&mut self, at: Place, kind: ProblemKind) -> Told {
        if self.problems.len() < MAX_PROBLEMS {
            self.problems.push((at, kind));
        }
        Told(())
    }

    /// For a value that the reading of the YAML has said something about.
    pub(super) const fn told_before() -> Told {
        Told(())
    }

    pub(super) fn count(&self) -> usize {
        self.problems.len()
    }

    /// Nobody reads on from here.
    pub(super) fn is_full(&self) -> bool {
        self.problems.len() >= MAX_PROBLEMS
    }

    pub(super) fn has_template_without_quotes(&self, line: usize) -> bool {
        let kind = ProblemKind::Unreadable(Unreadable::TemplateWithoutQuotes);
        self.problems
            .iter()
            .any(|(at, told)| at.line == line && *told == kind)
    }

    /// `field` of `part` is taken and changes nothing.
    pub(super) fn note(&mut self, part: Part, field: &'static str, line: usize) {
        let part = match part {
            Part::Trigger(_) => Part::Trigger(None),
            Part::Condition(_) => Part::Condition(None),
            Part::Step(_) => Part::Step(None),
            other => other,
        };
        self.notes.entry((part, field)).or_default().insert(line);
    }

    /// The problems by line, each with the rule it is in, or else the notes.
    /// A block that is repeated is looked at each time; what is wrong in it
    /// is told once.
    pub(super) fn finish(
        mut self,
        items: &[(Place, Option<String>)],
    ) -> Result<Vec<Note>, Vec<Problem>> {
        if self.problems.is_empty() {
            let notes = self.notes.into_iter().map(|((part, field), lines)| Note {
                field,
                part,
                lines: lines.into_iter().collect(),
            });
            return Ok(notes.collect());
        }
        self.problems.sort_by_key(|(at, _)| *at);
        let mut problems: Vec<(Place, Problem)> = Vec::new();
        for (at, kind) in self.problems {
            let earlier = problems.iter().rev().take_while(|(place, _)| *place == at);
            if earlier.into_iter().any(|(_, problem)| problem.kind == kind) {
                continue;
            }
            let number = items.partition_point(|(start, _)| *start <= at);
            let rule = number.checked_sub(1).and_then(|index| items.get(index));
            let problem = Problem {
                line: at.line,
                rule: rule.map(|(_, alias)| RuleName {
                    number,
                    alias: alias.clone(),
                }),
                kind,
            };
            problems.push((at, problem));
        }
        Err(problems.into_iter().map(|(_, problem)| problem).collect())
    }
}
