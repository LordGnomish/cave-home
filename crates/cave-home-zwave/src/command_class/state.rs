// SPDX-License-Identifier: Apache-2.0
//! What switches, dimmers and lamps say of themselves in the same way: a state
//! that may be unknown, how long a change takes, and where it leads.

use crate::wire::Body;

/// The octet for "I do not know" in a state and in a duration.
const UNKNOWN: u8 = 0xFE;
/// The octet for "on", and in a duration for the time the device has of itself.
const ON: u8 = 0xFF;
/// The highest level of a dimmer.
const FULL: u8 = 99;

/// A state a device reports.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State<T> {
    /// This is how it is.
    Is(T),
    /// The device says that it does not know, a blind after a power cut for
    /// example.
    Unknown,
}

impl<T: Copy> State<T> {
    /// The state, if the device knows it.
    pub const fn known(self) -> Option<T> {
        match self {
            Self::Is(state) => Some(state),
            Self::Unknown => None,
        }
    }
}

/// How long a change takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Duration {
    /// 0 to 127 seconds; 0 is at once.
    Seconds(u8),
    /// 1 to 127 minutes.
    Minutes(u8),
    /// As long as the device takes when nobody says anything. Only in orders.
    Default,
    /// The device is not there yet and cannot say how long it takes. Only in
    /// reports.
    Unknown,
}

impl Duration {
    /// The duration in an order.
    pub(super) const fn in_order(octet: u8) -> Self {
        match octet {
            ON => Self::Default,
            _ => Self::counted(octet),
        }
    }

    /// The duration in a report. 0xFF says nothing there.
    pub(super) const fn in_report(octet: u8) -> Option<Self> {
        match octet {
            ON => None,
            UNKNOWN => Some(Self::Unknown),
            _ => Some(Self::counted(octet)),
        }
    }

    const fn counted(octet: u8) -> Self {
        match octet {
            0..=0x7F => Self::Seconds(octet),
            _ => Self::Minutes(octet - 0x7F),
        }
    }

    /// The octet for this duration in an order. What does not fit is the
    /// longest that does, and a duration nobody knows is left to the device.
    pub(super) const fn for_order(self) -> u8 {
        match self {
            Self::Seconds(seconds @ 0..=0x7F) => seconds,
            Self::Seconds(_) => 0x7F,
            Self::Minutes(0) => 0,
            Self::Minutes(minutes @ 1..=0x7F) => minutes + 0x7F,
            Self::Minutes(_) => 0xFE,
            Self::Default | Self::Unknown => ON,
        }
    }

    /// The octet for this duration in a report, where 126 minutes are the
    /// longest.
    pub(super) const fn for_report(self) -> u8 {
        match self {
            Self::Minutes(0x7F..) => 0xFD,
            Self::Default | Self::Unknown => UNKNOWN,
            _ => self.for_order(),
        }
    }
}

/// Where a change leads that a device reports.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Change<T> {
    /// The state at the end. `None`: the device has sent an octet that has no
    /// meaning.
    pub target: Option<State<T>>,
    /// How long it still takes.
    pub duration: Option<Duration>,
}

/// A report: how it is and, from newer devices, where it goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Report<T> {
    /// How it is now. `None`: the device has sent an octet that has no meaning;
    /// what was known before stays.
    pub current: Option<State<T>>,
    /// Where it goes, if the device says that.
    pub change: Option<Change<T>>,
}

impl<T> Report<T> {
    /// A report of a device that says no more than how it is.
    pub const fn now(state: T) -> Self {
        Self {
            current: Some(State::Is(state)),
            change: None,
        }
    }

    fn read(body: &mut Body<'_>, state: fn(u8) -> Option<State<T>>) -> crate::ZwaveResult<Self> {
        let current = state(body.octet()?);
        // One octet more is no change: the two only come together.
        let change = body.octets(2).ok().map(|octets| Change {
            target: state(octets[0]),
            duration: Duration::in_report(octets[1]),
        });
        Ok(Self { current, change })
    }

    fn write(&self, frame: &mut Vec<u8>, octet: fn(&T) -> u8) {
        let state = |state: &Option<State<T>>| match state {
            Some(State::Is(state)) => octet(state),
            Some(State::Unknown) | None => UNKNOWN,
        };
        frame.push(state(&self.current));
        if let Some(change) = &self.change {
            frame.push(state(&change.target));
            frame.push(change.duration.unwrap_or(Duration::Unknown).for_report());
        }
    }
}

impl Report<u8> {
    pub(super) fn read_level(body: &mut Body<'_>) -> crate::ZwaveResult<Self> {
        Self::read(body, |octet| match octet {
            0..=FULL => Some(State::Is(octet)),
            // Old dimmers say "on" when they are fully on.
            ON => Some(State::Is(FULL)),
            UNKNOWN => Some(State::Unknown),
            _ => None,
        })
    }

    pub(super) fn write_level(self, frame: &mut Vec<u8>) {
        self.write(frame, |level| (*level).min(FULL));
    }
}

impl Report<bool> {
    pub(super) fn read_switch(body: &mut Body<'_>) -> crate::ZwaveResult<Self> {
        Self::read(body, |octet| match octet {
            0 => Some(State::Is(false)),
            ON => Some(State::Is(true)),
            UNKNOWN => Some(State::Unknown),
            _ => None,
        })
    }

    pub(super) fn write_switch(self, frame: &mut Vec<u8>) {
        self.write(frame, |on| switch_octet(*on));
    }
}

/// The octet for on or off.
pub(super) const fn switch_octet(on: bool) -> u8 {
    if on { ON } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_duration_has_its_octet() {
        for octet in 0..=0xFF {
            let duration = Duration::in_order(octet);
            assert_eq!(duration.for_order(), octet, "{duration:?}");
        }
        for octet in 0..=0xFE {
            let duration = Duration::in_report(octet);
            assert_eq!(duration.map(Duration::for_report), Some(octet));
        }
        assert_eq!(Duration::in_order(0x7F), Duration::Seconds(127));
        assert_eq!(Duration::in_order(0x80), Duration::Minutes(1));
        assert_eq!(Duration::in_order(0xFE), Duration::Minutes(127));
        assert_eq!(Duration::in_order(0xFF), Duration::Default);
        assert_eq!(Duration::in_report(0xFD), Some(Duration::Minutes(126)));
        assert_eq!(Duration::in_report(0xFE), Some(Duration::Unknown));
        assert_eq!(Duration::in_report(0xFF), None);
    }

    #[test]
    fn a_duration_that_does_not_fit_is_the_longest_one() {
        assert_eq!(Duration::Seconds(128).for_order(), 0x7F);
        assert_eq!(Duration::Minutes(0).for_order(), 0);
        assert_eq!(Duration::Minutes(128).for_order(), 0xFE);
        assert_eq!(Duration::Minutes(127).for_report(), 0xFD);
        assert_eq!(Duration::Default.for_report(), 0xFE);
        assert_eq!(Duration::Unknown.for_order(), 0xFF);
    }
}
