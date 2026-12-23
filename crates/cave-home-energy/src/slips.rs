// SPDX-License-Identifier: Apache-2.0
//! Names of sensors that a household has written down, and that its home does
//! not have.

use cave_home_hub::Home;
use std::collections::BTreeSet;
use time::{Duration, OffsetDateTime};

/// How long a sensor may be missing before that is told. After a start the
/// devices come one after the other.
pub const PATIENCE: Duration = Duration::minutes(10);

/// Tells of each name once.
#[derive(Debug, Clone)]
pub struct Slips {
    /// Since when somebody looks.
    since: OffsetDateTime,
    told: BTreeSet<String>,
}

impl Slips {
    #[must_use]
    pub const fn since(now: OffsetDateTime) -> Self {
        Self {
            since: now,
            told: BTreeSet::new(),
        }
    }

    /// Those of `names` that `home` does not have `now`, and that nobody has read
    /// about yet. There are none before some time has passed.
    pub fn find<'n>(
        &mut self,
        home: &Home,
        now: OffsetDateTime,
        names: impl IntoIterator<Item = &'n String>,
    ) -> Vec<&'n String> {
        if now - self.since < PATIENCE {
            return Vec::new();
        }
        let states = home.states();
        let names = names.into_iter();
        names
            .filter(|name| states.get(name).is_none() && self.told.insert((*name).clone()))
            .collect()
    }
}
