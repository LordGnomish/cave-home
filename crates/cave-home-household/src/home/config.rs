// SPDX-License-Identifier: Apache-2.0
//! Which lists a home has.

use super::ListsError;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListsConfig {
    pub lists: Vec<ListConfig>,
}

/// One list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListConfig {
    /// It is `todo.<id>` in the home, whatever its name is later, and its file is
    /// `<id>.json`.
    pub id: String,
    /// What the family calls it.
    pub name: String,
}

impl ListsConfig {
    pub(super) fn check(&self) -> Result<(), ListsError> {
        let mut ids = BTreeSet::new();
        for list in &self.lists {
            let id = &list.id;
            let is_letter = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_';
            let is_id = !id.is_empty()
                && id.len() <= 64
                && id.bytes().all(is_letter)
                && !id.starts_with('_')
                && !id.ends_with('_')
                && !id.contains("__");
            if !is_id {
                return Err(ListsError::Id(id.clone()));
            }
            if list.name.trim().is_empty() {
                return Err(ListsError::NoName);
            }
            if !ids.insert(id) {
                return Err(ListsError::SameId(id.clone()));
            }
        }
        Ok(())
    }
}
