// SPDX-License-Identifier: Apache-2.0
//! What somebody has written, and what is wrong with it.

use crate::support::{House, TestResult, read};
use serde_json::json;

/// What is wrong with the alarm that has these fields.
fn wrong(fields: &str) -> Vec<String> {
    let text = format!("alarm_control_panel:\n  - platform: manual\n    {fields}\n");
    let told = read(&text).err().unwrap_or_default();
    let place = "configuration.yaml, line 3: ";
    told.iter()
        .map(|line| line.trim_start_matches(place).to_owned())
        .collect()
}

#[test]
fn what_is_wrong_is_said_and_the_code_is_not() {
    for (fields, expected) in [
        (
            "cod: 4711",
            "`cod` is not a field of an alarm; did you mean `code`?",
        ),
        ("code: \"\"", "`code` of an alarm needs digits or letters"),
        ("code: [4711]", "`code` of an alarm needs digits or letters"),
        (
            "code: \" 4711\"",
            "`code` of an alarm has a space in front of it or behind it",
        ),
        (
            "code_template: \"{{ 4711 }}\"",
            "your home cannot work out a code yet; write one behind `code`",
        ),
        (
            "delay_time: soon",
            "`delay_time` needs seconds such as `30`, or a time such as `\"00:00:30\"`, up to a \
             day, not `soon`",
        ),
        (
            "delay_time: 1:30",
            "`delay_time` needs a time in quotes, `\"00:01:30\"` say, not `1:30`",
        ),
        (
            "arming_time: -1",
            "`arming_time` needs seconds such as `30`, or a time such as `\"00:00:30\"`, up to a \
             day, not `-1`",
        ),
        (
            "disarmed: {arming_time: 5}",
            "`arming_time` is not a field of a state of an alarm",
        ),
        (
            "arming_states: [armed_away, armed_nigth]",
            "`arming_states` cannot be `armed_nigth`; did you mean `armed_night`?",
        ),
        (
            "name: \"!\"",
            "the name of an alarm needs a letter or a digit",
        ),
    ] {
        let told = wrong(fields);
        assert_eq!(told.len(), 1, "{fields}: {told:?}");
        assert!(told[0].ends_with(expected), "{fields}: {}", told[0]);
        assert!(!told[0].contains("4711"), "{}", told[0]);
    }
}

#[test]
fn two_alarms_have_two_names() {
    let text = "alarm_control_panel:\n  - {platform: manual}\n  - {platform: manual}\n";
    let told = read(text).err().unwrap_or_default();
    assert_eq!(
        told,
        [
            "configuration.yaml, line 3: there is an alarm with this name already; give one of \
             them another `name`"
        ]
    );
    let text = "alarm_control_panel:\n  - {platform: manual}\n  - {platform: manual, name: Shed}\n";
    let ids = read(text).map(|config| config.ids());
    let expected = ["alarm_control_panel.ha_alarm", "alarm_control_panel.shed"];
    assert_eq!(ids, Ok(expected.map(str::to_owned).to_vec()));
}

/// Every way to write a time is the same time.
#[tokio::test(start_paused = true)]
async fn a_time_is_written_in_several_ways() -> TestResult {
    for time in [
        "90",
        "\"90\"",
        "\"0:01:30\"",
        "00:01:30",
        "\"00:01:30.0\"",
        "{minutes: 1, seconds: 30}",
        "{milliseconds: 90000}",
    ] {
        let text = format!(
            "alarm_control_panel: {{platform: manual, name: House, armed_home: {{arming_time: \
             {time}}}}}\n"
        );
        let house = House::new(&text)?;
        house.ask("arm_home", None).await?;
        assert_eq!(house.after(89).await, "arming", "{time}");
        assert_eq!(house.after(1).await, "armed_home", "{time}");
        house.stop().await?;
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_alarm_is_armed_only_as_somebody_wants() -> TestResult {
    let text = "alarm_control_panel: {platform: manual, name: House, arming_states: \
                [armed_away, armed_night]}\n";
    let house = House::new(text)?;
    assert_eq!(house.attribute("supported_features"), json!(2 + 4 + 8));
    let said = house.refuses("arm_home", None).await?;
    assert!(said.contains("cannot do that"), "{said}");
    house.ask("arm_night", None).await?;
    house.stop().await
}
