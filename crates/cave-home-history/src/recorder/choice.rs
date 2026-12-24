// SPDX-License-Identifier: Apache-2.0
//! Of which entities there is a history.

use std::collections::BTreeSet;

/// Some of the entities of a home.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choice {
    /// By their ids: `sensor.clock`.
    pub entity_ids: BTreeSet<String>,
    /// By what they are, the part of the id before the point: `camera`.
    pub kinds: BTreeSet<String>,
    /// By patterns for the id: `sensor.*_battery`. `*` is any text, `?` any
    /// character, `[ab]` one of these, `[!ab]` none of them.
    pub globs: Vec<String>,
}

impl Choice {
    fn is_empty(&self) -> bool {
        self.entity_ids.is_empty() && self.kinds.is_empty() && self.globs.is_empty()
    }

    fn has_kind(&self, id: &str) -> bool {
        self.kinds.contains(kind(id))
    }

    fn has_glob(&self, id: &str) -> bool {
        self.globs.iter().any(|glob| fits(glob, id))
    }
}

/// What the entity `id` is: the part before the point.
fn kind(id: &str) -> &str {
    id.split('.').next().unwrap_or(id)
}

/// The kinds of entities of which there is never a history, whatever the
/// settings say: where somebody is, how many people are in a zone, which is the
/// same in a home with one person, and when somebody was written to.
const PRIVATE: [&str; 4] = ["device_tracker", "notify", "person", "zone"];

/// Whether an entity `id` is of a kind of which there is never a history. It
/// can be the kind itself.
#[must_use]
pub fn is_private(id: &str) -> bool {
    PRIVATE.contains(&kind(id))
}

/// The class of what is `on` while somebody or their phone is at home, and `off`
/// while they are away. Motion and occupancy are about a room.
pub const PRESENCE: &str = "presence";

/// The state of whoever is at home. Other things can have it as well.
pub const HOME: &str = "home";

/// The state of whoever is away, whatever says it.
pub const AWAY: &str = "not_home";

/// Whether an entity `id` with the state `state` says of itself that it is
/// private: what it says is a password, or who is at home.
pub fn says_it_is_private<'a>(
    id: &str,
    state: Option<&str>,
    text: impl Fn(&'static str) -> Option<&'a str>,
) -> bool {
    let is_password = matches!(kind(id), "text" | "input_text") && text("mode") == Some("password");
    is_password || text("device_class") == Some(PRESENCE) || state == Some(AWAY)
}

/// Whether the entity `id` is to be recorded, as the recorder of Home
/// Assistant decides it (`helpers/entityfilter.py`, release 2026.5.2): an id
/// that is named decides before a pattern and a pattern before a kind, and an
/// entity that is named nowhere is recorded unless something is included by
/// kind or by pattern, or nothing is excluded. What [is private](is_private)
/// never is.
pub fn wants(include: &Choice, exclude: &Choice, id: &str) -> bool {
    if is_private(id) {
        return false;
    }
    if include.entity_ids.contains(id) {
        return true;
    }
    if exclude.entity_ids.contains(id) {
        return false;
    }
    if !include.kinds.is_empty() || !include.globs.is_empty() {
        return include.has_glob(id) || (include.has_kind(id) && !exclude.has_glob(id));
    }
    if !exclude.kinds.is_empty() || !exclude.globs.is_empty() {
        return !exclude.has_kind(id) && !exclude.has_glob(id);
    }
    include.is_empty()
}

/// Whether `glob` is a pattern for the whole of `text`, as in `fnmatch` of
/// Python.
pub fn fits(glob: &str, text: &str) -> bool {
    let (glob, text): (Vec<char>, Vec<char>) = (glob.chars().collect(), text.chars().collect());
    let (mut g, mut t) = (0, 0);
    // Where the last `*` is, and up to where it reaches so far. An earlier one
    // never has to reach further, so there is no more to go back to.
    let mut star = None;
    while t < text.len() {
        if glob.get(g) == Some(&'*') {
            star = Some((g, t));
            g += 1;
        } else if let Some(next) = one(&glob[g..], text[t]) {
            g += next;
            t += 1;
        } else if let Some((at, reached)) = star {
            star = Some((at, reached + 1));
            (g, t) = (at + 1, reached + 1);
        } else {
            return false;
        }
    }
    glob[g..].iter().all(|rest| *rest == '*')
}

/// How many characters of `glob` stand for `letter`, `None` if the first of
/// them do not.
fn one(glob: &[char], letter: char) -> Option<usize> {
    match glob.first()? {
        '?' => Some(1),
        '[' => {
            let is_not = glob.get(1) == Some(&'!');
            let start = if is_not { 2 } else { 1 };
            // A bracket right at the beginning is one of the letters.
            let len = glob.get(start + 1..)?.iter().position(|c| *c == ']');
            let Some(len) = len else {
                return (letter == '[').then_some(1);
            };
            let end = start + 1 + len;
            (is_among(&glob[start..end], letter) != is_not).then_some(end + 1)
        }
        same => (*same == letter).then_some(1),
    }
}

fn is_among(mut set: &[char], letter: char) -> bool {
    loop {
        match set {
            [first, '-', last, rest @ ..] => {
                if (*first..=*last).contains(&letter) {
                    return true;
                }
                set = rest;
            }
            [first, rest @ ..] => {
                if *first == letter {
                    return true;
                }
                set = rest;
            }
            [] => return false,
        }
    }
}
