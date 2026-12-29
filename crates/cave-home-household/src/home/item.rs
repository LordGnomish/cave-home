// SPDX-License-Identifier: Apache-2.0
//! The entries of a list, and how they stand in its file.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::fmt;
use time::format_description::well_known::{Iso8601, Rfc3339};
use time::macros::format_description;
use time::{Date, OffsetDateTime};
use uuid::Uuid;

/// The version of the file. One with a newer number is from a newer home.
const VERSION: u32 = 1;

/// The most entries of a list, and the most bytes of their texts. The whole list is
/// written with each change.
const MOST: usize = 5000;
const MOST_TEXT: usize = 8 * 1024 * 1024;

/// One list, in the order in which its entries came.
#[derive(Clone, Default)]
pub struct List {
    items: Vec<Item>,
}

/// Says nothing about what a family needs.
impl fmt::Debug for List {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("List")
            .field("items", &self.items.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    uid: String,
    summary: String,
    #[serde(default)]
    status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    due: Option<Due>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    /// When it was ticked off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    completed: Option<Due>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    NeedsAction,
    Completed,
}

/// A day, or a moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Due {
    Day(Date),
    Time(OffsetDateTime),
}

/// What happens to a field that an entry need not have.
#[derive(Debug, Clone, Default)]
pub enum Edit<T> {
    #[default]
    Keep,
    Clear,
    Set(T),
}

impl<T> Edit<T> {
    /// What the field is afterwards, when it was `before`.
    pub fn of(self, before: Option<T>) -> Option<T> {
        match self {
            Self::Keep => before,
            Self::Clear => None,
            Self::Set(after) => Some(after),
        }
    }
}

/// What is to be different in an entry.
#[derive(Clone, Default)]
pub struct Change {
    pub summary: Option<String>,
    pub status: Option<Status>,
    pub due: Edit<Due>,
    pub description: Edit<String>,
}

/// What every version of the file has.
#[derive(Deserialize)]
struct Version {
    version: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    version: u32,
    items: Vec<Item>,
}

/// There is no such entry.
#[derive(Debug, PartialEq, Eq)]
pub struct Missing(pub String);

impl TryFrom<String> for Due {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        // A moment has a day in front as well, so it goes first.
        let time = OffsetDateTime::parse(&text, &Rfc3339).map(Self::Time);
        let day = |_| Date::parse(&text, &Iso8601::DATE).map(Self::Day);
        time.or_else(day)
            .ok()
            .filter(|due| matches!(due, Self::Time(_)) || text.len() == 10)
            .ok_or("neither a day nor a time")
    }
}

impl From<Due> for String {
    /// `2027-01-05`, or `2027-01-05T09:00:00+03:00`.
    fn from(due: Due) -> Self {
        let day = format_description!("[year]-[month]-[day]");
        let time = format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second][offset_hour sign:mandatory]:[offset_minute]"
        );
        let text = match due {
            Due::Day(date) => date.format(&day),
            Due::Time(moment) => moment.format(&time),
        };
        text.unwrap_or_default()
    }
}

impl List {
    /// The list in a file.
    ///
    /// # Errors
    /// It is none, or from a newer home. This says what, and nothing of what is
    /// in the list.
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        // A newer home may write more into it than this one knows.
        let version = serde_json::from_slice(bytes);
        if version.is_ok_and(|Version { version }| version != VERSION) {
            return Err("it is from another version of cave-home".to_owned());
        }
        let written: Written = serde_json::from_slice(bytes).map_err(|error| {
            let (line, column) = (error.line(), error.column());
            format!("it is not as your home writes it, at line {line}, column {column}")
        })?;
        let mut ids = HashSet::new();
        if !written.items.iter().all(|item| ids.insert(&item.uid)) {
            return Err("two of its entries have the same `uid`".to_owned());
        }
        Ok(Self {
            items: written.items,
        })
    }

    pub fn to_bytes(&self) -> serde_json::Result<Vec<u8>> {
        let written = Written {
            version: VERSION,
            items: self.items.clone(),
        };
        serde_json::to_vec_pretty(&written)
    }

    /// How many entries are left.
    pub fn left(&self) -> usize {
        let items = self.items.iter();
        items
            .filter(|item| item.status == Status::NeedsAction)
            .count()
    }

    /// How many bytes its texts have.
    pub fn length(&self) -> usize {
        let text = |item: &Item| {
            let description = item.description.as_ref().map_or(0, String::len);
            item.summary.len() + description
        };
        self.items.iter().map(text).sum()
    }

    /// Whether there is no room for one more entry.
    pub fn is_full(&self) -> bool {
        self.items.len() >= MOST || self.length() >= MOST_TEXT
    }

    /// Whether its texts are longer than they were `before`, and too long.
    pub fn is_too_long(&self, before: usize) -> bool {
        self.length() > before.max(MOST_TEXT)
    }

    /// Put one more at the end.
    pub fn add(&mut self, summary: String, due: Option<Due>, description: Option<String>) {
        self.items.push(Item {
            uid: Uuid::new_v4().to_string(),
            summary,
            status: Status::NeedsAction,
            due,
            description,
            completed: None,
        });
    }

    /// The first one with this id or this name (`_find_by_uid_or_summary`).
    fn find(&self, name: &str) -> Result<usize, Missing> {
        let mut items = self.items.iter();
        items
            .position(|item| item.uid == name || item.summary == name)
            .ok_or_else(|| Missing(name.to_owned()))
    }

    /// Make the `change` in the entry `name`. It was done `now`, if it is done.
    pub fn update(
        &mut self,
        name: &str,
        change: Change,
        now: OffsetDateTime,
    ) -> Result<(), Missing> {
        let place = self.find(name)?;
        let Some(item) = self.items.get_mut(place) else {
            return Ok(());
        };
        if let Some(summary) = change.summary {
            item.summary = summary;
        }
        item.due = change.due.of(item.due);
        item.description = change.description.of(item.description.take());
        match change.status {
            Some(Status::Completed) if item.status != Status::Completed => {
                item.completed = Some(Due::Time(now));
            }
            Some(Status::NeedsAction) => item.completed = None,
            _ => {}
        }
        item.status = change.status.unwrap_or(item.status);
        Ok(())
    }

    /// Take out the entries `names`, or none if one of them is missing.
    pub fn remove(&mut self, names: &[String]) -> Result<(), Missing> {
        let places = names.iter().map(|name| self.find(name));
        let places: HashSet<usize> = places.collect::<Result<_, _>>()?;
        let mut place = 0..;
        self.items
            .retain(|_| place.next().is_none_or(|place| !places.contains(&place)));
        Ok(())
    }

    /// Take out what is done. Says whether there was any.
    pub fn remove_completed(&mut self) -> bool {
        let before = self.items.len();
        self.items.retain(|item| item.status != Status::Completed);
        self.items.len() < before
    }

    /// The entries of one of these, or all of them, as a service says them.
    pub fn said(&self, of: &[Status]) -> Value {
        let items = self.items.iter();
        let items = items.filter(|item| of.is_empty() || of.contains(&item.status));
        items.map(Item::said).collect()
    }
}

impl Item {
    fn said(&self) -> Value {
        let mut said = Map::from_iter([
            ("summary".to_owned(), json!(self.summary)),
            ("uid".to_owned(), json!(self.uid)),
            ("status".to_owned(), json!(self.status)),
        ]);
        let mut say = |name: &str, text: Option<String>| {
            said.extend(text.map(|text| (name.to_owned(), Value::String(text))));
        };
        say("due", self.due.map(Into::into));
        say("description", self.description.clone());
        say("completed", self.completed.map(Into::into));
        Value::Object(said)
    }
}

#[cfg(test)]
mod tests {
    use super::List;

    /// Somebody has an older home again, and the list needs nothing but the newer one.
    #[test]
    fn a_file_of_a_newer_home_is_told_from_a_damaged_one() {
        let error = |text: &str| List::read(text.as_bytes()).err().unwrap_or_default();
        for newer in [
            r#"{ "version": 2, "items": [] }"#,
            r#"{ "version": 2, "order": [], "items": [{ "id": 1, "who": "Ada" }] }"#,
        ] {
            let error = error(newer);
            assert_eq!(error, "it is from another version of cave-home", "{newer}");
        }
        let damaged = error(r#"{ "version": 1, "items": [{ "id": 1 }] }"#);
        assert!(damaged.contains("at line 1"), "{damaged}");
    }

    #[test]
    fn no_log_says_what_a_family_needs() {
        let mut list = List::default();
        list.add("Milk".to_owned(), None, None);
        assert_eq!(format!("{list:?}"), "List { items: 1, .. }");
    }
}
