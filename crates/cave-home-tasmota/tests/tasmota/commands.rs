// SPDX-License-Identifier: Apache-2.0
//! What a hub can tell a device to do.

use crate::TestResult;
use crate::support::{Hub, output};
use cave_home_tasmota::{Color, Command, CommandError, FullTopic, Outgoing, Output};

const FIRST: Output = Output::FIRST;

/// A device that has reported `state`.
fn device_with(state: &str) -> Result<Hub, Box<dyn std::error::Error>> {
    let mut hub = Hub::with_online("lamp")?;
    hub.hears("tele/lamp/STATE", state)?;
    Ok(hub)
}

fn told(hub: &Hub, command: Command) -> Result<Outgoing, CommandError> {
    hub.device.command(command)
}

fn message(topic: &str, payload: &str) -> Outgoing {
    Outgoing {
        topic: topic.to_owned(),
        payload: payload.to_owned(),
    }
}

const fn color(hue: u16, saturation: u8, brightness: u8) -> Command {
    Command::Color {
        color: Color { hue, saturation },
        brightness,
    }
}

#[test]
fn an_output_goes_on_and_off_and_changes_over() -> TestResult {
    // Commands, `Power<x>`: 1, 0 and 2 mean on, off and toggle in every
    // language, and `Power1` is `Power`.
    let hub = device_with(r#"{"POWER":"OFF"}"#)?;
    assert_eq!(
        told(&hub, Command::On(FIRST)),
        Ok(message("cmnd/lamp/POWER1", "1"))
    );
    assert_eq!(
        told(&hub, Command::Off(FIRST)),
        Ok(message("cmnd/lamp/POWER1", "0"))
    );
    assert_eq!(
        told(&hub, Command::Toggle(FIRST)),
        Ok(message("cmnd/lamp/POWER1", "2"))
    );
    Ok(())
}

#[test]
fn each_output_is_told_by_its_number() -> TestResult {
    // MQTT: "`cmnd/tasmota/POWER4 off` turns off the 4th relay".
    let hub = device_with(r#"{"POWER1":"OFF","POWER4":"ON"}"#)?;
    let fourth = output(4)?;
    assert_eq!(
        told(&hub, Command::Off(fourth)),
        Ok(message("cmnd/lamp/POWER4", "0"))
    );
    // It has no second one, as far as it has said.
    for command in [Command::On, Command::Off, Command::Toggle] {
        assert_eq!(
            told(&hub, command(output(2)?)),
            Err(CommandError::NoSuchOutput(output(2)?))
        );
    }
    Ok(())
}

#[test]
fn a_device_that_has_said_nothing_of_itself_cannot_be_told_anything() -> TestResult {
    let hub = Hub::with_online("lamp")?;
    assert_eq!(
        told(&hub, Command::On(FIRST)),
        Err(CommandError::NoSuchOutput(FIRST))
    );
    assert_eq!(
        told(&hub, Command::Brightness(50)),
        Err(CommandError::NotAble("brightness"))
    );
    Ok(())
}

#[test]
fn an_output_has_a_number_from_1_to_32() -> TestResult {
    // Commands, `PulseTime<x>`: "x = 1..32".
    assert_eq!(Output::new(0), None);
    assert_eq!(Output::new(33), None);
    assert_eq!(Output::new(255), None);
    for number in 1..=32 {
        assert_eq!(output(number)?.number(), number);
        assert_eq!(output(number)?.to_string(), number.to_string());
    }
    Ok(())
}

#[test]
fn a_light_is_told_its_brightness_in_percent() -> TestResult {
    // Commands, `Dimmer`: 0..100.
    let hub = device_with(r#"{"POWER":"ON","Dimmer":40}"#)?;
    for percent in [0, 1, 65, 100] {
        assert_eq!(
            told(&hub, Command::Brightness(percent)),
            Ok(message("cmnd/lamp/Dimmer", &percent.to_string()))
        );
    }
    assert_eq!(
        told(&hub, Command::Brightness(101)),
        Err(CommandError::OutOfRange {
            what: "brightness",
            value: 101,
            lowest: 0,
            highest: 100
        })
    );
    Ok(())
}

#[test]
fn a_light_is_told_its_white_temperature_in_mireds() -> TestResult {
    // Commands, `CT`: 153..500.
    let hub = device_with(r#"{"POWER":"ON","Dimmer":40,"CT":300}"#)?;
    for mireds in [153, 326, 500] {
        assert_eq!(
            told(&hub, Command::WhiteTemperature(mireds)),
            Ok(message("cmnd/lamp/CT", &mireds.to_string()))
        );
    }
    for mireds in [0, 152, 501, u16::MAX] {
        assert_eq!(
            told(&hub, Command::WhiteTemperature(mireds)),
            Err(CommandError::OutOfRange {
                what: "white temperature",
                value: mireds,
                lowest: 153,
                highest: 500
            })
        );
    }
    Ok(())
}

#[test]
fn a_light_is_told_its_color() -> TestResult {
    // Commands, `HSBColor`: 0..360, 0..100, 0..100.
    let hub = device_with(r#"{"POWER":"ON","Dimmer":40,"Color":"FF0000"}"#)?;
    for (command, payload) in [
        (color(0, 0, 0), "0,0,0"),
        (color(207, 35, 60), "207,35,60"),
        (color(360, 100, 100), "360,100,100"),
    ] {
        assert_eq!(
            told(&hub, command),
            Ok(message("cmnd/lamp/HSBColor", payload))
        );
    }
    for (command, what, value, highest) in [
        (color(361, 50, 50), "hue", 361, 360),
        (color(50, 101, 50), "saturation", 101, 100),
        (color(50, 50, 101), "brightness", 101, 100),
    ] {
        assert_eq!(
            told(&hub, command),
            Err(CommandError::OutOfRange {
                what,
                value,
                lowest: 0,
                highest
            })
        );
    }
    Ok(())
}

#[test]
fn a_light_with_white_of_its_own_is_told_how_bright_that_is() -> TestResult {
    // Commands, `White`: 1..100.
    let hub = device_with(r#"{"POWER":"ON","Dimmer":40,"Color":"30508000"}"#)?;
    for percent in [1, 100] {
        assert_eq!(
            told(&hub, Command::White(percent)),
            Ok(message("cmnd/lamp/White", &percent.to_string()))
        );
    }
    for percent in [0, 101] {
        assert_eq!(
            told(&hub, Command::White(percent)),
            Err(CommandError::OutOfRange {
                what: "white",
                value: u16::from(percent),
                lowest: 1,
                highest: 100
            })
        );
    }
    Ok(())
}

#[test]
fn a_device_is_only_told_what_it_can_do() -> TestResult {
    // Lights, "Light Types".
    let brightness = Command::Brightness(50);
    let temperature = Command::WhiteTemperature(300);
    let color = color(120, 100, 50);
    let white = Command::White(50);
    let all = [brightness, temperature, color, white];
    for (state, able) in [
        // A plug.
        (r#"{"POWER":"ON"}"#, [false, false, false, false]),
        (r#"{"POWER":"ON","Dimmer":1}"#, [true, false, false, false]),
        (
            r#"{"POWER":"ON","Color":"8000"}"#,
            [true, true, false, false],
        ),
        (
            r#"{"POWER":"ON","Color":"800000"}"#,
            [true, false, true, false],
        ),
        (
            r#"{"POWER":"ON","Color":"80000000"}"#,
            [true, false, true, true],
        ),
        (r#"{"POWER":"ON","Color":"8000000000"}"#, [true; 4]),
    ] {
        let hub = device_with(state)?;
        assert_eq!(
            all.map(|command| told(&hub, command).is_ok()),
            able,
            "{state}"
        );
        assert!(told(&hub, Command::Toggle(FIRST)).is_ok(), "{state}");
    }
    let plug = device_with(r#"{"POWER":"ON"}"#)?;
    let refused = all.map(|command| told(&plug, command).err());
    assert_eq!(
        refused,
        ["brightness", "white temperature", "color", "white"]
            .map(|what| Some(CommandError::NotAble(what)))
    );
    Ok(())
}

#[test]
fn a_command_goes_where_the_device_listens() -> TestResult {
    for (full_topic, report, topic) in [
        (
            FullTopic::device_first(),
            "lamp/tele/STATE",
            "lamp/cmnd/POWER1",
        ),
        (
            "tasmota/bedroom/%topic%/%prefix%/".parse()?,
            "tasmota/bedroom/lamp/tele/STATE",
            "tasmota/bedroom/lamp/cmnd/POWER1",
        ),
    ] {
        let mut hub = Hub::with_layout(full_topic, "lamp")?;
        hub.hears(report, r#"{"POWER":"ON"}"#)?;
        assert_eq!(told(&hub, Command::On(FIRST)), Ok(message(topic, "1")));
    }
    Ok(())
}

#[test]
fn a_command_changes_nothing_before_the_device_has_answered() -> TestResult {
    let mut hub = device_with(r#"{"POWER":"OFF","Dimmer":40}"#)?;
    told(&hub, Command::Brightness(80))?;
    told(&hub, Command::On(FIRST))?;
    assert_eq!(hub.outputs(), [(1, Some(false))]);
    hub.hears("stat/lamp/RESULT", r#"{"POWER":"ON","Dimmer":80}"#)?;
    assert_eq!(hub.outputs(), [(1, Some(true))]);
    Ok(())
}

#[test]
fn an_error_says_in_plain_words_what_is_wrong() -> TestResult {
    let plug = device_with(r#"{"POWER":"ON"}"#)?;
    let lamp = device_with(r#"{"POWER":"ON","Dimmer":40}"#)?;
    let said = |hub: &Hub, command| told(hub, command).err().map(|error| error.to_string());
    assert_eq!(
        said(&plug, Command::On(output(2)?)).as_deref(),
        Some("this device has no output 2")
    );
    assert_eq!(
        said(&plug, Command::Brightness(50)).as_deref(),
        Some("the brightness of this device cannot be set")
    );
    assert_eq!(
        said(&lamp, Command::Brightness(200)).as_deref(),
        Some("brightness can be 0 to 100, not 200")
    );
    Ok(())
}
