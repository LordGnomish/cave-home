// SPDX-License-Identifier: Apache-2.0
//! A siren (`components/mqtt/siren.py`, `components/siren/__init__.py`).
//!
//! It hears and says more than on and off in JSON, unless it has a template for
//! what it is told.

use super::part::OnOff;
use super::{Around, Kind, Look, NOTHING, Told, heard, is_assumed, worded};
use crate::fields::{Fields, Problem, needed};
use crate::template::{Said, Template};
use crate::text;
use crate::wish::{AskError, Wish};
use cave_home_hub::command::Siren as SirenWish;
use cave_home_hub::feature::siren::{DURATION, TONES, TURN_OFF, TURN_ON, VOLUME_SET};
use minijinja::Value;
use serde_json::{Map, Value as Json, json};

/// Names the templates for a command can use.
const COMMAND_NAMES: [&str; 4] = ["state", "tone", "duration", "volume_level"];

/// How it sounds. What is not known is `null`.
#[derive(Clone, Default)]
struct Sound {
    tone: Json,
    duration: Json,
    volume: Json,
}

#[derive(Clone)]
pub struct Siren {
    /// As the device has written them: each can be a text or a number.
    tones: Vec<Json>,
    has_duration: bool,
    has_volume: bool,
    command_topic: String,
    command_template: Option<Template>,
    off_template: Option<Template>,
    words: OnOff,
    state_topic: Option<String>,
    template: Option<Template>,
    /// What the device says for on and off.
    says: OnOff,
    is_assumed: bool,
    is_on: Option<bool>,
    sound: Sound,
}

impl Kind for Siren {
    const OWN_ATTRIBUTES: &'static [&'static str] =
        &["available_tones", "duration", "tone", "volume_level"];

    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let words = OnOff::read(fields)?;
        let or_the_same = |name, word: &str| {
            let said = fields.text(name)?.filter(|said| !said.is_empty());
            Ok(said.unwrap_or_else(|| word.to_owned()))
        };
        let state_topic = fields.heard_on("state_topic")?;
        let is_assumed = is_assumed(fields, state_topic.as_ref())?;
        let command_template = fields.template_with("command_template", &COMMAND_NAMES)?;
        let off_template = fields.template_with("command_off_template", &COMMAND_NAMES)?;
        // They are the names of tones, and what else stands there is none.
        fields.texts("available_tones")?;
        let tones = fields.list("available_tones").unwrap_or_default();
        Ok(Self {
            tones: tones.into_iter().cloned().collect(),
            has_duration: fields.is("support_duration", true)?,
            has_volume: fields.is("support_volume_set", true)?,
            command_topic: needed("command_topic", fields.told_on("command_topic")?)?,
            off_template: off_template.or_else(|| command_template.clone()),
            command_template,
            says: OnOff {
                on: or_the_same("state_on", &words.on)?,
                off: or_the_same("state_off", &words.off)?,
            },
            words,
            state_topic,
            template: fields.template("state_value_template")?,
            is_assumed,
            is_on: is_assumed.then_some(false),
            sound: Sound::default(),
        })
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        self.state_topic.iter().map(|topic| (&**topic, 0)).collect()
    }

    fn hear(&mut self, _part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        let text = heard(self.template.as_ref(), said, around)?;
        if self.says.hear(&text, &mut self.is_on).is_some() {
            return Some(());
        }
        let mut object: Map<String, Json> = serde_json::from_str(&text).ok()?;
        if let Some(Json::String(state)) = object.remove("state") {
            // Another word there does not change the rest.
            let _ = self.says.hear(&state, &mut self.is_on);
        }
        self.sound = self.heard_sound(&object)?;
        Some(())
    }

    fn look(&self) -> Look {
        let state = self.is_on.map(|is_on| if is_on { "on" } else { "off" });
        let mut features = TURN_ON | TURN_OFF;
        let mut look = Look::new(state).assumed(self.is_assumed);
        if self.has_duration {
            features |= DURATION;
            look = look.with("duration", self.sound.duration.clone());
        }
        if self.has_volume {
            features |= VOLUME_SET;
            look = look.with("volume_level", self.sound.volume.clone());
        }
        if !self.tones.is_empty() {
            features |= TONES;
            look = look
                .with("tone", self.sound.tone.clone())
                .with("available_tones", self.tones.clone());
        }
        look.with("supported_features", features)
    }

    fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        let Wish::Siren(wish) = wish else {
            return Err(AskError::NotSupported);
        };
        let mut wanted = Vec::new();
        if let SirenWish::On {
            tone,
            duration,
            volume,
        } = wish
        {
            if let Some(tone) = tone {
                wanted.push(("tone", self.tone(tone).ok_or(AskError::Value)?));
            }
            if let Some(duration) = duration.filter(|_| self.has_duration) {
                wanted.push(("duration", json!(duration.as_secs())));
            }
            if let Some(volume) = volume.filter(|_| self.has_volume) {
                wanted.push(("volume_level", json!(volume)));
            }
        }
        let is_on = *wish != SirenWish::Off;
        let payload = self.payload(is_on, &wanted, around)?;
        if self.is_assumed {
            self.is_on = Some(is_on);
            for (name, value) in wanted {
                match name {
                    "tone" => self.sound.tone = value,
                    "duration" => self.sound.duration = value,
                    _ => self.sound.volume = value,
                }
            }
        }
        // That is how a template says that there is nothing to tell.
        let is_nothing = payload.is_empty() || payload == NOTHING;
        let told = (!is_nothing).then(|| (self.command_topic.clone(), payload));
        Ok(told.into_iter().collect())
    }

    fn take_over(&mut self, before: &Self) {
        self.is_on = before.is_on.or(self.is_on);
        self.sound = before.sound.clone();
    }
}

impl Siren {
    /// The tone that is called `name`, as the device has written it.
    fn tone(&self, name: &str) -> Option<Json> {
        let mut tones = self.tones.iter();
        tones
            .find(|tone| text::json(tone).as_deref() == Some(name))
            .cloned()
    }

    /// What the device is told: its template, or JSON with the state first.
    fn payload(
        &self,
        is_on: bool,
        wanted: &[(&'static str, Json)],
        around: &Around<'_>,
    ) -> Result<String, AskError> {
        let word = self.words.word(is_on);
        let template = if is_on {
            &self.command_template
        } else {
            &self.off_template
        };
        if template.is_none() {
            let state = ("state", json!(word));
            let fields = std::iter::once(&state).chain(wanted);
            let fields: Vec<String> = fields
                .map(|(name, value)| format!("\"{name}\":{value}"))
                .collect();
            return Ok(format!("{{{}}}", fields.join(",")));
        }
        let wanted = wanted.iter();
        let own = wanted.map(|(name, value)| (*name, Value::from_serialize(value)));
        let state = [("state", Value::from(word))];
        worded(template.as_ref(), word, around, own.chain(state))
    }

    /// How it sounds after it has said `object`. `None` if there is something
    /// else in it, or a sound it does not have.
    fn heard_sound(&self, object: &Map<String, Json>) -> Option<Sound> {
        let said = Fields(object);
        let mut sound = self.sound.clone();
        let known = ["tone", "duration", "volume_level"];
        if object.keys().any(|name| !known.contains(&&**name)) {
            return None;
        }
        if let Some(tone) = said.text("tone").ok()? {
            if !self.tones.is_empty() {
                sound.tone = self.tone(&tone)?;
            }
        }
        if let Some(duration) = said.count("duration", 0).ok()? {
            sound.duration = json!(duration);
        }
        if let Some(volume) = said.number("volume_level").ok()? {
            sound.volume = (0.0..=1.0).contains(&volume).then(|| json!(volume))?;
        }
        Some(sound)
    }
}
