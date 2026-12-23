// SPDX-License-Identifier: Apache-2.0
//! Devices as a household has them, from the first start on.

use crate::TestResult;
use crate::simulated::{Message, Tasmota};
use crate::support::{Hub, output};
use cave_home_tasmota::{Change, Color, Command, LightKind, Output};
use std::error::Error;
use std::time::Duration;

const SECOND: Duration = Duration::from_secs(1);

/// The hub and one device, which talk to each other.
struct Home {
    hub: Hub,
    device: Tasmota,
}

type Changes = Result<Vec<Change>, Box<dyn Error>>;

impl Home {
    fn with(device: Tasmota) -> Result<Self, Box<dyn Error>> {
        Ok(Self {
            hub: Hub::new(device.topic)?,
            device,
        })
    }

    /// The device says this, and both go on until neither has anything more
    /// to say. What has changed for the hub.
    fn hears(&mut self, messages: Vec<Message>) -> Changes {
        let mut changes = Vec::new();
        for (topic, payload) in messages {
            changes.extend(self.hub.hears(&topic, payload)?);
        }
        while let Some(question) = self.hub.question() {
            for (topic, payload) in self.device.answers(&question) {
                changes.extend(self.hub.hears(&topic, payload)?);
            }
        }
        Ok(changes)
    }

    /// The hub tells the device to do this. What has changed.
    fn tells(&mut self, command: Command) -> Changes {
        let message = self.hub.device.command(command)?;
        let answer = self.device.answers(&message);
        assert!(!answer.is_empty(), "nobody heard {message:?}");
        self.hears(answer)
    }

    /// The device connects. A moment later it hears commands.
    fn device_starts(&mut self) -> Changes {
        let online = self.device.comes_online();
        let mut changes = self.hears(vec![online])?;
        self.device.is_subscribed = true;
        self.hub.waits(SECOND);
        changes.extend(self.hears(Vec::new())?);
        Ok(changes)
    }

    /// The broker notices that the device is gone.
    fn device_is_gone(&mut self) -> Changes {
        self.device.is_subscribed = false;
        let topic = format!("tele/{}/LWT", self.device.topic);
        self.hears(vec![(topic, "Offline".to_owned())])
    }
}

/// A lamp on a relay, with a button.
fn lamp() -> Tasmota {
    Tasmota {
        topic: "tasmota_005301",
        address: "00:00:5E:00:53:01",
        device_name: "Reading lamp",
        output_names: vec!["Reading lamp"],
        outputs: vec![false],
        light: Vec::new(),
        is_subscribed: false,
    }
}

#[test]
fn a_day_in_the_life_of_a_lamp() -> TestResult {
    let mut home = Home::with(lamp())?;

    // It is plugged in for the first time. The first question comes before it
    // listens, and is asked again.
    let changes = home.device_starts()?;
    assert_eq!(changes.first(), Some(&Change::Online));
    assert_eq!(changes.last(), Some(&Change::Firmware));
    assert_eq!(
        changes
            .iter()
            .filter(|change| **change == Change::Ready)
            .count(),
        1
    );
    let known = &home.hub.device;
    assert!(known.is_ready());
    assert_eq!(known.address(), Some("00:00:5E:00:53:01".parse()?));
    assert_eq!(known.name(), Some("Reading lamp"));
    assert_eq!(known.light(), None);
    assert_eq!(home.hub.outputs(), [(1, Some(false))]);

    // The Portal switches it on.
    let its_output = Change::Output(Output::FIRST);
    assert_eq!(home.tells(Command::On(Output::FIRST))?, [its_output]);
    assert_eq!(home.hub.outputs(), [(1, Some(true))]);
    // On again is no news.
    assert_eq!(home.tells(Command::On(Output::FIRST))?, []);

    // Somebody presses the button at the wall.
    let pressed = home.device.button_is_pressed(0);
    assert_eq!(home.hears(pressed)?, [its_output]);
    assert_eq!(home.hub.outputs(), [(1, Some(false))]);

    // Every five minutes it says the same again.
    for _ in 0..3 {
        home.hub.waits(300 * SECOND);
        let report = home.device.reports();
        assert_eq!(home.hears(vec![report])?, []);
    }

    // An automation changes it over.
    assert_eq!(home.tells(Command::Toggle(Output::FIRST))?, [its_output]);
    assert_eq!(home.hub.outputs(), [(1, Some(true))]);

    // Somebody pulls the plug.
    assert_eq!(home.device_is_gone()?, [Change::Online]);
    assert_eq!(home.hub.device.is_online(), Some(false));
    assert!(home.hub.device.is_ready(), "it still belongs to the home");

    // It comes back, dark, with a new name.
    home.device.outputs[0] = false;
    home.device.device_name = "Bedside lamp";
    let changes = home.device_starts()?;
    assert_eq!(changes, [Change::Online, Change::Name, its_output]);
    assert_eq!(home.hub.device.name(), Some("Bedside lamp"));
    assert_eq!(home.hub.outputs(), [(1, Some(false))]);
    Ok(())
}

#[test]
fn a_switch_for_two_lamps() -> TestResult {
    let mut home = Home::with(Tasmota {
        device_name: "Living room",
        output_names: vec!["Table", "Sofa"],
        outputs: vec![false, true],
        ..lamp()
    })?;
    let changes = home.device_starts()?;
    let ready = changes.iter().position(|change| *change == Change::Ready);
    let named = changes
        .iter()
        .rposition(|change| *change == Change::Outputs);
    assert!(
        named <= ready,
        "a name came after the device was ready: {changes:?}"
    );
    let second = output(2)?;
    let known = &home.hub.device;
    assert_eq!(known.name(), Some("Living room"));
    assert_eq!(known.output_name(Output::FIRST), Some("Table"));
    assert_eq!(known.output_name(second), Some("Sofa"));
    assert_eq!(home.hub.outputs(), [(1, Some(false)), (2, Some(true))]);

    // One does not move the other.
    assert_eq!(home.tells(Command::Off(second))?, [Change::Output(second)]);
    assert_eq!(home.hub.outputs(), [(1, Some(false)), (2, Some(false))]);
    let pressed = home.device.button_is_pressed(0);
    assert_eq!(home.hears(pressed)?, [Change::Output(Output::FIRST)]);
    assert_eq!(home.hub.outputs(), [(1, Some(true)), (2, Some(false))]);
    Ok(())
}

#[test]
fn a_lamp_that_can_be_dimmed() -> TestResult {
    let mut home = Home::with(Tasmota {
        light: vec![("Dimmer", "40".to_owned())],
        ..lamp()
    })?;
    home.device_starts()?;
    let light = home.hub.device.light().ok_or("not a light")?;
    assert_eq!(light.kind, LightKind::Dimmable);
    assert_eq!((light.output, light.brightness), (Output::FIRST, Some(40)));
    assert_eq!(home.hub.outputs(), [(1, Some(false))]);

    // It goes on with its brightness, and off at 0.
    let its_output = Change::Output(Output::FIRST);
    assert_eq!(
        home.tells(Command::Brightness(70))?,
        [its_output, Change::Light]
    );
    assert_eq!(home.hub.outputs(), [(1, Some(true))]);
    assert_eq!(
        home.tells(Command::Brightness(0))?,
        [its_output, Change::Light]
    );
    assert_eq!(home.hub.outputs(), [(1, Some(false))]);
    assert!(home.tells(Command::WhiteTemperature(300)).is_err());
    Ok(())
}

#[test]
fn a_lamp_with_colors() -> TestResult {
    let mut home = Home::with(Tasmota {
        outputs: vec![true],
        light: vec![
            ("Dimmer", "100".to_owned()),
            ("Color", r#""FF00000000""#.to_owned()),
            ("HSBColor", r#""0,100,100""#.to_owned()),
        ],
        ..lamp()
    })?;
    home.device_starts()?;
    let light = home.hub.device.light().ok_or("not a light")?;
    assert_eq!(light.kind, LightKind::RgbCct);
    let red = Color {
        hue: 0,
        saturation: 100,
    };
    assert_eq!(light.color, Some(red));

    let blue = Color {
        hue: 210,
        saturation: 100,
    };
    let command = Command::Color {
        color: blue,
        brightness: 60,
    };
    assert_eq!(home.tells(command)?, [Change::Light]);
    let light = home.hub.device.light().ok_or("not a light")?;
    assert_eq!((light.color, light.brightness), (Some(blue), Some(60)));

    assert_eq!(home.tells(Command::WhiteTemperature(400))?, [Change::Light]);
    let light = home.hub.device.light().ok_or("not a light")?;
    assert_eq!((light.color, light.white_temperature), (None, Some(400)));
    Ok(())
}

#[test]
fn a_plug_that_measures_what_the_washing_machine_uses() -> TestResult {
    let mut home = Home::with(Tasmota {
        topic: "washer",
        device_name: "Washing machine",
        output_names: vec!["Washing machine"],
        outputs: vec![true],
        ..lamp()
    })?;
    home.device_starts()?;
    // The form is described in Sonoff-Pow-R2.
    let sensor = (
        "tele/washer/SENSOR".to_owned(),
        r#"{"Time":"2026-12-23T18:05:00","ENERGY":{"Total":41.7,"Power":1870,"Factor":0.97,"Voltage":231,"Current":8.345}}"#.to_owned(),
    );
    assert_eq!(home.hears(vec![sensor])?, []);
    // MQTT: more power than there should be.
    let warning = ("tele/washer/POWER_HIGH".to_owned(), "ON".to_owned());
    assert_eq!(home.hears(vec![warning])?, []);

    assert_eq!(home.hub.device.light(), None);
    assert!(home.tells(Command::Brightness(50)).is_err());
    let its_output = Change::Output(Output::FIRST);
    assert_eq!(home.tells(Command::Off(Output::FIRST))?, [its_output]);
    Ok(())
}
