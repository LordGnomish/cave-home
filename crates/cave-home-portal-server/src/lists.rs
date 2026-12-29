// SPDX-License-Identifier: Apache-2.0
//! The lists of the home for their pages: what is on them, and what somebody
//! writes there. The services of the home do it (`todo.get_items` and the
//! others), so a page can do what a rule can.

use crate::days::cut;
use crate::refusal::Refusal;
use crate::view::moment;
use cave_home_hub::{Clock, Home};
use cave_home_portal::moment::Moment;
use cave_home_portal::page::{Due, ListEntry, ListLink, Problem};
use cave_home_portal::serving::{LONGEST_ENTRY, ListWish, field};
use serde_json::{Value, json};
use time::format_description::well_known::{Iso8601, Rfc3339};
use time::{Date, OffsetDateTime};

/// The most entries on a page.
const MOST: usize = 500;

const DOMAIN: &str = "todo";

/// One list of the home.
pub struct List {
    entity: String,
    pub id: String,
    pub name: String,
}

/// The ways to all of them, in the order of their ids.
pub fn links(home: &Home) -> Vec<ListLink> {
    let lists = home.states().all(Some(DOMAIN));
    let link = |list: &cave_home_hub::State| {
        let (_, id) = list.entity_id.split_once('.')?;
        Some(ListLink {
            id: id.to_owned(),
            name: list.name(),
        })
    };
    lists.iter().filter_map(link).collect()
}

impl List {
    /// The list `id` of `home`, `None` if it has none.
    pub fn of(home: &Home, id: &str) -> Option<Self> {
        let entity = format!("{DOMAIN}.{id}");
        let state = home.states().get(&entity)?;
        Some(Self {
            entity,
            id: id.to_owned(),
            name: state.name(),
        })
    }

    /// What is on it, `None` if the home cannot read it.
    async fn items(&self, home: &Home) -> Option<Vec<Value>> {
        // The home would write a line into the log each time that it is asked for
        // one that is not available.
        if home.states().get(&self.entity)?.state == "unavailable" {
            return None;
        }
        let data = json!({ "entity_id": self.entity });
        let services = home.services();
        let answer = services.call(DOMAIN, "get_items", Some(data), None, true);
        match answer
            .await
            .ok()??
            .get_mut(&self.entity)?
            .get_mut("items")?
            .take()
        {
            Value::Array(items) => Some(items),
            _ => None,
        }
    }

    /// What the page shows of it, and whether that is all: what is left as it
    /// came, and behind it what is done, the newest first.
    pub async fn entries(&self, home: &Home) -> Option<(Vec<ListEntry>, bool)> {
        let items = self.items(home).await?;
        Some(sorted(&items, home.clock()))
    }

    /// Do what the form of the page asks for: `field` has its fields.
    ///
    /// Whoever presses a button of an entry that is gone meanwhile gets what they
    /// want, or finds the page without it. An entry that is on the list and still
    /// to do is not written down once more.
    ///
    /// # Errors
    /// The form is not one of the page, or the home has not done it.
    pub async fn carry_out<'f>(
        &self,
        home: &Home,
        field: impl Fn(&str) -> Option<&'f str>,
    ) -> Result<(), Refusal> {
        let wish = field(field::ACTION).and_then(ListWish::from_word);
        let wish = wish.ok_or(Problem::OldPage)?;
        let items = self.items(home).await.ok_or(Problem::Hub)?;
        let text = |item: &Value, name: &str| item[name].as_str().unwrap_or_default().to_owned();
        let (service, mut data) = match wish {
            ListWish::Add => {
                let name = field(field::NAME).ok_or(Problem::OldPage)?.trim();
                if name.chars().count() > LONGEST_ENTRY {
                    return Err(Problem::OldPage.into());
                }
                let small = name.to_lowercase();
                let is_there = items.iter().any(|item| {
                    item["status"] == "needs_action"
                        && text(item, "summary").to_lowercase() == small
                });
                if name.is_empty() || is_there {
                    return Ok(());
                }
                ("add_item", json!({ "item": name }))
            }
            ListWish::RemoveDone => ("remove_completed_items", json!({})),
            ListWish::TickOff | ListWish::PutBack | ListWish::Remove => {
                let id = field(field::ENTRY).ok_or(Problem::OldPage)?;
                if !items.iter().any(|item| item["uid"] == id) {
                    return Ok(());
                }
                match wish {
                    ListWish::Remove => ("remove_item", json!({ "item": id })),
                    ListWish::TickOff => {
                        ("update_item", json!({ "item": id, "status": "completed" }))
                    }
                    _ => (
                        "update_item",
                        json!({ "item": id, "status": "needs_action" }),
                    ),
                }
            }
        };
        data["entity_id"] = json!(self.entity);
        let services = home.services();
        let done = services.call(DOMAIN, service, Some(data), None, false);
        let done = done.await.map(drop);
        done.map_err(|error| Refusal::because(Problem::Hub, &error))
    }
}

fn sorted(items: &[Value], clock: &Clock) -> (Vec<ListEntry>, bool) {
    let is_done = |item: &&Value| item["status"] == "completed";
    let (mut done, mut all): (Vec<_>, Vec<_>) = items.iter().partition(is_done);
    let when = |item: &Value| {
        let when = item["completed"].as_str();
        when.and_then(|when| OffsetDateTime::parse(when, &Rfc3339).ok())
    };
    done.sort_by_key(|item| std::cmp::Reverse(when(item)));
    all.append(&mut done);
    let is_all = all.len() <= MOST;
    let entries = all.into_iter().take(MOST);
    (entries.map(|item| entry(item, clock)).collect(), is_all)
}

fn entry(item: &Value, clock: &Clock) -> ListEntry {
    let text = |name: &str| item[name].as_str();
    let about = text("description").filter(|about| !about.trim().is_empty());
    ListEntry {
        id: text("uid").unwrap_or_default().to_owned(),
        name: cut(text("summary").unwrap_or_default()),
        about: about.map(cut),
        due: text("due").and_then(|due| read(due, clock)),
        is_done: item["status"] == "completed",
    }
}

/// `2027-01-05`, or `2027-01-05T09:00:00+03:00`.
fn read(due: &str, clock: &Clock) -> Option<Due> {
    // A moment has a day in front as well, so it goes first.
    if let Ok(time) = OffsetDateTime::parse(due, &Rfc3339) {
        return Some(Due::Time(moment(clock, time)));
    }
    let day = Date::parse(due, &Iso8601::DATE).ok()?;
    Some(Due::Day(Moment {
        days_ago: (clock.now().date() - day).whole_days(),
        year: day.year(),
        month: day.month().into(),
        day: day.day(),
        hour: 0,
        minute: 0,
    }))
}

#[cfg(test)]
mod tests {
    use super::{MOST, sorted};
    use cave_home_hub::Clock;
    use serde_json::{Value, json};

    fn item(name: &str, completed: Option<&str>) -> Value {
        let status = completed.map_or("needs_action", |_| "completed");
        json!({ "uid": name, "summary": name, "status": status, "completed": completed })
    }

    #[test]
    fn what_was_ticked_off_last_is_on_top_of_what_is_done() {
        let items = [
            item("a", Some("2026-12-24T09:00:00+01:00")),
            item("b", None),
            item("c", Some("2026-12-24T08:30:00+00:00")),
            item("d", None),
        ];
        let (entries, is_all) = sorted(&items, &Clock::system());
        let names: Vec<_> = entries.iter().map(|entry| &*entry.name).collect();
        assert_eq!(names, ["b", "d", "c", "a"]);
        assert!(is_all);
    }

    /// What is left is on the page before what is done.
    #[test]
    fn a_page_has_so_many_entries_and_no_more() {
        for (more, is_everything) in [(0, true), (1, false)] {
            let mut items = vec![item("done", Some("2026-12-24T09:00:00+01:00")); 1 + more];
            items.extend(vec![item("left", None); MOST - 1]);
            let (entries, is_all) = sorted(&items, &Clock::system());
            assert_eq!(entries.len(), MOST);
            let done = entries.iter().filter(|entry| entry.is_done).count();
            assert_eq!((done, is_all), (1, is_everything));
        }
    }

    /// Some programs write a blank where nothing is.
    #[test]
    fn a_description_without_a_word_is_none() {
        let mut item = item("a", None);
        item["description"] = json!(" \n");
        let (entries, _) = sorted(&[item], &Clock::system());
        assert_eq!(entries.first().map(|entry| entry.about.clone()), Some(None));
    }
}
