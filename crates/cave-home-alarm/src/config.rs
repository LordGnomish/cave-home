//! Per-panel timing and policy configuration.
//!
//! The alarm panel's behaviour is shaped by a handful of household-set numbers,
//! mirroring the HA `alarm_control_panel` configuration knobs:
//!
//! - **exit delay** — how long, after an arm command, the household has to
//!   leave before the watch begins (the panel sits in `Arming`).
//! - **entry delay** — how long, after a watched sensor trips, the household
//!   has to disarm before the alarm sounds (the panel sits in `Pending`).
//! - **trigger time** — how long the alarm sounds once triggered before it
//!   settles back to its prior armed state.
//! - **arm-requires-code** — whether arming needs a code (disarming always
//!   does): [`CodeToArm`].
//! - **home/night instant** — whether the home and night modes skip the entry
//!   delay (an instant interior/perimeter zone) and sound immediately:
//!   [`TripResponse`], once for each of the two modes.
//! - **stay triggered** — whether the alarm holds after the trigger time until
//!   someone disarms it, instead of settling back: [`AfterSiren`].
//!
//! Times are whole seconds. The caller supplies elapsed time as integer
//! seconds — this crate deliberately depends on no clock or time crate, so the
//! pure state machine is fully testable and deterministic.

/// Elapsed/duration time in whole seconds. The panel never reads a clock; the
/// caller (an adapter, a test) advances time explicitly.
pub type Seconds = u32;

/// Why a [`PanelConfig`] was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigError {
    /// The trigger time was zero — an alarm that sounds for no time is not an
    /// alarm. Safety: refuse the silent-alarm misconfiguration up front.
    ZeroTriggerTime,
    /// A delay exceeded the sane upper bound (`MAX_DELAY`), which usually means
    /// a units mistake (minutes entered as seconds, etc.).
    DelayTooLong,
}

impl core::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::ZeroTriggerTime => f.write_str("trigger time must be greater than zero"),
            Self::DelayTooLong => f.write_str("a configured delay is implausibly long"),
        }
    }
}

impl std::error::Error for ConfigError {}

/// Whether arming the panel needs a user code.
///
/// Disarming always needs one. This is the HA `alarm_control_panel`
/// `code_arm_required` knob.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CodeToArm {
    /// An arm command is accepted only together with a valid code.
    Required,
    /// The household may arm without a code. A code that is presented anyway
    /// is still checked.
    Optional,
}

impl CodeToArm {
    const fn is_required(self) -> bool {
        matches!(self, Self::Required)
    }
}

/// What a watched sensor trip does while the panel is armed in a given mode.
///
/// A panel has one of these for the home mode and one for the night mode; the
/// away and vacation modes always run the entry delay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TripResponse {
    /// The entry delay runs first (the panel sits in `Pending`), so a
    /// returning household can disarm before the alarm sounds. In the home
    /// mode this is for the perimeter only: interior motion is ignored.
    EntryDelay,
    /// The alarm sounds at once, without the entry delay: the mode is an
    /// instant zone. Interior motion sounds it too, in the home mode as well.
    Instant,
}

impl TripResponse {
    const fn is_instant(self) -> bool {
        matches!(self, Self::Instant)
    }
}

/// What the panel does once the alarm has sounded for the trigger time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AfterSiren {
    /// Return to the armed state the panel was in when the alarm went off.
    /// An alarm raised while disarmed has no such state and stays triggered.
    ReturnToArmed,
    /// Stay in `Triggered` until a human disarms the panel.
    StayTriggered,
}

impl AfterSiren {
    const fn stays_triggered(self) -> bool {
        matches!(self, Self::StayTriggered)
    }
}

/// Validated timing + policy configuration for one alarm panel.
///
/// Construct with [`PanelConfig::new`] (validated) — the fields are private so
/// an out-of-range or silent-alarm configuration can never reach the machine.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PanelConfig {
    exit_delay: Seconds,
    entry_delay: Seconds,
    trigger_time: Seconds,
    code_to_arm: CodeToArm,
    home_trip: TripResponse,
    night_trip: TripResponse,
    after_siren: AfterSiren,
}

// Hand-written to keep the text this type printed while the four policies were
// stored as `bool`s: they appear under the names of their predicates.
impl core::fmt::Debug for PanelConfig {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PanelConfig")
            .field("exit_delay", &self.exit_delay)
            .field("entry_delay", &self.entry_delay)
            .field("trigger_time", &self.trigger_time)
            .field("arm_requires_code", &self.code_to_arm.is_required())
            .field("home_instant", &self.home_trip.is_instant())
            .field("night_instant", &self.night_trip.is_instant())
            .field("stay_triggered", &self.after_siren.stays_triggered())
            .finish()
    }
}

impl PanelConfig {
    /// The longest delay we accept for any single phase. One hour is already
    /// far beyond any real exit/entry/siren window; longer is a units error.
    pub const MAX_DELAY: Seconds = 3600;

    /// Validate and construct a panel configuration.
    ///
    /// The three durations are whole seconds. `home_trip` and `night_trip` say
    /// what a sensor trip does while armed in the home and in the night mode.
    ///
    /// # Errors
    /// Returns [`ConfigError::ZeroTriggerTime`] if `trigger_time` is zero (a
    /// safety guard against a silent alarm) and [`ConfigError::DelayTooLong`]
    /// if any of the three durations exceeds [`PanelConfig::MAX_DELAY`].
    pub const fn new(
        exit_delay: Seconds,
        entry_delay: Seconds,
        trigger_time: Seconds,
        code_to_arm: CodeToArm,
        home_trip: TripResponse,
        night_trip: TripResponse,
        after_siren: AfterSiren,
    ) -> Result<Self, ConfigError> {
        if trigger_time == 0 {
            return Err(ConfigError::ZeroTriggerTime);
        }
        if exit_delay > Self::MAX_DELAY
            || entry_delay > Self::MAX_DELAY
            || trigger_time > Self::MAX_DELAY
        {
            return Err(ConfigError::DelayTooLong);
        }
        Ok(Self {
            exit_delay,
            entry_delay,
            trigger_time,
            code_to_arm,
            home_trip,
            night_trip,
            after_siren,
        })
    }

    /// A sensible residential default: 60 s to leave, 30 s to disarm on return,
    /// 4-minute siren, code required to arm and disarm, home/night modes use
    /// the entry delay (not instant), and the alarm auto-clears to its armed
    /// state after the siren time.
    #[must_use]
    pub fn residential_default() -> Self {
        // These literals are all within range and trigger_time != 0, so this
        // construction cannot fail; fall back to the strictest config if the
        // invariant is ever broken, so the panel still works.
        Self::new(
            60,
            30,
            240,
            CodeToArm::Required,
            TripResponse::EntryDelay,
            TripResponse::EntryDelay,
            AfterSiren::ReturnToArmed,
        )
        .unwrap_or(Self {
            exit_delay: 0,
            entry_delay: 0,
            trigger_time: 1,
            code_to_arm: CodeToArm::Required,
            home_trip: TripResponse::Instant,
            night_trip: TripResponse::Instant,
            after_siren: AfterSiren::StayTriggered,
        })
    }

    #[must_use]
    pub const fn exit_delay(&self) -> Seconds {
        self.exit_delay
    }

    #[must_use]
    pub const fn entry_delay(&self) -> Seconds {
        self.entry_delay
    }

    #[must_use]
    pub const fn trigger_time(&self) -> Seconds {
        self.trigger_time
    }

    /// Whether arming needs a code.
    #[must_use]
    pub const fn code_to_arm(&self) -> CodeToArm {
        self.code_to_arm
    }

    /// What a sensor trip does while armed in the home mode.
    #[must_use]
    pub const fn home_trip(&self) -> TripResponse {
        self.home_trip
    }

    /// What a sensor trip does while armed in the night mode.
    #[must_use]
    pub const fn night_trip(&self) -> TripResponse {
        self.night_trip
    }

    /// What the panel does once the alarm has sounded for the trigger time.
    #[must_use]
    pub const fn after_siren(&self) -> AfterSiren {
        self.after_siren
    }

    #[must_use]
    pub const fn arm_requires_code(&self) -> bool {
        self.code_to_arm.is_required()
    }

    /// Whether a sensor trip while in the given armed state should sound the
    /// alarm immediately (instant zone) rather than running the entry delay.
    #[must_use]
    pub const fn is_instant_for(&self, instant_home: bool, instant_night: bool) -> bool {
        (instant_home && self.home_instant()) || (instant_night && self.night_instant())
    }

    #[must_use]
    pub const fn home_instant(&self) -> bool {
        self.home_trip.is_instant()
    }

    #[must_use]
    pub const fn night_instant(&self) -> bool {
        self.night_trip.is_instant()
    }

    #[must_use]
    pub const fn stay_triggered(&self) -> bool {
        self.after_siren.stays_triggered()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn rejects_zero_trigger_time() {
        assert_eq!(
            PanelConfig::new(
                60,
                30,
                0,
                CodeToArm::Required,
                TripResponse::EntryDelay,
                TripResponse::EntryDelay,
                AfterSiren::ReturnToArmed
            ),
            Err(ConfigError::ZeroTriggerTime)
        );
    }

    #[test]
    fn rejects_implausibly_long_delay() {
        assert_eq!(
            PanelConfig::new(
                PanelConfig::MAX_DELAY + 1,
                30,
                240,
                CodeToArm::Required,
                TripResponse::EntryDelay,
                TripResponse::EntryDelay,
                AfterSiren::ReturnToArmed
            ),
            Err(ConfigError::DelayTooLong)
        );
        assert_eq!(
            PanelConfig::new(
                60,
                PanelConfig::MAX_DELAY + 1,
                240,
                CodeToArm::Required,
                TripResponse::EntryDelay,
                TripResponse::EntryDelay,
                AfterSiren::ReturnToArmed
            ),
            Err(ConfigError::DelayTooLong)
        );
        assert_eq!(
            PanelConfig::new(
                60,
                30,
                PanelConfig::MAX_DELAY + 1,
                CodeToArm::Required,
                TripResponse::EntryDelay,
                TripResponse::EntryDelay,
                AfterSiren::ReturnToArmed
            ),
            Err(ConfigError::DelayTooLong)
        );
    }

    #[test]
    fn accepts_zero_exit_and_entry_delay() -> TestResult {
        // A 0-second exit/entry delay (arm/trip is instant) is legitimate.
        let cfg = PanelConfig::new(
            0,
            0,
            240,
            CodeToArm::Optional,
            TripResponse::EntryDelay,
            TripResponse::EntryDelay,
            AfterSiren::ReturnToArmed,
        )?;
        assert_eq!(cfg.exit_delay(), 0);
        assert_eq!(cfg.entry_delay(), 0);
        Ok(())
    }

    #[test]
    fn residential_default_is_sane() {
        let cfg = PanelConfig::residential_default();
        assert_eq!(cfg.exit_delay(), 60);
        assert_eq!(cfg.entry_delay(), 30);
        assert_eq!(cfg.trigger_time(), 240);
        assert!(cfg.arm_requires_code());
        assert!(!cfg.stay_triggered());
    }

    #[test]
    fn instant_zone_predicate() -> TestResult {
        let cfg = PanelConfig::new(
            60,
            30,
            240,
            CodeToArm::Required,
            TripResponse::Instant,
            TripResponse::EntryDelay,
            AfterSiren::ReturnToArmed,
        )?;
        assert!(
            cfg.is_instant_for(true, false),
            "home instant zone fires instantly"
        );
        assert!(
            !cfg.is_instant_for(false, true),
            "night instant disabled here"
        );
        assert!(!cfg.is_instant_for(false, false));
        Ok(())
    }

    #[test]
    fn policies_read_back_as_given_and_agree_with_their_predicates() -> TestResult {
        for code_to_arm in [CodeToArm::Required, CodeToArm::Optional] {
            for home_trip in [TripResponse::EntryDelay, TripResponse::Instant] {
                for night_trip in [TripResponse::EntryDelay, TripResponse::Instant] {
                    for after_siren in [AfterSiren::ReturnToArmed, AfterSiren::StayTriggered] {
                        let cfg = PanelConfig::new(
                            60,
                            30,
                            240,
                            code_to_arm,
                            home_trip,
                            night_trip,
                            after_siren,
                        )?;
                        assert_eq!(cfg.code_to_arm(), code_to_arm);
                        assert_eq!(cfg.home_trip(), home_trip);
                        assert_eq!(cfg.night_trip(), night_trip);
                        assert_eq!(cfg.after_siren(), after_siren);
                        assert_eq!(cfg.arm_requires_code(), code_to_arm == CodeToArm::Required);
                        assert_eq!(cfg.home_instant(), home_trip == TripResponse::Instant);
                        assert_eq!(cfg.night_instant(), night_trip == TripResponse::Instant);
                        assert_eq!(
                            cfg.stay_triggered(),
                            after_siren == AfterSiren::StayTriggered
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn residential_default_policies() {
        let cfg = PanelConfig::residential_default();
        assert_eq!(cfg.code_to_arm(), CodeToArm::Required);
        assert_eq!(cfg.home_trip(), TripResponse::EntryDelay);
        assert_eq!(cfg.night_trip(), TripResponse::EntryDelay);
        assert_eq!(cfg.after_siren(), AfterSiren::ReturnToArmed);
    }
}
