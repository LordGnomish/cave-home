// SPDX-License-Identifier: Apache-2.0
//! What a TXT record says about a service (RFC 6763, 6).

use super::Broken;
use crate::text;

/// Keys with their values, in their order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Txt {
    entries: Vec<(String, Option<Vec<u8>>)>,
}

impl Txt {
    pub fn read(mut data: &[u8]) -> Result<Self, Broken> {
        let mut entries: Vec<(String, Option<Vec<u8>>)> = Vec::new();
        while let Some((length, rest)) = data.split_first() {
            let (entry, rest) = rest
                .split_at_checked(usize::from(*length))
                .ok_or(Broken::Record)?;
            data = rest;
            let mut parts = entry.splitn(2, |byte| *byte == b'=');
            let key = parts.next().unwrap_or_default();
            let key = String::from_utf8_lossy(key).to_ascii_lowercase();
            // An entry without a key says nothing, and the first of several
            // with the same key counts.
            if key.is_empty() || entries.iter().any(|(there, _)| *there == key) {
                continue;
            }
            entries.push((key, parts.next().map(<[u8]>::to_vec)));
        }
        Ok(Self { entries })
    }

    /// Whether the key is there, with a value or without.
    pub fn has(&self, key: &str) -> bool {
        self.entries
            .iter()
            .any(|(there, _)| there.eq_ignore_ascii_case(key))
    }

    /// The value as it is.
    pub fn value(&self, key: &str) -> Option<&[u8]> {
        self.entries
            .iter()
            .find(|(there, _)| there.eq_ignore_ascii_case(key))
            .and_then(|(_, value)| value.as_deref())
    }

    /// The value as text for people; nothing if there is none in it.
    pub fn text(&self, key: &str) -> Option<String> {
        text::clean(&String::from_utf8_lossy(self.value(key)?))
    }
}
