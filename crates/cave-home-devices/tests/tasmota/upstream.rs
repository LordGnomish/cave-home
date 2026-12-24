// SPDX-License-Identifier: Apache-2.0
//! Lamps of ours in Home Assistant and here: how each of them is in the home
//! when it has said something, and what it does when somebody wants something of
//! it.
//!
//! The lamps are ours (`lamps.json`). What Home Assistant makes of them, in the
//! release that `parity.manifest.toml` names, was written down by
//! `tests/tools/upstream.py` (`upstream.json`).

use crate::quiet::Silence;
use crate::support::{TestError, TestResult, within};
use cave_home_hub::{RegistryEntry, State};
use serde_json::{Map, Value, json};
use std::time::Duration;
use tokio::time::timeout;

const LAMPS: &str = include_str!("lamps.json");
const UPSTREAM: &str = include_str!("upstream.json");
const MANIFEST: &str = include_str!("../../parity.manifest.toml");

/// Nobody has more to say after that long. The clock of these tests stands
/// still as long as somebody has.
const A_WHILE: Duration = Duration::from_secs(3600);

/// A command: its name and its payload.
type Told = (String, String);

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn object(value: &Value) -> Result<&Map<String, Value>, TestError> {
    Ok(value.as_object().ok_or("it is no object")?)
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// What a device with `count` outputs calls the one with the number `output`.
fn power(output: usize, count: usize) -> String {
    match count {
        1 => "POWER".to_owned(),
        _ => format!("POWER{output}"),
    }
}

/// A lamp of `lamps.json` in a home that has asked it everything. It answers no
/// command, so whatever is wanted is wanted of a lamp that is as it has said
/// last.
struct Lamp {
    home: Silence,
    outputs: usize,
}

impl Lamp {
    async fn new(lamp: &Value) -> Result<Self, TestError> {
        let outputs = usize::try_from(lamp["outputs"].as_u64().ok_or("no outputs")?)?;
        // Everything is off, and its light has the values that it says first.
        let mut report = object(&lamp["says"][0])?.clone();
        for output in 1..=outputs {
            report.insert(power(output, outputs), json!("OFF"));
        }
        let names = list(&lamp["names"]);
        let mut answers = vec![
            ("tele/lamp/LWT", json!("Online")),
            (
                "tele/lamp/INFO1",
                json!({ "Info1": { "Module": "Relay board", "Version": "12.4.0" } }),
            ),
            (
                "stat/lamp/STATUS5",
                json!({ "StatusNET": { "Mac": "00:00:5E:00:53:01" } }),
            ),
            ("stat/lamp/RESULT", json!({ "DeviceName": lamp["name"] })),
            (
                "stat/lamp/STATUS",
                json!({ "Status": { "Module": 1, "FriendlyName": names.first() } }),
            ),
        ];
        for (index, name) in names.iter().enumerate() {
            let name = json!({ format!("FriendlyName{}", index + 1): name });
            answers.push(("stat/lamp/RESULT", name));
        }
        answers.push(("tele/lamp/STATE", Value::Object(report)));
        let home = Silence::new().await?;
        for (topic, answer) in answers {
            let answer = answer
                .as_str()
                .map_or_else(|| answer.to_string(), str::to_owned);
            home.says(topic, &answer).await?;
        }
        let mut lamp = Self { home, outputs };
        lamp.is_told().await?;
        Ok(lamp)
    }

    /// What the lamp is told and asked until nobody has more to say.
    async fn is_told(&mut self) -> Result<Vec<Told>, TestError> {
        let mut told = Vec::new();
        while let Ok(Some(message)) = timeout(A_WHILE, self.home.ear.next()).await {
            let name = message.topic.trim_start_matches("cmnd/lamp/").to_owned();
            told.push((name, String::from_utf8(message.payload.to_vec())?));
        }
        Ok(told)
    }

    async fn says(&mut self, message: &Value) -> TestResult {
        let message = message.to_string();
        self.home.says("stat/lamp/RESULT", &message).await?;
        assert_eq!(self.is_told().await?, [], "after {message}");
        Ok(())
    }

    /// The output with this number in the home.
    fn output(&self, number: &str) -> Result<(RegistryEntry, State), TestError> {
        let home = &self.home.home;
        let unique_id = format!("00005E005301-{number}");
        let mut entities = home.entities().list().into_iter();
        let entity = entities.find(|one| one.unique_id == unique_id);
        let entity = entity.ok_or("there is no such output")?;
        let state = home.states().get(&entity.entity_id);
        Ok((entity, state.ok_or("it has no state")?))
    }

    /// Every output is as `there` says. `when` is for whoever reads that one is
    /// not.
    fn is_as(&self, there: &Value, when: &str) -> TestResult {
        let there = object(there)?;
        assert_eq!(there.len(), self.outputs, "{when}");
        for (output, there) in there {
            let (_, state) = self.output(output)?;
            let mut is = Map::from_iter(state.attributes);
            is.remove("friendly_name");
            is.insert("state".to_owned(), json!(state.state));
            let mut there = object(there)?.clone();
            // The color that a white has is worked out there.
            if there.get("color_mode") == Some(&json!("color_temp")) {
                there.insert("hs_color".to_owned(), Value::Null);
            }
            if there.get("hs_color") == Some(&Value::Null) && !is.contains_key("hs_color") {
                there.remove("hs_color");
            }
            assert_eq!(is, there, "{when}, output {output}");
        }
        Ok(())
    }

    /// What the lamp is told when somebody calls `service` for the output with
    /// this number.
    async fn is_wanted(
        &mut self,
        service: &Value,
        output: &Value,
        data: &Value,
    ) -> Result<Vec<Told>, TestError> {
        let (entity, _) = self.output(&output.to_string())?;
        let (domain, service) = text(service).split_once('.').ok_or("no service")?;
        let mut data = data.clone();
        data["entity_id"] = json!(entity.entity_id);
        let services = self.home.home.services();
        let call = services.call(domain, service, Some(data), None, false);
        within("the call of a service", call).await??;
        self.is_told().await
    }
}

/// How a lamp is, as far as it can be told to be otherwise.
#[derive(Clone, Debug, PartialEq)]
struct Shown {
    is_on: Vec<bool>,
    brightness: Option<u64>,
    hue_and_saturation: Option<[u64; 2]>,
    temperature: Option<u64>,
    /// Whether its light comes from lamps that are only white.
    is_white: bool,
}

impl Shown {
    /// A lamp that is as `message` says.
    fn new(message: &Value, outputs: usize) -> Result<Self, TestError> {
        let is_on = |output| message[power(output, outputs)] == "ON";
        let color = message["HSBColor"].as_str().map(three).transpose()?;
        Ok(Self {
            is_on: (1..=outputs).map(is_on).collect(),
            brightness: message["Dimmer"].as_u64(),
            hue_and_saturation: color.map(|[hue, saturation, _]| [hue, saturation]),
            temperature: message["CT"].as_u64(),
            is_white: message["White"].as_u64().is_some_and(|white| white > 0),
        })
    }

    /// The lamp does what it is told (documentation, Commands and Lights).
    fn does(&mut self, (command, payload): &Told) -> TestResult {
        let number = || payload.parse::<u64>();
        let is_colored = self.hue_and_saturation.is_some();
        let light = self.is_on.len() - 1;
        match &*command.to_ascii_uppercase() {
            // Several commands in one.
            "BACKLOG" => {
                for one in payload.split(';').filter(|one| *one != "NoDelay") {
                    let (command, payload) = one.split_once(' ').ok_or("no payload")?;
                    self.does(&(command.to_owned(), payload.to_owned()))?;
                }
                return Ok(());
            }
            "DIMMER" => self.brightness = Some(number()?),
            "CT" => (self.temperature, self.is_white) = (Some(number()?), is_colored),
            "WHITE" => (self.brightness, self.is_white) = (Some(number()?), true),
            "HSBCOLOR" => {
                let [hue, saturation, brightness] = three(payload)?;
                self.hue_and_saturation = Some([hue, saturation]);
                (self.brightness, self.is_white) = (Some(brightness), false);
            }
            part @ ("HSBCOLOR1" | "HSBCOLOR2") => {
                let color = self.hue_and_saturation.as_mut().ok_or("it has no colors")?;
                color[usize::from(part.ends_with('2'))] = number()?;
                self.is_white = false;
            }
            command => {
                let output: usize = command.strip_prefix("POWER").ok_or(command)?.parse()?;
                self.is_on[output - 1] = match &**payload {
                    "1" | "ON" => true,
                    "0" | "OFF" => false,
                    _ => return Err(payload.clone().into()),
                };
                return Ok(());
            }
        }
        // A light goes on with every one of its values.
        self.is_on[light] = true;
        Ok(())
    }
}

/// The three numbers of a color.
fn three(color: &str) -> Result<[u64; 3], TestError> {
    let numbers = color.split(',').map(str::parse);
    let numbers: Vec<u64> = numbers.collect::<Result<_, _>>()?;
    Ok(<[u64; 3]>::try_from(numbers).map_err(|_| "it is no color")?)
}

/// What belongs together in two lists.
fn pairs<'a>(
    ours: &'a Value,
    there: &'a Value,
) -> Result<impl Iterator<Item = (&'a Value, &'a Value)>, TestError> {
    let (ours, there) = (list(ours), list(there));
    if ours.len() != there.len() {
        return Err(format!("{} answers to {} lines", there.len(), ours.len()).into());
    }
    Ok(ours.iter().zip(there))
}

/// Each lamp with what Home Assistant has made of it.
fn lamps() -> Result<Vec<(String, Value, Value)>, TestError> {
    let ours: Map<String, Value> = serde_json::from_str(LAMPS)?;
    let upstream: Value = serde_json::from_str(UPSTREAM)?;
    let with_answers = |(case, lamp): (String, Value)| {
        let there = upstream["lamps"][&case].clone();
        (case, lamp, there)
    };
    Ok(ours.into_iter().map(with_answers).collect())
}

/// The release stands in one place. Whoever names another one there has to ask
/// that one first (`tests/tools/README.md`).
#[test]
fn the_answers_are_from_the_release_in_the_manifest() -> TestResult {
    let upstream: Value = serde_json::from_str(UPSTREAM)?;
    let (core, library) = (&upstream["homeassistant"], &upstream["hatasmota"]);
    let asked = format!(
        "home-assistant/core {}, HATasmota {}",
        text(core),
        text(library)
    );
    let mut lines = MANIFEST.lines();
    let release = lines.find_map(|line| line.strip_prefix("upstream_release = "));
    assert_eq!(release, Some(&*format!("{asked:?}")));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_lamp_is_the_same_as_in_home_assistant() -> TestResult {
    for (case, lamp, there) in lamps()? {
        let mut here = Lamp::new(&lamp).await?;
        let [device] = &here.home.home.devices().list()[..] else {
            return Err(format!("{case}: it is not one device").into());
        };
        let device = json!({
            "name": device.name, "manufacturer": device.manufacturer, "model": device.model,
            "sw_version": device.sw_version, "connections": device.connections,
        });
        assert_eq!(device, there["device"], "{case}");
        for (output, id_and_name) in object(&there["outputs"])? {
            let (entity, _) = here.output(output)?;
            let domain = text(&id_and_name[0]).split_once('.').ok_or("no id")?.0;
            assert_eq!(entity.domain, domain, "{case}, output {output}");
        }
        for (said, there) in pairs(&lamp["says"], &there["states"])? {
            here.says(said).await?;
            here.is_as(there, &format!("{case}: {said}"))?;
        }
        here.home.says("tele/lamp/LWT", "Offline").await?;
        // Whoever may still be there is asked, and nobody answers.
        here.is_told().await?;
        here.is_as(&there["gone"], &format!("{case}: gone"))?;
        here.home.stop().await?;
    }
    Ok(())
}

/// What an output is called there begins with the name of its device, and one
/// that has no name is called after what it is. Here it is what somebody has
/// typed into the device, or else the device.
#[tokio::test(start_paused = true)]
async fn an_output_is_called_as_somebody_has_named_it() -> TestResult {
    for (case, lamp, there) in lamps()? {
        let here = Lamp::new(&lamp).await?;
        let device = text(&lamp["name"]);
        for (name, (output, id_and_name)) in
            list(&lamp["names"]).iter().zip(object(&there["outputs"])?)
        {
            let (entity, state) = here.output(output)?;
            let (called, called_there) = match name.as_str() {
                None => (device, format!("{device} {} {output}", entity.domain)),
                Some(name) if name == device => (name, name.to_owned()),
                Some(name) => (name, format!("{device} {name}")),
            };
            assert_eq!(state.name(), called, "{case}");
            assert_eq!(text(&id_and_name[1]), called_there, "{case}");
        }
        here.home.stop().await?;
    }
    Ok(())
}

/// The words are not the same. A color is one command here and several there, and
/// a light is told to go on at the end here and at the beginning there. What
/// becomes of the lamp is.
#[tokio::test(start_paused = true)]
async fn a_lamp_does_the_same_as_in_home_assistant() -> TestResult {
    for (case, lamp, there) in lamps()? {
        let mut here = Lamp::new(&lamp).await?;
        for said in list(&lamp["says"]) {
            here.says(said).await?;
        }
        let last = list(&lamp["says"]).last().ok_or("it says nothing")?;
        let before = Shown::new(last, here.outputs)?;
        for (wanted, told) in pairs(&lamp["wanted"], &there["told"])? {
            let mut as_there = before.clone();
            for message in list(told) {
                let name = text(&message[0]).trim_start_matches("cmnd/lamp/");
                as_there.does(&(name.to_owned(), text(&message[1]).to_owned()))?;
            }
            let commands = here.is_wanted(&wanted[0], &wanted[1], &wanted[2]).await?;
            let mut shown = before.clone();
            for command in &commands {
                shown.does(command)?;
            }
            assert_eq!(shown, as_there, "{case}: {wanted} is {commands:?}");
        }
        here.home.stop().await?;
    }
    Ok(())
}

/// Value by value: what a light says, and what it is told.
#[tokio::test(start_paused = true)]
async fn every_number_is_the_one_of_home_assistant() -> TestResult {
    let upstream: Value = serde_json::from_str(UPSTREAM)?;
    let scale = |name: &str, count: usize| {
        let numbers = list(&upstream["scales"][name]).to_vec();
        assert_eq!(numbers.len(), count, "{name}");
        numbers.into_iter().enumerate()
    };
    let with = |light: Value| {
        let name = "Reading lamp";
        json!({ "name": name, "names": [name], "outputs": 1, "says": [light] })
    };
    let (turn_on, first) = (json!("light.turn_on"), json!(1));

    let mut lamp = Lamp::new(&with(json!({ "Dimmer": 50 }))).await?;
    for (percent, there) in scale("brightness of 0 to 100 percent", 101) {
        lamp.says(&json!({ "POWER": "ON", "Dimmer": percent }))
            .await?;
        let (_, state) = lamp.output("1")?;
        assert_eq!(state.attributes["brightness"], there, "{percent} percent");
    }
    for (index, there) in scale("percent of a brightness from 1 to 255", 255) {
        let data = json!({ "brightness": index + 1 });
        let told = lamp.is_wanted(&turn_on, &first, &data).await?;
        assert_eq!(told[0], ("Dimmer".to_owned(), there.to_string()), "{data}");
    }
    lamp.home.stop().await?;

    let white = |mireds: usize| json!({ "Dimmer": 50, "Color": "4040", "CT": mireds });
    let mut lamp = Lamp::new(&with(white(326))).await?;
    for (index, there) in scale("Kelvin of 153 to 500 mireds", 348) {
        let mut said = white(153 + index);
        said["POWER"] = json!("ON");
        lamp.says(&said).await?;
        let (_, state) = lamp.output("1")?;
        assert_eq!(state.attributes["color_temp_kelvin"], there, "{said}");
    }
    for (index, there) in scale("mireds of 2000 to 6500 Kelvin, every 50th", 91) {
        let data = json!({ "color_temp_kelvin": 2000 + 50 * index });
        let told = lamp.is_wanted(&turn_on, &first, &data).await?;
        assert_eq!(told[0], ("CT".to_owned(), there.to_string()), "{data}");
    }
    lamp.home.stop().await
}
