// SPDX-License-Identifier: Apache-2.0
//! The settings of the household for a home that runs as a service.
//!
//! The package has them in one file, [`PATH`], as options of `cave-home run`.
//! systemd reads it (systemd.exec(5), `EnvironmentFile=`) and puts the options
//! into the command (systemd.service(5), "Command lines"); the home itself never does. `cave-home config` reads it in
//! the same way, so that a person can look for a slip before the home has to
//! start with it.

use crate::cli::{self, Command, ParseError};
use crate::config::{Config, ConfigLayer};
use crate::server::not_for_a_home;
use std::fmt;
use std::io::ErrorKind;
use std::iter::Peekable;
use std::path::Path;
use std::str::Chars;

/// Where the package puts the file.
pub const PATH: &str = "/etc/default/cave-home";

/// What the options are called in it.
const NAME: &str = "CAVE_HOME_OPTIONS";

/// Why the file cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    Unreadable(ErrorKind),
    /// This remark can take the options with it.
    Remark(String),
    /// One of the options is not right.
    Option(ParseError),
    /// It is right, and does not start a home.
    NotForAHome(String),
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(reason) => write!(f, "the file cannot be read ({reason})"),
            Self::Remark(remark) => write!(
                f,
                "the remark `{remark}` ends with a `\\`, and with that the line below it may not \
                 count: leave the `\\` out"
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
    match std::fs::read(path) {
        // A letter that is none makes no difference in a remark, and is a slip
        // in an option.
        Ok(text) => in_text(&String::from_utf8_lossy(&text)).map(Some),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Trouble::Unreadable(error.kind())),
    }
}

/// The settings in `text`, the content of the file.
///
/// # Errors
/// The home would not start with it.
pub fn in_text(text: &str) -> Result<ConfigLayer, Trouble> {
    if let Some(remark) = remark_that_goes_on(text) {
        return Err(Trouble::Remark(remark.to_owned()));
    }
    let words: Vec<String> = std::iter::once("run".to_owned())
        .chain(words_in(text))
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

/// A remark that ends with a backslash, right before the options. systemd took
/// the next line for a part of it before version 254, and Debian 12 has 252.
fn remark_that_goes_on(text: &str) -> Option<&str> {
    let mut lines = text
        .split('\n')
        .map(|line| line.trim_start_matches(is_space));
    let mut before = lines.next()?;
    lines.find_map(|line| {
        let remark = std::mem::replace(&mut before, line);
        let goes_on = remark.starts_with(['#', ';']) && remark.ends_with('\\');
        (goes_on && line.starts_with(NAME)).then_some(remark)
    })
}

/// Whether there is space at `c` for systemd. One that a web page has put
/// between two words is a letter like any other.
const fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

const fn ends_line(c: char) -> bool {
    matches!(c, '\n' | '\r')
}

/// The options in `text` as the service gets them, a word for each.
#[must_use]
pub fn words_in(text: &str) -> Vec<String> {
    let mut left = text.chars().peekable();
    let mut options = String::new();
    while let Some(&first) = left.peek() {
        if is_space(first) {
            left.next();
        } else if matches!(first, '#' | ';') {
            rest_of_line(&mut left);
        } else {
            let mut name = String::new();
            let ends = left.by_ref().find(|&c| {
                let ends = c == '=' || ends_line(c);
                if !ends {
                    name.push(c);
                }
                ends
            });
            if ends == Some('=') {
                let value = value(&mut left);
                // The last one counts.
                if name.trim_end_matches(is_space) == NAME {
                    options = value;
                }
            }
        }
    }
    parted(&options)
}

/// The line of the file that gives the service these `words`, the other way round
/// than [`words_in`].
#[must_use]
pub fn line_for(words: &[String]) -> String {
    let is_plain = |c: char| c.is_alphanumeric() || "/._-:=,".contains(c);
    let mut options = String::new();
    for word in words {
        if !options.is_empty() {
            options.push(' ');
        }
        if !word.is_empty() && word.chars().all(is_plain) {
            options.push_str(word);
        } else {
            let word = word.replace('\\', r"\\").replace('"', "\\\"");
            options.extend(["\"", &word, "\""]);
        }
    }
    let mut line = format!("{NAME}=\"");
    for c in options.chars() {
        if matches!(c, '"' | '\\' | '`' | '$') {
            line.push('\\');
        }
        line.push(c);
    }
    line.push_str("\"\n");
    line
}

type Letters<'a> = Peekable<Chars<'a>>;

fn rest_of_line(left: &mut Letters<'_>) {
    left.by_ref().find(|&c| ends_line(c));
}

/// What stands behind the `=`: parts in quotes and without, one after the
/// other, up to the end of the line. Quotes that do not end are no mistake for
/// systemd.
fn value(left: &mut Letters<'_>) -> String {
    let mut value = String::new();
    while let Some(first) = left.next() {
        match first {
            c if ends_line(c) => break,
            '\'' => value.extend(left.by_ref().take_while(|&c| c != '\'')),
            '"' => in_double_quotes(left, &mut value),
            c if is_space(c) => {}
            // Without quotes it goes to the end of the line.
            c => {
                let mut bare = String::new();
                let mut next = Some(c);
                while let Some(c) = next.filter(|&c| !ends_line(c)) {
                    // A line that goes on in the next one.
                    let c = if c == '\\' { left.next() } else { Some(c) };
                    bare.extend(c.filter(|&c| !ends_line(c)));
                    next = left.next();
                }
                value.push_str(bare.trim_end_matches(is_space));
                break;
            }
        }
    }
    value
}

fn in_double_quotes(left: &mut Letters<'_>, value: &mut String) {
    while let Some(c) = left.next().filter(|&c| c != '"') {
        if c != '\\' {
            value.push(c);
            continue;
        }
        match left.next() {
            Some('\n') | None => {}
            Some(c) => {
                if !matches!(c, '"' | '\\' | '`' | '$') {
                    value.push('\\');
                }
                value.push(c);
            }
        }
    }
}

/// The words of `options`: there is space between them, except in quotes.
fn parted(options: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut left = options.chars();
    while let Some(c) = left.next() {
        if quote == Some(c) {
            quote = None;
        } else if c == '\\' {
            word.get_or_insert_default().extend(left.next());
        } else if quote.is_none() && matches!(c, '"' | '\'') {
            quote = Some(c);
            word.get_or_insert_default();
        } else if quote.is_none() && is_space(c) {
            words.extend(word.take());
        } else {
            word.get_or_insert_default().push(c);
        }
    }
    words.extend(word);
    words
}

/// Why a service cannot open one of the ports in `config`, `None` if it can.
/// The ports below `first` are not for it ([`first_port`]).
#[must_use]
pub fn refused_port(config: &Config, first: u16) -> Option<String> {
    let ports = [
        (config.bind_port, "--port"),
        (config.device_port, "--device-port"),
        (config.portal_port, "--portal-port"),
    ];
    let (port, option) = ports.into_iter().find(|(port, _)| *port < first)?;
    Some(not_for_a_home(port, option))
}

/// The first port that every program may open (ip(7),
/// `ip_unprivileged_port_start`).
#[must_use]
pub fn first_port() -> u16 {
    let said = std::fs::read_to_string("/proc/sys/net/ipv4/ip_unprivileged_port_start");
    let first = said.ok().and_then(|text| text.trim().parse().ok());
    first.unwrap_or(1024)
}
