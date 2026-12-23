// SPDX-License-Identifier: Apache-2.0
//! Who may read what is written on a topic, and who may write there.
//!
//! Nothing is open by itself: a topic nobody has been let into is closed to
//! everybody, and so is one that does not exist. The two cannot be told apart
//! from outside.

use std::collections::{BTreeMap, BTreeSet};

/// Some accounts, or everybody, also without signing in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Who {
    everybody: bool,
    names: BTreeSet<String>,
}

impl Who {
    /// Everybody who reaches the hub.
    #[must_use]
    pub const fn everybody() -> Self {
        Self {
            everybody: true,
            names: BTreeSet::new(),
        }
    }

    /// Those with an account of one of these `names`.
    #[must_use]
    pub fn named<N: Into<String>>(names: impl IntoIterator<Item = N>) -> Self {
        Self {
            everybody: false,
            names: names.into_iter().map(Into::into).collect(),
        }
    }

    /// Whether `account` is among them. `None` is somebody who has not signed
    /// in.
    #[must_use]
    pub fn includes(&self, account: Option<&str>) -> bool {
        self.everybody || account.is_some_and(|name| self.names.contains(name))
    }
}

/// Who may read and who may write, for each topic there is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Access {
    topics: BTreeMap<String, (Who, Who)>,
}

impl Access {
    /// Let `readers` read and `writers` write on `topic`, and nobody else.
    pub fn open(&mut self, topic: impl Into<String>, readers: Who, writers: Who) {
        self.topics.insert(topic.into(), (readers, writers));
    }

    /// Whether `account` may read `topic`.
    #[must_use]
    pub fn may_read(&self, topic: &str, account: Option<&str>) -> bool {
        self.topics
            .get(topic)
            .is_some_and(|(readers, _)| readers.includes(account))
    }

    /// Whether `account` may write on `topic`.
    #[must_use]
    pub fn may_write(&self, topic: &str, account: Option<&str>) -> bool {
        self.topics
            .get(topic)
            .is_some_and(|(_, writers)| writers.includes(account))
    }

    /// The topics there are, by name.
    pub fn topics(&self) -> impl Iterator<Item = &str> {
        self.topics.keys().map(String::as_str)
    }
}
