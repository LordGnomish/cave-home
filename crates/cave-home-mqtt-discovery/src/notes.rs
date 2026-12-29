// SPDX-License-Identifier: Apache-2.0
//! What the log says about announcements: one line each time something begins,
//! with the topic and the reason, and nothing else a device has said.

use crate::fields::Problem;
use std::collections::HashMap;

/// How many things the log says something about at the same time. Whoever
/// announces a thousand things nobody can use does not fill the disk with it.
const MOST: usize = 256;

/// The most characters of a topic in a line.
const LONGEST: usize = 200;

/// `topic` as it stands in a line. Whoever announces something can write what
/// they like there, a line break too.
pub fn on_one_line(topic: &str) -> String {
    let plain = |c: char| if c.is_control() { ' ' } else { c };
    topic.chars().map(plain).take(LONGEST).collect()
}

#[derive(Default)]
pub struct Notes {
    /// What was said about what, until it is no longer so.
    pub said: HashMap<String, String>,
    is_full: bool,
}

impl Notes {
    /// Say once that `what` is not shown because of `why`.
    pub fn say(&mut self, what: &str, why: &Problem) {
        self.say_for(what, what, why);
    }

    /// The same once for all that belongs to `whole`.
    pub fn say_for(&mut self, whole: &str, what: &str, why: &Problem) {
        let step = why.next_step();
        let (whole, what, why) = (on_one_line(whole), on_one_line(what), why.to_string());
        if self.said.get(&whole) == Some(&why) {
            return;
        }
        if self.said.len() >= MOST && !self.said.contains_key(&whole) {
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
            "the device at `{what}` cannot be shown in your home as it introduces itself: {why} — \
             {step}"
        );
        self.said.insert(whole, why);
    }

    /// `what` is not so any more, and is said again if it begins once more.
    pub fn forget(&mut self, what: &str) {
        self.said.remove(&on_one_line(what));
        self.look_for_room();
    }

    /// The same for everything whose name begins like this.
    pub fn forget_all(&mut self, beginning: &str) {
        self.said.retain(|what, _| !what.starts_with(beginning));
        self.look_for_room();
    }

    /// Once there is room again, it is said again when there is none.
    fn look_for_room(&mut self) {
        self.is_full = self.is_full && self.said.len() >= MOST;
    }
}
