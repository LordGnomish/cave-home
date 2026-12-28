// SPDX-License-Identifier: Apache-2.0
//! The same sentences, said here and to Home Assistant in the same home.
//!
//! `tests/compared/said.json` has the sentences and what they mean here, and
//! `answers.json` what Home Assistant 2026.12.3 has made of them
//! (`tools/compare.py`).

use crate::support::{Family, TestError, TestResult, in_short};
use cave_home_voice::Lang;
use cave_home_voice::home::{Heard, House, Plan, Told};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// The sentences of `lang`, and what is to become of them.
pub fn said(lang: Lang) -> Result<BTreeMap<String, String>, TestError> {
    let mut said: BTreeMap<String, BTreeMap<String, String>> =
        serde_json::from_str(include_str!("../compared/said.json"))?;
    Ok(said.remove(lang.code()).ok_or("not in this language")?)
}

#[test]
fn a_sentence_means_what_it_says() -> TestResult {
    let mut wrong = Vec::new();
    for lang in Lang::ALL {
        let family = Family::speaking(lang)?;
        let house = House::of(&family.home);
        for (said, meant) in said(lang)? {
            let heard = in_short(&house.hear(&said, lang));
            if heard != meant {
                wrong.push(format!("{said}: {heard}, and not {meant}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// What Home Assistant has made of a sentence.
#[derive(Deserialize)]
struct Answer {
    /// The services, what they are for, and what they are told.
    #[serde(default)]
    calls: Vec<(String, Vec<String>, Map<String, Value>)>,
    #[serde(default)]
    so: Vec<String>,
    #[serde(default)]
    not: Vec<String>,
}

impl Answer {
    fn does_nothing(&self) -> bool {
        self.calls.is_empty() && self.so.is_empty() && self.not.is_empty()
    }

    fn is_the_same_as(&self, heard: &Heard) -> bool {
        match heard {
            Heard::Do(plan) => self.calls_the_same_as(plan),
            Heard::Told(told) => {
                let with = |wanted: bool| -> Vec<&str> {
                    let mut things: Vec<&str> = told
                        .iter()
                        .filter_map(|told| match told {
                            Told::Is { thing, so } => (*so == Some(wanted)).then_some(&**thing),
                            Told::Warm { thing, .. } => wanted.then_some(&**thing),
                        })
                        .collect();
                    things.sort_unstable();
                    things
                };
                with(true) == self.so && with(false) == self.not
            }
            _ => self.does_nothing(),
        }
    }

    fn calls_the_same_as(&self, plan: &Plan) -> bool {
        let ours = plan.calls.iter().map(|call| {
            let mut things = call.entities.clone();
            things.sort();
            let service = format!("{}.{}", call.domain, call.service);
            (service, things, call.data.clone())
        });
        ours.eq(self.calls.iter().cloned())
    }
}

/// Where Home Assistant does something, and here something else happens. Each
/// has a row in ADR-040.
const OTHERWISE: &[(&str, &[&str])] = &[
    (
        "a door or a garage opens only after a question",
        &[
            "garaj kapısını aç",
            "open the garage door",
            "schließ die Haustür auf",
            "unlock the front door",
            "öffne das Garagentor",
            "öffne die Haustür",
            "ön kapının kilidini aç",
        ],
    ),
    (
        "what a thing cannot do is said, and it is not asked for something else",
        &[
            "set the bath to -5 degrees",
            "set the bath to 45 degrees",
            "set the counter to 40 percent",
            "set the garage door to 50 percent",
            "set the right blind to 30 percent",
        ],
    ),
    (
        "a \"not\" is not passed over",
        &["don't turn on the counter"],
    ),
];

/// Where Home Assistant does something, the same happens here, but for what is
/// meant to be otherwise. Where it does nothing, more may be understood here.
#[test]
fn what_home_assistant_understands_is_the_same_here() -> TestResult {
    let answers: BTreeMap<String, BTreeMap<String, Answer>> =
        serde_json::from_str(include_str!("../compared/answers.json"))?;
    let mut otherwise = Vec::new();
    for lang in Lang::ALL {
        let family = Family::speaking(lang)?;
        let house = House::of(&family.home);
        let answers = answers.get(lang.code()).ok_or("not in this language")?;
        assert!(said(lang)?.keys().eq(answers.keys()), "ask it once more");
        for (said, answer) in answers {
            if !answer.does_nothing() && !answer.is_the_same_as(&house.hear(said, lang)) {
                otherwise.push(said.as_str());
            }
        }
    }
    let mut meant: Vec<&str> = OTHERWISE
        .iter()
        .flat_map(|(_, said)| said.iter().copied())
        .collect();
    meant.sort_unstable();
    otherwise.sort_unstable();
    assert_eq!(otherwise, meant);
    Ok(())
}
