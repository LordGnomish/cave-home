// SPDX-License-Identifier: Apache-2.0
//! Everything a device of the second generation or later has said about
//! itself.

use crate::thing::{mac, version};
use crate::value::{Fields, LONGEST_SLEEP, at, is_yes, overlay, size, size_of, text};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

/// How many parts a device may have. The largest one has a tenth of them.
const PARTS: usize = 512;

/// How much is kept of a device. The largest one says a tenth of it.
const MOST: usize = 512 * 1024;

/// How many effects a light may know, and how long the name of one is.
const EFFECTS: usize = 256;
const EFFECT: usize = 64;

/// Something a light can show by itself: a fire, a rainbow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Effect {
    pub name: String,
    /// Whether it is in the colour that somebody chooses.
    pub has_color: bool,
}

/// What a device is (`Shelly.GetDeviceInfo`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Info {
    /// What it calls itself: `shellyplus1-00005e005301`.
    pub id: String,
    /// In capital letters and without colons.
    pub mac: String,
    pub model: String,
    pub generation: u64,
    /// `1.4.4`
    pub version: String,
    /// What it wants a password for, which is what it calls itself. `None` if
    /// it has none.
    pub realm: Option<String>,
    /// The name on the box and who has made it, of a device by somebody else
    /// with a part by Shelly in it.
    pub product: Option<String>,
    pub maker: Option<String>,
}

impl Info {
    pub fn read(said: &Value) -> Option<Self> {
        let id = text(said, &["id"])?;
        Some(Self {
            id: id.to_owned(),
            mac: mac(text(said, &["mac"])?)?,
            model: text(said, &["model"]).unwrap_or_default().to_owned(),
            generation: at(said, &["gen"])?.as_u64()?,
            version: text(said, &["ver"]).unwrap_or_default().to_owned(),
            realm: is_yes(said, &["auth_en"]).then(|| id.to_owned()),
            product: text(said, &["jwt", "n"]).map(str::to_owned),
            maker: text(said, &["jwt", "m"]).map(str::to_owned),
        })
    }

    /// Whether its software is one the hub understands: 1.0 and later. Home
    /// Assistant draws the line there as well (`MIN_FIRMWARE_DATES` of
    /// aioshelly).
    pub fn is_new_enough(&self) -> bool {
        version(&self.version).is_none_or(|version| version >= [1, 0, 0])
    }
}

/// The MAC address in the name `id` of a device.
pub fn mac_in(id: &str) -> Option<String> {
    mac(id.rsplit_once('-')?.1)
}

/// What a device is, how it is set up, and how it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Known {
    pub info: Info,
    /// By component, `switch:0` say.
    pub config: Value,
    pub status: Value,
    /// The components a household has made or paired, which are not in the
    /// status of the device.
    pub extra: Vec<String>,
    /// What its lights can show.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
}

impl Known {
    pub const fn new(info: Info, config: Fields, status: Fields) -> Self {
        Self {
            info,
            config: Value::Object(config),
            status: Value::Object(status),
            extra: Vec::new(),
            effects: Vec::new(),
        }
    }

    /// The same with nothing in it that the home does not show.
    pub fn for_file(&self) -> Self {
        let shown = |all: &Value, of_all: &[&str]| {
            let named = all.as_object().into_iter().flatten();
            let named = named.filter(|(key, _)| key.contains(':'));
            let mut shown: Fields = named
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            let sys = of_all.iter().filter_map(|name| {
                let value = at(all, &["sys", name])?;
                Some(((*name).to_owned(), value.clone()))
            });
            shown.insert("sys".to_owned(), Value::Object(sys.collect()));
            Value::Object(shown)
        };
        // Where the house is, is not in there.
        let settings = ["device", "ui_data", "cfg_rev"];
        let status = [
            "wakeup_period",
            "cfg_rev",
            "available_updates",
            "relay_in_thermostat",
        ];
        Self {
            config: shown(&self.config, &settings),
            status: shown(&self.status, &status),
            ..self.clone()
        }
    }

    /// The name of the device, or what it calls itself.
    pub fn name(&self) -> &str {
        text(&self.config, &["sys", "device", "name"]).unwrap_or(&self.info.id)
    }

    /// How often it wakes up, `None` if it does not sleep.
    pub fn sleeps(&self) -> Option<Duration> {
        let seconds = at(&self.status, &["sys", "wakeup_period"])?.as_u64()?;
        (seconds > 0).then(|| Duration::from_secs(seconds).min(LONGEST_SLEEP))
    }

    /// The number of its settings, which is another one after each change: of
    /// those the hub has read, and of those the device has now.
    pub fn revisions(&self) -> (Option<u64>, Option<u64>) {
        let of = |said| at(said, &["sys", "cfg_rev"]).and_then(Value::as_u64);
        (of(&self.config), of(&self.status))
    }

    /// Lay `news` over the status. What has more parts than any device has is
    /// not taken, and neither is a part that says nothing.
    pub fn is_now(&mut self, mut news: Fields) {
        news.retain(|_, part| part.is_object());
        if let Some(status) = self.room_for(&news, false) {
            overlay(status, news);
        }
    }

    /// The status, if it does not get too many parts with `news`, or too long.
    /// `is_whole` is for news that take the place of what was there.
    fn room_for(&mut self, news: &Fields, is_whole: bool) -> Option<&mut Fields> {
        let before = self.size();
        let status = self.status.as_object_mut()?;
        let replaced = news.keys().filter(|_| is_whole);
        let replaced: usize = replaced.filter_map(|name| status.get(name)).map(size).sum();
        if before - replaced + size_of(news) > MOST {
            return None;
        }
        let is_new = |name: &&String| !status.contains_key(*name);
        let count = status.len() + news.keys().filter(is_new).count();
        (count <= PARTS).then_some(status)
    }

    fn size(&self) -> usize {
        size(&self.config) + size(&self.status)
    }

    /// Take the whole status of some parts: what one of them does not name any
    /// more is over. An error is named only while there is one.
    pub fn is_wholly(&mut self, mut news: Fields) {
        news.retain(|_, part| part.is_object());
        if let Some(status) = self.room_for(&news, true) {
            status.extend(news);
        }
    }

    /// Know the components that `before` had, where the device has not said
    /// anything else about them.
    pub fn keep_extra(&mut self, before: &Self) {
        let mut all = self.size();
        for key in &before.extra {
            if self.extra.contains(key) {
                continue;
            }
            let part = |all: &Value| size(&all[key.as_str()]) + key.len() + 4;
            all += part(&before.config) + part(&before.status);
            if self.extra.len() >= PARTS || all > MOST {
                return;
            }
            self.extra.push(key.clone());
            for (all, known) in [
                (&mut self.config, &before.config),
                (&mut self.status, &before.status),
            ] {
                all[key.as_str()] = known[key.as_str()].clone();
            }
        }
    }

    /// Take a page of the components a household has made or paired
    /// (`Shelly.GetComponents`). Returns whether there was room for all of them.
    pub fn learn(&mut self, components: &[Value]) -> bool {
        let mut has_room = true;
        let mut all = self.size();
        for component in components {
            let Some(key) = text(component, &["key"]) else {
                continue;
            };
            let part = |name: &str| at(component, &[name]).and_then(Value::as_object).cloned();
            let mut config = part("config").unwrap_or_default();
            config.extend(part("attrs").unwrap_or_default());
            let status = part("status").unwrap_or_default();
            let with = all + size_of(&config) + size_of(&status) + 2 * key.len() + 8;
            let is_new = !self.extra.iter().any(|known| known == key);
            // The status takes the place of the one before.
            let is_too_long = with - size(&self.status[key]).min(with) > MOST;
            if is_too_long || (is_new && self.extra.len() >= PARTS) {
                has_room = false;
                continue;
            }
            all = with;
            if is_new {
                self.extra.push(key.to_owned());
            }
            if let Value::Object(all) = &mut self.config {
                let news = Fields::from_iter([(key.to_owned(), Value::Object(config))]);
                overlay(all, news);
            }
            if let Value::Object(all) = &mut self.status {
                all.insert(key.to_owned(), Value::Object(status));
            }
        }
        has_room
    }

    /// Take a page of the effects of its lights (`LedStrip.ListAllEffects`).
    pub fn learn_effects(&mut self, effects: &[Value]) {
        let effects = effects.iter().filter_map(|effect| {
            let name = text(effect, &["key"]).filter(|name| name.len() <= EFFECT)?;
            let controls = effect["controls"].as_array();
            Some(Effect {
                name: name.to_owned(),
                has_color: controls.is_some_and(|all| all.iter().any(|one| one == "rgb")),
            })
        });
        let room = EFFECTS.saturating_sub(self.effects.len());
        self.effects.extend(effects.take(room));
    }

    /// Whether the valve `key` follows its gateway.
    pub fn follows(&mut self, key: &str, enable: Value) {
        if let Value::Object(all) = &mut self.config {
            let one = Fields::from_iter([("enable".to_owned(), enable)]);
            overlay(
                all,
                Fields::from_iter([(key.to_owned(), Value::Object(one))]),
            );
        }
    }

    /// The numbers of the blinds that move.
    pub fn moving(&self) -> Vec<u64> {
        self.parts("cover")
            .filter(|(_, key)| {
                let state = text(&self.status, &[key, "state"]);
                state.is_some_and(|state| ["opening", "closing"].contains(&state))
            })
            .map(|(id, _)| id)
            .collect()
    }

    /// The components of this kind, by their numbers.
    pub fn parts<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = (u64, &'a str)> {
        let all = self.status.as_object().into_iter().flatten();
        let mut parts: Vec<(u64, &str)> = all
            .filter(|(_, status)| status.is_object())
            .filter_map(|(key, _)| {
                let (name, id) = key.split_once(':')?;
                (name == kind).then_some((id.parse().ok()?, key.as_str()))
            })
            .collect();
        parts.sort_unstable();
        parts.into_iter()
    }

    /// The settings of the component `key`.
    pub fn settings(&self, key: &str) -> &Value {
        &self.config[key]
    }

    /// Whether the household has said that the relay `id` is a lamp
    /// (`is_rpc_channel_type_light`, `components/shelly/utils.py`).
    pub fn is_lamp(&self, id: u64) -> bool {
        let kinds = at(&self.config, &["sys", "ui_data", "consumption_types"]);
        let kind = kinds
            .and_then(Value::as_array)
            .and_then(|kinds| kinds.get(usize::try_from(id).ok()?)?.as_str());
        kind.is_some_and(|kind| kind.to_lowercase().starts_with("light"))
    }

    /// Whether the relay belongs to the thermostat of the device.
    pub fn is_relay_of_thermostat(&self) -> bool {
        is_yes(&self.status, &["sys", "relay_in_thermostat"])
    }

    /// Whether it wants to be told where the hub is, so that it can call it
    /// when it wakes up.
    pub fn has_no_hub(&self) -> bool {
        let ws = self.settings("ws");
        ws.is_object() && !(is_yes(ws, &["enable"]) && text(ws, &["server"]).is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn info() -> Value {
        json!({
            "id": "shellyplus2pm-00005e005302", "mac": "00005E005302", "model": "SNSW-102P16EU",
            "gen": 2, "ver": "1.4.4", "app": "Plus2PM", "auth_en": false, "auth_domain": null,
        })
    }

    #[test]
    fn a_device_says_what_it_is() -> Result<(), &'static str> {
        let read = Info::read(&info()).ok_or("nothing is read")?;
        assert_eq!((read.mac.as_str(), read.realm), ("00005E005302", None));
        let mut locked = info();
        locked["auth_en"] = json!(true);
        locked["auth_domain"] = json!("something else");
        let read = Info::read(&locked).ok_or("nothing is read")?;
        assert_eq!(read.realm.as_deref(), Some("shellyplus2pm-00005e005302"));
        for (name, value) in [
            ("id", json!(null)),
            ("mac", json!("00")),
            ("gen", json!("2")),
        ] {
            let mut said = info();
            said[name] = value;
            assert_eq!(Info::read(&said), None, "{name}");
        }
        Ok(())
    }

    #[test]
    fn software_before_the_first_version_is_too_old() -> Result<(), &'static str> {
        for (version, is_new_enough) in [
            ("1.0.0", true),
            ("0.14.1", false),
            ("2.0.0-beta1", true),
            ("20240101", true),
        ] {
            let mut said = info();
            said["ver"] = json!(version);
            let read = Info::read(&said).ok_or("nothing is read")?;
            assert_eq!(read.is_new_enough(), is_new_enough, "{version}");
        }
        Ok(())
    }

    #[test]
    fn a_name_has_the_address_in_it() {
        let mac = mac_in("shellyhtg3-00005e005303");
        assert_eq!(mac.as_deref(), Some("00005E005303"));
        for id in ["shellyhtg3", "shelly-htg3", "00005e005303", ""] {
            assert_eq!(mac_in(id), None, "{id}");
        }
    }

    #[test]
    fn a_device_has_only_so_many_parts() -> Result<(), &'static str> {
        let info = Info::read(&info()).ok_or("no device")?;
        let mut known = Known::new(info, Fields::new(), Fields::new());
        let many = |count: usize, value: u64| -> Fields {
            let parts = (0..count).map(|id| (format!("switch:{id}"), json!({"apower": value})));
            parts.collect()
        };
        let count = |known: &Known| known.parts("switch").count();
        known.is_now(many(PARTS, 1));
        assert_eq!(count(&known), PARTS);
        // Those it has go on changing, and one more is not taken.
        known.is_now(many(PARTS, 2));
        assert_eq!(known.status["switch:0"]["apower"], json!(2));
        known.is_now(many(PARTS + 1, 3));
        assert_eq!(known.status["switch:0"]["apower"], json!(2));
        assert_eq!(count(&known), PARTS);
        Ok(())
    }

    #[test]
    fn a_component_is_learned_once() -> Result<(), &'static str> {
        let info = Info::read(&info()).ok_or("no device")?;
        let mut known = Known::new(info, Fields::new(), Fields::new());
        let one = |id: usize, value: u64| {
            json!({
                "key": format!("number:{id}"), "config": {"name": "x"}, "attrs": {"role": "y"},
                "status": {"value": value},
            })
        };
        assert!(known.learn(&[one(200, 1), json!({"status": {}}), one(201, 1)]));
        assert!(known.learn(&[one(200, 2)]));
        assert_eq!(known.extra, ["number:200", "number:201"]);
        assert_eq!(
            known.settings("number:200"),
            &json!({"name": "x", "role": "y"})
        );
        assert_eq!(known.status["number:200"], json!({"value": 2}));
        let many: Vec<Value> = (0..PARTS + 5).map(|id| one(id, 1)).collect();
        assert!(!known.learn(&many), "there is no room for all of them");
        assert_eq!(known.extra.len(), PARTS);
        // One that is known goes on changing, also behind one that is too much.
        assert!(!known.learn(&[one(PARTS + 9, 1), one(200, 3)]));
        assert_eq!(known.status["number:200"], json!({"value": 3}));
        Ok(())
    }

    #[test]
    fn it_sleeps_if_it_wakes_up() -> Result<(), &'static str> {
        let info = Info::read(&info()).ok_or("no device")?;
        let mut known = Known::new(info, Fields::new(), Fields::new());
        for (period, seconds) in [(json!(null), None), (json!(0), None), (json!(60), Some(60))] {
            known.status = json!({"sys": {"wakeup_period": period}});
            assert_eq!(known.sleeps().map(|period| period.as_secs()), seconds);
        }
        Ok(())
    }

    #[test]
    fn a_sensor_has_a_hub_if_it_calls_somebody() -> Result<(), &'static str> {
        let info = Info::read(&info()).ok_or("no device")?;
        let mut known = Known::new(info, Fields::new(), Fields::new());
        let server = "ws://192.0.2.10:8126/";
        for (ws, has_none) in [
            (json!(null), false),
            (json!({"enable": false, "server": null}), true),
            (json!({"enable": true, "server": null}), true),
            (json!({"enable": false, "server": server}), true),
            (json!({"enable": true, "server": server}), false),
        ] {
            known.config = json!({"ws": ws});
            assert_eq!(known.has_no_hub(), has_none, "{ws}");
        }
        Ok(())
    }

    #[test]
    fn what_is_kept_has_a_limit_as_well() -> Result<(), &'static str> {
        let info = Info::read(&info()).ok_or("no device")?;
        let page = |from: usize| -> Vec<Value> {
            let ids = from..from + PARTS - 10;
            ids.map(|id| json!({"key": format!("number:{id}"), "status": {"value": id}}))
                .collect()
        };
        let mut before = Known::new(info.clone(), Fields::new(), Fields::new());
        before.learn(&page(0));
        let mut now = Known::new(info, Fields::new(), Fields::new());
        now.learn(&page(1000));
        now.keep_extra(&before);
        assert_eq!(now.extra.len(), PARTS);
        assert_eq!(now.parts("number").count(), PARTS);
        // The same for how much it is.
        let texts = |from: usize| -> Vec<Value> {
            let value = "x".repeat(20_000);
            let ids = from..from + 15;
            ids.map(|id| json!({"key": format!("text:{id}"), "status": {"value": value}}))
                .collect()
        };
        let info = Info::read(&self::info()).ok_or("no device")?;
        let mut large = Known::new(info.clone(), Fields::new(), Fields::new());
        large.learn(&texts(0));
        let mut other = Known::new(info, Fields::new(), Fields::new());
        other.learn(&texts(100));
        other.keep_extra(&large);
        assert!(other.extra.len() > 15 && other.extra.len() < 30);
        assert!(other.size() <= MOST, "{}", other.size());
        // Too much at once changes nothing.
        let known = now.clone();
        let mut more = Fields::from_iter([("number:1000".to_owned(), json!({}))]);
        more.insert("one:more".to_owned(), json!({}));
        now.is_wholly(more);
        assert_eq!(now, known);
        Ok(())
    }

    #[test]
    fn what_is_kept_of_a_device_has_a_size() -> Result<(), &'static str> {
        let info = Info::read(&info()).ok_or("no device")?;
        let names = |from: usize| -> Fields {
            let names = (from..from + 5000).map(|id| (format!("name_{id}"), json!(1)));
            Fields::from_iter([("humidity:0".to_owned(), Value::Object(names.collect()))])
        };
        let size = |known: &Known| known.status.to_string().len() + known.config.to_string().len();
        let mut known = Known::new(info, Fields::new(), Fields::new());
        for round in 0..40 {
            known.is_now(names(round * 5000));
        }
        assert!(size(&known) < 600 * 1024, "{}", size(&known));
        // A whole status takes the place of what was there.
        let small = Fields::from_iter([("humidity:0".to_owned(), json!({"rh": 50.0}))]);
        known.is_wholly(small);
        assert_eq!(known.status, json!({"humidity:0": {"rh": 50.0}}));
        known.is_now(names(0));
        assert_eq!(known.status["humidity:0"]["name_1"], json!(1));
        let long = "x".repeat(20_000);
        for id in 200..300 {
            let one = json!({"key": format!("text:{id}"), "status": {"value": long}});
            known.learn(&[one]);
        }
        assert!(size(&known) < 600 * 1024, "{}", size(&known));
        assert!(known.parts("text").count() > 5);
        Ok(())
    }
}
