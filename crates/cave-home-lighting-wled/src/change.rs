// SPDX-License-Identifier: Apache-2.0
//! What a light strip is told
//! (<https://kno.wled.ge/interfaces/json-api/#setting-new-values>).

use serde_json::{Map, Value, json};

/// What a command is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Target {
    /// The strip as a whole.
    Strip,
    /// The part with this number.
    Part(u8),
}

/// How a strip or a part of it is to be. What is `None` stays as it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Change {
    pub on: Option<bool>,
    pub brightness: Option<u8>,
    /// Red, green, blue and white.
    pub color: Option<[u8; 4]>,
    /// In the words of the device: from 0 to 255, or in Kelvin.
    pub temperature: Option<u16>,
    pub effect: Option<u8>,
    pub palette: Option<u8>,
    pub speed: Option<u8>,
    pub intensity: Option<u8>,
    /// How long it takes, in tenths of a second. Without it, as long as the
    /// device takes for everything.
    pub transition: Option<u16>,
}

impl Change {
    /// The message that asks for this change. The answer to it is the state
    /// the strip has then.
    ///
    /// A part that `is_alone` is the strip: its switch and its brightness are
    /// those of the whole, as in Home Assistant (`WLEDSegmentLight`,
    /// `components/wled/light.py`, release 2026.5.2).
    #[must_use]
    pub fn body(&self, target: Target, is_alone: bool) -> Value {
        let mut whole = Map::new();
        // The answer has the state in it.
        whole.insert("v".to_owned(), json!(true));
        put(&mut whole, "tt", self.transition);
        let Target::Part(id) = target else {
            put(&mut whole, "on", self.on);
            put(&mut whole, "bri", self.brightness);
            return Value::Object(whole);
        };
        let mut part = Map::new();
        part.insert("id".to_owned(), json!(id));
        put(&mut part, "on", self.on);
        if is_alone {
            put(&mut whole, "on", self.on);
            if self.on == Some(false) {
                return Value::Object(whole);
            }
            put(&mut whole, "bri", self.brightness);
            put(&mut part, "bri", self.brightness.map(|_| u8::MAX));
        } else {
            put(&mut part, "bri", self.brightness);
        }
        put(&mut part, "col", self.color.map(|color| [color]));
        put(&mut part, "cct", self.temperature);
        put(&mut part, "fx", self.effect);
        put(&mut part, "pal", self.palette);
        put(&mut part, "sx", self.speed);
        put(&mut part, "ix", self.intensity);
        whole.insert("seg".to_owned(), json!([part]));
        Value::Object(whole)
    }

    /// Whether nothing of `earlier` is left once this has been done too, so
    /// that `earlier` need not be done at all.
    #[must_use]
    pub const fn covers(&self, earlier: &Self) -> bool {
        const fn sets<T>(this: Option<&T>, earlier: Option<&T>) -> bool {
            this.is_some() || earlier.is_none()
        }
        sets(self.on.as_ref(), earlier.on.as_ref())
            && sets(self.brightness.as_ref(), earlier.brightness.as_ref())
            && sets(self.color.as_ref(), earlier.color.as_ref())
            && sets(self.temperature.as_ref(), earlier.temperature.as_ref())
            && sets(self.effect.as_ref(), earlier.effect.as_ref())
            && sets(self.palette.as_ref(), earlier.palette.as_ref())
            && sets(self.speed.as_ref(), earlier.speed.as_ref())
            && sets(self.intensity.as_ref(), earlier.intensity.as_ref())
    }
}

/// The message that asks for the preset or the playlist `id`.
#[must_use]
pub fn preset(id: u8) -> Value {
    json!({ "ps": id, "v": true })
}

/// The message that starts the night light or ends it. How long it takes and how
/// bright it is at the end is as somebody has set it in the app.
#[must_use]
pub fn nightlight(on: bool) -> Value {
    json!({ "nl": { "on": on }, "v": true })
}

fn put<T: serde::Serialize>(fields: &mut Map<String, Value>, name: &str, value: Option<T>) {
    if let Some(value) = value {
        fields.insert(name.to_owned(), json!(value));
    }
}
