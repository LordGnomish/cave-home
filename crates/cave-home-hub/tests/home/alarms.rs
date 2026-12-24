// SPDX-License-Identifier: Apache-2.0
//! The services of `siren` and `alarm_control_panel` (`components/{siren,
//! alarm_control_panel}/__init__.py` of Home Assistant 2026.5.2).

use crate::support::{OneDevice, TestResult};
use cave_home_hub::command::{Alarm, Code, Command, Siren};
use cave_home_hub::feature::alarm_control_panel::{
    ARM_AWAY, ARM_CUSTOM, ARM_HOME, ARM_NIGHT, ARM_VACATION, TRIGGER,
};
use cave_home_hub::feature::siren::{DURATION, TONES, TURN_OFF, TURN_ON, VOLUME_SET};
use serde_json::{Value, json};
use std::time::Duration;

const fn on(tone: Option<String>, duration: Option<Duration>, volume: Option<f64>) -> Siren {
    Siren::On {
        tone,
        duration,
        volume,
    }
}

#[tokio::test]
async fn a_siren_sounds_as_somebody_wants_and_as_it_can() -> TestResult {
    let mut siren = OneDevice::new("siren")?;
    let wanted = json!({ "tone": "bell", "duration": "30", "volume_level": 0.5 });
    let half_a_minute = Some(Duration::from_secs(30));
    let bell = || Some("bell".to_owned());
    for (can, data, expected) in [
        (0, json!({}), on(None, None, None)),
        // What it has not said it can do is left out.
        (0, wanted.clone(), on(None, None, None)),
        (TONES, wanted.clone(), on(bell(), None, None)),
        (DURATION, wanted.clone(), on(None, half_a_minute, None)),
        (VOLUME_SET, wanted.clone(), on(None, None, Some(0.5))),
        (
            TONES | DURATION | VOLUME_SET,
            wanted,
            on(bell(), half_a_minute, Some(0.5)),
        ),
    ] {
        let looks = json!({
            "supported_features": TURN_ON | can, "available_tones": ["bell", "horn"],
        });
        siren.says("off", &looks)?;
        let command = siren.asks("turn_on", &data).await?;
        assert_eq!(command, Command::Siren(expected), "{can} {data}");
    }
    let both = json!({ "supported_features": TURN_ON | TURN_OFF });
    for (state, expected) in [("on", Siren::Off), ("off", on(None, None, None))] {
        siren.says(state, &both)?;
        let command = siren.asks("toggle", &json!({})).await?;
        assert_eq!(command, Command::Siren(expected), "{state}");
    }
    let command = siren.asks("turn_off", &json!({})).await?;
    assert_eq!(command, Command::Siren(Siren::Off));
    for (can, cannot) in [(TURN_ON, "turn_off"), (TURN_OFF, "turn_on")] {
        siren.says("on", &json!({ "supported_features": can }))?;
        for service in ["toggle", cannot] {
            let said = siren.refuses(service, &json!({})).await?;
            assert!(said.contains("the device cannot do that"), "{said}");
        }
    }
    Ok(())
}

/// Tones have names, or numbers, or numbers with a name each. The device is told
/// the number then.
#[tokio::test]
async fn a_tone_is_one_that_the_siren_has() -> TestResult {
    let mut siren = OneDevice::new("siren")?;
    let looks =
        |tones: &Value| json!({ "supported_features": TURN_ON | TONES, "available_tones": tones });
    for (tones, tone, expected) in [
        (json!(["bell", 7]), json!("bell"), Ok("bell")),
        (json!(["bell", 7]), json!(7), Ok("7")),
        (json!(["bell", 7]), json!("07"), Ok("7")),
        (json!({ "1": "Fire", "2": "Bell" }), json!("Bell"), Ok("2")),
        (json!({ "1": "Fire", "2": "Bell" }), json!(1), Ok("1")),
        (
            json!({ "1": "Fire", "2": "Bell" }),
            json!("bell"),
            Err("the device takes `Fire`, `Bell` for `tone`"),
        ),
        (
            json!(["bell", 7]),
            json!("horn"),
            Err("the device takes `bell`, `7` for `tone`"),
        ),
        (
            json!([]),
            json!("bell"),
            Err("the device has no `available_tones`"),
        ),
        (
            json!(null),
            json!("bell"),
            Err("the device has no `available_tones`"),
        ),
    ] {
        siren.says("off", &looks(&tones))?;
        let data = json!({ "tone": tone });
        match expected {
            Ok(expected) => {
                let expected = Command::Siren(on(Some(expected.to_owned()), None, None));
                assert_eq!(siren.asks("turn_on", &data).await?, expected, "{tones}");
            }
            Err(why) => {
                let said = siren.refuses("turn_on", &data).await?;
                assert!(said.contains(why), "{tones} {tone}: {said}");
            }
        }
    }
    for (data, why) in [
        (json!({ "tone": null }), "a text for `tone`"),
        (json!({ "duration": -1 }), "0 or more for `duration`"),
        (json!({ "volume_level": 1.1 }), "0 to 1 for `volume_level`"),
    ] {
        let said = siren.refuses("turn_on", &data).await?;
        assert!(said.contains(why), "{data}: {said}");
    }
    Ok(())
}

#[tokio::test]
async fn an_alarm_is_armed_with_a_code_and_disarmed() -> TestResult {
    let mut alarm = OneDevice::new("alarm_control_panel")?;
    let all = ARM_HOME | ARM_AWAY | ARM_NIGHT | ARM_VACATION | ARM_CUSTOM | TRIGGER;
    let code = Some(Code::new("2580".to_owned()));
    let typed = json!({ "code": 2580 });
    for (service, needs, wants_code, expected) in [
        ("alarm_disarm", 0, false, Alarm::Disarm),
        ("alarm_arm_home", ARM_HOME, true, Alarm::ArmHome),
        ("alarm_arm_away", ARM_AWAY, true, Alarm::ArmAway),
        ("alarm_arm_night", ARM_NIGHT, true, Alarm::ArmNight),
        ("alarm_arm_vacation", ARM_VACATION, true, Alarm::ArmVacation),
        (
            "alarm_arm_custom_bypass",
            ARM_CUSTOM,
            true,
            Alarm::ArmCustom,
        ),
        ("alarm_trigger", TRIGGER, false, Alarm::Trigger),
    ] {
        alarm.says("disarmed", &json!({ "supported_features": needs }))?;
        let command = alarm.asks(service, &typed).await?;
        assert_eq!(command, Command::Alarm(expected, code.clone()), "{service}");
        // One wants a code to be armed, unless it says that it does not.
        for nothing in [json!({}), json!({ "code": "" })] {
            if wants_code {
                let said = alarm.refuses(service, &nothing).await?;
                assert!(said.contains("the device needs a `code`"), "{said}");
            }
        }
        let without = json!({ "supported_features": needs, "code_arm_required": !wants_code });
        alarm.says("disarmed", &without)?;
        let command = alarm.asks(service, &json!({})).await?;
        assert_eq!(command, Command::Alarm(expected, None), "{service}");
        if needs != 0 {
            alarm.says("disarmed", &json!({ "supported_features": all & !needs }))?;
            let said = alarm.refuses(service, &typed).await?;
            assert!(said.contains("the device cannot do that"), "{said}");
        }
    }
    assert!(alarm.home.states().is_state(&alarm.id, "disarmed"));
    Ok(())
}
