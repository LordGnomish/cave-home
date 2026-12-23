// SPDX-License-Identifier: Apache-2.0
//! Who listens to which topic.
//!
//! The broker is asked for every topic once, however many things listen to it,
//! and hands out what it has kept of the topic each time it is asked. So a
//! listener that is new hears what was kept, and the others do not hear it a
//! second time.

use crate::fields::Problem;
use cave_home_mqtt::broker::topic::topic_matches;
use std::collections::{HashMap, VecDeque};

/// The number of a thing.
pub type Number = u64;

/// The most things that listen to one topic: with each message on it all of
/// them have something to do.
const MOST_LISTENERS: usize = 256;
/// The most filters with a wildcard. Each of them is looked at with every
/// message.
const MOST_WILDCARDS: usize = 64;

struct Listener {
    number: Number,
    /// Whether it waits for what the broker has kept.
    is_new: bool,
}

#[derive(Default)]
pub struct Routes {
    topics: HashMap<String, Vec<Listener>>,
    wildcards: HashMap<String, Vec<Listener>>,
    /// The filters the broker has still to be asked for: those that are new,
    /// and those it is asked for once more.
    new: VecDeque<String>,
    again: VecDeque<String>,
    /// Those nobody listens to any more.
    over: Vec<String>,
}

fn is_wildcard(filter: &str) -> bool {
    filter.contains(['+', '#'])
}

impl Routes {
    /// Whether there is room for `number` to listen to `filters`.
    pub fn check(&self, filters: &[String], number: Number) -> Result<(), Problem> {
        let mut wildcards = self.wildcards.len();
        for filter in filters {
            let table = self.table(filter);
            let listeners = table.get(filter);
            let is_full = listeners.is_some_and(|listeners| {
                listeners.len() >= MOST_LISTENERS
                    && !listeners.iter().any(|known| known.number == number)
            });
            wildcards += usize::from(is_wildcard(filter) && listeners.is_none());
            if is_full || (is_wildcard(filter) && wildcards > MOST_WILDCARDS) {
                return Err(Problem::ListenersFull);
            }
        }
        Ok(())
    }

    fn table(&self, filter: &str) -> &HashMap<String, Vec<Listener>> {
        if is_wildcard(filter) {
            &self.wildcards
        } else {
            &self.topics
        }
    }

    fn table_mut(&mut self, filter: &str) -> &mut HashMap<String, Vec<Listener>> {
        if is_wildcard(filter) {
            &mut self.wildcards
        } else {
            &mut self.topics
        }
    }

    /// Have `number` listen to `filters`, and to nothing of `before` that is
    /// not among them.
    pub fn listen(&mut self, number: Number, filters: &[String], before: &[String]) {
        for filter in before.iter().filter(|filter| !filters.contains(filter)) {
            let table = self.table_mut(filter);
            let Some(listeners) = table.get_mut(filter) else {
                continue;
            };
            listeners.retain(|listener| listener.number != number);
            if listeners.is_empty() {
                table.remove(filter);
                self.over.push(filter.clone());
            }
        }
        for filter in filters.iter().filter(|filter| !before.contains(filter)) {
            let listeners = self.table_mut(filter).entry(filter.clone()).or_default();
            listeners.push(Listener {
                number,
                is_new: true,
            });
            self.over.retain(|over| over != filter);
            if !self.new.contains(filter) {
                self.new.push_back(filter.clone());
            }
        }
    }

    /// Ask for everything once more: messages got lost.
    pub fn ask_again(&mut self) {
        let mut filters = Vec::new();
        for (filter, listeners) in self.topics.iter_mut().chain(&mut self.wildcards) {
            for listener in listeners {
                listener.is_new = true;
            }
            filters.push(filter.clone());
        }
        filters.sort_unstable();
        self.again = filters.into();
    }

    /// Whether there is something to be asked for once more.
    pub fn is_waiting(&self) -> bool {
        !self.again.is_empty()
    }

    /// The next filter that somebody has just begun to listen to.
    pub fn next_new(&mut self) -> Option<String> {
        while let Some(filter) = self.new.pop_front() {
            if self.table(&filter).contains_key(&filter) {
                return Some(filter);
            }
        }
        None
    }

    /// The next filter to ask the broker for once more.
    pub fn next_again(&mut self) -> Option<String> {
        while let Some(filter) = self.again.pop_front() {
            if self.table(&filter).contains_key(&filter) {
                return Some(filter);
            }
        }
        None
    }

    /// The filters the broker need not send anything for any more.
    pub fn take_over(&mut self) -> Vec<String> {
        std::mem::take(&mut self.over)
    }

    /// Those who are to hear a message on `topic`, each with the filters it is
    /// for. `is_kept`: the broker had kept it.
    pub fn listeners(&mut self, topic: &str, is_kept: bool) -> Vec<(Number, Vec<String>)> {
        let mut found: Vec<(Number, Vec<String>)> = Vec::new();
        let mut add = |filter: &str, listeners: &mut Vec<Listener>, is_exact: bool| {
            for listener in listeners {
                if is_kept && !listener.is_new {
                    continue;
                }
                // There is one kept message for a topic, and any number of
                // them for a wildcard.
                listener.is_new = is_kept && !is_exact;
                match found
                    .iter_mut()
                    .find(|(number, _)| *number == listener.number)
                {
                    Some((_, filters)) => filters.push(filter.to_owned()),
                    None => found.push((listener.number, vec![filter.to_owned()])),
                }
            }
        };
        if let Some(listeners) = self.topics.get_mut(topic) {
            add(topic, listeners, true);
        }
        for (filter, listeners) in &mut self.wildcards {
            if topic_matches(filter, topic) {
                add(filter, listeners, false);
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filters(list: &[&str]) -> Vec<String> {
        list.iter().map(|filter| (*filter).to_owned()).collect()
    }

    fn numbers(routes: &mut Routes, topic: &str, is_kept: bool) -> Vec<Number> {
        let found = routes.listeners(topic, is_kept);
        found.into_iter().map(|(number, _)| number).collect()
    }

    #[test]
    fn what_was_kept_is_for_those_who_are_new() {
        let mut routes = Routes::default();
        routes.listen(1, &filters(&["a", "b"]), &[]);
        assert_eq!(routes.next_new().as_deref(), Some("a"));
        assert_eq!(routes.next_new().as_deref(), Some("b"));
        assert_eq!(routes.next_new(), None);
        assert_eq!(numbers(&mut routes, "a", true), [1]);
        assert!(numbers(&mut routes, "a", true).is_empty());
        routes.listen(2, &filters(&["a"]), &[]);
        assert_eq!(routes.next_new().as_deref(), Some("a"));
        assert_eq!(numbers(&mut routes, "a", true), [2]);
        assert_eq!(numbers(&mut routes, "a", false), [1, 2]);
        // Something new was said on b before what was kept arrived.
        assert_eq!(numbers(&mut routes, "b", false), [1]);
        assert!(numbers(&mut routes, "b", true).is_empty());
        routes.ask_again();
        assert_eq!(numbers(&mut routes, "a", true), [1, 2]);
        assert_eq!(routes.next_new(), None);
        assert_eq!(routes.next_again().as_deref(), Some("a"));
        assert!(routes.is_waiting());
        assert_eq!(routes.next_again().as_deref(), Some("b"));
        assert!(!routes.is_waiting());
    }

    #[test]
    fn a_topic_nobody_listens_to_is_over() {
        let mut routes = Routes::default();
        routes.listen(1, &filters(&["a", "b/+"]), &[]);
        routes.listen(2, &filters(&["a"]), &[]);
        while routes.next_new().is_some() {}
        routes.listen(1, &filters(&["c"]), &filters(&["a", "b/+"]));
        assert_eq!(routes.take_over(), ["b/+"]);
        assert!(numbers(&mut routes, "b/1", false).is_empty());
        assert_eq!(numbers(&mut routes, "a", false), [2]);
        routes.listen(2, &[], &filters(&["a"]));
        // It is wanted again before anybody was told.
        routes.listen(3, &filters(&["a"]), &[]);
        assert_eq!(routes.take_over(), [] as [&str; 0]);
    }

    #[test]
    fn a_topic_has_room_for_so_many() {
        let mut routes = Routes::default();
        let topic = filters(&["a"]);
        for number in 0..256 {
            assert_eq!(routes.check(&topic, number), Ok(()));
            routes.listen(number, &topic, &[]);
        }
        assert_eq!(routes.check(&topic, 5), Ok(()));
        assert_eq!(routes.check(&topic, 256), Err(Problem::ListenersFull));
        for number in 0..64 {
            let filter = filters(&[&format!("{number}/+")]);
            assert_eq!(routes.check(&filter, 1), Ok(()));
            routes.listen(1, &filter, &[]);
        }
        assert_eq!(
            routes.check(&filters(&["x/#"]), 1),
            Err(Problem::ListenersFull)
        );
        assert_eq!(routes.check(&filters(&["5/+"]), 2), Ok(()));
    }
}
