//! Pins for `PanelConfig`: what its four policy inputs produce.
//!
//! `PanelConfig::new` takes three durations and four policy inputs. Each table
//! below has one line for every combination of the four policy inputs (sixteen,
//! in the order `all_policies` yields them) and records what a caller can
//! observe for that combination: what the configuration reads back, and what a
//! panel built from it does.
//!
//! A line starts with the inputs as four characters, in constructor order:
//!
//! - `C` — arming requires a code (`arm_requires_code`),
//! - `H` — a trip in home mode sounds at once (`home_instant`),
//! - `N` — a trip in night mode sounds at once (`night_instant`),
//! - `S` — the alarm stays triggered after the siren time (`stay_triggered`),
//!
//! with `-` where the input is off. `config_with_times` is the only place in
//! this file that calls the constructor.

use cave_home_alarm::{
    AfterSiren, AlarmCommand, AlarmError, AlarmPanel, AlarmState, CodeCredential, CodeToArm,
    ConfigError, PanelConfig, Seconds, TripResponse, UserCode, Zone,
};

type Fallible<T> = Result<T, Box<dyn std::error::Error>>;
type TestResult = Fallible<()>;

/// The four policy inputs in constructor order: `arm_requires_code`,
/// `home_instant`, `night_instant`, `stay_triggered`.
type Policy = [bool; 4];

/// The keypad code enrolled on every panel in this file.
const CODE: &str = "1379";

/// Exit delay of the panels in the tables, in seconds.
const EXIT: Seconds = 10;
/// Entry delay of the panels in the tables, in seconds.
const ENTRY: Seconds = 5;
/// Siren time of the panels in the tables, in seconds.
const SIREN: Seconds = 20;

/// The four arm commands, in the order the tables list them.
const ARM_COMMANDS: [AlarmCommand; 4] = [
    AlarmCommand::ArmHome,
    AlarmCommand::ArmAway,
    AlarmCommand::ArmNight,
    AlarmCommand::ArmVacation,
];

/// A configuration with the given durations and policy inputs.
const fn config_with_times(
    exit: Seconds,
    entry: Seconds,
    siren: Seconds,
    policy: Policy,
) -> Result<PanelConfig, ConfigError> {
    let [
        arm_requires_code,
        home_instant,
        night_instant,
        stay_triggered,
    ] = policy;
    PanelConfig::new(
        exit,
        entry,
        siren,
        if arm_requires_code {
            CodeToArm::Required
        } else {
            CodeToArm::Optional
        },
        if home_instant {
            TripResponse::Instant
        } else {
            TripResponse::EntryDelay
        },
        if night_instant {
            TripResponse::Instant
        } else {
            TripResponse::EntryDelay
        },
        if stay_triggered {
            AfterSiren::StayTriggered
        } else {
            AfterSiren::ReturnToArmed
        },
    )
}

/// A configuration with the durations of the tables and the given policy
/// inputs.
const fn config(policy: Policy) -> Result<PanelConfig, ConfigError> {
    config_with_times(EXIT, ENTRY, SIREN, policy)
}

/// Every combination of the four policy inputs: the last input alternates
/// fastest, and `false` comes before `true`.
fn all_policies() -> Vec<Policy> {
    let mut all = Vec::new();
    for arm_requires_code in [false, true] {
        for home_instant in [false, true] {
            for night_instant in [false, true] {
                for stay_triggered in [false, true] {
                    all.push([
                        arm_requires_code,
                        home_instant,
                        night_instant,
                        stay_triggered,
                    ]);
                }
            }
        }
    }
    all
}

/// Four flags as the letters `C`, `H`, `N`, `S`, with `-` for a flag that is
/// off.
fn mask(flags: Policy) -> String {
    flags
        .into_iter()
        .zip(['C', 'H', 'N', 'S'])
        .map(|(on, letter)| if on { letter } else { '-' })
        .collect()
}

/// The state a command led to, or the error that refused it.
fn outcome(result: Result<AlarmState, AlarmError>) -> String {
    result.map_or_else(|error| format!("{error:?}"), |state| format!("{state:?}"))
}

fn user_code() -> Fallible<UserCode> {
    Ok(UserCode::parse(CODE)?)
}

/// A disarmed panel with the given policy inputs.
fn new_panel(policy: Policy) -> Fallible<AlarmPanel> {
    Ok(AlarmPanel::new(
        config(policy)?,
        CodeCredential::enroll(&user_code()?),
    ))
}

/// A panel settled in the armed mode `arm` asks for: armed with the code, exit
/// delay elapsed.
fn armed(policy: Policy, arm: AlarmCommand) -> Fallible<AlarmPanel> {
    let mut panel = new_panel(policy)?;
    panel.apply_with_code(arm, &user_code()?)?;
    let settled = panel.tick(EXIT);
    if Some(settled) == arm.target_armed_state() {
        Ok(panel)
    } else {
        Err(format!("{arm:?} settled in {settled:?}").into())
    }
}

/// The states after a door (perimeter) trip and after a motion (interior)
/// trip, each on a fresh panel armed with `arm`.
fn trips(policy: Policy, arm: AlarmCommand) -> Fallible<String> {
    let door = armed(policy, arm)?.sensor_trip(Zone::Perimeter);
    let motion = armed(policy, arm)?.sensor_trip(Zone::Interior);
    Ok(format!("{door:?} {motion:?}"))
}

/// Compiles only for a plain value type: copyable, comparable, printable and
/// free to cross threads.
const fn assert_value_type<T: Copy + Eq + std::fmt::Debug + Send + Sync + 'static>() {}

/// Compares one rendered line per policy combination with `expected`.
fn assert_table(expected: &[&str; 16], observe: impl Fn(Policy) -> Fallible<String>) -> TestResult {
    let policies = all_policies();
    assert_eq!(policies.len(), expected.len());
    for (policy, want) in policies.into_iter().zip(expected) {
        let line = format!("{} | {}", mask(policy), observe(policy)?);
        assert_eq!(&line, want);
    }
    Ok(())
}

/// What the configuration reads back: the four getters (same letters as the
/// inputs), then `is_instant_for(home, night)` for neither mode, home only,
/// night only and both.
const READS_BACK: [&str; 16] = [
    "---- | ---- | false false false false",
    "---S | ---S | false false false false",
    "--N- | --N- | false false true true",
    "--NS | --NS | false false true true",
    "-H-- | -H-- | false true false true",
    "-H-S | -H-S | false true false true",
    "-HN- | -HN- | false true true true",
    "-HNS | -HNS | false true true true",
    "C--- | C--- | false false false false",
    "C--S | C--S | false false false false",
    "C-N- | C-N- | false false true true",
    "C-NS | C-NS | false false true true",
    "CH-- | CH-- | false true false true",
    "CH-S | CH-S | false true false true",
    "CHN- | CHN- | false true true true",
    "CHNS | CHNS | false true true true",
];

/// Commands given without a code: the four arm commands (home, away, night,
/// vacation) on a disarmed panel, then `Disarm` on a panel armed away, then
/// the panic `Trigger` on a disarmed panel.
const WITHOUT_CODE: [&str; 16] = [
    "---- | Arming Arming Arming Arming | CodeRejected | Triggered",
    "---S | Arming Arming Arming Arming | CodeRejected | Triggered",
    "--N- | Arming Arming Arming Arming | CodeRejected | Triggered",
    "--NS | Arming Arming Arming Arming | CodeRejected | Triggered",
    "-H-- | Arming Arming Arming Arming | CodeRejected | Triggered",
    "-H-S | Arming Arming Arming Arming | CodeRejected | Triggered",
    "-HN- | Arming Arming Arming Arming | CodeRejected | Triggered",
    "-HNS | Arming Arming Arming Arming | CodeRejected | Triggered",
    "C--- | CodeRejected CodeRejected CodeRejected CodeRejected | CodeRejected | Triggered",
    "C--S | CodeRejected CodeRejected CodeRejected CodeRejected | CodeRejected | Triggered",
    "C-N- | CodeRejected CodeRejected CodeRejected CodeRejected | CodeRejected | Triggered",
    "C-NS | CodeRejected CodeRejected CodeRejected CodeRejected | CodeRejected | Triggered",
    "CH-- | CodeRejected CodeRejected CodeRejected CodeRejected | CodeRejected | Triggered",
    "CH-S | CodeRejected CodeRejected CodeRejected CodeRejected | CodeRejected | Triggered",
    "CHN- | CodeRejected CodeRejected CodeRejected CodeRejected | CodeRejected | Triggered",
    "CHNS | CodeRejected CodeRejected CodeRejected CodeRejected | CodeRejected | Triggered",
];

/// The state after a door trip and after a motion trip, on a panel armed
/// home, away, night and for vacation (entry delay not yet elapsed).
const TRIPS: [&str; 16] = [
    "---- | Pending ArmedHome | Pending Pending | Pending Pending | Pending Pending",
    "---S | Pending ArmedHome | Pending Pending | Pending Pending | Pending Pending",
    "--N- | Pending ArmedHome | Pending Pending | Triggered Triggered | Pending Pending",
    "--NS | Pending ArmedHome | Pending Pending | Triggered Triggered | Pending Pending",
    "-H-- | Triggered Triggered | Pending Pending | Pending Pending | Pending Pending",
    "-H-S | Triggered Triggered | Pending Pending | Pending Pending | Pending Pending",
    "-HN- | Triggered Triggered | Pending Pending | Triggered Triggered | Pending Pending",
    "-HNS | Triggered Triggered | Pending Pending | Triggered Triggered | Pending Pending",
    "C--- | Pending ArmedHome | Pending Pending | Pending Pending | Pending Pending",
    "C--S | Pending ArmedHome | Pending Pending | Pending Pending | Pending Pending",
    "C-N- | Pending ArmedHome | Pending Pending | Triggered Triggered | Pending Pending",
    "C-NS | Pending ArmedHome | Pending Pending | Triggered Triggered | Pending Pending",
    "CH-- | Triggered Triggered | Pending Pending | Pending Pending | Pending Pending",
    "CH-S | Triggered Triggered | Pending Pending | Pending Pending | Pending Pending",
    "CHN- | Triggered Triggered | Pending Pending | Triggered Triggered | Pending Pending",
    "CHNS | Triggered Triggered | Pending Pending | Triggered Triggered | Pending Pending",
];

/// The state once the siren time is over: after a door trip in away mode ran
/// through the entry delay, after a panic trigger in night mode, and after a
/// panic trigger on a disarmed panel.
const SIREN_END: [&str; 16] = [
    "---- | ArmedAway ArmedNight Triggered",
    "---S | Triggered Triggered Triggered",
    "--N- | ArmedAway ArmedNight Triggered",
    "--NS | Triggered Triggered Triggered",
    "-H-- | ArmedAway ArmedNight Triggered",
    "-H-S | Triggered Triggered Triggered",
    "-HN- | ArmedAway ArmedNight Triggered",
    "-HNS | Triggered Triggered Triggered",
    "C--- | ArmedAway ArmedNight Triggered",
    "C--S | Triggered Triggered Triggered",
    "C-N- | ArmedAway ArmedNight Triggered",
    "C-NS | Triggered Triggered Triggered",
    "CH-- | ArmedAway ArmedNight Triggered",
    "CH-S | Triggered Triggered Triggered",
    "CHN- | ArmedAway ArmedNight Triggered",
    "CHNS | Triggered Triggered Triggered",
];

#[test]
fn every_policy_combination_reads_back_as_given() -> TestResult {
    assert_table(&READS_BACK, |policy| {
        let cfg = config(policy)?;
        let getters = [
            cfg.arm_requires_code(),
            cfg.home_instant(),
            cfg.night_instant(),
            cfg.stay_triggered(),
        ];
        Ok(format!(
            "{} | {} {} {} {}",
            mask(getters),
            cfg.is_instant_for(false, false),
            cfg.is_instant_for(true, false),
            cfg.is_instant_for(false, true),
            cfg.is_instant_for(true, true),
        ))
    })
}

#[test]
fn the_durations_read_back_under_every_policy_combination() -> TestResult {
    for policy in all_policies() {
        let cfg = config(policy)?;
        assert_eq!(
            (cfg.exit_delay(), cfg.entry_delay(), cfg.trigger_time()),
            (10, 5, 20),
            "{}",
            mask(policy)
        );
    }
    Ok(())
}

#[test]
fn commands_without_a_code_under_every_policy_combination() -> TestResult {
    assert_table(&WITHOUT_CODE, |policy| {
        let mut arms = Vec::new();
        for arm in ARM_COMMANDS {
            let mut panel = new_panel(policy)?;
            let result = panel.apply(arm);
            if result.is_err() {
                // A refused arm command leaves the panel as it was.
                assert_eq!(panel.state(), AlarmState::Disarmed);
            }
            arms.push(outcome(result));
        }
        let disarm = armed(policy, AlarmCommand::ArmAway)?.apply(AlarmCommand::Disarm);
        let panic = new_panel(policy)?.apply(AlarmCommand::Trigger);
        Ok(format!(
            "{} | {} | {}",
            arms.join(" "),
            outcome(disarm),
            outcome(panic)
        ))
    })
}

#[test]
fn sensor_trips_under_every_policy_combination() -> TestResult {
    assert_table(&TRIPS, |policy| {
        let mut modes = Vec::new();
        for arm in ARM_COMMANDS {
            modes.push(trips(policy, arm)?);
        }
        Ok(modes.join(" | "))
    })
}

#[test]
fn siren_end_under_every_policy_combination() -> TestResult {
    assert_table(&SIREN_END, |policy| {
        let mut tripped = armed(policy, AlarmCommand::ArmAway)?;
        tripped.sensor_trip(Zone::Perimeter);
        assert_eq!(tripped.tick(ENTRY), AlarmState::Triggered);

        let mut panic_at_night = armed(policy, AlarmCommand::ArmNight)?;
        panic_at_night.apply(AlarmCommand::Trigger)?;

        let mut panic_when_off = new_panel(policy)?;
        panic_when_off.apply(AlarmCommand::Trigger)?;

        Ok(format!(
            "{:?} {:?} {:?}",
            tripped.tick(SIREN),
            panic_at_night.tick(SIREN),
            panic_when_off.tick(SIREN),
        ))
    })
}

#[test]
fn validation_does_not_depend_on_the_policy_inputs() -> TestResult {
    for policy in all_policies() {
        assert_eq!(
            config_with_times(EXIT, ENTRY, 0, policy),
            Err(ConfigError::ZeroTriggerTime)
        );
        assert_eq!(
            config_with_times(3601, ENTRY, SIREN, policy),
            Err(ConfigError::DelayTooLong)
        );
        assert_eq!(
            config_with_times(EXIT, 3601, SIREN, policy),
            Err(ConfigError::DelayTooLong)
        );
        assert_eq!(
            config_with_times(EXIT, ENTRY, 3601, policy),
            Err(ConfigError::DelayTooLong)
        );
        // A zero siren time is reported before a delay that is too long.
        assert_eq!(
            config_with_times(3601, 3601, 0, policy),
            Err(ConfigError::ZeroTriggerTime)
        );
        // The bounds themselves are accepted.
        let widest = config_with_times(3600, 3600, 3600, policy)?;
        assert_eq!(
            (
                widest.exit_delay(),
                widest.entry_delay(),
                widest.trigger_time()
            ),
            (3600, 3600, 3600)
        );
        let narrowest = config_with_times(0, 0, 1, policy)?;
        assert_eq!(
            (
                narrowest.exit_delay(),
                narrowest.entry_delay(),
                narrowest.trigger_time()
            ),
            (0, 0, 1)
        );
    }
    assert_eq!(
        ConfigError::ZeroTriggerTime.to_string(),
        "trigger time must be greater than zero"
    );
    assert_eq!(
        ConfigError::DelayTooLong.to_string(),
        "a configured delay is implausibly long"
    );
    Ok(())
}

#[test]
fn a_configuration_is_a_plain_copyable_value() -> TestResult {
    assert_value_type::<PanelConfig>();
    let original = config([true, false, true, false])?;
    let copy = original;
    assert_eq!(original, copy);
    Ok(())
}

#[test]
fn configurations_are_equal_only_for_equal_inputs() -> TestResult {
    for left in all_policies() {
        for right in all_policies() {
            assert_eq!(
                config(left)? == config(right)?,
                left == right,
                "{} and {}",
                mask(left),
                mask(right)
            );
        }
        // The durations take part in the comparison as well.
        assert_ne!(config(left)?, config_with_times(EXIT, ENTRY, 21, left)?);
    }
    Ok(())
}

#[test]
fn residential_default_is_code_to_arm_entry_delays_and_auto_return() -> TestResult {
    let default = PanelConfig::residential_default();
    assert_eq!(
        default,
        config_with_times(60, 30, 240, [true, false, false, false])?
    );
    assert_eq!(
        [
            default.arm_requires_code(),
            default.home_instant(),
            default.night_instant(),
            default.stay_triggered(),
        ],
        [true, false, false, false]
    );
    Ok(())
}

#[test]
fn debug_text_lists_the_durations_and_the_four_policies() -> TestResult {
    for policy in all_policies() {
        let [code, home, night, stay] = policy;
        assert_eq!(
            format!("{:?}", config(policy)?),
            format!(
                "PanelConfig {{ exit_delay: 10, entry_delay: 5, trigger_time: 20, \
                 arm_requires_code: {code}, home_instant: {home}, night_instant: {night}, \
                 stay_triggered: {stay} }}"
            )
        );
    }
    assert_eq!(
        format!("{:?}", PanelConfig::residential_default()),
        "PanelConfig { exit_delay: 60, entry_delay: 30, trigger_time: 240, \
         arm_requires_code: true, home_instant: false, night_instant: false, \
         stay_triggered: false }"
    );
    assert_eq!(
        format!("{:#?}", config([true, false, true, false])?),
        "PanelConfig {\n    exit_delay: 10,\n    entry_delay: 5,\n    trigger_time: 20,\n    \
         arm_requires_code: true,\n    home_instant: false,\n    night_instant: true,\n    \
         stay_triggered: false,\n}"
    );
    Ok(())
}

#[test]
fn a_panel_prints_its_configuration_in_its_debug_text() -> TestResult {
    for policy in all_policies() {
        let rendered = format!("{:?}", new_panel(policy)?);
        let cfg = format!("config: {:?}, code: ", config(policy)?);
        assert!(rendered.contains(&cfg), "{rendered}");
    }
    Ok(())
}
