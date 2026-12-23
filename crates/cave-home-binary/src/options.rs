// SPDX-License-Identifier: Apache-2.0
//! The settings of the household for a home that runs as a service.
//!
//! The package has them in one file, [`PATH`], as options of `cave-home run`.
//! systemd reads it (systemd.exec(5), `EnvironmentFile=`) and puts the options
//! into the command; the home itself never does. `cave-home config` reads it in
//! the same way, so that a person can look for a slip before the home has to
//! start with it.

use crate::cli::{self, Command, ParseError};
use crate::config::ConfigLayer;
use std::fmt;
use std::io::ErrorKind;
use std::path::Path;

/// Where the package puts the file.
pub const PATH: &str = "/etc/default/cave-home";

/// What the options are called in it.
const NAME: &str = "CAVE_HOME_OPTIONS";

/// Why the file cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    Unreadable(ErrorKind),
    /// The quotes around the options are not one pair.
    Quotes,
    /// One of the options is not right.
    Option(ParseError),
    /// It is right, and does not start a home.
    NotForAHome(String),
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(reason) => write!(f, "the file cannot be read ({reason})"),
            Self::Quotes => write!(
                f,
                "after `{NAME}=` come the options, with one `\"` before the first and one after \
                 the last"
            ),
            Self::Option(error) => error.fmt(f),
            Self::NotForAHome(option) => write!(f, "`{option}` starts no home: leave it out"),
        }
    }
}

impl std::error::Error for Trouble {}

/// The settings in the file at `path`, `None` if there is no such file.
///
/// # Errors
/// The home would not start with it.
pub fn read(path: &Path) -> Result<Option<ConfigLayer>, Trouble> {
    match std::fs::read_to_string(path) {
        Ok(text) => in_text(&text).map(Some),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Trouble::Unreadable(error.kind())),
    }
}

/// The settings in `text`, the content of the file.
///
/// # Errors
/// The home would not start with it.
pub fn in_text(text: &str) -> Result<ConfigLayer, Trouble> {
    let mut values = text.lines().rev().filter_map(|line| {
        let (name, value) = line.split_once('=')?;
        (name.trim() == NAME).then(|| value.trim())
    });
    let options = without_quotes(values.next().unwrap_or_default()).ok_or(Trouble::Quotes)?;
    // systemd parts them where there is space, whatever is around it.
    let words: Vec<String> = std::iter::once("run")
        .chain(options.split_whitespace())
        .map(str::to_owned)
        .collect();
    match cli::parse(&words) {
        Ok(Command::Run { flags }) => Ok(*flags),
        Ok(_) => {
            let is_other = |word: &&String| ["--plan", "--help", "-h"].contains(&word.as_str());
            let option = words.iter().find(is_other).cloned();
            Err(Trouble::NotForAHome(option.unwrap_or_default()))
        }
        Err(error) => Err(Trouble::Option(error)),
    }
}

/// `value` without the pair of quotes around it, if it has one. `None` if it
/// has any others.
fn without_quotes(value: &str) -> Option<&str> {
    let quotes = ['"', '\''];
    let inside = quotes.into_iter().find_map(|quote| {
        let rest = value.strip_prefix(quote)?;
        rest.strip_suffix(quote)
    });
    let inside = inside.unwrap_or(value);
    (!inside.contains(quotes)).then_some(inside)
}
