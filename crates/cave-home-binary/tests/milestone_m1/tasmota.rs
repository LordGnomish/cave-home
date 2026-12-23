// SPDX-License-Identifier: Apache-2.0
//! Simulated devices with Tasmota: what they say, what they answer and what
//! they do, as the public documentation describes it (the pages are listed in
//! `SOURCES.md` of cave-home-tasmota). No firmware was looked at. Every name
//! and value is of a home of ours.

use crate::program::Access;
use crate::support::{TestError, TestResult, within};
use crate::wire::Wire;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;

/// A device with one output: its settings, and how it is at the moment.
#[derive(Clone, Debug)]
pub struct Device {
    topic: String,
    /// Its MAC address, one of those for documentation (RFC 9542, section
    /// 2.1.1).
    address: String,
    /// What the household calls it.
    name: String,
    pub is_on: bool,
    /// How bright its light is, in per cent. `None`: it is no light.
    brightness: Option<u8>,
}

/// A lamp that can be dimmed. It is off.
pub fn reading_lamp() -> Device {
    Device {
        topic: "lamp".to_owned(),
        address: "00:00:5E:00:53:01".to_owned(),
        name: "Reading lamp".to_owned(),
        is_on: false,
        brightness: Some(40),
    }
}

/// A switch at the wall. It is off.
pub fn wall_switch() -> Device {
    Device {
        topic: "wall".to_owned(),
        address: "00:00:5E:00:53:02".to_owned(),
        name: "Wall switch".to_owned(),
        is_on: false,
        brightness: None,
    }
}

/// Topic and payload.
type Says = (String, String);

impl Device {
    fn says(&self, prefix: &str, name: &str, payload: impl Into<String>) -> Says {
        (format!("{prefix}/{}/{name}", self.topic), payload.into())
    }

    const fn word(&self) -> &'static str {
        if self.is_on { "ON" } else { "OFF" }
    }

    /// Everything about its output and its light.
    fn state(&self) -> Value {
        let mut state = Map::from_iter([("POWER".to_owned(), json!(self.word()))]);
        if let Some(brightness) = self.brightness {
            state.insert("Dimmer".to_owned(), json!(brightness));
        }
        Value::Object(state)
    }

    /// What it says about its output when that has changed.
    fn power(&self) -> Vec<Says> {
        vec![
            self.says(
                "stat",
                "RESULT",
                json!({ "POWER": self.word() }).to_string(),
            ),
            self.says("stat", "POWER", self.word()),
        ]
    }

    /// What it answers when it hears `payload` on the topic of the command
    /// `name`.
    fn answer(&mut self, name: &str, payload: &str) -> Vec<Says> {
        let firmware = "12.4.0(home)";
        let (answer, content) = match (name.to_ascii_uppercase().as_str(), payload) {
            ("STATUS", "") => (
                "STATUS",
                json!({ "Status": { "FriendlyName": [self.name] } }),
            ),
            ("STATUS", "2") => ("STATUS2", json!({ "StatusFWR": { "Version": firmware } })),
            ("STATUS", "5") => ("STATUS5", json!({ "StatusNET": { "Mac": self.address } })),
            ("STATUS", "11") => ("STATUS11", json!({ "StatusSTS": self.state() })),
            ("DEVICENAME", "") => ("RESULT", json!({ "DeviceName": self.name })),
            ("FRIENDLYNAME1", "") => ("RESULT", json!({ "FriendlyName1": self.name })),
            ("STATETEXT1", "") => ("RESULT", json!({ "StateText1": "OFF" })),
            ("STATETEXT2", "") => ("RESULT", json!({ "StateText2": "ON" })),
            ("POWER" | "POWER1", "0" | "1") => {
                self.is_on = payload == "1";
                return self.power();
            }
            _ => ("RESULT", json!({ "Command": "Unknown" })),
        };
        vec![self.says("stat", answer, content.to_string())]
    }

    /// Plug it in, with what a person has entered in its settings: it connects
    /// to the home, says that it is there and listens.
    pub async fn plug_in(&self, access: &Access) -> Result<Plugged, TestError> {
        let device = self.clone();
        let client_id = format!("DVES_{}", device.address.replace(':', ""));
        let last_will = format!("tele/{}/LWT", device.topic);
        let connecting = Wire::connect(access, &client_id, &last_will);
        let mut wire = within("a connection", connecting).await??;
        wire.publish(&last_will, "Online", true).await?;
        wire.subscribe(&format!("cmnd/{}/#", device.topic)).await?;
        for (topic, payload) in device.power() {
            wire.publish(&topic, &payload, false).await?;
        }
        let (hand, presses) = unbounded_channel();
        let (sender, commands) = unbounded_channel();
        let running = tokio::spawn(live(device, wire, presses, sender));
        Ok(Plugged {
            hand,
            commands,
            running,
        })
    }
}

/// A command as a device was given it: its name and its value.
pub type Told = (String, String);

/// What a device does all day. It returns the device as it was last.
async fn live(
    mut device: Device,
    mut wire: Wire,
    mut presses: UnboundedReceiver<()>,
    commands: UnboundedSender<Told>,
) -> Result<Device, TestError> {
    loop {
        let says = tokio::select! {
            packet = wire.packet() => {
                let Some(packet) = packet? else {
                    // The home has stopped.
                    return Ok(device);
                };
                let heard = wire.take_in(packet).await?;
                let name = heard.topic.rsplit('/').next().unwrap_or_default();
                let says = device.answer(name, &heard.payload);
                if name.to_ascii_uppercase().starts_with("POWER") {
                    let _ = commands.send((name.to_owned(), heard.payload));
                }
                says
            }
            press = presses.recv() => {
                if press.is_none() {
                    // Somebody has pulled the plug.
                    return Ok(device);
                }
                device.is_on = !device.is_on;
                device.power()
            }
        };
        for (topic, payload) in says {
            wire.publish(&topic, &payload, false).await?;
        }
    }
}

/// A device that is connected to the home, on its own from here on.
pub struct Plugged {
    /// Whoever presses its button.
    hand: UnboundedSender<()>,
    commands: UnboundedReceiver<Told>,
    running: JoinHandle<Result<Device, TestError>>,
}

impl Plugged {
    /// Somebody presses its button.
    pub fn press(&self) -> TestResult {
        Ok(self.hand.send(())?)
    }

    /// The next command it is given.
    pub async fn command(&mut self) -> Result<Told, TestError> {
        within("a command", self.commands.recv())
            .await?
            .ok_or_else(|| "the device has gone".into())
    }

    /// The commands it has been given and nobody has looked at yet.
    pub fn commands_so_far(&mut self) -> Vec<Told> {
        let mut commands = Vec::new();
        while let Ok(command) = self.commands.try_recv() {
            commands.push(command);
        }
        commands
    }

    /// Pull its plug: it has no time for a goodbye. Returns the device as it
    /// was last, with everything a person has entered in it.
    pub async fn unplug(self) -> Result<Device, TestError> {
        drop(self.hand);
        within("the end of a device", self.running).await??
    }

    /// Wait until the home has closed its connection. Returns the device as
    /// [`unplug`](Self::unplug) does.
    pub async fn wait_for_the_end(self) -> Result<Device, TestError> {
        within("the end of the connection", self.running).await??
    }
}
