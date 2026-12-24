// SPDX-License-Identifier: Apache-2.0
//! An alarm system (`components/mqtt/alarm_control_panel.py`,
//! `components/alarm_control_panel/__init__.py`).
//!
//! The code can be compared here (`code`), or by the device (`REMOTE_CODE` for
//! digits, `REMOTE_CODE_TEXT`), which is told it then in its template. A code
//! that is not right is an error for whoever typed it, and the device is told
//! nothing.

use super::{Around, Kind, Look, NOTHING, Told, heard, worded};
use crate::fields::{Fields, Problem, needed};
use crate::template::{Said, Template};
use crate::wish::{AskError, Wish};
use cave_home_hub::command::{Alarm as AlarmWish, Code};
use cave_home_hub::feature::alarm_control_panel::{
    ARM_AWAY, ARM_CUSTOM, ARM_HOME, ARM_NIGHT, ARM_VACATION, TRIGGER,
};
use minijinja::Value;
use serde_json::Value as Json;

/// The functions by the names a device gives them.
const FUNCTIONS: [(&str, u32); 6] = [
    ("arm_home", ARM_HOME),
    ("arm_away", ARM_AWAY),
    ("arm_night", ARM_NIGHT),
    ("arm_vacation", ARM_VACATION),
    ("arm_custom_bypass", ARM_CUSTOM),
    ("trigger", TRIGGER),
];

/// How it can be.
const STATES: [&str; 10] = [
    "disarmed",
    "armed_home",
    "armed_away",
    "armed_night",
    "armed_vacation",
    "armed_custom_bypass",
    "pending",
    "arming",
    "disarming",
    "triggered",
];

/// What it is told: the field with the word, and the word if there is none.
const COMMANDS: [(AlarmWish, &str, &str); 7] = [
    (AlarmWish::Disarm, "payload_disarm", "DISARM"),
    (AlarmWish::ArmHome, "payload_arm_home", "ARM_HOME"),
    (AlarmWish::ArmAway, "payload_arm_away", "ARM_AWAY"),
    (AlarmWish::ArmNight, "payload_arm_night", "ARM_NIGHT"),
    (
        AlarmWish::ArmVacation,
        "payload_arm_vacation",
        "ARM_VACATION",
    ),
    (
        AlarmWish::ArmCustom,
        "payload_arm_custom_bypass",
        "ARM_CUSTOM_BYPASS",
    ),
    (AlarmWish::Trigger, "payload_trigger", "TRIGGER"),
];

/// Who looks at the code.
#[derive(Clone)]
enum Check {
    /// There is none.
    Nobody,
    /// The hub: it is this one.
    Here(String),
    /// The device, and it wants digits or letters as well.
    Device { is_number: bool },
}

#[derive(Clone)]
pub struct Alarm {
    features: u32,
    check: Check,
    /// What it takes a code for.
    arms_with_code: bool,
    disarms_with_code: bool,
    triggers_with_code: bool,
    command_topic: String,
    command_template: Option<Template>,
    /// The word for each of [`COMMANDS`].
    words: [String; 7],
    state_topic: String,
    template: Option<Template>,
    state: Option<&'static str>,
}

impl Kind for Alarm {
    const OWN_ATTRIBUTES: &'static [&'static str] =
        &["changed_by", "code_arm_required", "code_format"];

    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let all = || FUNCTIONS.map(|(name, _)| name.to_owned()).to_vec();
        let mut features = 0;
        for name in fields.texts("supported_features")?.unwrap_or_else(all) {
            let known = FUNCTIONS.iter().find(|(known, _)| *known == name);
            features |= known.ok_or(Problem::Value("supported_features"))?.1;
        }
        let mut words: [String; 7] = Default::default();
        for (word, (_, field, default)) in words.iter_mut().zip(COMMANDS) {
            *word = fields.text_or(field, default)?;
        }
        let command_template = fields.template_with("command_template", &["action", "code"])?;
        Ok(Self {
            features,
            check: match fields.text("code")? {
                None => Check::Nobody,
                Some(code) if code == "REMOTE_CODE" => Check::Device { is_number: true },
                Some(code) if code == "REMOTE_CODE_TEXT" => Check::Device { is_number: false },
                Some(code) => Check::Here(code),
            },
            arms_with_code: fields.is("code_arm_required", true)?,
            disarms_with_code: fields.is("code_disarm_required", true)?,
            triggers_with_code: fields.is("code_trigger_required", true)?,
            command_topic: needed("command_topic", fields.told_on("command_topic")?)?,
            command_template,
            words,
            state_topic: needed("state_topic", fields.heard_on("state_topic")?)?,
            template: fields.template("value_template")?,
            state: None,
        })
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        vec![(&self.state_topic, 0)]
    }

    fn hear(&mut self, _part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        let text = heard(self.template.as_ref(), said, around)?;
        self.state = if text == NOTHING {
            None
        } else {
            Some(STATES.into_iter().find(|known| *known == text)?)
        };
        Some(())
    }

    fn look(&self) -> Look {
        let format = match &self.check {
            Check::Nobody => None,
            Check::Here(code) => {
                let is_digit = |digit: u8| digit.is_ascii_digit();
                Some(!code.is_empty() && code.bytes().all(is_digit))
            }
            Check::Device { is_number } => Some(*is_number),
        };
        let format = format.map(|is_number| if is_number { "number" } else { "text" });
        Look::new(self.state)
            .with("code_format", format)
            .with("changed_by", Json::Null)
            .with("code_arm_required", self.arms_with_code)
            .with("supported_features", self.features)
    }

    fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        let Wish::Alarm { alarm, code } = wish else {
            return Err(AskError::NotSupported);
        };
        let code = code
            .as_ref()
            .map(Code::as_str)
            .filter(|code| !code.is_empty());
        let is_needed = match alarm {
            AlarmWish::Disarm => self.disarms_with_code,
            AlarmWish::Trigger => self.triggers_with_code,
            _ => self.arms_with_code,
        };
        let is_right = match &self.check {
            Check::Nobody => true,
            Check::Here(right) => code == Some(right),
            Check::Device { .. } => code.is_some(),
        };
        if is_needed && !is_right {
            return Err(AskError::Code);
        }
        let mut commands = COMMANDS.iter().zip(&self.words);
        let command = commands.find(|((command, _, _), _)| command == alarm);
        let word = &**command.ok_or(AskError::NotSupported)?.1;
        let payload = if self.command_template.is_some() {
            let nothing = || Value::from(());
            let code = code.map_or_else(nothing, Value::from);
            let own = [("action", Value::from(word)), ("code", code)];
            worded(self.command_template.as_ref(), nothing(), around, own)?
        } else {
            word.to_owned()
        };
        Ok(vec![(self.command_topic.clone(), payload)])
    }

    fn take_over(&mut self, before: &Self) {
        self.state = before.state;
    }
}
