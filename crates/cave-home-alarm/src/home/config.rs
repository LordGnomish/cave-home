// SPDX-License-Identifier: Apache-2.0
// Source: home-assistant/core homeassistant/components/manual/alarm_control_panel.py (PLATFORM_SCHEMA)
//! The alarms of a home, read from the section `alarm_control_panel` of its
//! `configuration.yaml`.

use super::panel::{Mode, Plan, Times};
use cave_home_configuration::{Block, Expected, Findings, Node, Value};
use cave_home_core::util::slugify;
use std::fmt;
use std::time::Duration;

/// The section, and the domain of what is in it.
pub const SECTION: &str = "alarm_control_panel";

/// The platform of an alarm that the home is itself.
pub const PLATFORM: &str = "manual";

const WHAT: &str = "an alarm";

/// `DEFAULT_ALARM_NAME`
const USUAL_NAME: &str = "HA Alarm";

/// `DEFAULT_DELAY_TIME`, `DEFAULT_TRIGGER_TIME` and `DEFAULT_ARMING_TIME`
const USUAL_TIMES: Times = Times {
    delay: Duration::from_secs(60),
    sounding: Duration::from_secs(120),
    arming: Duration::from_secs(60),
};

/// Nobody waits longer for an alarm.
const LONGEST: f64 = 24.0 * 60.0 * 60.0;

const TIME: &str = "seconds such as `30`, or a time such as `\"00:00:30\"`, up to a day";

/// The alarms of a home, for [`Alarms::start`](super::Alarms::start).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Config {
    pub(super) alarms: Vec<Settings>,
    /// Whether nobody could read the section.
    pub(super) is_not_read: bool,
}

/// One of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// What tells it from the others for ever.
    pub key: String,
    pub object_id: String,
    pub name: String,
    pub code: Option<Secret>,
    /// Whether arming it needs the code as well.
    pub code_arms: bool,
    /// In which ways it can be armed.
    pub modes: Vec<Mode>,
    pub plan: Plan,
}

/// The code of an alarm. Its debug output does not have it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether it can be typed on keys with digits only (`code_format`).
    #[must_use]
    pub fn is_number(&self) -> bool {
        self.0.bytes().all(|byte| byte.is_ascii_digit())
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// What a file says about the times of one state.
#[derive(Default, Clone, Copy)]
struct Given {
    delay: Option<Duration>,
    sounding: Option<Duration>,
    arming: Option<Duration>,
}

impl Given {
    fn or(self, usual: Times) -> Times {
        Times {
            delay: self.delay.unwrap_or(usual.delay),
            sounding: self.sounding.unwrap_or(usual.sounding),
            arming: self.arming.unwrap_or(usual.arming),
        }
    }
}

impl Config {
    /// Nobody could read the section. The alarms that the home has are not
    /// removed: they may be there again when somebody has corrected that.
    #[must_use]
    pub const fn not_read() -> Self {
        Self {
            alarms: Vec::new(),
            is_not_read: true,
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.alarms.is_empty()
    }

    /// The ids that they have in a home without others.
    #[must_use]
    pub fn ids(&self) -> Vec<String> {
        let ids = self.alarms.iter();
        ids.map(|alarm| format!("{SECTION}.{}", alarm.object_id))
            .collect()
    }

    /// Reads `item`, one thing of the platform [`PLATFORM`] in the section. What is
    /// wrong is told to `found`, and then there is nothing to be made of this.
    pub fn read(&mut self, item: &Node, found: &Findings) {
        let Some(block) = item.block(WHAT, found) else {
            return;
        };
        let _ = block.field("platform");
        let name = block.take("name", text);
        let name = name.unwrap_or_else(|| USUAL_NAME.to_owned());
        let unique_id = block.take("unique_id", text);
        let code = code(&block, found);
        let code_arms = block.take("code_arm_required", Node::to_bool);
        let usual = given(&block, true).or(USUAL_TIMES);
        let state = |name, arms| {
            let field = block.field(name);
            let state = field.and_then(|field| field.value.block("a state of an alarm", found));
            let given = state.map(|state| {
                let given = given(&state, arms);
                state.finish();
                given
            });
            given.unwrap_or_default().or(usual)
        };
        let plan = Plan {
            usual,
            disarmed: state("disarmed", false),
            armed: Mode::ALL.map(|mode| state(mode.word(), true)),
            disarms: block
                .take("disarm_after_trigger", Node::to_bool)
                .unwrap_or_default(),
        };
        if let Some(field) = block.field("triggered") {
            if let Some(state) = field
                .value
                .block("the state `triggered` of an alarm", found)
            {
                state.finish();
            }
        }
        let modes = modes(&block, found);
        block.unused(&["entity_namespace", "scan_interval"]);
        let place = block.place().clone();
        block.finish();

        let object_id = slugify(&name);
        let key = unique_id.unwrap_or_else(|| object_id.clone());
        if object_id.is_empty() {
            found.problem(&place, "the name of an alarm needs a letter or a digit");
            return;
        }
        if self.alarms.iter().any(|alarm| alarm.key == key) {
            let what = "there is an alarm with this name already; give one of them another `name`";
            found.problem(&place, what);
            return;
        }
        self.alarms.push(Settings {
            key,
            object_id,
            name,
            code,
            code_arms: code_arms.unwrap_or(true),
            modes,
            plan,
        });
    }
}

/// The code. What is wrong with it is told without it.
fn code(block: &Block<'_>, found: &Findings) -> Option<Secret> {
    if let Some(field) = block.field("code_template") {
        // An alarm that goes by nothing would be one without a code.
        let what = "your home cannot work out a code yet; write one behind `code`";
        found.problem(&field.place, what);
    }
    let field = block.field("code")?;
    let code = field.value.to_text().unwrap_or_default();
    if code.trim().is_empty() {
        found.problem(&field.place, "`code` of an alarm needs digits or letters");
        return None;
    }
    if code.trim() != code {
        let what = "`code` of an alarm has a space in front of it or behind it";
        found.problem(&field.place, what);
        return None;
    }
    Some(Secret(code.to_owned()))
}

/// `with_arming` for what it can be armed as.
fn given(block: &Block<'_>, with_arming: bool) -> Given {
    Given {
        delay: block.take("delay_time", time),
        sounding: block.take("trigger_time", time),
        arming: with_arming
            .then(|| block.take("arming_time", time))
            .flatten(),
    }
}

fn modes(block: &Block<'_>, found: &Findings) -> Vec<Mode> {
    let Some(field) = block.field("arming_states") else {
        return Mode::ALL.to_vec();
    };
    let words = Mode::ALL.map(Mode::word);
    let items = field.value.items().iter();
    let given: Vec<_> = items
        .filter_map(|item| found.value("arming_states", item, |node| node.to_word(&words)))
        .collect();
    let all = Mode::ALL.into_iter();
    all.filter(|mode| given.contains(&mode.word())).collect()
}

fn text(node: &Node) -> Result<String, Expected> {
    let text = node.to_text()?.trim();
    if text.is_empty() {
        return Err(Expected::Text);
    }
    Ok(text.to_owned())
}

/// How long something takes (`cv.time_period`): a number of seconds, hours and
/// minutes with a colon between them, or a block with names.
fn time(node: &Node) -> Result<Duration, Expected> {
    let seconds = match &node.value {
        Value::Text { text, plain } => match (text.trim(), *plain) {
            // Another reader takes `1:30` for ninety seconds, and `"1:30"` for
            // ninety minutes.
            (text, true) if text.contains(':') && !text.starts_with('0') => {
                return Err(Expected::Said("a time in quotes, `\"00:01:30\"` say"));
            }
            (text, _) => seconds(text),
        },
        Value::Fields(fields) if !fields.is_empty() => {
            let parts = fields.iter().map(|field| {
                let of_one = match field.name.as_str() {
                    "days" => 86_400.0,
                    "hours" => 3600.0,
                    "minutes" => 60.0,
                    "seconds" => 1.0,
                    "milliseconds" => 0.001,
                    _ => return None,
                };
                Some(field.value.to_number().ok()? * of_one)
            });
            parts.sum()
        }
        _ => None,
    };
    let seconds = seconds.filter(|seconds| (0.0..=LONGEST).contains(seconds));
    let time = seconds.and_then(|seconds| Duration::try_from_secs_f64(seconds).ok());
    // To the millisecond: nobody means the rest.
    let time = time.and_then(|time| u64::try_from((time.as_micros() + 500) / 1000).ok());
    time.map(Duration::from_millis).ok_or(Expected::Said(TIME))
}

fn seconds(text: &str) -> Option<f64> {
    let digits = |part: &str| {
        let is_number = !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
        is_number.then(|| part.parse::<f64>().ok()).flatten()
    };
    let parts: Vec<&str> = text.split(':').collect();
    match parts[..] {
        [seconds] => seconds.parse().ok(),
        [hours, minutes] => Some(digits(hours)?.mul_add(3600.0, digits(minutes)? * 60.0)),
        [hours, minutes, seconds] => {
            let (whole, rest) = seconds.split_once('.').unwrap_or((seconds, "0"));
            digits(whole)?;
            digits(rest)?;
            let seconds: f64 = seconds.parse().ok()?;
            Some(digits(hours)?.mul_add(3600.0, digits(minutes)?.mul_add(60.0, seconds)))
        }
        _ => None,
    }
}
