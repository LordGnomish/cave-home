// SPDX-License-Identifier: Apache-2.0
//! What the log says about announcements: one line each time something begins,
//! with the topic and the reason, and nothing else a device has said.

use std::collections::HashMap;
use std::fmt::Display;

/// How many things the log says something about at the same time. Whoever
/// announces a thousand things nobody can use does not fill the disk with it.
const MOST: usize = 256;

#[derive(Default)]
pub struct Notes {
    /// What was said about what, until it is no longer so.
    said: HashMap<String, String>,
    is_full: bool,
}

impl Notes {
    /// Say once that `what` is not shown because of `why`.
    pub fn say(&mut self, what: &str, why: &impl Display) {
        let why = why.to_string();
        if self.said.get(what) == Some(&why) {
            return;
        }
        if self.said.len() >= MOST && !self.said.contains_key(what) {
            if !self.is_full {
                self.is_full = true;
                tracing::warn!(
                    target: "cave_home_mqtt_discovery",
                    "more devices than these cannot be shown in your home, and are not named here"
                );
            }
            return;
        }
        tracing::warn!(
            target: "cave_home_mqtt_discovery",
            "the device at `{what}` cannot be shown in your home as it introduces itself: {why}"
        );
        self.said.insert(what.to_owned(), why);
    }

    /// `what` is not so any more, and is said again if it begins once more.
    pub fn forget(&mut self, what: &str) {
        self.said.remove(what);
        self.is_full = self.is_full && self.said.len() >= MOST;
    }

    /// The same for everything whose name begins like this.
    pub fn forget_all(&mut self, beginning: &str) {
        self.said.retain(|what, _| !what.starts_with(beginning));
    }
}
