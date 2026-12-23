// SPDX-License-Identifier: Apache-2.0
//! What a message says, and what of it is new.

use crate::TestResult;
use crate::support::{Hub, output};
use cave_home_tasmota::{Change, Color, Light, LightKind, MacAddress, Output};

const ON: Option<bool> = Some(true);
const OFF: Option<bool> = Some(false);

// ---- online and offline --------------------------------------------------------------

#[test]
fn a_device_is_online_and_offline_as_its_last_will_says() -> TestResult {
    let mut hub = Hub::new("tasmota_005301")?;
    assert_eq!(hub.device.is_online(), None);
    // MQTT: the broker has kept `Online` for the hub.
    let changes = hub.finds("tele/tasmota_005301/LWT", "Online")?;
    assert_eq!(changes, [Change::Online]);
    assert_eq!(hub.device.is_online(), Some(true));
    // The Will, published by the broker.
    let changes = hub.hears("tele/tasmota_005301/LWT", "Offline")?;
    assert_eq!(changes, [Change::Online]);
    assert_eq!(hub.device.is_online(), Some(false));
    // Twice the same is no news.
    assert_eq!(hub.hears("tele/tasmota_005301/LWT", "Offline")?, []);
    Ok(())
}

#[test]
fn a_device_that_has_taken_another_topic_is_not_at_this_one_any_more() -> TestResult {
    // SetOption10: the message on the old topic is removed, which is an empty
    // retained one (MQTT 5.0 §3.3.1.3).
    let mut hub = Hub::with_online("lamp")?;
    assert_eq!(hub.hears("tele/lamp/LWT", "")?, [Change::Online]);
    assert_eq!(hub.device.is_online(), Some(false));
    Ok(())
}

#[test]
fn a_word_that_is_neither_online_nor_offline_changes_nothing() -> TestResult {
    // The broker publishes the last will, so it is no sign of life either.
    let mut hub = Hub::with_online("lamp")?;
    for known in ["Online", "Offline"] {
        hub.hears("tele/lamp/LWT", known)?;
        for word in ["Çevrimdışı", "online?", "0", r#"{"LWT":"Online"}"#] {
            assert_eq!(hub.finds("tele/lamp/LWT", word)?, [], "{word}");
            assert_eq!(hub.hears("tele/lamp/LWT", word)?, [], "{word}");
        }
        assert_eq!(hub.device.is_online(), Some(known == "Online"));
    }
    Ok(())
}

#[test]
fn a_device_that_says_something_is_online() -> TestResult {
    // The Will of a connection that broke can arrive after the device is back
    // with another connection.
    let mut hub = Hub::with_online("lamp")?;
    hub.hears("tele/lamp/LWT", "Offline")?;
    let changes = hub.hears("tele/lamp/SENSOR", r#"{"Time":"2026-12-23T08:00:00"}"#)?;
    assert_eq!(changes, [Change::Online]);
    assert_eq!(hub.device.is_online(), Some(true));

    // A message that was kept says nothing about now.
    hub.hears("tele/lamp/LWT", "Offline")?;
    hub.finds("tele/lamp/STATE", r#"{"POWER":"ON"}"#)?;
    assert_eq!(hub.device.is_online(), Some(false));
    assert_eq!(hub.outputs(), [(1, ON)]);
    Ok(())
}

#[test]
fn a_device_that_goes_to_sleep_is_not_online() -> TestResult {
    // DeepSleep: it says `Offline` itself, and until when it sleeps. The
    // answer to `DeepSleepTime` and the report of such a device are signs of
    // life like all others.
    let mut hub = Hub::with_online("garden-sensor")?;
    let going_to_sleep = r#"{"DeepSleep":{"Time":"2026-12-23T15:00:00","Epoch":1798038000}}"#;
    assert_eq!(
        hub.hears("stat/garden-sensor/DEEPSLEEP", going_to_sleep)?,
        []
    );
    assert_eq!(hub.device.is_online(), Some(true), "not yet");
    hub.hears("tele/garden-sensor/LWT", "Offline")?;
    for topic in ["stat/garden-sensor/DEEPSLEEP", "stat/garden-sensor/RESULT"] {
        assert_eq!(hub.hears(topic, going_to_sleep)?, []);
        assert_eq!(hub.device.is_online(), Some(false));
    }
    for (topic, payload) in [
        ("stat/garden-sensor/RESULT", r#"{"DeepSleepTime":900}"#),
        (
            "tele/garden-sensor/STATE",
            r#"{"Uptime":"0T00:00:21","Wifi":{"DeepSleep":900}}"#,
        ),
    ] {
        hub.hears("tele/garden-sensor/LWT", "Offline")?;
        hub.hears(topic, payload)?;
        assert_eq!(hub.device.is_online(), Some(true), "{payload}");
    }
    Ok(())
}

// ---- outputs ------------------------------------------------------------------------

#[test]
fn power_is_said_in_json_and_as_a_word_and_is_news_once() -> TestResult {
    // MQTT, "Command flow".
    let mut hub = Hub::with_online("hall_lamp")?;
    let changes = hub.hears("stat/hall_lamp/RESULT", r#"{"POWER":"OFF"}"#)?;
    assert_eq!(changes, [Change::Outputs, Change::Output(Output::FIRST)]);
    assert_eq!(hub.outputs(), [(1, OFF)]);
    assert_eq!(hub.hears("stat/hall_lamp/POWER", "OFF")?, []);

    let changes = hub.hears("stat/hall_lamp/RESULT", r#"{"POWER":"ON"}"#)?;
    assert_eq!(changes, [Change::Output(Output::FIRST)]);
    assert_eq!(hub.hears("stat/hall_lamp/POWER", "ON")?, []);
    assert_eq!(hub.device.is_on(Output::FIRST), ON);
    Ok(())
}

#[test]
fn each_of_several_outputs_has_its_own_state() -> TestResult {
    // MQTT, "Examples"; TuyaMCU.
    let mut hub = Hub::with_online("floor-lamp")?;
    hub.hears("stat/floor-lamp/RESULT", r#"{"POWER1":"ON"}"#)?;
    hub.hears("stat/floor-lamp/POWER1", "ON")?;
    hub.hears("stat/floor-lamp/POWER4", "OFF")?;
    assert_eq!(hub.outputs(), [(1, ON), (4, OFF)]);
    assert_eq!(hub.device.is_on(output(2)?), None);
    Ok(())
}

#[test]
fn power_and_power1_are_the_same_output() -> TestResult {
    // Commands, `Power<x>`; SetOption26.
    let mut hub = Hub::with_online("lamp")?;
    hub.hears("stat/lamp/RESULT", r#"{"POWER":"ON"}"#)?;
    assert_eq!(
        hub.hears("stat/lamp/RESULT", r#"{"POWER1":"OFF"}"#)?,
        [Change::Output(Output::FIRST)]
    );
    assert_eq!(hub.outputs(), [(1, OFF)]);
    Ok(())
}

#[test]
fn json_on_the_power_topic_is_read_as_json() -> TestResult {
    // DeepSleep: a device with SetOption4 says both on one topic.
    let mut hub = Hub::with_online("garden-sensor")?;
    hub.hears("stat/garden-sensor/POWER", r#"{"POWER":"ON"}"#)?;
    assert_eq!(hub.outputs(), [(1, ON)]);
    assert_eq!(hub.hears("stat/garden-sensor/POWER", "ON")?, []);
    assert_eq!(
        hub.hears("stat/garden-sensor/POWER", r#"{"POWER":"OFF"}"#)?,
        [Change::Output(Output::FIRST)]
    );
    Ok(())
}

#[test]
fn a_regular_report_has_all_outputs() -> TestResult {
    // ADC.
    let mut hub = Hub::with_online("tasmota")?;
    hub.hears(
        "tele/tasmota/STATE",
        r#"{"Time":"2026-12-23T07:45:10","Uptime":"2T03:14:05","UptimeSec":184445,"Vcc":3.3,"Heap":26,"SleepMode":"Dynamic","Sleep":50,"LoadAvg":21,"MqttCount":3,"POWER":"OFF","Wifi":{"AP":1,"SSId":"OurHome","BSSId":"00:00:5E:00:53:10","Channel":6,"RSSI":74,"LinkCount":2,"Downtime":"0T00:00:04"}}"#,
    )?;
    assert_eq!(hub.outputs(), [(1, OFF)]);
    assert_eq!(hub.device.light(), None);

    // DeepSleep: a device without any. What was heard before is gone.
    let changes = hub.hears(
        "tele/tasmota/STATE",
        r#"{"Time":"2026-12-23T07:50:02","Epoch":1798012202,"Uptime":"0T00:00:21","UptimeSec":21,"Heap":23,"SleepMode":"Dynamic","Sleep":50,"LoadAvg":24,"MqttCount":1,"Wifi":{"AP":1,"SSId":"OurHome","BSSId":"00:00:5E:00:53:10","Channel":6,"RSSI":61,"LinkCount":1,"Downtime":"0T00:00:05","DeepSleep":900,"Heap":24800}}"#,
    )?;
    assert_eq!(changes, [Change::Outputs]);
    assert_eq!(hub.outputs(), []);
    Ok(())
}

#[test]
fn an_answer_about_one_output_takes_none_of_the_others_away() -> TestResult {
    let mut hub = Hub::with_online("switch")?;
    hub.hears("tele/switch/STATE", r#"{"POWER1":"OFF","POWER2":"ON"}"#)?;
    assert_eq!(
        hub.hears("stat/switch/RESULT", r#"{"POWER1":"ON"}"#)?,
        [Change::Output(Output::FIRST)]
    );
    assert_eq!(hub.outputs(), [(1, ON), (2, ON)]);
    Ok(())
}

#[test]
fn the_words_for_on_and_off_can_be_the_households_own() -> TestResult {
    // JSON-Status-Responses: "ON" => "AN"; Commands, `StateText<x>`.
    let mut hub = Hub::with_online("lampe")?;
    hub.hears("tele/lampe/STATE", r#"{"POWER1":"AN","POWER2":"AUS"}"#)?;
    // Nobody can know yet which one is on.
    assert_eq!(hub.outputs(), [(1, None), (2, None)]);

    assert_eq!(
        hub.hears("stat/lampe/RESULT", r#"{"StateText1":"AUS"}"#)?,
        [Change::Output(output(2)?)]
    );
    assert_eq!(
        hub.hears("stat/lampe/RESULT", r#"{"StateText2":"AN"}"#)?,
        [Change::Output(Output::FIRST)]
    );
    assert_eq!(hub.outputs(), [(1, ON), (2, OFF)]);
    // The words of the documentation are understood as well.
    hub.hears("stat/lampe/RESULT", r#"{"POWER1":"OFF"}"#)?;
    assert_eq!(hub.device.is_on(Output::FIRST), OFF);
    Ok(())
}

#[test]
fn own_words_come_before_those_of_the_documentation() -> TestResult {
    // A contact that the household reads the other way round.
    let mut hub = Hub::with_online("contact")?;
    hub.hears("stat/contact/RESULT", r#"{"StateText1":"ON"}"#)?;
    hub.hears("stat/contact/RESULT", r#"{"StateText2":"OFF"}"#)?;
    hub.hears("stat/contact/POWER", "ON")?;
    assert_eq!(hub.device.is_on(Output::FIRST), OFF);
    Ok(())
}

#[test]
fn numbers_and_other_spellings_of_on_and_off_are_understood() -> TestResult {
    // Commands, "How to use commands": 0, off and false; 1, on and true.
    // Rules has a message with "1".
    let mut hub = Hub::with_online("kettle")?;
    for (value, expected) in [
        (r#""1""#, ON),
        (r#""0""#, OFF),
        ("1", ON),
        ("0", OFF),
        ("true", ON),
        ("false", OFF),
        (r#""on""#, ON),
        (r#""Off""#, OFF),
        (r#""TRUE""#, ON),
    ] {
        hub.hears("stat/kettle/RESULT", format!(r#"{{"POWER1":{value}}}"#))?;
        assert_eq!(hub.device.is_on(Output::FIRST), expected, "{value}");
        hub.hears("stat/kettle/POWER1", value.trim_matches('"'))?;
        assert_eq!(hub.device.is_on(Output::FIRST), expected, "{value}");
    }
    Ok(())
}

#[test]
fn an_output_whose_state_cannot_be_read_is_there_all_the_same() -> TestResult {
    // openHAB: a report with `"POWER":"POWER"`.
    let mut hub = Hub::with_online("heater")?;
    hub.hears(
        "tele/heater/STATE",
        r#"{"Time":"2026-12-23T08:10:00", "Uptime":340, "Vcc":3.2, "POWER":"POWER", "Wifi":{"AP":1, "SSID":"OurHome", "RSSI":88, "APMac":"00:00:5E:00:53:10"}}"#,
    )?;
    assert_eq!(hub.outputs(), [(1, None)]);
    hub.hears("stat/heater/RESULT", r#"{"POWER":"OFF"}"#)?;
    assert_eq!(hub.outputs(), [(1, OFF)]);

    hub.hears(
        "tele/heater/STATE",
        r#"{"POWER1":null,"POWER2":["ON"],"POWER3":"ON","POWER4":""}"#,
    )?;
    assert_eq!(hub.outputs(), [(1, None), (2, None), (3, ON), (4, None)]);
    Ok(())
}

#[test]
fn a_state_that_is_known_stays_when_a_message_has_none() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    hub.hears("stat/lamp/POWER", "ON")?;
    // The first is what a broker passes on when a retained message is
    // removed (MQTT 5.0 §3.3.1.3).
    for (topic, payload) in [
        ("stat/lamp/POWER", ""),
        ("stat/lamp/POWER", "  "),
        ("stat/lamp/POWER", "null"),
        ("stat/lamp/RESULT", r#"{"POWER":""}"#),
        ("stat/lamp/RESULT", r#"{"POWER":null}"#),
        ("stat/lamp/RESULT", r#"{"POWER1":{"ON":1}}"#),
    ] {
        assert_eq!(hub.hears(topic, payload)?, [], "{topic} {payload}");
    }
    assert_eq!(hub.outputs(), [(1, ON)]);
    Ok(())
}

#[test]
fn power_of_something_else_is_no_output() -> TestResult {
    let mut hub = Hub::with_online("tasmota")?;
    for (topic, payload) in [
        // MQTT: a warning that the power is lower than it should be.
        ("tele/tasmota/POWER_LOW", "ON"),
        // Matter.
        (
            "stat/tasmota/RESULT",
            r#"{"MtrUpdate":{"Ep":4,"Name":"Pantry","Power":true}}"#,
        ),
        ("stat/tasmota/COMMAND", r#"{"Name":"Pantry","Power":1}"#),
        // Commands, `ZbReceived`: a lamp behind a gateway.
        (
            "tele/tasmota/SENSOR",
            r#"{"ZbReceived":{"0x1C4E":{"Dimmer":130,"Endpoint":1,"LinkQuality":55}}}"#,
        ),
        // MCP230xx.
        (
            "stat/tasmota/RESULT",
            r#"{"S29cmnd_D3":{"COMMAND":"ON","STATE":"ON"}}"#,
        ),
        // Buttons-and-Switches: the household names a switch as it likes.
        (
            "tele/tasmota/SENSOR",
            r#"{"Time":"2026-12-23T08:00:00","Switch1":"OFF"}"#,
        ),
        (
            "tele/tasmota/SENSOR",
            r#"{"Time":"2026-12-23T08:00:00","POWER":"ON","Dimmer":20}"#,
        ),
        // Numbers no output has.
        ("stat/tasmota/RESULT", r#"{"POWER0":"ON","POWER33":"ON"}"#),
        (
            "stat/tasmota/RESULT",
            r#"{"POWER01":"ON","POWER+1":"ON","POWER 1":"ON","power1":"ON"}"#,
        ),
        ("stat/tasmota/POWER300", "ON"),
    ] {
        assert_eq!(hub.hears(topic, payload)?, [], "{topic} {payload}");
    }
    assert_eq!(hub.outputs(), []);
    assert_eq!(hub.device.light(), None);
    Ok(())
}

// ---- lights -------------------------------------------------------------------------

#[test]
fn a_device_that_reports_a_brightness_is_a_light() -> TestResult {
    // TuyaMCU: five outputs and a brightness, on `stat`.
    let mut hub = Hub::with_online("floor-lamp")?;
    let changes = hub.hears(
        "stat/floor-lamp/STATE",
        r#"{"Time":"2026-12-23T19:20:30","Uptime":"1T02:03:04","UptimeSec":93784,"Heap":25,"SleepMode":"Dynamic","Sleep":0,"LoadAvg":980,"MqttCount":2,"POWER1":"ON","POWER2":"OFF","POWER3":"ON","POWER4":"OFF","POWER5":"ON","Dimmer":70,"Fade":"OFF","Speed":1,"LedTable":"OFF","Wifi":{"AP":1,"SSId":"OurHome","BSSId":"00:00:5E:00:53:10","Channel":6,"RSSI":48,"LinkCount":1,"Downtime":"0T00:00:07"}}"#,
    )?;
    assert_eq!(
        hub.outputs(),
        [(1, ON), (2, OFF), (3, ON), (4, OFF), (5, ON)]
    );
    assert_eq!(
        hub.device.light(),
        Some(Light {
            // Home-Assistant, Commands: relays are numbered before lights.
            output: output(5)?,
            kind: LightKind::Dimmable,
            brightness: Some(70),
            white_temperature: None,
            color: None,
            white: None,
        })
    );
    assert_eq!(changes.last(), Some(&Change::Light));
    Ok(())
}

#[test]
fn a_new_brightness_is_news_and_the_same_one_is_not() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    hub.hears("tele/lamp/STATE", r#"{"POWER":"ON","Dimmer":40}"#)?;
    let changes = hub.hears("stat/lamp/RESULT", r#"{"POWER":"ON","Dimmer":65}"#)?;
    assert_eq!(changes, [Change::Light]);
    assert_eq!(
        hub.device.light().and_then(|light| light.brightness),
        Some(65)
    );
    assert_eq!(hub.hears("stat/lamp/RESULT", r#"{"Dimmer":65}"#)?, []);
    Ok(())
}

/// The kind of light and its color after a report with `values` in it.
fn light_with(values: &str) -> Result<(LightKind, Option<Color>), Box<dyn std::error::Error>> {
    let mut hub = Hub::with_online("lamp")?;
    hub.hears("tele/lamp/STATE", format!(r#"{{"POWER":"ON",{values}}}"#))?;
    let light = hub.device.light().ok_or("not a light")?;
    Ok((light.kind, light.color))
}

#[test]
fn the_kind_of_a_light_is_the_number_of_its_channels() -> TestResult {
    // Lights, "Light Types": which commands each type has. The colors in the
    // two ways of SetOption17: Home-Assistant, Commands.
    use LightKind::{Cct, Dimmable, Rgb, RgbCct, Rgbw};
    for (values, expected) in [
        (r#""Dimmer":50"#, Dimmable),
        (r#""Dimmer":50,"Color":"80""#, Dimmable),
        (r#""Dimmer":50,"Color":"128""#, Dimmable),
        (r#""Dimmer":50,"Color":"8000""#, Cct),
        (r#""Dimmer":50,"Color":"128,0""#, Cct),
        (r#""Dimmer":50,"CT":300"#, Cct),
        (r#""Dimmer":50,"Color":"800000""#, Rgb),
        (r#""Dimmer":50,"Color":"128,0,0""#, Rgb),
        (r#""Dimmer":50,"HSBColor":"0,100,50""#, Rgb),
        (r#""Dimmer":50,"Color":"30508000""#, Rgbw), // Lights, White Blend Mode
        (r#""Dimmer":50,"Color":"48,80,128,0""#, Rgbw),
        (r#""Dimmer":50,"HSBColor":"0,100,50","White":0"#, Rgbw),
        (r#""Dimmer":50,"Color":"8000000000""#, RgbCct),
        (r#""Dimmer":50,"Color":"128,0,0,0,0""#, RgbCct),
        (r#""Dimmer":50,"HSBColor":"0,100,50","CT":153"#, RgbCct),
        // White of a light with one or two channels is its brightness.
        (r#""Dimmer":50,"White":50"#, Dimmable),
        (r#""Dimmer":50,"CT":300,"White":50"#, Cct),
    ] {
        assert_eq!(light_with(values)?.0, expected, "{values}");
    }
    Ok(())
}

#[test]
fn the_kind_says_what_a_light_can_do() {
    use LightKind::{Cct, Dimmable, Rgb, RgbCct, Rgbw};
    let kinds = [Dimmable, Cct, Rgb, Rgbw, RgbCct];
    assert_eq!(
        kinds.map(LightKind::has_color),
        [false, false, true, true, true]
    );
    assert_eq!(
        kinds.map(LightKind::has_white_temperature),
        [false, true, false, false, true]
    );
    assert_eq!(
        kinds.map(LightKind::has_white),
        [false, false, false, true, true]
    );
}

#[test]
fn a_color_is_read_from_every_way_of_writing_it() -> TestResult {
    let color = |hue, saturation| Some(Color { hue, saturation });
    for (values, expected) in [
        (r#""HSBColor":"0,100,100""#, color(0, 100)),
        (r#""HSBColor":"360,100,100""#, color(360, 100)), // Commands, `Json`
        (r#""HSBColor":"207,35,60""#, color(207, 35)),
        (r#""Color":"FF0000""#, color(0, 100)),
        (r##""Color":"#00FF00""##, color(120, 100)),
        (r#""Color":"0000ff""#, color(240, 100)),
        (r#""Color":"255,255,0""#, color(60, 100)),
        (r#""Color":"255,0,255""#, color(300, 100)),
        (r#""Color":"FF8000""#, color(30, 100)),
        (r#""Color":"FF0080""#, color(330, 100)),
        (r#""Color":"FF8080""#, color(0, 50)),
        (r#""Color":"FFFFFF""#, color(0, 0)),
        // The same color at a tenth of the brightness. Rules.
        (r#""Color":"10,0,0""#, color(0, 100)),
        // What the device itself says about hue and saturation is exact.
        (r#""Color":"803430","HSBColor":"3,62,50""#, color(3, 62)),
    ] {
        assert_eq!(light_with(values)?.1, expected, "{values}");
    }
    Ok(())
}

#[test]
fn a_light_that_shows_white_has_no_color() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    hub.hears(
        "tele/lamp/STATE",
        r#"{"POWER":"ON","Dimmer":100,"Color":"FF00000000","HSBColor":"0,100,100"}"#,
    )?;
    assert!(
        hub.device
            .light()
            .is_some_and(|light| light.color.is_some())
    );

    // White from the channels for white.
    hub.hears(
        "stat/lamp/RESULT",
        r#"{"POWER":"ON","Dimmer":100,"Color":"00000000FF","HSBColor":"0,0,0","CT":500}"#,
    )?;
    let light = hub.device.light().ok_or("not a light")?;
    assert_eq!((light.color, light.white_temperature), (None, Some(500)));
    assert_eq!(light.kind, LightKind::RgbCct);

    // All channels dark: nothing about the color is said.
    hub.hears("stat/lamp/RESULT", r#"{"Color":"0,0,255,0,0"}"#)?;
    hub.hears("stat/lamp/RESULT", r#"{"POWER":"OFF","Color":"0,0,0,0,0"}"#)?;
    let light = hub.device.light().ok_or("not a light")?;
    assert_eq!(
        light.color,
        Some(Color {
            hue: 240,
            saturation: 100
        })
    );
    Ok(())
}

#[test]
fn values_outside_the_documented_ranges_are_not_taken() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    hub.hears(
        "tele/lamp/STATE",
        r#"{"POWER":"ON","Dimmer":40,"CT":300,"White":20,"HSBColor":"10,20,40"}"#,
    )?;
    let before = hub.device.light();
    for payload in [
        r#"{"Dimmer":101}"#,
        r#"{"Dimmer":-1}"#,
        r#"{"Dimmer":40.5}"#,
        r#"{"Dimmer":"60"}"#,
        r#"{"Dimmer":1e300}"#,
        r#"{"CT":152}"#,
        r#"{"CT":501}"#,
        r#"{"CT":0}"#,
        r#"{"White":101}"#,
        r#"{"HSBColor":"361,20,40"}"#,
        r#"{"HSBColor":"10,101,40"}"#,
        r#"{"HSBColor":"11,21"}"#,
        r#"{"HSBColor":"11,21,41,51"}"#,
        r#"{"HSBColor":[11,21,41]}"#,
        r#"{"HSBColor":"ten,20,40"}"#,
        r#"{"Color":"256,0,0"}"#,
        r#"{"Color":"FF000000000000"}"#,
        r#"{"Color":"FFF"}"#,
        r#"{"Color":"GG0000"}"#,
        r#"{"Color":"1,2,3,4,5,6"}"#,
        r#"{"Color":""}"#,
        r##"{"Color":"#"}"##,
        r#"{"Color":"ü0ü0"}"#,
        r#"{"Color":7}"#,
    ] {
        assert_eq!(hub.hears("stat/lamp/RESULT", payload)?, [], "{payload}");
    }
    assert_eq!(hub.device.light(), before);
    Ok(())
}

#[test]
fn a_light_learns_more_about_itself_and_keeps_what_it_knew() -> TestResult {
    // One value after the other, and then a report with one of them.
    let mut hub = Hub::with_online("lamp")?;
    hub.hears("tele/lamp/STATE", r#"{"POWER":"ON","Dimmer":40}"#)?;
    for value in [
        r#"{"CT":200}"#,
        r#"{"White":20}"#,
        r#"{"Color":"0,0,255"}"#,
        r#"{"Uptime":"0T00:10:00","POWER":"ON","CT":210}"#,
    ] {
        hub.hears("tele/lamp/STATE", value)?;
        hub.hears("stat/lamp/RESULT", value)?;
    }
    assert_eq!(
        hub.device.light(),
        Some(Light {
            output: Output::FIRST,
            kind: LightKind::RgbCct,
            brightness: Some(40),
            white_temperature: Some(210),
            color: Some(Color {
                hue: 240,
                saturation: 100
            }),
            white: Some(20),
        })
    );
    Ok(())
}

#[test]
fn a_device_that_is_set_up_differently_after_a_restart_is_what_it_is_now() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    hub.hears(
        "tele/lamp/STATE",
        r#"{"POWER1":"ON","POWER2":"ON","Dimmer":40,"Color":"FF0000"}"#,
    )?;
    // Commands, `Module`: another module takes a restart.
    hub.hears("tele/lamp/LWT", "Online")?;
    hub.hears("tele/lamp/STATE", r#"{"POWER":"ON","Dimmer":40}"#)?;
    let light = hub.device.light().ok_or("not a light")?;
    assert_eq!(
        (light.kind, light.output),
        (LightKind::Dimmable, Output::FIRST)
    );

    let changes = hub.hears("tele/lamp/STATE", r#"{"POWER":"ON"}"#)?;
    assert_eq!(changes, [Change::Light]);
    assert_eq!(hub.device.light(), None);
    Ok(())
}

#[test]
fn a_plug_that_measures_energy_is_not_a_light() -> TestResult {
    let mut hub = Hub::with_online("washer")?;
    hub.hears("tele/washer/STATE", r#"{"Vcc":3.3,"POWER":"ON"}"#)?;
    // The form is described in Sonoff-Pow-R2.
    for (topic, payload) in [
        (
            "tele/washer/SENSOR",
            r#"{"Time":"2026-12-23T18:05:00","ENERGY":{"TotalStartTime":"2026-10-01T09:30:00","Total":41.7,"Yesterday":0.92,"Today":1.31,"Period":155,"Power":1870,"ApparentPower":1928,"ReactivePower":469,"Factor":0.97,"Voltage":231,"Current":8.345}}"#,
        ),
        (
            "stat/washer/STATUS8",
            r#"{"StatusSNS":{"Time":"2026-12-23T18:05:12","ENERGY":{"TotalStartTime":"2026-10-01T09:30:00","Total":41.8,"Yesterday":0.92,"Today":1.32,"Power":1858,"ApparentPower":1916,"ReactivePower":468,"Factor":0.97,"Voltage":230,"Current":8.33}}}"#,
        ),
    ] {
        assert_eq!(hub.hears(topic, payload)?, []);
    }
    assert_eq!(hub.outputs(), [(1, ON)]);
    assert_eq!(hub.device.light(), None);
    Ok(())
}

// ---- name, model, firmware, address ---------------------------------------------------

#[test]
fn a_device_says_model_and_firmware_when_it_starts() -> TestResult {
    // AWS-IoT has the values themselves, openHAB an object around them.
    let values = r#"{"Module":"Wall plug","Version":"12.4.0(plugs)","FallbackTopic":"cmnd/DVES_005301_fb/","GroupTopic":"plugs"}"#;
    for payload in [values.to_owned(), format!(r#"{{"Info1":{values}}}"#)] {
        let mut hub = Hub::with_online("tasmota")?;
        assert_eq!(
            hub.hears("tele/tasmota/INFO1", payload)?,
            [Change::Model, Change::Firmware]
        );
        assert_eq!(hub.device.model(), Some("Wall plug"));
        assert_eq!(hub.device.firmware(), Some("12.4.0(plugs)"));
    }
    Ok(())
}

#[test]
fn the_answers_to_status_are_read_wherever_they_come() -> TestResult {
    // JSON-Status-Responses, "Basic Response", with an address in it. Each
    // part alone, on the topic that openHAB and MQTT show, and all in one.
    let status = r#""Status":{"Module":1,"FriendlyName":"Hall","Topic":"sonoff","ButtonTopic":"0","Power":0,"PowerOnState":0,"LedState":1,"SaveData":0,"SaveState":1,"ButtonRetain":0,"PowerRetain":0}"#;
    let firmware = r#""StatusFWR":{"Version":"5.12.0a","BuildDateTime":"2018.02.11 16:15:40","Boot":31,"Core":"2_4_0","SDK":"2.1.0(deb1901)"}"#;
    let network = r#""StatusNET":{"Hostname":"XXX","IPAddress":"192.0.2.10","Gateway":"192.0.2.1","Subnetmask":"255.255.255.0","DNSServer":"192.0.2.1","Mac":"00:00:5E:00:53:0A","Webserver":2,"WifiConfig":4}"#;
    let state = r#""StatusSTS":{"Time":"2018.02.15 01:00:50","Uptime":"1 02:33:26","Vcc":3.504,"POWER":"OFF","Wifi":{"AP":1,"SSId":"Home","RSSI":100,"APMac":"00:00:5E:00:53:F0"}}"#;
    let one_by_one = [
        ("stat/sonoff/STATUS", format!("{{{status}}}")),
        ("stat/sonoff/STATUS2", format!("{{{firmware}}}")),
        ("stat/sonoff/STATUS5", format!("{{{network}}}")),
        ("stat/sonoff/STATUS11", format!("{{{state}}}")),
    ];
    let at_once = [(
        "stat/sonoff/STATUS0",
        format!("{{{status},{firmware},{network},{state}}}"),
    )];
    for messages in [&one_by_one[..], &at_once[..]] {
        let mut hub = Hub::with_online("sonoff")?;
        for (topic, payload) in messages {
            hub.hears(topic, payload)?;
        }
        assert_eq!(hub.device.name(), Some("Hall"));
        assert_eq!(hub.device.firmware(), Some("5.12.0a"));
        assert_eq!(hub.device.address(), Some("00:00:5E:00:53:0A".parse()?));
        assert_eq!(hub.outputs(), [(1, OFF)]);
        assert_eq!(hub.device.light(), None);
    }
    Ok(())
}

#[test]
fn the_household_names_the_device_and_each_output() -> TestResult {
    // Home-Assistant: `DeviceName` for the device, `FriendlyName<x>` for its
    // outputs. Commands: the first is the name of the device as well unless
    // it has one of its own.
    let mut hub = Hub::with_online("switch")?;
    let changes = hub.hears("stat/switch/RESULT", r#"{"FriendlyName1":"Table"}"#)?;
    assert_eq!(changes, [Change::Name, Change::Outputs]);
    assert_eq!(hub.device.name(), Some("Table"));

    hub.hears("stat/switch/RESULT", r#"{"FriendlyName2":"Sofa"}"#)?;
    let changes = hub.hears("stat/switch/RESULT", r#"{"DeviceName":"Living room"}"#)?;
    assert_eq!(changes, [Change::Name]);
    assert_eq!(hub.device.name(), Some("Living room"));
    assert_eq!(hub.device.output_name(Output::FIRST), Some("Table"));
    assert_eq!(hub.device.output_name(output(2)?), Some("Sofa"));
    assert_eq!(hub.device.output_name(output(3)?), None);
    Ok(())
}

#[test]
fn several_names_in_one_answer_are_those_of_the_outputs() -> TestResult {
    let mut hub = Hub::with_online("switch")?;
    hub.hears(
        "stat/switch/STATUS",
        r#"{"Status":{"FriendlyName":["Table",7,"","Sofa"]}}"#,
    )?;
    assert_eq!(hub.device.output_name(Output::FIRST), Some("Table"));
    assert_eq!(hub.device.output_name(output(2)?), None);
    assert_eq!(hub.device.output_name(output(3)?), None);
    assert_eq!(hub.device.output_name(output(4)?), Some("Sofa"));

    // More names than any device has outputs.
    let names = vec![r#""Lamp""#; 1000].join(",");
    hub.hears(
        "stat/switch/STATUS",
        format!(r#"{{"Status":{{"FriendlyName":[{names}]}}}}"#),
    )?;
    assert_eq!(hub.device.output_name(output(32)?), Some("Lamp"));
    Ok(())
}

#[test]
fn the_name_every_device_comes_with_is_none_the_household_gave_it() -> TestResult {
    // MQTT: "something more descriptive than generic \"Tasmota\"".
    let mut hub = Hub::with_online("lamp")?;
    hub.hears("stat/lamp/RESULT", r#"{"DeviceName":"Tasmota"}"#)?;
    hub.hears(
        "stat/lamp/STATUS",
        r#"{"Status":{"FriendlyName":"Tasmota"}}"#,
    )?;
    assert_eq!(hub.device.name(), None);
    assert_eq!(hub.device.output_name(Output::FIRST), None);

    hub.hears("stat/lamp/RESULT", r#"{"FriendlyName1":" Reading lamp "}"#)?;
    assert_eq!(hub.device.name(), Some("Reading lamp"));
    // A name that is taken back.
    hub.hears("stat/lamp/RESULT", r#"{"FriendlyName1":"Tasmota"}"#)?;
    assert_eq!(hub.device.name(), None);
    Ok(())
}

#[test]
fn a_text_that_no_setting_can_hold_is_not_taken() -> TestResult {
    // Commands: all text settings together have at most 698 characters.
    let mut hub = Hub::with_online("lamp")?;
    hub.hears("stat/lamp/RESULT", r#"{"DeviceName":"Lamp"}"#)?;
    let of_length = |length| format!(r#"{{"DeviceName":"{}"}}"#, "ü".repeat(length));
    assert_eq!(hub.hears("stat/lamp/RESULT", of_length(699))?, []);
    assert_eq!(hub.device.name(), Some("Lamp"));
    assert_eq!(
        hub.hears("stat/lamp/RESULT", of_length(698))?,
        [Change::Name]
    );
    Ok(())
}

#[test]
fn the_address_is_that_of_one_device_or_none() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    let network = |mac: &str| format!(r#"{{"StatusNET":{{"Mac":{mac}}}}}"#);
    for mac in [
        r#""2C:3A:E8:XX:XX:XX""#, // JSON-Status-Responses, made unreadable there
        r#""00:00:00:00:00:00""#, // nobody
        r#""FF:FF:FF:FF:FF:FF""#, // everybody
        r#""01:00:5E:90:10:00""#, // a group, RFC 9542 §2.1.1
        r#""00:00:5E:00:53""#,
        r#""00:00:5E:00:53:01:02""#,
        r#""0:0:5E:0:53:1""#,
        r#""00-00-5E-00-53-01""#,
        r#""+0:00:5E:00:53:01""#,
        r#""""#,
        "5",
        "null",
    ] {
        assert_eq!(hub.hears("stat/lamp/STATUS5", network(mac))?, [], "{mac}");
    }
    assert_eq!(hub.device.address(), None);

    let changes = hub.hears("stat/lamp/STATUS5", network(r#""00:00:5e:00:53:01""#))?;
    assert_eq!(changes, [Change::Address]);
    let address = hub.device.address().ok_or("no address")?;
    assert_eq!(address.to_string(), "00:00:5E:00:53:01");
    assert_eq!(address.to_string().parse::<MacAddress>()?, address);
    Ok(())
}

// ---- messages nobody expects -------------------------------------------------------------

#[test]
fn a_message_that_cannot_be_read_changes_nothing() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    hub.hears(
        "tele/lamp/STATE",
        r#"{"POWER":"ON","Dimmer":40,"HSBColor":"10,20,40"}"#,
    )?;
    let deep = "[".repeat(10_000);
    let payloads: [&[u8]; 17] = [
        b"",
        b" ",
        b"\xff\xfe\x00\x01",
        b"{\"POWER\":\"OFF\"\xff}",
        b"{\"POWER\":\"OFF\"",
        b"{\"POWER\":\"OFF\"} and more",
        b"{'POWER':'OFF'}",
        b"{\"POWER\":nan}",
        b"[{\"POWER\":\"OFF\"}]",
        b"\"POWER\"",
        b"null",
        b"17",
        b"{\"Dimmer\":1e999}",
        // JSON that says nothing takes nothing away.
        b"{}",
        b"{\"Time\":\"2026-12-23T08:00:00\"}",
        b"{\"StatusSTS\":{},\"Status\":{},\"StatusFWR\":{},\"StatusNET\":{},\"Info1\":{}}",
        deep.as_bytes(),
    ];
    for name in [
        "RESULT", "STATE", "STATUS", "STATUS11", "INFO1", "SENSOR", "?",
    ] {
        for payload in payloads {
            let topic = format!("stat/lamp/{name}");
            assert_eq!(hub.hears(&topic, payload)?, [], "{topic} {payload:?}");
        }
    }
    assert_eq!(hub.outputs(), [(1, ON)]);
    assert_eq!(hub.device.is_online(), Some(true));
    Ok(())
}

#[test]
fn a_message_larger_than_any_of_a_device_is_not_read() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    let of_size = |size: usize| {
        let around = r#"{"POWER":"ON","x":""}"#;
        format!(
            r#"{{"POWER":"ON","x":"{}"}}"#,
            "x".repeat(size - around.len())
        )
    };
    assert_eq!(of_size(16 * 1024 + 1).len(), 16 * 1024 + 1);
    assert_eq!(hub.hears("tele/lamp/STATE", of_size(16 * 1024 + 1))?, []);
    assert_eq!(hub.outputs(), []);
    hub.hears("tele/lamp/STATE", of_size(16 * 1024))?;
    assert_eq!(hub.outputs(), [(1, ON)]);

    // Nor does it introduce a device.
    let full_topic = cave_home_tasmota::FullTopic::default();
    for (size, expected) in [(16 * 1024, true), (16 * 1024 + 1, false)] {
        let payload = of_size(size);
        let message = full_topic.incoming("tele/lamp/STATE", payload.as_bytes(), false)?;
        assert_eq!(message.introduces_a_device(), expected);
    }
    Ok(())
}

#[test]
fn what_can_be_read_counts_next_to_what_cannot() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    hub.hears(
        "stat/lamp/STATUS0",
        r#"{"Status":7,"StatusFWR":{"Version":12},"StatusNET":["Mac"],"Unknown":{"POWER":"OFF"},"StatusSTS":{"POWER1":"ON","POWER2":{"a":1},"Dimmer":"bright","CT":250,"Color":null,"":0}}"#,
    )?;
    assert_eq!(hub.outputs(), [(1, ON), (2, None)]);
    let light = hub.device.light().ok_or("not a light")?;
    assert_eq!(
        (light.brightness, light.white_temperature),
        (None, Some(250))
    );
    assert_eq!(hub.device.firmware(), None);
    Ok(())
}

#[test]
fn a_message_of_another_device_says_nothing_about_this_one() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    assert_eq!(hub.hears("stat/lamp2/POWER", "ON")?, []);
    assert_eq!(hub.hears("tele/lamp2/LWT", "Offline")?, []);
    assert_eq!(hub.outputs(), []);
    assert_eq!(hub.device.is_online(), Some(true));
    assert_eq!(hub.device.topic().as_str(), "lamp");
    Ok(())
}
