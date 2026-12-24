// SPDX-License-Identifier: Apache-2.0
//! Secrets in the words of others.
//!
//! A message of this crate never has one in it. But some readers get a text
//! with the secrets in it and show what is wrong there, and a device may say in
//! the log where it has tried to connect.

use crate::problem::shown;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::net::Ipv6Addr;

/// From this length on, in characters, a secret is one wherever it stands, and
/// so is as much of its beginning. A shorter one is a word: `471` is not in
/// `4710`.
const LONG: usize = 8;

/// Words that a person may call a secret and that say nothing: they stand in
/// half of all messages.
const HARMLESS: [&str; 14] = [
    "admin",
    "bridge",
    "cave-home",
    "false",
    "home",
    "hub",
    "localhost",
    "no",
    "off",
    "on",
    "root",
    "true",
    "user",
    "yes",
];

/// What is not to be shown, by its first letter, the longest first.
#[derive(Clone, Default)]
pub struct Hiding(HashMap<char, Vec<Hidden>>);

#[derive(Clone)]
struct Hidden {
    text: String,
    /// How many characters it has.
    length: usize,
    /// What stands in its place.
    instead: String,
}

impl Hiding {
    /// Both are names and what is behind them.
    pub fn of(secrets: Vec<(String, String)>, variables: Vec<(String, String)>) -> Self {
        let mut all: HashMap<char, Vec<Hidden>> = HashMap::new();
        let mut hide = |text: String, instead: String| {
            let length = text.chars().count();
            let Some(first) = text.chars().next().filter(|_| length > 2) else {
                return;
            };
            if HARMLESS.iter().any(|word| word.eq_ignore_ascii_case(&text)) {
                return;
            }
            let hidden = all.entry(first).or_default();
            if hidden.iter().all(|earlier| earlier.text != text) {
                hidden.push(Hidden {
                    text,
                    length,
                    instead,
                });
            }
        };
        for (name, text) in secrets {
            let instead = format!("the secret {}", shown(&name));
            for form in as_addresses(&text) {
                hide(form, instead.clone());
            }
            hide(in_one_line(&text), instead.clone());
            hide(text, instead);
        }
        for (name, text) in variables {
            // A short one is a port or a time zone more often than a secret.
            if text.chars().count() >= LONG {
                let instead = format!("the environment variable {}", shown(&name));
                for form in as_addresses(&text) {
                    hide(form, instead.clone());
                }
                hide(in_one_line(&text), instead.clone());
                hide(text, instead);
            }
        }
        for hidden in all.values_mut() {
            hidden.sort_by_key(|found| Reverse(found.length));
        }
        Self(all)
    }

    /// Has everything that `other` hides be hidden here as well.
    pub fn add(&mut self, other: &Self) {
        for (first, others) in &other.0 {
            let hidden = self.0.entry(*first).or_default();
            for one in others {
                if hidden.iter().all(|earlier| earlier.text != one.text) {
                    hidden.push(one.clone());
                }
            }
            hidden.sort_by_key(|found| Reverse(found.length));
        }
    }

    /// `words` with a name in the place of everything that is not to be shown.
    pub fn from(&self, words: &str) -> String {
        let mut said = String::with_capacity(words.len());
        let mut before = None;
        let mut rest = words;
        while let Some(first) = rest.chars().next() {
            let length = if let Some((hidden, length)) = self.at(before, first, rest) {
                said.push_str(&hidden.instead);
                length
            } else {
                said.push(first);
                first.len_utf8()
            };
            let (done, after) = rest.split_at(length);
            before = done.chars().next_back();
            rest = after;
        }
        said
    }

    /// What `rest` begins with, and how many bytes of it that is.
    fn at(&self, before: Option<char>, first: char, rest: &str) -> Option<(&Hidden, usize)> {
        let hidden = self.0.get(&first)?;
        let is_whole = |found: &&Hidden| {
            rest.strip_prefix(found.text.as_str()).is_some_and(|after| {
                let next_to_it = [before, after.chars().next()];
                let mut next_to_it = next_to_it.into_iter().flatten();
                found.length >= LONG || !next_to_it.any(char::is_alphanumeric)
            })
        };
        if let Some(found) = hidden.iter().find(is_whole) {
            return Some((found, found.text.len()));
        }
        // Whoever shows a long text cuts it.
        let begins = hidden.iter().filter_map(|found| {
            let same = found.text.chars().zip(rest.chars());
            let same = same.take_while(|(one, other)| one == other);
            let (count, length) = same.fold((0, 0), |(count, length), (c, _)| {
                (count + 1, length + c.len_utf8())
            });
            let after = &rest[length..];
            let is_cut = after.is_empty() || after.starts_with('…') || after.starts_with("...");
            (count >= LONG && is_cut).then_some((found, length))
        });
        begins.max_by_key(|(_, length)| *length)
    }
}

/// How an adapter writes `text` if it is the address of a device: without
/// `http://`, in small letters, and with or without the port. Nothing if it is no
/// address.
fn as_addresses(text: &str) -> Vec<String> {
    let place = text.trim();
    let place = place.split_once("://").map_or(place, |(_, place)| place);
    let place = place.strip_suffix('/').unwrap_or(place);
    if place.contains(char::is_whitespace) {
        return Vec::new();
    }
    let is_port = |port: &str| port.parse::<u16>().is_ok();
    let host = match place.rsplit_once(':') {
        // The colons of `2001:db8::1` have no port behind them.
        Some((host, port)) if is_port(port) && (!host.contains(':') || host.ends_with(']')) => host,
        _ => place,
    };
    let bare = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'));
    let bare = bare.unwrap_or(host);
    let mut forms = vec![place.to_owned(), host.to_owned(), bare.to_owned()];
    forms.extend(bare.parse::<Ipv6Addr>().map(|number| number.to_string()));
    let small: Vec<String> = forms.iter().map(|form| form.to_ascii_lowercase()).collect();
    forms.extend(small);
    forms
}

/// As a text of several lines stands in a message.
fn in_one_line(text: &str) -> String {
    let words = text.split(|c: char| c.is_whitespace() || c.is_control());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    words.join(" ")
}
