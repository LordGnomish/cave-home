// SPDX-License-Identifier: Apache-2.0
//! `alarm_control_panel`: `alarm_disarm`, `alarm_arm_home`, `alarm_arm_away`,
//! `alarm_arm_night`, `alarm_arm_vacation`, `alarm_arm_custom_bypass` and
//! `alarm_trigger`, each with the `code` that somebody has typed
//! (`components/alarm_control_panel/__init__.py`).
//!
//! An alarm is only armed with a code, unless it says that it wants none
//! (`code_arm_required`). Whether the code is the right one, only the alarm
//! knows. This home keeps no code that it would add by itself.

use super::{Choose, Kind, Service};
use crate::command::{Alarm, Code};
use crate::feature::alarm_control_panel::{
    ARM_AWAY, ARM_CUSTOM, ARM_HOME, ARM_NIGHT, ARM_VACATION, TRIGGER,
};
use crate::service::{Field, Fields};
use crate::{Command, ControlError};
use serde_json::Value;

pub const ALARM: Kind = Kind {
    domain: "alarm_control_panel",
    features: |_| 0,
    services: &[
        with_code("alarm_disarm", &[], |fields| read(Alarm::Disarm, fields)),
        with_code("alarm_arm_home", &[ARM_HOME], |fields| {
            read(Alarm::ArmHome, fields)
        }),
        with_code("alarm_arm_away", &[ARM_AWAY], |fields| {
            read(Alarm::ArmAway, fields)
        }),
        with_code("alarm_arm_night", &[ARM_NIGHT], |fields| {
            read(Alarm::ArmNight, fields)
        }),
        with_code("alarm_arm_vacation", &[ARM_VACATION], |fields| {
            read(Alarm::ArmVacation, fields)
        }),
        with_code("alarm_arm_custom_bypass", &[ARM_CUSTOM], |fields| {
            read(Alarm::ArmCustom, fields)
        }),
        with_code("alarm_trigger", &[TRIGGER], |fields| {
            read(Alarm::Trigger, fields)
        }),
    ],
};

const fn with_code(
    name: &'static str,
    needs: &'static [u32],
    read: fn(Fields<'_>) -> Result<Choose, String>,
) -> Service {
    Service {
        name,
        takes: &[&["code"]],
        needs,
        read,
    }
}

/// `AlarmControlPanelEntity.check_code_arm_required` for what arms it.
fn read(alarm: Alarm, fields: Fields<'_>) -> Result<Choose, String> {
    let code = fields.get("code").map(Field::text).transpose()?;
    let code = code.filter(|code| !code.is_empty()).map(Code::new);
    let arms = !matches!(alarm, Alarm::Disarm | Alarm::Trigger);
    Ok(Box::new(move |device| {
        let is_required = device.state.attributes.get("code_arm_required");
        if arms && code.is_none() && is_required != Some(&Value::Bool(false)) {
            let why = "the device needs a `code`".to_owned();
            return Err(ControlError::Unsuitable(why));
        }
        Ok(Command::Alarm(alarm, code.clone()))
    }))
}
