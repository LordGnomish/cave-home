// SPDX-License-Identifier: Apache-2.0
//! The alarm of the house: what it says, and what can be asked of it, by the
//! states of Home Assistant (`components/alarm_control_panel/const.py`).

use crate::control;
use crate::viewmodel::{ActionKind, EntityState};
use crate::words::{self, Words};

/// The ways to turn it on, each with its feature
/// (`AlarmControlPanelEntityFeature`), in the order of the page.
const WAYS: [(ActionKind, u32); 5] = [
    (ActionKind::ArmAway, 2),
    (ActionKind::ArmHome, 1),
    (ActionKind::ArmNight, 4),
    (ActionKind::ArmVacation, 32),
    (ActionKind::ArmCustom, 16),
];

/// What it says about itself.
pub fn says(state: &EntityState) -> Words {
    match &*state.token() {
        "disarmed" => words::ALARM_OFF,
        "armed_away" => words::ALARM_AWAY,
        "armed_home" => words::ALARM_HOME,
        "armed_night" => words::ALARM_NIGHT,
        "armed_vacation" => words::ALARM_VACATION,
        "armed_custom_bypass" => words::ALARM_CUSTOM,
        "arming" => words::ALARM_ARMING,
        "disarming" => words::ALARM_DISARMING,
        "pending" => words::ALARM_PENDING,
        "triggered" => words::ALARM_TRIGGERED,
        // A word that nobody knows is never "off".
        _ => words::UNKNOWN,
    }
}

/// Whether it sounds, or is about to.
pub fn is_loud(state: &EntityState) -> bool {
    ["pending", "triggered"].contains(&&*state.token())
}

/// What it can be asked for next. One that nobody knows anything about can be
/// turned on and off. The key "Enter" presses the first button, and does not turn
/// that one on.
pub fn next_actions(state: &EntityState) -> Vec<ActionKind> {
    let ways = WAYS
        .iter()
        .filter(|(_, feature)| control::has(state, *feature));
    let ways = ways.map(|(way, _)| *way);
    match says(state) {
        words::ALARM_OFF => ways.collect(),
        words::UNKNOWN => std::iter::once(ActionKind::Disarm).chain(ways).collect(),
        _ => vec![ActionKind::Disarm],
    }
}

/// Whether it wants a code for `kind`. Turning it on needs none if it has said so.
pub fn needs_a_code(state: &EntityState, kind: ActionKind) -> bool {
    if kind == ActionKind::Disarm {
        state.text("code_format").is_some()
    } else {
        state.text("code_arm_required").is_some()
    }
}

/// What is open while somebody turns it on. It does not notice what is open
/// already.
pub fn open(state: &EntityState) -> &[String] {
    match says(state) {
        words::ALARM_OFF | words::ALARM_ARMING | words::UNKNOWN => state.list("open"),
        _ => &[],
    }
}
