// SPDX-License-Identifier: Apache-2.0
// Source: home-assistant/core homeassistant/components/manual/alarm_control_panel.py
//! What an alarm is, and what becomes of it when somebody arms it, when
//! something is noticed and when time passes.
//!
//! It knows no clock: whoever uses it says how long the home has been running,
//! which nobody can set.

use std::time::Duration;

/// A way to arm it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mode {
    Away,
    Home,
    Night,
    Vacation,
    /// Without some of its sensors.
    Custom,
}

impl Mode {
    pub const ALL: [Self; 5] = [
        Self::Away,
        Self::Home,
        Self::Night,
        Self::Vacation,
        Self::Custom,
    ];

    /// The state of an alarm that is armed like this.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Away => "armed_away",
            Self::Home => "armed_home",
            Self::Night => "armed_night",
            Self::Vacation => "armed_vacation",
            Self::Custom => "armed_custom_bypass",
        }
    }
}

/// What an alarm is for longer: it stays so until somebody does something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rest {
    /// Nobody knows whether it was armed.
    Unknown,
    Disarmed,
    Armed(Mode),
}

impl Rest {
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Disarmed => "disarmed",
            Self::Armed(mode) => mode.word(),
        }
    }

    /// The other way round.
    #[must_use]
    pub fn of(word: &str) -> Option<Self> {
        let armed = Mode::ALL.map(Self::Armed);
        let mut all = [Self::Unknown, Self::Disarmed].into_iter().chain(armed);
        all.find(|rest| rest.word() == word)
    }
}

/// The times of an alarm that is in one of the states it stays in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Times {
    /// How long somebody who comes home has, before it sounds.
    pub delay: Duration,
    /// How long it sounds. With none it does not.
    pub sounding: Duration,
    /// How long somebody who leaves has, until it is armed like this.
    pub arming: Duration,
}

/// All times of an alarm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// For the state that nobody knows.
    pub usual: Times,
    pub disarmed: Times,
    /// In the order of [`Mode::ALL`].
    pub armed: [Times; 5],
    /// Whether it is disarmed after it has sounded, and not as it was before.
    pub disarms: bool,
}

impl Plan {
    #[must_use]
    pub const fn times(&self, rest: Rest) -> Times {
        match rest {
            Rest::Unknown => self.usual,
            Rest::Disarmed => self.disarmed,
            Rest::Armed(mode) => self.armed[mode as usize],
        }
    }
}

/// How an alarm is at the moment. Each `until` is how long the home will have
/// been running then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Rests(Rest),
    /// Somebody is leaving.
    Arming {
        from: Rest,
        to: Mode,
        until: Duration,
    },
    /// Something was noticed, and it will sound unless somebody disarms it.
    Pending {
        from: Rest,
        until: Duration,
    },
    Sounds {
        from: Rest,
        until: Duration,
    },
}

impl Phase {
    /// The state of the alarm in the home (`AlarmControlPanelState`).
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Rests(rest) => rest.word(),
            Self::Arming { .. } => "arming",
            Self::Pending { .. } => "pending",
            Self::Sounds { .. } => "triggered",
        }
    }

    /// What it was before, as long as it does not rest.
    #[must_use]
    pub const fn before(self) -> Option<Rest> {
        match self {
            Self::Rests(_) => None,
            Self::Arming { from, .. } | Self::Pending { from, .. } | Self::Sounds { from, .. } => {
                Some(from)
            }
        }
    }

    /// What it will be when the time is over, if that is known.
    #[must_use]
    pub const fn next(self) -> Option<&'static str> {
        match self {
            Self::Rests(_) | Self::Sounds { .. } => None,
            Self::Arming { to, .. } => Some(to.word()),
            Self::Pending { .. } => Some("triggered"),
        }
    }

    /// When its time is over.
    #[must_use]
    pub const fn until(self) -> Option<Duration> {
        match self {
            Self::Rests(_) => None,
            Self::Arming { until, .. }
            | Self::Pending { until, .. }
            | Self::Sounds { until, .. } => Some(until),
        }
    }
}

/// An alarm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Panel {
    plan: Plan,
    phase: Phase,
}

impl Panel {
    #[must_use]
    pub const fn new(plan: Plan, phase: Phase) -> Self {
        Self { plan, phase }
    }

    #[must_use]
    pub const fn phase(&self) -> Phase {
        self.phase
    }

    /// The home has been running for `now`: go on with what is over.
    pub fn pass(&mut self, now: Duration) {
        while let Some(until) = self.phase.until().filter(|until| *until <= now) {
            self.phase = match self.phase {
                Phase::Rests(_) => return,
                Phase::Arming { to, .. } => Phase::Rests(Rest::Armed(to)),
                Phase::Pending { from, .. } => {
                    // If the computer has slept, nobody has heard it until now.
                    let is_late = now >= until.saturating_add(LATE);
                    let begins = if is_late { now } else { until };
                    self.sound(from, begins)
                }
                Phase::Sounds { from, .. } => Phase::Rests(self.after(from)),
            };
        }
    }

    /// What it is when it has sounded.
    #[must_use]
    pub const fn after(&self, from: Rest) -> Rest {
        if self.plan.disarms {
            Rest::Disarmed
        } else {
            from
        }
    }

    /// Sound from `begins` on.
    #[must_use]
    pub const fn sound(&self, from: Rest, begins: Duration) -> Phase {
        let until = begins.saturating_add(self.plan.times(from).sounding);
        Phase::Sounds { from, until }
    }

    /// Sound as `held` says, unless somebody has done something meanwhile.
    pub fn go_on(&mut self, held: Phase, now: Duration) {
        if matches!(self.phase, Phase::Pending { .. }) {
            self.phase = held;
            self.pass(now);
        }
    }

    pub const fn disarm(&mut self) {
        self.phase = Phase::Rests(Rest::Disarmed);
    }

    /// Whether arming it now would silence it: it sounds, or is about to.
    #[must_use]
    pub const fn is_alarmed(&self) -> bool {
        matches!(self.phase, Phase::Pending { .. } | Phase::Sounds { .. })
    }

    /// Arm it like `to`. One that is armed like this already, or is about to be,
    /// goes on as it is.
    pub fn arm(&mut self, to: Mode, now: Duration) {
        let is_so = match self.phase {
            Phase::Rests(rest) => rest == Rest::Armed(to),
            Phase::Arming { to: before, .. } => before == to,
            Phase::Pending { .. } | Phase::Sounds { .. } => false,
        };
        if is_so {
            return;
        }
        let from = self.rest();
        let until = now.saturating_add(self.plan.times(Rest::Armed(to)).arming);
        self.phase = Phase::Arming { from, to, until };
        self.pass(now);
    }

    /// Something was noticed.
    pub fn trigger(&mut self, now: Duration) {
        // Whoever is leaving finds it armed when it has sounded.
        let from = match self.phase {
            Phase::Arming { to, .. } => Rest::Armed(to),
            _ => self.rest(),
        };
        let is_quiet = |rest| self.plan.times(rest).sounding.is_zero();
        if self.is_alarmed() || is_quiet(self.rest()) || is_quiet(from) {
            return;
        }
        let until = now.saturating_add(self.plan.times(from).delay);
        self.phase = Phase::Pending { from, until };
        self.pass(now);
    }

    /// What it is, or was before something began.
    const fn rest(&self) -> Rest {
        match self.phase {
            Phase::Rests(rest) => rest,
            Phase::Arming { from, .. }
            | Phase::Pending { from, .. }
            | Phase::Sounds { from, .. } => from,
        }
    }
}

/// How late the home can be with something without that being worth a word.
const LATE: Duration = Duration::from_secs(2);

#[cfg(test)]
mod tests {
    use super::*;

    const fn seconds(count: u64) -> Duration {
        Duration::from_secs(count)
    }

    const fn times(delay: u64, sounding: u64, arming: u64) -> Times {
        Times {
            delay: seconds(delay),
            sounding: seconds(sounding),
            arming: seconds(arming),
        }
    }

    const PLAN: Plan = Plan {
        usual: times(30, 120, 60),
        disarmed: times(0, 5, 0),
        armed: [
            times(20, 100, 40),
            times(0, 90, 0),
            times(10, 0, 20),
            times(30, 120, 60),
            times(30, 120, 60),
        ],
        disarms: false,
    };

    fn panel(rest: Rest) -> Panel {
        Panel::new(PLAN, Phase::Rests(rest))
    }

    /// How it is at each of these seconds.
    fn at<const N: usize>(panel: &mut Panel, seconds: [u64; N]) -> [&'static str; N] {
        seconds.map(|second| {
            panel.pass(Duration::from_secs(second));
            panel.phase().word()
        })
    }

    #[test]
    fn somebody_leaves_and_somebody_else_comes() {
        let mut panel = panel(Rest::Disarmed);
        panel.arm(Mode::Away, seconds(0));
        assert_eq!(panel.phase().next(), Some("armed_away"));
        assert_eq!(at(&mut panel, [39, 40]), ["arming", "armed_away"]);
        panel.trigger(seconds(50));
        assert_eq!(panel.phase().next(), Some("triggered"));
        // A second one changes nothing about the time.
        panel.trigger(seconds(60));
        assert_eq!(at(&mut panel, [69, 70]), ["pending", "triggered"]);
        panel.trigger(seconds(100));
        assert_eq!(at(&mut panel, [169, 170]), ["triggered", "armed_away"]);
        panel.trigger(seconds(200));
        panel.disarm();
        assert_eq!(at(&mut panel, [500]), ["disarmed"]);
    }

    #[test]
    fn without_a_time_it_is_so_at_once() {
        let mut panel = panel(Rest::Disarmed);
        panel.arm(Mode::Home, seconds(0));
        assert_eq!(panel.phase().word(), "armed_home");
        panel.trigger(seconds(1));
        assert_eq!(panel.phase().word(), "triggered");
        // This one does not sound.
        panel.disarm();
        panel.arm(Mode::Night, seconds(1));
        assert_eq!(at(&mut panel, [21]), ["armed_night"]);
        panel.trigger(seconds(22));
        assert_eq!(panel.phase().word(), "armed_night");
        // Nor while somebody leaves, who has all of the time.
        panel.disarm();
        panel.arm(Mode::Night, seconds(30));
        panel.trigger(seconds(31));
        assert_eq!(at(&mut panel, [49, 50]), ["arming", "armed_night"]);
    }

    #[test]
    fn it_can_be_disarmed_after_it_has_sounded_and_sound_again() {
        let plan = Plan {
            disarms: true,
            ..PLAN
        };
        let mut panel = Panel::new(plan, Phase::Rests(Rest::Armed(Mode::Away)));
        panel.trigger(seconds(0));
        let states = at(&mut panel, [20, 119, 120]);
        assert_eq!(states, ["triggered", "triggered", "disarmed"]);
        panel.trigger(seconds(130));
        assert_eq!(panel.phase().word(), "triggered");
    }

    /// It was never armed in the first way, and nobody says that it was.
    #[test]
    fn whoever_arms_it_in_another_way_while_leaving_begins_again() {
        let mut panel = panel(Rest::Disarmed);
        panel.arm(Mode::Away, seconds(0));
        panel.arm(Mode::Away, seconds(30));
        assert_eq!(panel.phase().until(), Some(seconds(40)));
        panel.arm(Mode::Vacation, seconds(30));
        assert_eq!(panel.phase().before(), Some(Rest::Disarmed));
        assert_eq!(at(&mut panel, [89, 90]), ["arming", "armed_vacation"]);
    }

    /// Something is noticed while somebody leaves: the times are those of the way
    /// it will be armed.
    #[test]
    fn it_is_armed_after_it_has_sounded_while_somebody_left() {
        let mut panel = panel(Rest::Disarmed);
        panel.arm(Mode::Away, seconds(0));
        panel.trigger(seconds(10));
        assert_eq!(panel.phase().before(), Some(Rest::Armed(Mode::Away)));
        assert_eq!(
            at(&mut panel, [29, 30, 129, 130]),
            ["pending", "triggered", "triggered", "armed_away"]
        );
    }

    /// The computer has slept through all of it.
    #[test]
    fn what_nobody_has_heard_sounds_when_somebody_can() {
        let mut panel = panel(Rest::Armed(Mode::Away));
        panel.trigger(seconds(0));
        assert_eq!(
            at(&mut panel, [1000, 1099, 1100]),
            ["triggered", "triggered", "armed_away"]
        );
    }

    #[test]
    fn one_that_nobody_knows_sounds_as_well() {
        let mut panel = panel(Rest::Unknown);
        panel.trigger(seconds(0));
        assert_eq!(
            at(&mut panel, [29, 30, 150]),
            ["pending", "triggered", "unknown"]
        );
    }

    #[test]
    fn every_word_has_its_state() {
        for mode in Mode::ALL {
            assert_eq!(Rest::of(mode.word()), Some(Rest::Armed(mode)));
            assert_eq!(PLAN.armed[mode as usize], PLAN.times(Rest::Armed(mode)));
        }
        assert_eq!(Rest::of("disarmed"), Some(Rest::Disarmed));
        assert_eq!(Rest::of("arming"), None);
    }
}
