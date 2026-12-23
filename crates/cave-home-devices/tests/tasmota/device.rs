// SPDX-License-Identifier: Apache-2.0
//! A simulated Tasmota device: what it says, what it answers and what it
//! does, as the public documentation describes it (the pages are listed in
//! `SOURCES.md` of cave-home-tasmota). No firmware was looked at. Every name
//! and value is of a home of ours.

use crate::support::{Hub, TestError, TestResult, within};
use crate::wire::{Heard, Hello, Wire};
use serde_json::{Map, Value, json};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;
use tokio::time::sleep;

/// A device with its settings, and how it is at the moment.
#[derive(Clone, Debug)]
pub struct Device {
    pub topic: String,
    /// Its MAC address.
    pub address: String,
    /// `DeviceName`
    pub name: String,
    /// `FriendlyName<x>`, one for each output.
    pub output_names: Vec<String>,
    /// Whether each output is on.
    pub outputs: Vec<bool>,
    /// The values of its light in the regular report, empty for a device that
    /// is no light. The light has the last output.
    pub light: Map<String, Value>,
    /// The name of its module, which it says after a start.
    pub module: String,
    pub version: String,
    /// `StateText1` and `StateText2`, its words for off and on.
    pub words: [String; 2],
    /// Whether the broker keeps its last will (`SetOption104` is off).
    pub is_kept: bool,
    /// Whether it does what it is told.
    pub obeys: bool,
    /// Whether it says who it is and nothing else when it is asked.
    pub is_taciturn: bool,
    /// How long it takes for an answer. One from another device at its topic
    /// comes first then.
    pub takes: Duration,
}

/// A lamp on a relay.
pub fn lamp() -> Device {
    Device {
        topic: "lamp".to_owned(),
        address: "00:00:5E:00:53:01".to_owned(),
        name: "Reading lamp".to_owned(),
        output_names: vec!["Tasmota".to_owned()],
        outputs: vec![false],
        light: Map::new(),
        module: "Relay board".to_owned(),
        version: "12.4.0(plugs)".to_owned(),
        words: ["OFF".to_owned(), "ON".to_owned()],
        is_kept: true,
        obeys: true,
        is_taciturn: false,
        takes: Duration::ZERO,
    }
}

/// The lamp, with a light that has these values.
pub fn light(values: &Value) -> Device {
    Device {
        light: values.as_object().cloned().unwrap_or_default(),
        ..lamp()
    }
}

/// A switch at the wall for two things.
pub fn wall_switch() -> Device {
    Device {
        topic: "wall".to_owned(),
        address: "00:00:5E:00:53:02".to_owned(),
        name: "Living room".to_owned(),
        output_names: vec!["Table".to_owned(), "Sofa".to_owned()],
        outputs: vec![false, true],
        ..lamp()
    }
}

/// Topic and payload.
type Says = (String, String);

impl Device {
    fn says(&self, prefix: &str, name: &str, payload: impl Into<String>) -> Says {
        (format!("{prefix}/{}/{name}", self.topic), payload.into())
    }

    pub fn last_will(&self) -> String {
        format!("tele/{}/LWT", self.topic)
    }

    /// `POWER`, or `POWER1` and so on for a device with several outputs.
    fn power_key(&self, index: usize) -> String {
        if self.outputs.len() == 1 {
            "POWER".to_owned()
        } else {
            format!("POWER{}", index + 1)
        }
    }

    fn word(&self, index: usize) -> &str {
        &self.words[usize::from(self.outputs[index])]
    }

    /// Everything about its outputs and its light.
    fn state(&self) -> Value {
        let mut state = Map::from_iter([
            ("Time".to_owned(), json!("2026-12-23T18:00:00")),
            ("Uptime".to_owned(), json!("0T00:05:00")),
        ]);
        for index in 0..self.outputs.len() {
            state.insert(self.power_key(index), json!(self.word(index)));
        }
        state.extend(self.light.clone());
        Value::Object(state)
    }

    /// The regular report.
    fn report(&self) -> Says {
        self.says("tele", "STATE", self.state().to_string())
    }

    /// What it says after a start, when it has announced itself.
    fn introduction(&self) -> Vec<Says> {
        let start = json!({ "Info1": { "Module": self.module, "Version": self.version } });
        let mut says = vec![self.says("tele", "INFO1", start.to_string())];
        for index in 0..self.outputs.len() {
            says.extend(self.power(index));
        }
        says
    }

    /// What it says about an output that has changed.
    fn power(&self, index: usize) -> Vec<Says> {
        let key = self.power_key(index);
        let result = json!({ (key.clone()): self.word(index) });
        vec![
            self.says("stat", "RESULT", result.to_string()),
            self.says("stat", &key, self.word(index)),
        ]
    }

    /// What it answers to the command `name`.
    fn answer(&mut self, name: &str, payload: &str) -> Vec<Says> {
        let result = |answer: Value| vec![self.says("stat", "RESULT", answer.to_string())];
        let status = |name: &str, answer: Value| vec![self.says("stat", name, answer.to_string())];
        match (name.to_ascii_uppercase().as_str(), payload) {
            ("STATUS", "") => {
                let names = json!({ "Module": 1, "FriendlyName": self.output_names.first() });
                status("STATUS", json!({ "Status": names }))
            }
            ("STATUS", "2") => {
                let firmware = json!({ "Version": self.version });
                status("STATUS2", json!({ "StatusFWR": firmware }))
            }
            ("STATUS", "5") => {
                let network = json!({ "Hostname": self.topic, "Mac": self.address });
                status("STATUS5", json!({ "StatusNET": network }))
            }
            _ if self.is_taciturn => Vec::new(),
            ("STATUS", "11") => status("STATUS11", json!({ "StatusSTS": self.state() })),
            ("DEVICENAME", "") => result(json!({ "DeviceName": self.name })),
            ("STATETEXT1", "") => result(json!({ "StateText1": self.words[0] })),
            ("STATETEXT2", "") => result(json!({ "StateText2": self.words[1] })),
            ("DIMMER", percent) => self.dims(percent),
            (name, payload) => {
                if let Some(index) = index(name, "FRIENDLYNAME") {
                    let answer = json!({ format!("FriendlyName{}", index + 1): self.output_names.get(index) });
                    return result(answer);
                }
                let Some(index) = index(name, "POWER") else {
                    return result(json!({ "Command": "Unknown" }));
                };
                if self.obeys {
                    self.outputs[index] = payload == "1";
                    self.power(index)
                } else {
                    Vec::new()
                }
            }
        }
    }

    /// A light goes on with a brightness, and off at 0.
    fn dims(&mut self, percent: &str) -> Vec<Says> {
        let percent = percent.parse::<u8>().unwrap_or_default();
        self.light.insert("Dimmer".to_owned(), json!(percent));
        if let Some(output) = self.outputs.last_mut() {
            *output = percent > 0;
        }
        vec![self.says("stat", "RESULT", self.state().to_string())]
    }
}

/// Whether `name` tells a device to do something, and does not ask it anything.
fn is_command(name: &str) -> bool {
    name.starts_with("POWER") || ["Dimmer", "HSBColor", "CT", "White"].contains(&name)
}

/// The index in `name`: `POWER2` has 1.
fn index(name: &str, what: &str) -> Option<usize> {
    let number: usize = name.strip_prefix(what)?.parse().ok()?;
    number.checked_sub(1)
}

/// What a person does with a device, or what happens to it.
enum Act {
    /// Press the button of an output.
    Press(usize),
    /// The time for its regular report has come.
    Report,
    /// It begins to listen to commands.
    Listen,
    /// It says something of its own.
    Say(String, String),
    /// It says something else in the place of its last will.
    LastWill(String),
    /// It says goodbye.
    Leave,
}

/// How a device leaves its topic when it gets another one: what it says in the
/// place of its last will, if anything, and whether it is cut off, so that the
/// broker says `Offline` there for it.
#[derive(Clone, Copy, Debug)]
pub struct Farewell {
    pub says: Option<&'static str>,
    pub is_cut_off: bool,
}

/// It takes its last will away (`SetOption10 0`, which every device has unless
/// somebody changes it), says `Offline` (`SetOption10 1`), or says nothing. The
/// documentation does not say how the connection ends.
pub const FAREWELLS: [Farewell; 5] = [
    Farewell {
        says: Some(""),
        is_cut_off: false,
    },
    Farewell {
        says: Some(""),
        is_cut_off: true,
    },
    Farewell {
        says: Some("Offline"),
        is_cut_off: false,
    },
    Farewell {
        says: None,
        is_cut_off: true,
    },
    Farewell {
        says: None,
        is_cut_off: false,
    },
];

/// A device that is connected to the broker, on its own from here on.
pub struct Plugged {
    acts: UnboundedSender<Act>,
    /// What it has been asked and told, each after it has answered.
    heard: UnboundedReceiver<Heard>,
    running: JoinHandle<Result<Device, TestError>>,
}

impl Device {
    /// Plug it in: it connects to the broker of `hub`, says that it is there
    /// and listens.
    pub async fn plug_in(&self, hub: &Hub) -> Result<Plugged, TestError> {
        self.start(hub.address, true).await
    }

    /// The same for one that does not hear anything until
    /// [`Plugged::listen`].
    pub async fn plug_in_deaf(&self, hub: &Hub) -> Result<Plugged, TestError> {
        self.start(hub.address, false).await
    }

    async fn start(&self, broker: SocketAddr, listens: bool) -> Result<Plugged, TestError> {
        let device = self.clone();
        let hello = Hello {
            client_id: &format!("DVES_{}", device.address.replace(':', "")),
            will_topic: &device.last_will(),
            will_payload: "Offline",
            will_is_retained: device.is_kept,
        };
        let mut wire = within("a connection", Wire::connect(broker, &hello)).await??;
        wire.publish(hello.will_topic, "Online", device.is_kept)
            .await?;
        if listens {
            wire.subscribe(&format!("cmnd/{}/#", device.topic)).await?;
        }
        let (acts, to_do) = unbounded_channel();
        let (sender, heard) = unbounded_channel();
        let running = tokio::spawn(live(device, wire, to_do, sender));
        Ok(Plugged {
            acts,
            heard,
            running,
        })
    }
}

/// What a device does all day. It returns the device as it was last.
async fn live(
    mut device: Device,
    mut wire: Wire,
    mut acts: UnboundedReceiver<Act>,
    heard: UnboundedSender<Heard>,
) -> Result<Device, TestError> {
    for (topic, payload) in device.introduction() {
        wire.publish(&topic, &payload, false).await?;
    }
    loop {
        let says = tokio::select! {
            packet = wire.packet() => {
                let Some(packet) = packet? else {
                    return Ok(device);
                };
                let message = wire.take_in(packet).await?;
                if !device.takes.is_zero() {
                    sleep(device.takes).await;
                }
                let name = message.topic.rsplit('/').next().unwrap_or_default();
                let answers = device.answer(name, &message.payload);
                for (topic, payload) in answers {
                    wire.publish(&topic, &payload, false).await?;
                }
                let _ = heard.send(message);
                Vec::new()
            }
            act = acts.recv() => match act {
                Some(Act::Press(index)) => {
                    device.outputs[index] = !device.outputs[index];
                    device.power(index)
                }
                Some(Act::Report) => vec![device.report()],
                Some(Act::Say(topic, payload)) => vec![(topic, payload)],
                Some(Act::LastWill(payload)) => {
                    wire.publish(&device.last_will(), &payload, true).await?;
                    Vec::new()
                }
                Some(Act::Listen) => {
                    wire.subscribe(&format!("cmnd/{}/#", device.topic)).await?;
                    Vec::new()
                }
                Some(Act::Leave) => {
                    wire.disconnect().await?;
                    return Ok(device);
                }
                // Somebody has pulled the plug.
                None => return Ok(device),
            },
        };
        for (topic, payload) in says {
            wire.publish(&topic, &payload, false).await?;
        }
    }
}

impl Plugged {
    /// Somebody presses the button of the output with this index.
    pub fn press(&self, index: usize) -> TestResult {
        Ok(self.acts.send(Act::Press(index))?)
    }

    /// The time for its regular report has come.
    pub fn reports(&self) -> TestResult {
        Ok(self.acts.send(Act::Report)?)
    }

    /// From now on it hears what it is asked.
    pub fn listen(&self) -> TestResult {
        Ok(self.acts.send(Act::Listen)?)
    }

    /// It says something that is not in its nature.
    pub fn says(&self, topic: &str, payload: &str) -> TestResult {
        Ok(self
            .acts
            .send(Act::Say(topic.to_owned(), payload.to_owned()))?)
    }

    /// Pull the plug: it has no time for a goodbye. Returns the device as it
    /// was last.
    pub async fn unplug(self) -> Result<Device, TestError> {
        drop(self.acts);
        within("the end of a device", self.running).await??
    }

    /// It says goodbye, so that the broker does not say that it is gone.
    pub async fn leaves(self) -> Result<Device, TestError> {
        self.acts.send(Act::Leave)?;
        within("the goodbye of a device", self.running).await??
    }

    /// Somebody gives it the topic `topic`: it leaves the one it had, and is to
    /// be plugged in again.
    pub async fn gets_topic(self, topic: &str, leaves: Farewell) -> Result<Device, TestError> {
        if let Some(payload) = leaves.says {
            self.acts.send(Act::LastWill(payload.to_owned()))?;
        }
        let device = if leaves.is_cut_off {
            self.unplug().await?
        } else {
            self.leaves().await?
        };
        Ok(Device {
            topic: topic.to_owned(),
            ..device
        })
    }

    /// The next thing it has heard, and answered.
    async fn hears(&mut self) -> Result<Heard, TestError> {
        within("a message for a device", self.heard.recv())
            .await?
            .ok_or_else(|| "the device has gone".into())
    }

    /// The next command it was given, without the questions.
    pub async fn command(&mut self) -> Result<Heard, TestError> {
        loop {
            let heard = self.hears().await?;
            if is_command(heard.topic.rsplit('/').next().unwrap_or_default()) {
                return Ok(heard);
            }
        }
    }

    /// Wait until it has answered the question `name` with `payload`.
    pub async fn is_asked(&mut self, name: &str, payload: &str) -> TestResult {
        loop {
            let heard = self.hears().await?;
            if heard.topic.ends_with(&format!("/{name}")) && heard.payload == payload {
                // The broker keeps no question for a device that is away.
                assert_eq!((heard.qos, heard.retained), (0, false), "{heard:?}");
                return Ok(());
            }
        }
    }

    /// The commands it has been given until now, as name and payload.
    pub fn commands_so_far(&mut self) -> Vec<(String, String)> {
        let mut commands = Vec::new();
        while let Ok(heard) = self.heard.try_recv() {
            let name = heard.topic.rsplit('/').next().unwrap_or_default();
            if is_command(name) {
                commands.push((name.to_owned(), heard.payload));
            }
        }
        commands
    }
}
