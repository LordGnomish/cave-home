// SPDX-License-Identifier: Apache-2.0
//! From the bus to the recorder, without the bus ever waiting for a disk.

use crate::store::{Description, Value};

use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;

/// What the bus has said about an entity.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub entity_id: Arc<str>,
    /// When, by the clock that nobody sets.
    pub steady: i64,
    /// `None` when the entity was removed.
    pub state: Option<Arc<str>>,
    /// Whether it says that it is nobody's business: a password, or who is at
    /// home. Then the state is not in here.
    pub is_private: bool,
    /// What a group is made of. It is as private as the most private of them.
    pub members: Vec<Arc<str>>,
    /// Whether there is to be a history of it. One that is not wanted is in
    /// here for what it says about others, or about what is written already.
    pub is_wanted: bool,
    pub description: Arc<Description>,
    /// The attributes that are kept, as far as it has them.
    pub parts: Vec<(&'static str, Value)>,
}

#[derive(Debug, Default)]
struct Content {
    /// In the order in which they came.
    reports: Vec<Report>,
    /// The last one of each entity since there was no place in `reports`.
    latest: HashMap<Arc<str>, (usize, Report)>,
    /// How many have come since there was no place.
    count: usize,
    lost: u64,
}

/// Reports that wait to be written down. There is place for so many, and for
/// the last one of every entity: so what is lost was the state for a short
/// time only.
#[derive(Debug)]
pub struct Inbox {
    size: usize,
    content: Mutex<Content>,
}

impl Inbox {
    pub fn new(size: usize) -> Self {
        Self {
            size,
            content: Mutex::default(),
        }
    }

    /// Whoever takes or puts something holds the lock for as long as it takes
    /// to move a pointer.
    pub fn put(&self, report: Report) {
        let mut content = self.content.lock();
        if content.reports.len() < self.size {
            content.reports.push(report);
            return;
        }
        content.count += 1;
        let place = (content.count, report);
        let before = content.latest.insert(place.1.entity_id.clone(), place);
        content.lost += u64::from(before.is_some());
    }

    /// All there are, in the order in which they came.
    pub fn take(&self) -> Vec<Report> {
        let mut content = self.content.lock();
        let mut reports = std::mem::take(&mut content.reports);
        let latest = std::mem::take(&mut content.latest);
        content.count = 0;
        drop(content);
        let mut latest: Vec<_> = latest.into_values().collect();
        latest.sort_unstable_by_key(|(count, _)| *count);
        reports.extend(latest.into_iter().map(|(_, report)| report));
        reports
    }

    /// How many were lost since the start.
    pub fn lost(&self) -> u64 {
        self.content.lock().lost
    }
}
