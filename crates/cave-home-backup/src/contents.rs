// SPDX-License-Identifier: Apache-2.0
//! What a copy says about itself.
//!
//! A copy is a `tar` archive, encrypted in the `age` format
//! (<https://age-encryption.org/v1>). In the archive are, in this order:
//!
//! 1. [`HEAD`], a [`Head`]: who has made it, and when. It comes first, so that
//!    a program that is too old says so at once.
//! 2. The files and folders of the home, below [`HOME`].
//! 3. [`LIST`], a [`Contents`]: what is in the copy, with sizes and SHA-256
//!    sums. A copy without it is not whole.
//!
//! A file that has changed while it was copied is in there more than once. The
//! last one counts, for `tar` as well. A file of the archive that the list does
//! not name has gone while the copy was made, and does not belong to the home.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

/// The number of this form of a copy. A program that changes it so that an
/// older one would restore something else than a whole home counts it up.
pub const FORMAT: u32 = 1;

pub const HEAD: &str = "about.json";
pub const LIST: &str = "contents.json";
pub const HOME: &str = "home";

/// Who makes copies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct About {
    /// The version of the program: `1.4.0`, or `1.4.0+20261224100000.5756b98` for
    /// that of a commit after it.
    pub program: String,
    /// What the home is called.
    pub home: String,
}

/// The beginning of a copy. What a later format adds is not an error here: its
/// number is what counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Head {
    pub format: u32,
    pub program: String,
    pub home: String,
    pub made: Timestamp,
}

/// What is in a copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contents {
    /// The version of the program that has made it.
    pub program: String,
    /// What the home is called.
    pub home: String,
    pub made: Timestamp,
    /// The files and folders, each folder before what is in it.
    pub items: Vec<Item>,
    /// What of the home is not in it, because a link led to something that was
    /// not there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
    /// How many more there are that are not named.
    #[serde(default)]
    pub left_out_more: usize,
}

impl Contents {
    /// When it was made, for a person in the time zone of this computer.
    #[must_use]
    pub fn when(&self) -> String {
        when(self.made)
    }

    /// What is not in it, as a sentence, if there is something.
    #[must_use]
    pub fn warning(&self) -> Option<String> {
        warning(&self.left_out, self.left_out_more)
    }

    /// The same for a home that was restored from it, where nothing can be done
    /// about it any more.
    #[must_use]
    pub fn lacks(&self) -> Option<String> {
        let (names, is) = named(&self.left_out, self.left_out_more)?;
        Some(format!(
            "{names} {is} not in this copy of your home: a disk was missing when it was made. An \
             older copy may have it"
        ))
    }

    /// How many files there are.
    #[must_use]
    pub fn files(&self) -> usize {
        self.items.iter().filter(|item| !item.is_folder()).count()
    }

    /// How many bytes they have.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.items.iter().map(|item| item.bytes).sum()
    }
}

/// How many of the links that lead nowhere are named.
pub const NAMED: usize = 3;

/// The names of what a copy lacks, and `more`, and whether that `is` one thing or
/// `are` several.
fn named(left_out: &[String], more: usize) -> Option<(String, &'static str)> {
    let mut names: Vec<String> = left_out.iter().map(|name| format!("`{name}`")).collect();
    if more > 0 {
        names.push(format!("{more} more"));
    }
    let last = names.pop()?;
    Some(if names.is_empty() {
        (last, "is")
    } else {
        (format!("{} and {last}", names.join(", ")), "are")
    })
}

/// What the family has to do about a copy without `left_out` and `more`.
pub fn warning(left_out: &[String], more: usize) -> Option<String> {
    let (names, is) = named(left_out, more)?;
    let lead = if is == "is" { "it leads" } else { "they lead" };
    Some(format!(
        "{names} {is} not in this copy of your home, because {lead} to a place that is not there \
         — connect the disk that is missing, or delete the link"
    ))
}

/// `time` for a person in the time zone of this computer.
pub fn when(time: Timestamp) -> String {
    let time = jiff::tz::TimeZone::system().to_datetime(time);
    time.strftime("%-d %B %Y, %H:%M").to_string()
}

/// A file or a folder of the home.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// Where it is in the data folder.
    #[serde(with = "path")]
    pub path: PathBuf,
    /// Its permissions, as chmod(1) counts them.
    pub mode: u32,
    /// How large a file is. A folder has 0.
    pub bytes: u64,
    /// The SHA-256 sum of a file. A folder has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

impl Item {
    #[must_use]
    pub const fn is_folder(&self) -> bool {
        self.sha256.is_none()
    }
}

/// A path as a text, or as a list of bytes if it is none.
mod path {
    use super::{OsStrExt, OsString, OsStringExt, Path, PathBuf};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(untagged)]
    enum Name {
        Text(String),
        Bytes(Vec<u8>),
    }

    pub fn serialize<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
        let name = path.to_str().map_or_else(
            || Name::Bytes(path.as_os_str().as_bytes().to_owned()),
            |text| Name::Text(text.to_owned()),
        );
        name.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PathBuf, D::Error> {
        Ok(match Name::deserialize(deserializer)? {
            Name::Text(text) => PathBuf::from(text),
            Name::Bytes(bytes) => PathBuf::from(OsString::from_vec(bytes)),
        })
    }
}

/// The three numbers and the rest of a version (<https://semver.org>).
fn parts(version: &str) -> Option<([u64; 3], Option<&str>)> {
    let version = version.split('+').next()?;
    let (numbers, before) = match version.split_once('-') {
        Some((numbers, before)) => (numbers, Some(before)),
        None => (version, None),
    };
    let mut found = [0; 3];
    let mut numbers = numbers.split('.');
    for number in &mut found {
        *number = numbers.next()?.parse().ok()?;
    }
    numbers.next().is_none().then_some((found, before))
}

/// When the commit was made of which a package is, as packaging/version.sh writes
/// it: `20261224100000` of `1.4.0+20261224100000.5756b98`.
fn time_of(version: &str) -> Option<&str> {
    let (_, build) = version.split_once('+')?;
    let time = build.split('.').next()?;
    let is_time = time.len() == 14 && time.bytes().all(|sign| sign.is_ascii_digit());
    is_time.then_some(time)
}

/// Whether the version `theirs` is newer than `ours`. One that is no version
/// is newer: nobody knows what it writes. Of two versions before the same
/// release the one with another name counts as newer.
///
/// Packages of commits have the number of the release before them and a time.
/// They come after that release, and the later one is newer.
pub fn is_newer(theirs: &str, ours: &str) -> bool {
    if theirs == ours {
        return false;
    }
    // Nothing, for a release, comes before every time.
    let is_later = time_of(theirs) > time_of(ours);
    let (Some((theirs, theirs_before)), Some((ours, ours_before))) = (parts(theirs), parts(ours))
    else {
        return true;
    };
    match theirs.cmp(&ours) {
        std::cmp::Ordering::Equal => match (theirs_before, ours_before) {
            (None, None) => is_later,
            (Some(_), None) => false,
            (None, Some(_)) => true,
            (Some(theirs), Some(ours)) => theirs != ours || is_later,
        },
        order => order.is_gt(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Item, is_newer};
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    #[test]
    fn versions_are_compared_by_their_numbers() {
        for (theirs, ours, newer) in [
            ("0.0.0", "0.0.0", false),
            ("0.1.0", "0.0.9", true),
            ("0.9.0", "0.10.0", false),
            ("1.0.0", "1.0.0-rc.1", true),
            ("1.0.0-rc.1", "1.0.0", false),
            ("1.0.0-rc.2", "1.0.0-rc.1", true),
            ("1.0.0+abc", "1.0.0", false),
            // This is no time.
            ("1.0.0+2027.abc", "1.0.0", false),
            // Packages of commits: the time in them is the only difference.
            (
                "0.0.0+20261224100000.abc",
                "0.0.0+20261224100000.abc",
                false,
            ),
            ("0.0.0+20261224100000.abc", "0.0.0+20261224095959.def", true),
            (
                "0.0.0+20261224095959.def",
                "0.0.0+20261224100000.abc",
                false,
            ),
            (
                "0.0.0+20261224100000.abc",
                "0.0.0+20261224100000.def",
                false,
            ),
            ("0.0.0+20261224100000.abc", "0.1.0", false),
            ("0.1.0", "0.0.0+20261224100000.abc", true),
            // A package of a commit comes after the release with its number.
            ("1.0.0+20270101000000.abc", "1.0.0", true),
            ("1.0.0", "1.0.0+20270101000000.abc", false),
            (
                "1.0.0-rc.1+20270101000001.a",
                "1.0.0-rc.1+20270101000000.b",
                true,
            ),
            (
                "1.0.0-rc.1+20270101000000.b",
                "1.0.0-rc.1+20270101000001.a",
                false,
            ),
            ("1.0.0-rc.1+20270101000001.a", "1.0.0", false),
            ("yesterday", "1.0.0", true),
            ("1.0", "1.0.0", true),
        ] {
            assert_eq!(is_newer(theirs, ours), newer, "{theirs} {ours}");
        }
    }

    /// The list is there for a person too, so a name is a text if it can be.
    #[test]
    fn a_name_is_a_text_unless_it_is_none() -> Result<(), serde_json::Error> {
        for (name, written) in [
            (b"k\xc3\xb6y".to_vec(), "\"köy\""),
            (vec![255, 47, 65], "[255,47,65]"),
        ] {
            let item = Item {
                path: OsString::from_vec(name).into(),
                mode: 0o600,
                bytes: 0,
                sha256: None,
            };
            let text = serde_json::to_string(&item)?;
            assert_eq!(
                text,
                format!("{{\"path\":{written},\"mode\":384,\"bytes\":0}}")
            );
            assert_eq!(serde_json::from_str::<Item>(&text)?, item);
        }
        Ok(())
    }
}
