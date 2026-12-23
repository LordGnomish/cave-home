// SPDX-License-Identifier: Apache-2.0
//! What a hub asks a device, how often, and when the device is known well
//! enough to be shown in the home.

use crate::TestResult;
use crate::support::{Hub, output};
use cave_home_tasmota::{Change, FullTopic, MacAddress, Output};
use std::collections::BTreeMap;
use std::time::Duration;

const SECOND: Duration = Duration::from_secs(1);
/// The time before the last moment of a second.
const ALMOST_A_SECOND: Duration = Duration::from_millis(999);
const MOMENT: Duration = Duration::from_millis(1);

/// A question as (topic, payload), and an answer as (topic, payload).
type Message = (&'static str, &'static str);

const ASK_ADDRESS: Message = ("cmnd/lamp/Status", "5");
const ASK_DEVICE_NAME: Message = ("cmnd/lamp/DeviceName", "");
const ASK_STATUS: Message = ("cmnd/lamp/Status", "");
const ASK_STATE: Message = ("cmnd/lamp/Status", "11");
const ASK_FIRMWARE: Message = ("cmnd/lamp/Status", "2");

const ADDRESS: Message = (
    "stat/lamp/STATUS5",
    r#"{"StatusNET":{"Hostname":"lamp","Mac":"00:00:5E:00:53:01"}}"#,
);
const OTHER_ADDRESS: Message = (
    "stat/lamp/STATUS5",
    r#"{"StatusNET":{"Hostname":"lamp","Mac":"00:00:5E:00:53:02"}}"#,
);
const DEVICE_NAME: Message = ("stat/lamp/RESULT", r#"{"DeviceName":"Reading lamp"}"#);
const STATUS: Message = (
    "stat/lamp/STATUS",
    r#"{"Status":{"Module":1,"FriendlyName":"Reading lamp","Topic":"lamp"}}"#,
);
const STATE: Message = (
    "stat/lamp/STATUS11",
    r#"{"StatusSTS":{"Uptime":"0T00:00:05","POWER":"OFF","Dimmer":40}}"#,
);
const FIRMWARE: Message = (
    "stat/lamp/STATUS2",
    r#"{"StatusFWR":{"Version":"12.4.0(plugs)"}}"#,
);
/// The regular report, which nobody has asked for.
const REPORT: Message = (
    "tele/lamp/STATE",
    r#"{"Uptime":"0T00:05:00","POWER":"OFF","Dimmer":40}"#,
);

/// Everything a hub asks a simple lamp, in this order, and the answers. At the
/// end it asks once more who is there.
const INTERVIEW: [(Message, Message); 6] = [
    (ASK_ADDRESS, ADDRESS),
    (ASK_DEVICE_NAME, DEVICE_NAME),
    (ASK_STATUS, STATUS),
    (ASK_STATE, STATE),
    (ASK_FIRMWARE, FIRMWARE),
    WHO_ELSE,
];

const WHO_ELSE: (Message, Message) = (ASK_ADDRESS, ADDRESS);

fn asked((topic, payload): Message) -> (String, String) {
    (topic.to_owned(), payload.to_owned())
}

/// The hub asks each question once, and the device answers each at once.
fn go_through(hub: &mut Hub, interview: &[(Message, Message)]) -> TestResult {
    for (question, answer) in interview {
        assert_eq!(hub.asks(), Some(asked(*question)));
        assert_eq!(hub.asks(), None, "one question at a time");
        hub.hears(answer.0, answer.1)?;
    }
    Ok(())
}

/// A lamp that has answered everything.
fn known_lamp() -> Result<Hub, Box<dyn std::error::Error>> {
    let mut hub = Hub::with_online("lamp")?;
    go_through(&mut hub, &INTERVIEW)?;
    assert_eq!(hub.asks(), None);
    Ok(hub)
}

/// Nobody answers for this long. How often each question was asked.
fn asks_into_silence(hub: &mut Hub, seconds: u32) -> BTreeMap<(String, String), u32> {
    let mut asked = BTreeMap::new();
    for _ in 0..seconds {
        while let Some(question) = hub.asks() {
            *asked.entry(question).or_default() += 1;
        }
        hub.waits(SECOND);
    }
    asked
}

// ---- the questions -------------------------------------------------------------------

#[test]
fn a_device_is_asked_for_one_thing_after_the_other_and_for_each_once() -> TestResult {
    let mut hub = known_lamp()?;
    assert_eq!(hub.device.address(), Some("00:00:5E:00:53:01".parse()?));
    assert_eq!(hub.device.name(), Some("Reading lamp"));
    assert_eq!(hub.device.firmware(), Some("12.4.0(plugs)"));
    assert_eq!(hub.outputs(), [(1, Some(false))]);
    assert!(hub.device.light().is_some());
    assert!(asks_into_silence(&mut hub, 3600).is_empty());
    Ok(())
}

#[test]
fn a_device_is_not_asked_for_what_it_has_said_by_itself() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    // What a device says after a start: AWS-IoT, DeepSleep.
    hub.hears(
        "tele/lamp/INFO1",
        r#"{"Module":"Wall plug","Version":"12.4.0(plugs)"}"#,
    )?;
    hub.hears(REPORT.0, REPORT.1)?;
    go_through(&mut hub, &INTERVIEW[..3])?;
    go_through(&mut hub, &[WHO_ELSE])?;
    assert_eq!(hub.asks(), None);
    Ok(())
}

#[test]
fn an_answer_that_comes_early_is_not_asked_for_later() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    assert_eq!(hub.asks(), Some(asked(ASK_ADDRESS)));
    hub.hears(DEVICE_NAME.0, DEVICE_NAME.1)?;
    assert_eq!(hub.asks(), None, "the first question is still open");
    hub.hears(ADDRESS.0, ADDRESS.1)?;
    assert_eq!(hub.asks(), Some(asked(ASK_STATUS)));
    Ok(())
}

#[test]
fn a_question_without_an_answer_is_repeated_with_growing_pauses_and_given_up() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    assert_eq!(hub.asks(), Some(asked(ASK_ADDRESS)));
    for pause in [1, 2, 4, 8, 16] {
        hub.waits((pause - 1) * SECOND + ALMOST_A_SECOND);
        assert_eq!(hub.asks(), None, "{pause} seconds");
        hub.waits(MOMENT);
        assert_eq!(hub.asks(), Some(asked(ASK_ADDRESS)), "{pause} seconds");
        assert_eq!(hub.asks(), None);
    }
    hub.waits(31 * SECOND + ALMOST_A_SECOND);
    assert_eq!(hub.asks(), None);
    // Six times is enough. The next one.
    hub.waits(MOMENT);
    assert_eq!(hub.asks(), Some(asked(ASK_DEVICE_NAME)));
    // A late answer is still welcome.
    assert_eq!(hub.hears(ADDRESS.0, ADDRESS.1)?, [Change::Address]);
    Ok(())
}

#[test]
fn a_device_that_never_answers_is_left_alone_after_a_while() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    let asked = asks_into_silence(&mut hub, 3600);
    assert_eq!(asked.len(), 5);
    assert!(asked.values().all(|times| *times == 6), "{asked:?}");
    assert!(asks_into_silence(&mut hub, 24 * 3600).is_empty());
    Ok(())
}

#[test]
fn the_moment_of_the_next_question_is_known_before() -> TestResult {
    // A hub that waits from one of these moments to the next asks the same as
    // one that looks every second.
    let mut every_second = Hub::with_online("lamp")?;
    let expected = asks_into_silence(&mut every_second, 3600);

    let mut hub = Hub::with_online("lamp")?;
    let mut questions = BTreeMap::new();
    let mut pauses = Vec::new();
    loop {
        while let Some(question) = hub.asks() {
            *questions.entry(question).or_default() += 1;
        }
        let Some(pause) = hub.pause() else {
            break;
        };
        pauses.push(pause.as_secs());
        hub.waits(pause.saturating_sub(MOMENT));
        assert_eq!(hub.asks(), None, "too early");
        assert_eq!(hub.pause(), Some(MOMENT));
        hub.waits(MOMENT);
    }
    assert_eq!(questions, expected);
    assert_eq!(pauses, [1, 2, 4, 8, 16, 32].repeat(5));
    Ok(())
}

#[test]
fn there_is_no_next_question_when_everything_is_said_or_nobody_is_there() -> TestResult {
    let mut hub = Hub::new("lamp")?;
    assert_eq!(hub.pause(), None, "nothing is known of it");
    hub.hears("tele/lamp/LWT", "Online")?;
    for (question, answer) in &INTERVIEW[..5] {
        assert_eq!(hub.asks(), Some(asked(*question)));
        assert_eq!(hub.pause(), Some(SECOND));
        hub.hears(answer.0, answer.1)?;
    }
    go_through(&mut hub, &[WHO_ELSE])?;
    assert_eq!(hub.asks(), None);
    assert_eq!(hub.pause(), None, "it has said everything");

    hub.hears("tele/lamp/LWT", "Online")?;
    assert_eq!(hub.asks(), Some(asked(ASK_ADDRESS)));
    assert_eq!(hub.pause(), Some(SECOND));
    hub.hears("tele/lamp/LWT", "Offline")?;
    assert_eq!(hub.pause(), None, "it is away");
    Ok(())
}

#[test]
fn a_device_that_is_not_there_is_not_asked() -> TestResult {
    let mut hub = Hub::new("lamp")?;
    assert_eq!(hub.asks(), None, "nothing is known of it");
    hub.finds("tele/lamp/LWT", "Offline")?;
    assert_eq!(hub.asks(), None);
    hub.finds("tele/lamp/LWT", "Online")?;
    assert_eq!(hub.asks(), Some(asked(ASK_ADDRESS)));
    hub.hears("tele/lamp/LWT", "Offline")?;
    assert!(asks_into_silence(&mut hub, 60).is_empty());
    Ok(())
}

#[test]
fn a_device_that_comes_back_is_asked_again() -> TestResult {
    // Home-Assistant, "Sync Power State": after an outage nobody knows what
    // has happened in between. After a restart the device may be another one,
    // have another firmware, another name.
    let mut hub = known_lamp()?;
    hub.hears("tele/lamp/LWT", "Offline")?;
    hub.hears("tele/lamp/LWT", "Online")?;
    go_through(&mut hub, &INTERVIEW)?;
    // Without `Offline` in between: it has said goodbye and is back.
    hub.hears("tele/lamp/LWT", "Online")?;
    assert_eq!(hub.asks(), Some(asked(ASK_ADDRESS)));
    Ok(())
}

#[test]
fn the_questions_go_where_the_device_listens() -> TestResult {
    for (full_topic, online, question) in [
        (
            FullTopic::device_first(),
            "lamp/tele/LWT",
            "lamp/cmnd/Status",
        ),
        (
            "plugs/%prefix%/%topic%/".parse()?,
            "plugs/tele/lamp/LWT",
            "plugs/cmnd/lamp/Status",
        ),
    ] {
        let mut hub = Hub::with_layout(full_topic, "lamp")?;
        hub.hears(online, "Online")?;
        assert_eq!(hub.asks(), Some((question.to_owned(), "5".to_owned())));
    }
    Ok(())
}

// ---- questions that only some devices are asked -------------------------------------------

#[test]
fn a_device_with_several_outputs_is_asked_for_the_names_it_has_not_said() -> TestResult {
    // The documentation shows one friendly name in `Status`; Commands,
    // `FriendlyName<x>`; Alexa: there are four of them.
    let mut hub = Hub::with_online("lamp")?;
    hub.hears(
        "tele/lamp/STATE",
        r#"{"POWER1":"ON","POWER2":"ON","POWER3":"ON","POWER4":"ON","POWER5":"ON"}"#,
    )?;
    go_through(
        &mut hub,
        &[
            (ASK_ADDRESS, ADDRESS),
            (ASK_DEVICE_NAME, DEVICE_NAME),
            (ASK_STATUS, STATUS),
            (
                ("cmnd/lamp/FriendlyName2", ""),
                ("stat/lamp/RESULT", r#"{"FriendlyName2":"Sofa"}"#),
            ),
            (
                ("cmnd/lamp/FriendlyName3", ""),
                ("stat/lamp/RESULT", r#"{"FriendlyName3":"Tasmota"}"#),
            ),
            (
                ("cmnd/lamp/FriendlyName4", ""),
                ("stat/lamp/RESULT", r#"{"FriendlyName4":"Hall"}"#),
            ),
            (ASK_FIRMWARE, FIRMWARE),
            WHO_ELSE,
        ],
    )?;
    assert_eq!(hub.asks(), None);
    let names: Vec<_> = hub
        .device
        .outputs()
        .map(|output| hub.device.output_name(output))
        .collect();
    assert_eq!(
        names,
        [Some("Reading lamp"), Some("Sofa"), None, Some("Hall"), None]
    );
    Ok(())
}

#[test]
fn a_device_that_says_all_names_at_once_is_not_asked_for_them() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    go_through(
        &mut hub,
        &[
            (ASK_ADDRESS, ADDRESS),
            (ASK_DEVICE_NAME, DEVICE_NAME),
            (
                ASK_STATUS,
                (
                    "stat/lamp/STATUS",
                    r#"{"Status":{"FriendlyName":["Table","Sofa"]}}"#,
                ),
            ),
            (
                ASK_STATE,
                (
                    "stat/lamp/STATUS11",
                    r#"{"StatusSTS":{"POWER1":"ON","POWER2":"OFF"}}"#,
                ),
            ),
            (ASK_FIRMWARE, FIRMWARE),
            WHO_ELSE,
        ],
    )?;
    assert_eq!(hub.asks(), None);
    assert_eq!(hub.device.output_name(output(2)?), Some("Sofa"));
    Ok(())
}

#[test]
fn a_device_with_other_words_for_on_and_off_is_asked_for_them() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    hub.hears("tele/lamp/STATE", r#"{"POWER":"AN"}"#)?;
    go_through(&mut hub, &INTERVIEW[..3])?;
    go_through(
        &mut hub,
        &[
            (
                ("cmnd/lamp/StateText1", ""),
                ("stat/lamp/RESULT", r#"{"StateText1":"AUS"}"#),
            ),
            (
                ("cmnd/lamp/StateText2", ""),
                ("stat/lamp/RESULT", r#"{"StateText2":"AN"}"#),
            ),
            (ASK_FIRMWARE, FIRMWARE),
            WHO_ELSE,
        ],
    )?;
    assert_eq!(hub.outputs(), [(1, Some(true))]);

    // A word that is none of these either is no reason to ask again.
    hub.hears("stat/lamp/RESULT", r#"{"POWER":"HOLD"}"#)?;
    assert_eq!(hub.outputs(), [(1, None)]);
    assert_eq!(hub.asks(), None);
    Ok(())
}

#[test]
fn the_model_of_a_device_with_a_template_is_the_name_of_the_template() -> TestResult {
    // Modules, Templates: module 0 has the name of the template.
    let template = (
        "stat/lamp/RESULT",
        r#"{"NAME":"Kitchen board","GPIO":[32,0,224,0,0,0,0,0,0,416,417,418,0,0],"FLAG":0,"BASE":18}"#,
    );
    let with_template = (
        "stat/lamp/STATUS",
        r#"{"Status":{"Module":0,"FriendlyName":"Reading lamp"}}"#,
    );
    let mut interview = INTERVIEW.to_vec();
    interview[2].1 = with_template;
    interview.insert(5, (("cmnd/lamp/Template", ""), template));
    let mut hub = Hub::with_online("lamp")?;
    go_through(&mut hub, &interview)?;
    assert_eq!(hub.device.model(), Some("Kitchen board"));
    assert_eq!(hub.asks(), None);

    // A device that has said its model by itself is not asked.
    let mut hub = Hub::with_online("lamp")?;
    hub.hears("tele/lamp/INFO1", r#"{"Module":"Desk lamp"}"#)?;
    go_through(&mut hub, &interview[..5])?;
    go_through(&mut hub, &[WHO_ELSE])?;
    assert_eq!(hub.asks(), None);
    assert_eq!(hub.device.model(), Some("Desk lamp"));

    // The template of a device that is set up with a module is not in use.
    let mut hub = known_lamp()?;
    hub.hears(template.0, template.1)?;
    assert_eq!(hub.device.model(), None);
    Ok(())
}

// ---- ready to be shown -----------------------------------------------------------------

#[test]
fn a_device_is_ready_when_it_is_known_who_it_is_and_what_it_has() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    for (question, answer) in &INTERVIEW[..3] {
        assert_eq!(hub.asks(), Some(asked(*question)));
        let changes = hub.hears(answer.0, answer.1)?;
        assert!(!changes.contains(&Change::Ready), "{answer:?}");
        assert!(!hub.device.is_ready());
    }
    let changes = hub.hears(STATE.0, STATE.1)?;
    assert_eq!(
        changes,
        [
            Change::Outputs,
            Change::Output(Output::FIRST),
            Change::Light,
            Change::Ready
        ]
    );
    assert!(hub.device.is_ready());

    // It stays ready while it is away and when it is back.
    for (topic, payload) in [
        ("tele/lamp/LWT", "Offline"),
        ("tele/lamp/LWT", "Online"),
        ADDRESS,
        STATE,
    ] {
        assert!(!hub.hears(topic, payload)?.contains(&Change::Ready));
        assert!(hub.device.is_ready());
    }
    Ok(())
}

#[test]
fn a_device_is_not_ready_before_it_was_asked_for_its_names() -> TestResult {
    // So that it is not shown without a name first and renamed a moment
    // later.
    for (one, other) in [(DEVICE_NAME, STATUS), (STATUS, DEVICE_NAME)] {
        let mut hub = Hub::with_online("lamp")?;
        hub.hears(REPORT.0, REPORT.1)?;
        hub.hears(ADDRESS.0, ADDRESS.1)?;
        assert!(!hub.device.is_ready());
        hub.hears(one.0, one.1)?;
        assert!(!hub.device.is_ready());
        assert_eq!(hub.hears(other.0, other.1)?.last(), Some(&Change::Ready));
    }

    // With two outputs there is another name to ask for.
    let mut hub = Hub::with_online("lamp")?;
    hub.hears("tele/lamp/STATE", r#"{"POWER1":"ON","POWER2":"ON"}"#)?;
    for (topic, payload) in [ADDRESS, DEVICE_NAME, STATUS] {
        hub.hears(topic, payload)?;
    }
    assert!(!hub.device.is_ready());
    hub.hears("stat/lamp/RESULT", r#"{"FriendlyName2":"Sofa"}"#)?;
    assert!(hub.device.is_ready());
    Ok(())
}

#[test]
fn a_device_that_does_not_say_its_names_is_ready_without_them() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    hub.hears(ADDRESS.0, ADDRESS.1)?;
    asks_into_silence(&mut hub, 3600);
    assert_eq!(hub.hears(REPORT.0, REPORT.1)?.last(), Some(&Change::Ready));
    assert_eq!(hub.device.name(), None);
    Ok(())
}

#[test]
fn a_device_without_outputs_is_ready_too() -> TestResult {
    // DeepSleep: a device that only measures.
    let mut hub = Hub::with_online("lamp")?;
    for (topic, payload) in [ADDRESS, DEVICE_NAME, STATUS] {
        hub.hears(topic, payload)?;
    }
    let changes = hub.hears("tele/lamp/STATE", r#"{"Uptime":"0T00:00:14"}"#)?;
    assert_eq!(changes, [Change::Ready]);
    assert_eq!(hub.outputs(), []);
    Ok(())
}

// ---- who it is ---------------------------------------------------------------------------

#[test]
fn a_device_that_has_not_said_who_it_is_is_asked_anew_with_its_next_report() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    asks_into_silence(&mut hub, 3600);
    hub.hears(REPORT.0, REPORT.1)?;
    assert_eq!(hub.asks(), Some(asked(ASK_ADDRESS)));

    // One that is known is not asked again for the rest.
    let mut hub = Hub::with_online("lamp")?;
    hub.hears(ADDRESS.0, ADDRESS.1)?;
    asks_into_silence(&mut hub, 3600);
    hub.hears(REPORT.0, REPORT.1)?;
    assert_eq!(hub.asks(), None);
    Ok(())
}

#[test]
fn a_device_whose_address_is_of_no_use_is_not_asked_for_it_for_ever() -> TestResult {
    let mut interview = INTERVIEW[..5].to_vec();
    interview[0].1 = (
        "stat/lamp/STATUS5",
        r#"{"StatusNET":{"Mac":"00:00:00:00:00:00"}}"#,
    );
    let mut hub = Hub::with_online("lamp")?;
    go_through(&mut hub, &interview)?;
    for _ in 0..3 {
        hub.hears(REPORT.0, REPORT.1)?;
        assert_eq!(hub.asks(), None);
    }
    assert_eq!(hub.device.address(), None);
    assert!(!hub.device.is_ready());
    Ok(())
}

#[test]
fn another_device_at_the_same_topic_is_a_new_one() -> TestResult {
    let mut hub = known_lamp()?;
    hub.hears("tele/lamp/LWT", "Offline")?;
    // The household has put another lamp in its place, with the same topic.
    hub.hears("tele/lamp/LWT", "Online")?;
    assert_eq!(hub.asks(), Some(asked(ASK_ADDRESS)));
    let changes = hub.hears(OTHER_ADDRESS.0, OTHER_ADDRESS.1)?;
    let was: MacAddress = "00:00:5E:00:53:01".parse()?;
    assert_eq!(changes.first(), Some(&Change::Replaced { was }));
    assert_eq!(hub.device.address(), Some("00:00:5E:00:53:02".parse()?));

    // Nothing of the old one is said about the new one.
    assert!(!hub.device.is_ready());
    assert_eq!(hub.device.is_online(), Some(true));
    assert_eq!(hub.device.name(), None);
    assert_eq!(hub.device.firmware(), None);
    assert_eq!(hub.outputs(), []);
    assert_eq!(hub.device.light(), None);

    go_through(&mut hub, &INTERVIEW[1..5])?;
    go_through(&mut hub, &[(ASK_ADDRESS, OTHER_ADDRESS)])?;
    assert!(hub.device.is_ready());
    assert_eq!(hub.asks(), None);
    Ok(())
}

#[test]
fn what_a_new_device_said_before_its_address_is_asked_again() -> TestResult {
    let mut hub = known_lamp()?;
    hub.hears("tele/lamp/LWT", "Online")?;
    hub.hears("tele/lamp/STATE", r#"{"POWER1":"ON","POWER2":"ON"}"#)?;
    hub.hears(OTHER_ADDRESS.0, OTHER_ADDRESS.1)?;
    go_through(&mut hub, &INTERVIEW[1..5])?;
    assert_eq!(hub.outputs(), [(1, Some(false))]);
    Ok(())
}

#[test]
fn two_devices_with_one_topic_are_noticed() -> TestResult {
    // FAQ: a common mistake. Both hear the question, and both answer.
    let mut hub = Hub::with_online("lamp")?;
    assert_eq!(hub.asks(), Some(asked(ASK_ADDRESS)));
    assert_eq!(hub.hears(ADDRESS.0, ADDRESS.1)?, [Change::Address]);
    assert_eq!(
        hub.hears(OTHER_ADDRESS.0, OTHER_ADDRESS.1)?,
        [Change::SharedTopic]
    );
    // The one that answered first counts. Said once is enough.
    assert_eq!(hub.device.address(), Some("00:00:5E:00:53:01".parse()?));
    assert_eq!(hub.hears(ADDRESS.0, ADDRESS.1)?, []);
    assert_eq!(hub.hears(OTHER_ADDRESS.0, OTHER_ADDRESS.1)?, []);
    assert_eq!(hub.asks(), Some(asked(ASK_DEVICE_NAME)));
    Ok(())
}

/// The mistake is usually made with a second device while the first one has
/// been there for weeks. The new one says that it is there before it listens
/// (SOURCES.md, "What the documentation leaves open", 10), and a hub that asks
/// at once is heard by the first one only.
#[test]
fn a_second_device_that_did_not_hear_the_first_question_is_noticed() -> TestResult {
    let mut hub = known_lamp()?;
    hub.hears("tele/lamp/LWT", "Online")?;
    for (question, answer) in &INTERVIEW[..5] {
        assert_eq!(hub.asks(), Some(asked(*question)));
        assert!(
            !hub.hears(answer.0, answer.1)?
                .contains(&Change::SharedTopic)
        );
    }
    // Everybody listens by now.
    assert_eq!(hub.asks(), Some(asked(ASK_ADDRESS)));
    assert_eq!(hub.hears(ADDRESS.0, ADDRESS.1)?, []);
    assert_eq!(
        hub.hears(OTHER_ADDRESS.0, OTHER_ADDRESS.1)?,
        [Change::SharedTopic]
    );
    assert_eq!(hub.device.address(), Some("00:00:5E:00:53:01".parse()?));
    assert_eq!(hub.asks(), None);
    assert!(asks_into_silence(&mut hub, 3600).is_empty());
    Ok(())
}

#[test]
fn a_first_device_that_starts_again_next_to_a_second_one_is_noticed_too() -> TestResult {
    // This time the second one hears the question alone, and looks like
    // another device in the place of the first.
    let mut hub = known_lamp()?;
    hub.hears("tele/lamp/LWT", "Online")?;
    assert_eq!(hub.asks(), Some(asked(ASK_ADDRESS)));
    let was: MacAddress = "00:00:5E:00:53:01".parse()?;
    let changes = hub.hears(OTHER_ADDRESS.0, OTHER_ADDRESS.1)?;
    assert_eq!(changes.first(), Some(&Change::Replaced { was }));
    go_through(&mut hub, &INTERVIEW[1..5])?;
    assert_eq!(hub.asks(), Some(asked(ASK_ADDRESS)));
    assert_eq!(
        hub.hears(ADDRESS.0, ADDRESS.1)?,
        [Change::SharedTopic],
        "it is still there"
    );
    Ok(())
}

#[test]
fn who_else_is_there_is_asked_once_and_not_more_often_than_anything_else() -> TestResult {
    // Nobody has to answer: the device itself has done so before.
    let mut hub = Hub::with_online("lamp")?;
    go_through(&mut hub, &INTERVIEW[..5])?;
    assert_eq!(hub.asks(), Some(asked(ASK_ADDRESS)));
    assert_eq!(hub.pause(), None, "no answer is waited for");
    assert!(asks_into_silence(&mut hub, 3600).is_empty());

    // The first question got its answer at the last attempt. Whoever is
    // there has heard one of the six.
    let mut hub = Hub::with_online("lamp")?;
    for _ in 0..5 {
        assert_eq!(hub.asks(), Some(asked(ASK_ADDRESS)));
        hub.waits(16 * SECOND);
    }
    go_through(&mut hub, &INTERVIEW[..5])?;
    assert!(asks_into_silence(&mut hub, 3600).is_empty());
    Ok(())
}

// ---- what the broker has kept ----------------------------------------------------------------

/// The report of some time ago, from a device that is set to have it kept
/// (Commands, `StateRetain`). A hub that subscribes hears it next to `Online`,
/// in any order.
const KEPT_REPORT: Message = (
    "tele/lamp/STATE",
    r#"{"Uptime":"0T00:05:00","POWER":"ON","Dimmer":90}"#,
);

fn brightness(hub: &Hub) -> Option<u8> {
    hub.device.light()?.brightness
}

#[test]
fn a_kept_report_is_not_the_answer_to_a_question() -> TestResult {
    for is_online_first in [true, false] {
        // Known as off, with a brightness of 40.
        let mut hub = known_lamp()?;
        let kept = [("tele/lamp/LWT", "Online"), KEPT_REPORT];
        for index in if is_online_first { [0, 1] } else { [1, 0] } {
            let (topic, payload) = kept[index];
            assert_eq!(hub.finds(topic, payload)?, [], "nothing of it is new");
        }
        assert_eq!(hub.outputs(), [(1, Some(false))]);
        assert_eq!(brightness(&hub), Some(40));
        go_through(&mut hub, &INTERVIEW[..5])?;
    }
    Ok(())
}

#[test]
fn a_kept_report_is_used_until_the_device_has_answered() -> TestResult {
    let mut hub = Hub::new("lamp")?;
    hub.finds("tele/lamp/LWT", "Online")?;
    hub.finds(KEPT_REPORT.0, KEPT_REPORT.1)?;
    assert_eq!(hub.outputs(), [(1, Some(true))]);
    assert_eq!(brightness(&hub), Some(90));
    // It is not said to be all there is, so nobody adds it to the home yet.
    go_through(&mut hub, &INTERVIEW[..3])?;
    assert!(!hub.device.is_ready());
    go_through(&mut hub, &INTERVIEW[3..4])?;
    assert!(hub.device.is_ready());
    assert_eq!(hub.outputs(), [(1, Some(false))]);
    assert_eq!(brightness(&hub), Some(40));
    Ok(())
}

#[test]
fn what_was_kept_only_fills_gaps() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    // One of two outputs has spoken.
    hub.hears("stat/lamp/RESULT", r#"{"POWER1":"OFF","Dimmer":40}"#)?;
    let kept = r#"{"POWER1":"ON","POWER2":"ON","POWER3":"ON","Dimmer":90}"#;
    hub.finds("tele/lamp/STATE", kept)?;
    let states = [(1, Some(false)), (2, Some(true)), (3, Some(true))];
    assert_eq!(hub.outputs(), states);
    assert_eq!(brightness(&hub), Some(40));
    // Now it says that there are two, and what it is called.
    hub.hears("tele/lamp/STATE", r#"{"POWER1":"OFF","POWER2":"OFF"}"#)?;
    hub.hears(DEVICE_NAME.0, DEVICE_NAME.1)?;
    hub.finds("tele/lamp/STATE", kept)?;
    hub.finds("stat/lamp/RESULT", r#"{"DeviceName":"Old name"}"#)?;
    assert_eq!(hub.outputs(), [(1, Some(false)), (2, Some(false))]);
    assert_eq!(hub.device.name(), Some("Reading lamp"));
    Ok(())
}

#[test]
fn a_kept_report_does_not_make_a_light_of_a_device_that_is_none() -> TestResult {
    // A plug in the place of a lamp, whose last report is still there.
    let mut hub = Hub::with_online("lamp")?;
    hub.hears("tele/lamp/STATE", r#"{"POWER":"OFF"}"#)?;
    assert_eq!(hub.finds(KEPT_REPORT.0, KEPT_REPORT.1)?, []);
    assert_eq!(hub.device.light(), None);
    Ok(())
}

#[test]
fn a_kept_model_is_used_until_the_device_says_what_it_is() -> TestResult {
    // What a device said when it started (Commands, `InfoRetain`): this one
    // the last time, or the one that had this topic before.
    let mut hub = Hub::with_online("lamp")?;
    let kept = r#"{"Module":"Desk lamp","Version":"9.1.0"}"#;
    let changes = hub.finds("tele/lamp/INFO1", kept)?;
    assert_eq!(changes, [Change::Model, Change::Firmware]);
    hub.finds(KEPT_REPORT.0, KEPT_REPORT.1)?;
    assert_eq!(hub.device.model(), Some("Desk lamp"));
    assert_eq!(hub.device.firmware(), Some("9.1.0"));

    let mut interview = INTERVIEW.to_vec();
    interview[2].1 = ("stat/lamp/STATUS", r#"{"Status":{"Module":0}}"#);
    let template = ("stat/lamp/RESULT", r#"{"NAME":"Kitchen board"}"#);
    interview.insert(5, (("cmnd/lamp/Template", ""), template));
    go_through(&mut hub, &interview)?;
    assert_eq!(hub.device.model(), Some("Kitchen board"));
    assert_eq!(hub.device.firmware(), Some("12.4.0(plugs)"));

    // Asked once is enough, whatever is found later.
    assert_eq!(hub.finds("tele/lamp/INFO1", kept)?, []);
    assert_eq!(hub.asks(), None);
    Ok(())
}

#[test]
fn a_device_is_asked_for_names_and_words_that_were_kept() -> TestResult {
    let mut hub = Hub::with_online("lamp")?;
    for (topic, payload) in [
        (
            "stat/lamp/STATUS",
            r#"{"Status":{"FriendlyName":["Table","Old name"]}}"#,
        ),
        ("stat/lamp/RESULT", r#"{"StateText1":"ZU"}"#),
        ("stat/lamp/RESULT", r#"{"StateText2":"AUF"}"#),
    ] {
        hub.finds(topic, payload)?;
    }
    hub.hears("tele/lamp/STATE", r#"{"POWER1":"AUF","POWER2":"ZU"}"#)?;
    go_through(
        &mut hub,
        &[
            (ASK_ADDRESS, ADDRESS),
            (ASK_DEVICE_NAME, DEVICE_NAME),
            (ASK_STATUS, STATUS),
            (
                ("cmnd/lamp/FriendlyName2", ""),
                ("stat/lamp/RESULT", r#"{"FriendlyName2":"Sofa"}"#),
            ),
            (
                ("cmnd/lamp/StateText1", ""),
                ("stat/lamp/RESULT", r#"{"StateText1":"ZU"}"#),
            ),
            (
                ("cmnd/lamp/StateText2", ""),
                ("stat/lamp/RESULT", r#"{"StateText2":"AUF"}"#),
            ),
            (ASK_FIRMWARE, FIRMWARE),
            WHO_ELSE,
        ],
    )?;
    assert_eq!(hub.device.output_name(output(2)?), Some("Sofa"));
    assert_eq!(hub.outputs(), [(1, Some(true)), (2, Some(false))]);
    Ok(())
}

#[test]
fn a_kept_address_does_not_say_who_is_there() -> TestResult {
    // It can be that of the device that had this topic before.
    let mut hub = Hub::with_online("lamp")?;
    assert_eq!(hub.finds(OTHER_ADDRESS.0, OTHER_ADDRESS.1)?, []);
    assert_eq!(hub.device.address(), None);
    go_through(&mut hub, &INTERVIEW[..5])?;
    assert_eq!(hub.finds(OTHER_ADDRESS.0, OTHER_ADDRESS.1)?, []);
    assert_eq!(hub.device.address(), Some("00:00:5E:00:53:01".parse()?));
    Ok(())
}
