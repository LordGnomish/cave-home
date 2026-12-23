// SPDX-License-Identifier: Apache-2.0
//! Names (RFC 1035, 3.1 and 4.1.4).

use super::Broken;
use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};

/// The most bytes a name has in a message, with the empty label at its end.
const LONGEST: usize = 255;
/// The most bytes a label has.
const LONGEST_LABEL: usize = 63;

/// A name, as it is in a message: labels with their length in front, without
/// the empty one at the end. Large and small ASCII letters are the same; a
/// device can have any other character in its name, a dot as well.
#[derive(Debug, Clone)]
pub struct Name {
    bytes: Vec<u8>,
}

impl Name {
    /// The name with the parts between the dots of `text`. A part that is too
    /// long for a label is cut.
    pub fn of(text: &str) -> Self {
        let mut bytes = Vec::with_capacity(text.len() + 1);
        for part in text.split('.').filter(|part| !part.is_empty()) {
            push_label(&mut bytes, part.as_bytes());
        }
        Self { bytes }
    }

    /// The name that begins at `at` in `message`, and where the next thing
    /// begins.
    pub fn read(message: &[u8], at: usize) -> Result<(Self, usize), Broken> {
        let mut bytes = Vec::new();
        let mut here = at;
        // Where the name goes on behind it, once it has pointed elsewhere.
        let mut next = None;
        // A pointer leads to before everything read so far, so it ends.
        let mut before = at;
        loop {
            let length = *message.get(here).ok_or(Broken::CutOff)?;
            match length {
                0 => return Ok((Self { bytes }, next.unwrap_or(here + 1))),
                1..=63 => {
                    let end = here + 1 + usize::from(length);
                    let label = message.get(here + 1..end).ok_or(Broken::CutOff)?;
                    if bytes.len() + label.len() + 2 > LONGEST {
                        return Err(Broken::Name);
                    }
                    push_label(&mut bytes, label);
                    here = end;
                }
                0xc0.. => {
                    let low = *message.get(here + 1).ok_or(Broken::CutOff)?;
                    let target = usize::from(u16::from_be_bytes([length & 0x3f, low]));
                    if target >= before {
                        return Err(Broken::Name);
                    }
                    next = next.or(Some(here + 2));
                    before = target;
                    here = target;
                }
                _ => return Err(Broken::Name),
            }
        }
    }

    /// The labels, first to last.
    pub fn labels(&self) -> impl Iterator<Item = &[u8]> {
        let mut rest = self.bytes.as_slice();
        std::iter::from_fn(move || {
            let (length, behind) = rest.split_first()?;
            let (label, behind) = behind.split_at_checked(usize::from(*length))?;
            rest = behind;
            Some(label)
        })
    }

    /// The first label, as text: what a device is called in "Hall._hue._tcp.local".
    pub fn first(&self) -> String {
        self.labels()
            .next()
            .map(|label| String::from_utf8_lossy(label).into_owned())
            .unwrap_or_default()
    }

    /// Whether this is one label in front of `parent`.
    pub fn is_directly_in(&self, parent: &Self) -> bool {
        self.labels().next().is_some_and(|label| {
            self.bytes
                .get(label.len() + 1..)
                .is_some_and(|rest| rest.eq_ignore_ascii_case(&parent.bytes))
        })
    }

    /// The bytes of the name without the empty label.
    pub(super) fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

fn push_label(bytes: &mut Vec<u8>, label: &[u8]) {
    let label = label.get(..LONGEST_LABEL).unwrap_or(label);
    if let Ok(length) = u8::try_from(label.len()) {
        bytes.push(length);
        bytes.extend(label);
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (at, label) in self.labels().enumerate() {
            if at > 0 {
                f.write_str(".")?;
            }
            f.write_str(&String::from_utf8_lossy(label))?;
        }
        Ok(())
    }
}

// The length of a label is at most 63 and no letter, so all bytes can be
// compared in the same way.
impl PartialEq for Name {
    fn eq(&self, other: &Self) -> bool {
        self.bytes.eq_ignore_ascii_case(&other.bytes)
    }
}

impl Eq for Name {}

impl Hash for Name {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for byte in &self.bytes {
            state.write_u8(byte.to_ascii_lowercase());
        }
    }
}

impl Ord for Name {
    fn cmp(&self, other: &Self) -> Ordering {
        let small = |name: &Self| name.bytes.to_ascii_lowercase();
        small(self).cmp(&small(other))
    }
}

impl PartialOrd for Name {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
