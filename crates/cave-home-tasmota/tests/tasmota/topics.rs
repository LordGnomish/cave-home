// SPDX-License-Identifier: Apache-2.0
//! Whom a message is from, and what a hub subscribes to.

use crate::TestResult;
use cave_home_tasmota::{DeviceTopic, FullTopic, FullTopicError, TopicError};

/// The device a topic belongs to, for a hub that expects `full_topic`.
fn device(full_topic: &FullTopic, topic: &str) -> Result<String, TopicError> {
    let message = full_topic.incoming(topic, b"", false)?;
    Ok(message.device().to_string())
}

// ---- the layouts ------------------------------------------------------------------

#[test]
fn a_hub_hears_everything_devices_with_the_default_layout_say() {
    let full_topic = FullTopic::default();
    assert_eq!(full_topic.to_string(), "%prefix%/%topic%/"); // MQTT
    assert_eq!(full_topic.filters(), ["stat/+/+", "tele/+/+"]);
}

#[test]
fn a_hub_hears_devices_with_the_other_order() {
    // Tasmota-Device-Manager; Home-Assistant has `tasmotas/cmnd/state`.
    let full_topic = FullTopic::device_first();
    assert_eq!(full_topic.to_string(), "%topic%/%prefix%/");
    assert_eq!(full_topic.filters(), ["+/stat/+", "+/tele/+"]);
}

#[test]
fn the_layouts_the_documentation_shows_can_be_used() -> TestResult {
    // MQTT, "FullTopic" and "Configure MQTT using WebUI".
    for (text, filters, example) in [
        ("%prefix%/%topic%/", "tele/+/+", "tele/lamp/LWT"),
        (
            "tasmota/%topic%/%prefix%/",
            "tasmota/+/tele/+",
            "tasmota/lamp/tele/LWT",
        ),
        (
            "tasmota/bedroom/%topic%/%prefix%/",
            "tasmota/bedroom/+/tele/+",
            "tasmota/bedroom/lamp/tele/LWT",
        ),
        (
            "penthouse/bedroom1/bathroom2/%topic%/%prefix%/",
            "penthouse/bedroom1/bathroom2/+/tele/+",
            "penthouse/bedroom1/bathroom2/lamp/tele/LWT",
        ),
        (
            "%prefix%/home/cellar/%topic%/",
            "tele/home/cellar/+/+",
            "tele/home/cellar/lamp/LWT",
        ),
        (
            "lights/%prefix%/%topic%/",
            "lights/tele/+/+",
            "lights/tele/lamp/LWT",
        ),
        (
            "%prefix%/top_floor/bathroom/%topic%/",
            "tele/top_floor/bathroom/+/+",
            "tele/top_floor/bathroom/lamp/LWT",
        ),
    ] {
        let full_topic: FullTopic = text.parse()?;
        assert_eq!(full_topic.to_string(), text);
        assert_eq!(full_topic.filters()[1], filters);
        assert_eq!(device(&full_topic, example)?, "lamp");
    }
    Ok(())
}

#[test]
fn the_slash_at_the_end_of_a_layout_may_be_missing() -> TestResult {
    assert_eq!(
        "%prefix%/%topic%".parse::<FullTopic>()?,
        FullTopic::default()
    );
    Ok(())
}

#[test]
fn a_layout_that_does_not_name_prefix_and_device_once_is_refused() {
    let parse = |text: &str| text.parse::<FullTopic>().err();
    assert_eq!(parse("%topic%/"), Some(FullTopicError::Missing("%prefix%")));
    assert_eq!(
        parse("%prefix%/lamp/"),
        Some(FullTopicError::Missing("%topic%"))
    );
    assert_eq!(
        parse("%prefix%/%topic%/%prefix%/"),
        Some(FullTopicError::Twice("%prefix%"))
    );
    assert_eq!(
        parse("%topic%/%prefix%/%topic%/"),
        Some(FullTopicError::Twice("%topic%"))
    );
}

#[test]
fn a_layout_with_a_part_that_cannot_be_used_is_refused_and_the_part_named() {
    for (text, part) in [
        ("", ""),
        ("/", ""),
        ("%prefix%//%topic%/", ""),
        ("%prefix%/+/%topic%/", "+"),
        ("%prefix%/#/%topic%/", "#"),
        ("%prefix%/a\0b/%topic%/", "a\0b"),
        // Documented, and not known to this crate.
        ("%prefix%/%hostname%/%topic%/", "%hostname%"),
        ("%prefix%/%id%/%topic%/", "%id%"),
        // Prefix and device each have a level of their own.
        ("%prefix%-%topic%/", "%prefix%-%topic%"),
        ("%prefix%/my_%topic%/", "my_%topic%"),
    ] {
        assert_eq!(
            text.parse::<FullTopic>(),
            Err(FullTopicError::Unusable(part.to_owned())),
            "{text:?}"
        );
    }
}

#[test]
fn a_layout_has_at_most_a_hundred_characters() -> TestResult {
    // MQTT, "FullTopic": "100 character limit".
    let of_length = |length: usize| {
        let rest = length - "%prefix%/%topic%/".len() - 1;
        format!("{}/%prefix%/%topic%/", "ö".repeat(rest))
    };
    of_length(100).parse::<FullTopic>()?;
    assert_eq!(
        of_length(101).parse::<FullTopic>(),
        Err(FullTopicError::TooLong)
    );
    Ok(())
}

// ---- whom a message is from ---------------------------------------------------------

#[test]
fn a_topic_names_its_device() -> TestResult {
    let full_topic = FullTopic::default();
    for (topic, expected) in [
        ("stat/tasmota_switch/RESULT", "tasmota_switch"), // MQTT
        ("stat/tasmota_switch/POWER", "tasmota_switch"),  // MQTT
        ("tele/tasmota/SENSOR", "tasmota"),               // MQTT
        ("tele/demo-sensor/LWT", "demo-sensor"),          // DeepSleep
        ("stat/tasmota/STATUS6", "tasmota"),              // MQTT
    ] {
        assert_eq!(device(&full_topic, topic)?, expected);
    }
    assert_eq!(device(&FullTopic::device_first(), "lamp/tele/LWT")?, "lamp");
    Ok(())
}

#[test]
fn a_device_can_have_an_unusual_name() -> TestResult {
    for name in [
        "XP-TS_10",      // MQTT: "as long as the user knows what it is"
        "hallswitch",    // MQTT
        "kitchen-light", // MQTT
        "GD-30W",        // TuyaMCU
        "Lampe über dem Eßtisch",
        "çalışma odası",
        "💡",
        " ",
        "$lamp",
        "%topic%",
        "a.b,c;d:e*f?",
        "Stat",
        "CMND",
        "tasmota",
    ] {
        let topic = DeviceTopic::new(name)?;
        assert_eq!(topic.as_str(), name);
        for full_topic in [FullTopic::default(), FullTopic::device_first()] {
            let written = full_topic.filters()[0]
                .replacen('+', name, 1)
                .replace('+', "RESULT");
            assert_eq!(device(&full_topic, &written)?, name, "{written}");
        }
    }
    Ok(())
}

#[test]
fn what_cannot_be_one_part_of_a_topic_is_no_name() {
    for name in [
        "", "/", "a/b", "/lamp", "lamp/", "+", "lamp+", "#", "a#b", "a\0b",
    ] {
        assert_eq!(
            DeviceTopic::new(name),
            Err(TopicError::NotATopic),
            "{name:?}"
        );
    }
    // Commands: all text settings together have at most 698 characters.
    assert!(DeviceTopic::new(&"ü".repeat(698)).is_ok());
    assert_eq!(
        DeviceTopic::new(&"ü".repeat(699)),
        Err(TopicError::NotATopic)
    );
}

#[test]
fn a_device_named_like_a_prefix_cannot_be_told_from_one() {
    // `stat/tele/POWER`: the device `tele` with the prefix first, or the
    // device `stat` with the device first?
    for name in ["cmnd", "stat", "tele"] {
        assert_eq!(DeviceTopic::new(name), Err(TopicError::LikeAPrefix));
    }
    for full_topic in [FullTopic::default(), FullTopic::device_first()] {
        assert_eq!(
            device(&full_topic, "stat/tele/POWER"),
            Err(TopicError::LikeAPrefix)
        );
    }
}

#[test]
fn a_name_that_every_device_listens_to_is_no_name_of_one() {
    // MQTT: "Default GroupTopic is `tasmotas`"; JSON-Status-Responses and
    // AWS-IoT show `sonoffs` for older versions. A command to it would switch
    // the whole home.
    for name in ["tasmotas", "sonoffs"] {
        assert_eq!(DeviceTopic::new(name), Err(TopicError::ForEveryDevice));
        assert_eq!(
            device(&FullTopic::default(), &format!("tele/{name}/LWT")),
            Err(TopicError::ForEveryDevice)
        );
    }
}

#[test]
fn a_topic_of_something_else_is_not_a_message_of_a_device() {
    for topic in [
        "",
        "/",
        "stat",
        "stat/lamp",
        "stat/lamp/",
        "stat/lamp/RESULT/more",
        "/stat/lamp/RESULT",
        "lamp/stat/RESULT",
        "STAT/lamp/RESULT",
        "cmnd/lamp/POWER",         // what a device is told, not what it says
        "tele/Zigbee/5ADF/SENSOR", // Commands: a device behind a gateway
        "domoticz/in",             // Domoticz
        "homeassistant/light/lamp/config",
        "tasmota/discovery/00005E005301/config",
        "tool/tablesaw/power", // Rules
    ] {
        assert_eq!(
            device(&FullTopic::default(), topic),
            Err(TopicError::NotFromADevice),
            "{topic:?}"
        );
    }
    assert_eq!(
        device(&FullTopic::device_first(), "stat/lamp/RESULT"),
        Err(TopicError::NotFromADevice)
    );
}

#[test]
fn no_topic_is_from_two_devices_for_a_hub_that_hears_both_orders() {
    let words = ["cmnd", "stat", "tele", "lamp", "RESULT", "POWER"];
    for first in words {
        for second in words {
            for third in words {
                let topic = format!("{first}/{second}/{third}");
                let one = device(&FullTopic::default(), &topic);
                let other = device(&FullTopic::device_first(), &topic);
                assert!(
                    one.is_err() || other.is_err(),
                    "{topic}: {one:?} and {other:?}"
                );
            }
        }
    }
}

// ---- which message introduces a device ---------------------------------------------------

#[test]
fn a_device_introduces_itself_with_its_last_will_or_its_regular_report() -> TestResult {
    let introduces = |topic: &str, payload: &str| -> Result<bool, TopicError> {
        Ok(FullTopic::default()
            .incoming(topic, payload.as_bytes(), true)?
            .introduces_a_device())
    };
    assert!(introduces("tele/tasmota_XXXXXX/LWT", "Online")?); // MQTT
    assert!(introduces("tele/tasmota_XXXXXX/LWT", "Offline")?); // MQTT
    // With SetOption104 nothing is retained: a hub that starts later hears
    // the regular report first. Dynamic-Sleep, shortened.
    assert!(introduces(
        "tele/sound1/STATE",
        r#"{"Uptime":"0T05:05:17","POWER":"OFF"}"#
    )?);

    // SetOption10: the message of a device that has taken another topic.
    assert!(!introduces("tele/lamp/LWT", "")?);
    assert!(!introduces("tele/lamp/STATE", "")?);
    assert!(!introduces("tele/lamp/STATE", "warm")?);
    // Messages that a household can make up in its own rules.
    assert!(!introduces("stat/custom-topic/BUTTON", "2")?); // Buttons-and-Switches
    assert!(!introduces("stat/GarageDoor/STATE", "open")?); // Rules
    assert!(!introduces("stat/GarageDoor/STATE", r#"{"POWER":"ON"}"#)?);
    assert!(!introduces(
        "stat/topic/BLACKOUT",
        r#"{"From":"1","To":"2"}"#
    )?); // Rules
    Ok(())
}
