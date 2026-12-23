// SPDX-License-Identifier: Apache-2.0
//! What a device has said about itself, all of it.

use crate::im::{Attribute, AttributeReport};
use crate::tlv::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The clusters that say what a device is.
pub const DESCRIPTOR: u32 = 0x1D;
pub const BASIC: u32 = 0x28;
pub const BRIDGED: u32 = 0x39;

/// The features of a cluster, and the commands it understands: attributes that
/// every cluster has (7.13).
pub const FEATURES: u32 = 0xFFFC;
pub const COMMANDS: u32 = 0xFFF9;

/// The kinds of endpoints that are not a thing themselves.
const AGGREGATOR: u32 = 0x0E;
const BRIDGED_NODE: u32 = 0x13;

/// How many attributes are kept of one device, and how many things in a list. A
/// bridge with 200 lamps has 15000 of them.
const MOST_ATTRIBUTES: usize = 50_000;
const LONGEST_LIST: usize = 5_000;

#[derive(Debug, Clone, Default)]
pub struct Picture {
    all: BTreeMap<Attribute, Value>,
}

impl Picture {
    /// Take in what the device says. Returns whether anything is new.
    pub fn take(&mut self, reports: Vec<AttributeReport>) -> bool {
        let mut is_new = false;
        for report in reports {
            // A device may not want to tell something. What it has told before
            // stays.
            let Ok(value) = report.value else { continue };
            if report.is_added {
                if let Some(Value::Array(items)) = self.all.get_mut(&report.at) {
                    if items.len() < LONGEST_LIST {
                        items.push(value);
                        is_new = true;
                    }
                }
                continue;
            }
            if self.all.get(&report.at) == Some(&value) {
                continue;
            }
            if self.all.len() < MOST_ATTRIBUTES || self.all.contains_key(&report.at) {
                self.all.insert(report.at, value);
                is_new = true;
            }
        }
        is_new
    }

    pub fn get(&self, endpoint: u16, cluster: u32, attribute: u32) -> Option<&Value> {
        self.all.get(&Attribute {
            endpoint,
            cluster,
            attribute,
        })
    }

    pub fn number<N: TryFrom<i128>>(
        &self,
        endpoint: u16,
        cluster: u32,
        attribute: u32,
    ) -> Option<N> {
        self.get(endpoint, cluster, attribute)?.number()
    }

    /// A text as one short line, `None` if there is nothing in it.
    pub fn line(&self, endpoint: u16, cluster: u32, attribute: u32) -> Option<String> {
        one_line(self.get(endpoint, cluster, attribute)?.text()?)
    }

    /// The numbers in a list, or the first ones of the structures in it.
    fn numbers<N: TryFrom<i128>>(&self, endpoint: u16, attribute: u32) -> Vec<N> {
        let items = self.get(endpoint, DESCRIPTOR, attribute);
        let items = items.and_then(Value::items).unwrap_or_default();
        let number = |item: &Value| item.get(0).unwrap_or(item).number();
        items.iter().filter_map(number).collect()
    }

    /// What kinds of things `endpoint` says it is.
    pub fn kinds(&self, endpoint: u16) -> Vec<u32> {
        self.numbers(endpoint, 0)
    }

    pub fn parts(&self, endpoint: u16) -> Vec<u16> {
        self.numbers(endpoint, 3)
    }

    /// The endpoints the device has now. A bridge may have had others before.
    pub fn endpoints(&self) -> BTreeSet<u16> {
        self.parts(0).into_iter().chain([0]).collect()
    }

    pub fn is_bridged(&self, endpoint: u16) -> bool {
        self.kinds(endpoint).contains(&BRIDGED_NODE)
    }

    /// Whether the device has others behind it.
    pub fn is_bridge(&self) -> bool {
        let mut endpoints = self.endpoints().into_iter();
        endpoints.any(|endpoint| self.kinds(endpoint).contains(&AGGREGATOR))
    }

    /// The endpoint that stands for the thing `endpoint` is a part of, which is
    /// itself for most (`get_compose_parent` of Home Assistant).
    pub fn whole(&self, endpoint: u16) -> u16 {
        let is_whole = |other: &u16| {
            *other != 0
                && *other != endpoint
                && !self.kinds(*other).contains(&AGGREGATOR)
                && self.parts(*other).contains(&endpoint)
        };
        self.endpoints()
            .into_iter()
            .find(is_whole)
            .unwrap_or(endpoint)
    }

    /// Whether another endpoint has this attribute as well.
    pub fn is_repeated(&self, endpoint: u16, cluster: u32, attribute: u32) -> bool {
        let mut endpoints = self.endpoints().into_iter();
        endpoints.any(|other| other != endpoint && self.get(other, cluster, attribute).is_some())
    }
}

/// How many characters of a name are kept. A page breaks a name into lines
/// however long it is, and with this one a tile is still a tile among others.
const LONGEST: usize = 64;

/// `text` without line breaks and other characters that are no text, cut to
/// [`LONGEST`]. `None` if nothing is left.
pub fn one_line(text: &str) -> Option<String> {
    let text = text.replace(char::is_control, " ");
    let words: Vec<&str> = text.split_whitespace().collect();
    let line: String = words.join(" ").chars().take(LONGEST).collect();
    let line = line.trim_end();
    (!line.is_empty()).then(|| line.to_owned())
}
