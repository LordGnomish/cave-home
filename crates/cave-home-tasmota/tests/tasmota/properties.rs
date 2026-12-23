// SPDX-License-Identifier: Apache-2.0
//! What holds for every message, whoever sends it.

use cave_home_tasmota::{
    Change, Color, Command, CommandError, Device, DeviceTopic, FullTopic, MacAddress, Outgoing,
    Output,
};
use proptest::collection::{btree_map, vec};
use proptest::prelude::*;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const FIRST: Output = Output::FIRST;

fn config() -> ProptestConfig {
    ProptestConfig {
        cases: 512,
        // The seed of a failure is in the message of the test.
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

/// Names of messages, those with a meaning and any others.
fn name() -> impl Strategy<Value = String> {
    prop_oneof![
        proptest::sample::select(vec![
            "LWT", "RESULT", "STATE", "STATUS", "STATUS0", "STATUS2", "STATUS5", "STATUS11",
            "INFO1", "SENSOR", "POWER", "POWER1", "POWER2", "POWER32", "POWER33",
        ])
        .prop_map(str::to_owned),
        "[^/+#\\x00]{1,12}",
    ]
}

/// Keys with a meaning, and any others.
fn key() -> impl Strategy<Value = String> {
    prop_oneof![
        proptest::sample::select(vec![
            "POWER",
            "POWER1",
            "POWER2",
            "POWER32",
            "POWER33",
            "Dimmer",
            "CT",
            "White",
            "Color",
            "HSBColor",
            "Status",
            "StatusSTS",
            "StatusNET",
            "StatusFWR",
            "Info1",
            "Mac",
            "Version",
            "Module",
            "NAME",
            "GPIO",
            "Uptime",
            "DeviceName",
            "FriendlyName",
            "FriendlyName1",
            "FriendlyName2",
            "StateText1",
            "StateText2",
        ])
        .prop_map(str::to_owned),
        ".{0,8}",
    ]
}

/// Values with a meaning somewhere, and any others.
fn value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        (0_u16..=600).prop_map(Value::from),
        any::<f64>().prop_map(Value::from),
        proptest::sample::select(vec![
            "ON",
            "OFF",
            "on",
            "AN",
            "1",
            "Tasmota",
            "Lamp",
            "FF0000",
            "FF00000000",
            "0,0,0,5,5",
            "255,0,0",
            "207,35,60",
            "360,100,100",
            "00:00:5E:00:53:01",
            "00:00:5E:00:53:02",
        ])
        .prop_map(Value::from),
        ".{0,12}".prop_map(Value::from),
    ];
    leaf.prop_recursive(3, 24, 6, |inner| {
        prop_oneof![
            vec(inner.clone(), 0..5).prop_map(Value::from),
            object_of(inner).prop_map(Value::from),
        ]
    })
}

fn object_of(value: impl Strategy<Value = Value>) -> impl Strategy<Value = Map<String, Value>> {
    btree_map(key(), value, 0..6).prop_map(|values| values.into_iter().collect())
}

/// Whole messages with a meaning, so that a row of them leads somewhere.
const MESSAGES: [&str; 16] = [
    r#"{"StatusNET":{"Mac":"00:00:5E:00:53:01"}}"#,
    r#"{"StatusNET":{"Mac":"00:00:5E:00:53:02"}}"#,
    r#"{"Status":{"Module":0,"FriendlyName":"Lamp"}}"#,
    r#"{"Status":{"Module":1,"FriendlyName":["Table","Sofa"]}}"#,
    r#"{"StatusFWR":{"Version":"12.4.0(plugs)"}}"#,
    r#"{"StatusSTS":{"POWER1":"ON","POWER2":"AN","Dimmer":5}}"#,
    r#"{"StatusSTS":{"Uptime":"0T00:00:05"}}"#,
    r#"{"Uptime":68,"POWER":"ON"}"#,
    r#"{"Uptime":68,"POWER":"OFF","Dimmer":40,"Color":"FF00000000"}"#,
    r#"{"Module":"Wall plug","Version":"12.4.0(plugs)"}"#,
    r#"{"DeviceName":"Lamp"}"#,
    r#"{"FriendlyName2":"Sofa"}"#,
    r#"{"NAME":"Kitchen board","GPIO":[32,0],"FLAG":0,"BASE":18}"#,
    r#"{"StateText1":"AUS"}"#,
    r#"{"StateText2":"AN"}"#,
    r#"{"POWER2":"AUS","CT":200}"#,
];

fn payload() -> impl Strategy<Value = Vec<u8>> {
    let json = || object_of(value()).prop_map(|values| Value::from(values).to_string());
    prop_oneof![
        1 => proptest::sample::select(vec!["Online", "Offline", "ON", "OFF", ""])
            .prop_map(|word| word.as_bytes().to_vec()),
        4 => proptest::sample::select(MESSAGES.to_vec())
            .prop_map(|message| message.as_bytes().to_vec()),
        // More of something than there can be.
        1 => (0_usize..1000).prop_map(|names| {
            json!({"Status": {"FriendlyName": vec!["Lamp"; names]}}).to_string().into_bytes()
        }),
        1 => vec(any::<u8>(), 0..64),
        3 => json().prop_map(String::into_bytes),
        // JSON that breaks off.
        1 => (json(), any::<prop::sample::Index>()).prop_map(|(json, end)| {
            let mut json = json.into_bytes();
            json.truncate(end.index(json.len()));
            json
        }),
    ]
}

/// A message on `stat` or `tele`, and how long after the one before.
#[derive(Clone, Debug)]
struct Heard {
    topic: String,
    payload: Vec<u8>,
    retained: bool,
    after: Duration,
}

fn heard() -> impl Strategy<Value = Heard> {
    let prefix = proptest::sample::select(vec!["stat", "tele"]);
    (prefix, name(), payload(), any::<bool>(), 0_u64..40).prop_map(
        |(prefix, name, payload, retained, seconds)| Heard {
            topic: format!("{prefix}/lamp/{name}"),
            payload,
            retained,
            after: Duration::from_secs(seconds),
        },
    )
}

fn lamp() -> Result<Device, TestCaseError> {
    Ok(Device::new(FullTopic::default(), DeviceTopic::new("lamp")?))
}

fn receive(device: &mut Device, heard: &Heard) -> Result<Vec<Change>, TestCaseError> {
    let message = FullTopic::default().incoming(&heard.topic, &heard.payload, heard.retained)?;
    // Must not stop the hub either.
    let _ = message.introduces_a_device();
    Ok(device.receive(&message))
}

/// What must be true of a device at any time.
fn check(device: &Device) -> Result<(), TestCaseError> {
    let outputs: Vec<Output> = device.outputs().collect();
    prop_assert!(
        outputs
            .iter()
            .all(|output| (1..=32).contains(&output.number()))
    );
    if device.is_ready() {
        prop_assert!(device.address().is_some());
    }
    if let Some(light) = device.light() {
        prop_assert!(light.brightness.is_none_or(|brightness| brightness <= 100));
        prop_assert!(light.white.is_none_or(|white| white <= 100));
        prop_assert!(
            light
                .white_temperature
                .is_none_or(|mireds| (153..=500).contains(&mireds))
        );
        prop_assert!(
            light
                .color
                .is_none_or(|color| color.hue <= 360 && color.saturation <= 100)
        );
        prop_assert!(outputs.is_empty() || outputs.last() == Some(&light.output));
    }
    let names = outputs
        .iter()
        .filter_map(|output| device.output_name(*output));
    for name in names.chain(device.name()) {
        prop_assert!(!name.trim().is_empty() && name != "Tasmota");
    }
    Ok(())
}

/// The value of a payload that must be numbers with commas in between.
fn numbers(payload: &str) -> Result<Vec<u16>, TestCaseError> {
    let numbers: Result<Vec<u16>, _> = payload.split(',').map(str::parse).collect();
    Ok(numbers?)
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn no_message_stops_the_hub_or_makes_it_believe_the_impossible(
        messages in vec(heard(), 0..20),
    ) {
        let mut device = lamp()?;
        let mut now = Instant::now();
        for message in &messages {
            now += message.after;
            receive(&mut device, message)?;
            check(&device)?;
            let mut questions = 0;
            while let Some(question) = device.next_question(now) {
                prop_assert_eq!(device.is_online(), Some(true));
                prop_assert!(question.topic.starts_with("cmnd/lamp/"));
                questions += 1;
                prop_assert!(questions < 100, "it asks and asks: {:?}", question);
            }
        }
    }

    #[test]
    fn a_device_is_asked_the_same_at_most_six_times_while_it_is_connected(
        messages in vec(heard(), 0..40),
    ) {
        let mut device = lamp()?;
        let mut now = Instant::now();
        // One that has not said who it is can be asked anew with a report.
        receive(&mut device, &Heard {
            topic: "stat/lamp/STATUS5".to_owned(),
            payload: br#"{"StatusNET":{"Mac":"00:00:5E:00:53:01"}}"#.to_vec(),
            retained: false,
            after: Duration::ZERO,
        })?;
        let mut asked: BTreeMap<(String, String), u32> = BTreeMap::new();
        for message in &messages {
            now += message.after;
            let begins_anew = receive(&mut device, message)?
                .iter()
                .any(|change| matches!(change, Change::Online | Change::Replaced { .. }));
            if begins_anew || message.topic.ends_with("/LWT") {
                asked.clear();
            }
            while let Some(Outgoing { topic, payload }) = device.next_question(now) {
                let times = asked.entry((topic, payload)).or_default();
                *times += 1;
                prop_assert!(*times <= 6, "{:?}", asked);
            }
        }
    }

    #[test]
    fn the_same_message_again_changes_nothing(messages in vec(heard(), 1..12)) {
        let mut device = lamp()?;
        for message in &messages {
            receive(&mut device, message)?;
            prop_assert_eq!(receive(&mut device, message)?, []);
        }
    }

    #[test]
    fn what_is_as_documented_counts_whatever_else_is_in_the_message(
        mut others in object_of(value()),
        is_on in any::<bool>(),
        brightness in 0_u8..=100,
    ) {
        // The words for on and off would mean something else.
        others.remove("StateText1");
        others.remove("StateText2");
        others.insert("POWER3".to_owned(), json!(if is_on { "ON" } else { "OFF" }));
        others.insert("Dimmer".to_owned(), json!(brightness));
        // Parts of an answer to `Status` can have a brightness of their own.
        others.remove("StatusSTS");
        let mut device = lamp()?;
        receive(&mut device, &Heard {
            topic: "stat/lamp/RESULT".to_owned(),
            payload: Value::from(others).to_string().into_bytes(),
            retained: false,
            after: Duration::ZERO,
        })?;
        prop_assert_eq!(Output::new(3).and_then(|output| device.is_on(output)), Some(is_on));
        prop_assert_eq!(device.light().and_then(|light| light.brightness), Some(brightness));
    }

    #[test]
    fn a_message_of_a_device_is_from_the_device_that_a_command_reaches(
        name in "[^/+#\\x00]{1,20}",
        before in vec("[a-zA-Z0-9_ äöüßçğış$-]{1,8}", 0..3),
        is_device_first in any::<bool>(),
    ) {
        let Ok(topic) = DeviceTopic::new(&name) else {
            // `cmnd` and the like.
            return Ok(());
        };
        let mut levels = before;
        levels.push(if is_device_first { "%topic%/%prefix%" } else { "%prefix%/%topic%" }.to_owned());
        let full_topic: FullTopic = format!("{}/", levels.join("/")).parse()?;
        let mut device = Device::new(full_topic.clone(), topic.clone());

        let report = full_topic
            .to_string()
            .replace("%prefix%", "tele")
            .replace("%topic%", &name)
            + "STATE";
        let message = full_topic.incoming(&report, br#"{"POWER":"ON"}"#, false)?;
        prop_assert_eq!(message.device(), &topic);
        device.receive(&message);
        prop_assert_eq!(device.is_on(FIRST), Some(true));

        let command = device.command(Command::Off(FIRST))?;
        let expected = full_topic
            .to_string()
            .replace("%prefix%", "cmnd")
            .replace("%topic%", &name)
            + "POWER1";
        prop_assert_eq!(command.topic, expected);
    }

    #[test]
    fn no_topic_stops_the_hub(
        topic in ".{0,40}",
        payload in vec(any::<u8>(), 0..40),
        layout in ".{0,30}|(%prefix%|%topic%|[a-z]{1,3}|/){1,8}",
    ) {
        for full_topic in [FullTopic::default(), FullTopic::device_first()] {
            if let Ok(message) = full_topic.incoming(&topic, &payload, false) {
                prop_assert!(!message.device().as_str().is_empty());
            }
        }
        if let Ok(full_topic) = layout.parse::<FullTopic>() {
            prop_assert_eq!(full_topic.to_string().parse::<FullTopic>()?, full_topic);
        }
    }

    #[test]
    fn a_command_is_as_documented_or_an_error(
        percent in any::<u8>(),
        mireds in any::<u16>(),
        hue in any::<u16>(),
        saturation in any::<u8>(),
    ) {
        let mut device = lamp()?;
        receive(&mut device, &Heard {
            topic: "tele/lamp/STATE".to_owned(),
            payload: br#"{"POWER":"ON","Color":"8000000000"}"#.to_vec(),
            retained: false,
            after: Duration::ZERO,
        })?;
        let color = Command::Color { color: Color { hue, saturation }, brightness: percent };
        for (command, given, is_documented) in [
            (Command::Brightness(percent), vec![u16::from(percent)], percent <= 100),
            (Command::White(percent), vec![u16::from(percent)], (1..=100).contains(&percent)),
            (Command::WhiteTemperature(mireds), vec![mireds], (153..=500).contains(&mireds)),
            (
                color,
                vec![hue, u16::from(saturation), u16::from(percent)],
                hue <= 360 && saturation <= 100 && percent <= 100,
            ),
        ] {
            match device.command(command) {
                Ok(message) => {
                    prop_assert!(is_documented);
                    prop_assert_eq!(numbers(&message.payload)?, given);
                }
                Err(error) => {
                    prop_assert!(!is_documented);
                    let is_expected = matches!(error, CommandError::OutOfRange { .. });
                    prop_assert!(is_expected);
                }
            }
        }
    }

    #[test]
    fn an_address_is_the_same_after_it_was_stored(octets in any::<[u8; 6]>(), text in ".{0,20}") {
        let written = octets.map(|octet| format!("{octet:02x}")).join(":");
        let is_one_device = octets[0] & 1 == 0 && octets != [0; 6];
        let address = written.parse::<MacAddress>();
        prop_assert_eq!(address.is_ok(), is_one_device);
        if let Ok(address) = address {
            prop_assert_eq!(address.to_string(), written.to_uppercase());
            prop_assert_eq!(address.to_string().parse::<MacAddress>()?, address);
        }
        // Any other text is one, or an error.
        let _ = text.parse::<MacAddress>();
    }
}
