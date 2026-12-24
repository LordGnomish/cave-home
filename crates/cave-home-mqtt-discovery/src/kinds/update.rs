// SPDX-License-Identifier: Apache-2.0
//! The program of a device, and whether there is a newer one
//! (`components/mqtt/update.py`, `components/update/__init__.py`).

use super::{Around, Kind, LONGEST, Look, Told, heard, heard_if_there};
use crate::entity::page;
use crate::fields::{Fields, Problem};
use crate::template::{Said, Template};
use crate::wish::{AskError, Wish};
use crate::{classes, version};
use cave_home_hub::feature::update::INSTALL;
use serde_json::{Map, Value as Json};

/// It says how far it is (`UpdateEntityFeature.PROGRESS`).
const PROGRESS: u32 = 4;

/// The numbers of the parts, in the order in which they are heard.
const STATE: u8 = 0;
const LATEST: u8 = 1;

/// The most characters of what is new that are shown.
const LONGEST_SUMMARY: usize = 255;

/// The most bytes of an address.
const LONGEST_PAGE: usize = 2048;

/// What a device can say about its program in one message.
const KNOWN: [&str; 8] = [
    "installed_version",
    "latest_version",
    "title",
    "release_summary",
    "release_url",
    "entity_picture",
    "in_progress",
    "update_percentage",
];

#[derive(Clone)]
pub struct Update {
    class: Option<&'static str>,
    digits: u32,
    command_topic: Option<String>,
    /// What it is told to begin.
    word: Option<String>,
    state_topic: Option<String>,
    template: Option<Template>,
    latest_topic: Option<String>,
    latest_template: Option<Template>,
    title: Option<String>,
    summary: Option<String>,
    page: Option<String>,
    picture: Option<String>,
    installed: Option<String>,
    latest: Option<String>,
    is_under_way: bool,
    /// How far it is, in percent: `null` if nobody knows.
    progress: Json,
}

impl Kind for Update {
    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        Ok(Self {
            class: fields.one_of("device_class", &classes::UPDATE)?,
            digits: fields.count("display_precision", 0)?.unwrap_or(0),
            command_topic: fields.told_on("command_topic")?,
            word: fields.text("payload_install")?,
            state_topic: fields.heard_on("state_topic")?,
            template: fields.template("value_template")?,
            latest_topic: fields.heard_on("latest_version_topic")?,
            latest_template: fields.template("latest_version_template")?,
            title: fields.text("title")?,
            summary: fields.text("release_summary")?,
            page: fields.text("release_url")?,
            picture: None,
            installed: None,
            latest: None,
            is_under_way: false,
            progress: Json::Null,
        })
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        [(&self.state_topic, STATE), (&self.latest_topic, LATEST)]
            .into_iter()
            .filter_map(|(topic, part)| Some((topic.as_deref()?, part)))
            .collect()
    }

    fn hear(&mut self, part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        if part == LATEST {
            let text = heard(self.latest_template.as_ref(), said, around);
            let is_word = |text: &String| (1..=LONGEST).contains(&text.len());
            self.latest = Some(text.filter(is_word)?);
            return Some(());
        }
        let text = heard_if_there(self.template.as_ref(), said, around)?;
        if text.is_empty() {
            return None;
        }
        if let Ok(object) = serde_json::from_str::<Map<String, Json>>(&text) {
            return self.hear_all(&object).ok();
        }
        self.installed = Some(text)
            .filter(|text| text.len() <= LONGEST)
            .or_else(|| self.installed.take());
        Some(())
    }

    fn look(&self) -> Look {
        let state = self
            .installed
            .as_ref()
            .zip(self.latest.as_ref())
            .map(|(installed, latest)| {
                // Where nobody can tell, another one is a newer one.
                let is_newer = || version::is_newer(latest, installed).unwrap_or(true);
                let is_newer = latest != installed && is_newer();
                if is_newer { "on" } else { "off" }
            });
        let summary = self.summary.as_ref();
        let summary = summary.map(|text| text.chars().take(LONGEST_SUMMARY).collect::<String>());
        let progress = self.is_under_way.then(|| self.progress.clone());
        let install = self.command_topic.as_ref().map_or(0, |_| INSTALL);
        Look::new(state)
            .with("auto_update", false)
            .with("display_precision", self.digits)
            .with("installed_version", self.installed.clone())
            .with("in_progress", self.is_under_way)
            .with("latest_version", self.latest.clone())
            .with("release_summary", summary)
            .with("release_url", self.page.clone())
            .with("skipped_version", Json::Null)
            .with("title", self.title.clone())
            .with("update_percentage", progress)
            .with("supported_features", PROGRESS | install)
            .with_some("device_class", self.class)
            .with_some("entity_picture", self.picture.clone())
    }

    fn ask(&mut self, wish: &Wish, _around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        if *wish != Wish::Install {
            return Err(AskError::NotSupported);
        }
        let told = self.command_topic.clone().zip(self.word.clone());
        // Whether it has begun, it says itself.
        Ok(vec![told.ok_or(AskError::NotSupported)?])
    }

    fn take_over(&mut self, before: &Self) {
        self.installed.clone_from(&before.installed);
        self.latest.clone_from(&before.latest);
        self.is_under_way = before.is_under_way;
        self.progress.clone_from(&before.progress);
        self.picture.clone_from(&before.picture);
    }
}

impl Update {
    /// Take in a message with several values, or nothing of it if one of them
    /// cannot be used.
    fn hear_all(&mut self, object: &Map<String, Json>) -> Result<(), Problem> {
        if object.keys().any(|name| !KNOWN.contains(&&**name)) {
            return Err(Problem::NotReadable);
        }
        let said = Fields(object);
        let mut new = self.clone();
        for (name, value) in [
            ("installed_version", &mut new.installed),
            ("latest_version", &mut new.latest),
            ("title", &mut new.title),
            ("release_summary", &mut new.summary),
        ] {
            if let Some(mut text) = said.text(name)? {
                if name == "release_summary" {
                    text = text.chars().take(LONGEST_SUMMARY).collect();
                } else if text.len() > LONGEST {
                    return Err(Problem::Value(name));
                }
                *value = Some(text);
            }
        }
        for (name, value) in [
            ("release_url", &mut new.page),
            ("entity_picture", &mut new.picture),
        ] {
            if let Some(address) = page(said, name)? {
                if address.len() > LONGEST_PAGE {
                    return Err(Problem::Value(name));
                }
                *value = Some(address);
            }
        }
        if let Some(progress) = said.get("update_percentage") {
            let percent = progress.as_f64();
            let is_percent = percent.is_some_and(|percent| (0.0..=100.0).contains(&percent));
            if !is_percent && !progress.is_null() {
                return Err(Problem::Value("update_percentage"));
            }
            new.progress = progress.clone();
            new.is_under_way = is_percent;
        }
        new.is_under_way = said.is("in_progress", new.is_under_way)?;
        *self = new;
        Ok(())
    }
}
