// SPDX-License-Identifier: Apache-2.0
//! Who has moved the bolt.
//!
//! A lock tells of an action when it is about to do it, and of its state apart
//! from that. A key, or a hand at the knob, moves the bolt without any action.
//! So an action counts only for the changes that come of it, and nothing is said
//! about who was at the door last week when somebody else is now: whoever is
//! named has done what the state shows.

use super::codes::{Action, Kind};
use std::time::{Duration, Instant};

/// How long after an action a change of the state can come of it. The longest
/// one is lock 'n' go, which waits between unlocking and locking for as long as
/// the household has set.
const ALIVE: Duration = Duration::from_secs(120);

/// How long after a change of the state the action behind it can still be told.
/// The two are sent in different ways, and either can be there first.
const LATE: Duration = Duration::from_secs(5);

/// How somebody has asked a device for something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// With the app of Nuki, on their page, or through a bridge.
    App,
    /// By itself, because the phone of somebody came home.
    AutoUnlock,
    /// With a code at the keypad.
    Keypad,
    /// With a finger at the keypad.
    Fingerprint,
    /// With the button on the keypad for whoever leaves.
    KeypadButton,
    Fob,
    /// The button of the lock.
    Button,
    /// By itself, after some time.
    AutoLock,
    /// By itself, at a time somebody has set in the app.
    Schedule,
    /// Through Apple Home, or something else that speaks Matter.
    Matter,
    /// This home.
    Home,
    /// Another program that is connected to the home as devices are.
    Program,
}

impl Way {
    /// Its name in the attribute `last_action_by`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::AutoUnlock => "auto_unlock",
            Self::Keypad => "keypad",
            Self::Fingerprint => "fingerprint",
            Self::KeypadButton => "keypad_button",
            Self::Fob => "fob",
            Self::Button => "button",
            Self::AutoLock => "auto_lock",
            Self::Schedule => "schedule",
            Self::Matter => "matter",
            Self::Home => "home",
            Self::Program => "program",
        }
    }
}

/// An action a device is about to do, and who wants it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deed {
    pub action: Action,
    pub way: Way,
    /// The number the lock has for the person or the phone.
    pub person: Option<u32>,
    /// The number the lock has for the code at the keypad.
    pub code: Option<u32>,
}

impl Deed {
    /// What the home itself has asked for.
    pub const fn of_the_home(action: Action) -> Self {
        Self {
            action,
            way: Way::Home,
            person: None,
            code: None,
        }
    }

    /// The five numbers of a `lockActionEvent`. `None` for something nobody
    /// understands, and for a button that does nothing.
    pub fn from_event(kind: Kind, text: &str) -> Option<Self> {
        let mut numbers = text.split(',').map(|number| number.trim().parse::<u32>());
        let mut next = || numbers.next()?.ok();
        let (action, trigger, person, code, more) = (next()?, next()?, next()?, next()?, next()?);
        if numbers.next().is_some() {
            return None;
        }
        let person = Some(person).filter(|person| *person != 0);
        let code = Some(code).filter(|code| *code != 0);
        let way = match trigger {
            // A code at the keypad has a number, and a finger is told by the
            // last one. The numbers 0 and 1 without a code are from the app.
            0 => match (code, more) {
                (_, 2) => Way::Fingerprint,
                (Some(_), 0) => Way::KeypadButton,
                (Some(_), _) => Way::Keypad,
                (None, 1) => Way::AutoUnlock,
                (None, _) => Way::App,
            },
            2 => Way::Button,
            // The table of the documentation has only the time for this one,
            // and its example of a fob has it as well. A fob belongs to
            // somebody.
            3 if person.is_some() => Way::Fob,
            3 => Way::Schedule,
            6 => Way::AutoLock,
            171 => Way::Matter,
            // It cannot be told from here whether that is this home.
            172 => Way::Program,
            _ => return None,
        };
        Some(Self {
            action: Action::from_code(kind, u8::try_from(action).ok()?)?,
            way,
            person,
            code,
        })
    }

    /// It, as something that this home has asked for if `is_ours`. All programs
    /// that are connected to the lock have one number.
    #[must_use]
    pub fn or_ours(mut self, is_ours: bool) -> Self {
        if is_ours && self.way == Way::Program {
            self.way = Way::Home;
        }
        self
    }

    /// Whether a device can be in the state `code` because of it.
    const fn leads_to(&self, code: u8) -> bool {
        match self.action {
            Action::Unlock => matches!(code, 2 | 3 | 254),
            Action::Lock | Action::FullLock => matches!(code, 1 | 4 | 254),
            // The latch goes back by itself, and then the door is unlocked.
            Action::Unlatch => matches!(code, 2 | 3 | 5 | 7 | 254),
            Action::LockNGo => matches!(code, 1 | 2 | 3 | 4 | 6 | 254),
            Action::LockNGoUnlatch => matches!(code, 1..=7 | 254),
            Action::RingToOpen | Action::Continuous => code == 3,
            Action::RingToOpenOff | Action::ContinuousOff => code == 1,
        }
    }

    /// Whether nothing comes after the state `code`.
    const fn ends_with(&self, code: u8) -> bool {
        match self.action {
            Action::Unlock | Action::RingToOpen | Action::Continuous => code == 3,
            Action::Lock
            | Action::FullLock
            | Action::LockNGo
            | Action::LockNGoUnlatch
            | Action::RingToOpenOff
            | Action::ContinuousOff => code == 1,
            Action::Unlatch => false,
        }
    }
}

/// The states of a device, and who is behind the present one.
#[derive(Debug, Default)]
pub struct Story {
    /// The state as it was told last, and when it has come to that. Nobody
    /// knows when for the first one.
    state: Option<(u8, Option<Instant>)>,
    behind: Option<Deed>,
    /// An action that something may still come of, and when it was told.
    alive: Option<(Deed, Instant)>,
}

impl Story {
    /// Who is behind the present state, if that is known.
    pub const fn behind(&self) -> Option<Deed> {
        self.behind
    }

    /// The device is in the state `code` now.
    pub fn is_in(&mut self, code: u8, now: Instant) {
        let Some((before, _)) = self.state else {
            // How it was found says nothing about how it has come to that.
            self.state = Some((code, None));
            return;
        };
        if before == code {
            return;
        }
        self.state = Some((code, Some(now)));
        let alive = self.alive.take().filter(|(deed, since)| {
            now.saturating_duration_since(*since) <= ALIVE && deed.leads_to(code)
        });
        self.behind = alive.map(|(deed, _)| deed);
        self.alive = alive.filter(|(deed, _)| !deed.ends_with(code));
    }

    /// The device is about to do something, or has just begun with it.
    pub fn hears_of(&mut self, deed: Deed, now: Instant) {
        self.alive = Some((deed, now));
        let Some((code, Some(since))) = self.state else {
            return;
        };
        let is_fresh = now.saturating_duration_since(since) <= LATE;
        if is_fresh && self.behind.is_none() && deed.leads_to(code) {
            self.behind = Some(deed);
            self.alive = self.alive.filter(|(deed, _)| !deed.ends_with(code));
        }
    }

    /// Nobody knows any more how it is, nor what happens meanwhile.
    pub fn is_lost(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    fn deed(text: &str) -> Option<Deed> {
        Deed::from_event(Kind::Lock, text)
    }

    /// A lock that was found locked.
    fn locked(now: Instant) -> Story {
        let mut story = Story::default();
        story.is_in(1, now);
        story
    }

    fn way(story: &Story) -> Option<Way> {
        story.behind().map(|deed| deed.way)
    }

    #[test]
    fn an_event_says_who_and_how() {
        for (text, action, way, person, code) in [
            (
                "3,0,40001,7001,1",
                Action::Unlatch,
                Way::Keypad,
                Some(40_001),
                Some(7001),
            ),
            (
                "2,0,40001,7001,0",
                Action::Lock,
                Way::KeypadButton,
                Some(40_001),
                Some(7001),
            ),
            (
                "1,0,40001,7002,2",
                Action::Unlock,
                Way::Fingerprint,
                Some(40_001),
                Some(7002),
            ),
            (
                "1,0,40002,0,1",
                Action::Unlock,
                Way::AutoUnlock,
                Some(40_002),
                None,
            ),
            (
                "1,0,40002,0,0",
                Action::Unlock,
                Way::App,
                Some(40_002),
                None,
            ),
            ("4,2,0,0,0", Action::LockNGo, Way::Button, None, None),
            (
                "3,3,40003,0,3",
                Action::Unlatch,
                Way::Fob,
                Some(40_003),
                None,
            ),
            ("2,3,0,0,0", Action::Lock, Way::Schedule, None, None),
            ("2,6,0,0,0", Action::Lock, Way::AutoLock, None, None),
            ("6,171,0,0,0", Action::FullLock, Way::Matter, None, None),
            ("1,172,0,0,0", Action::Unlock, Way::Program, None, None),
        ] {
            let expected = Deed {
                action,
                way,
                person,
                code,
            };
            assert_eq!(deed(text), Some(expected), "{text}");
        }
    }

    #[test]
    fn an_event_that_nobody_understands_is_none() {
        for text in [
            "",
            "1",
            "1,0,0,0",
            "1,0,0,0,0,0",
            "a,0,0,0,0",
            "1,0,-1,0,0",
            "1,99,0,0,0",
            // A button and a fob that do nothing.
            "90,2,0,0,2",
            "80,3,40003,0,1",
            // 257 is 1 in a byte.
            "257,0,0,0,0",
        ] {
            assert_eq!(deed(text), None, "{text}");
        }
    }

    #[test]
    fn whoever_unlocks_is_named_until_something_else_moves_the_bolt() {
        let now = Instant::now();
        let mut story = locked(now);
        assert_eq!(way(&story), None, "it was found like that");
        story.hears_of(Deed::of_the_home(Action::Unlock), now);
        assert_eq!(way(&story), None, "nothing has moved yet");
        for code in [2, 3, 3] {
            story.is_in(code, now + SECOND);
            assert_eq!(way(&story), Some(Way::Home), "{code}");
        }
        // Somebody turns the knob, and no action is told. A second later the
        // knob is turned back.
        for code in [1, 3] {
            story.is_in(code, now + 2 * SECOND);
            assert_eq!(way(&story), None, "{code}");
        }
    }

    #[test]
    fn lock_n_go_is_one_action_until_the_door_is_locked() {
        let now = Instant::now();
        let mut story = locked(now);
        story.hears_of(Deed::of_the_home(Action::LockNGo), now);
        for code in [2, 6, 4, 1] {
            story.is_in(code, now + SECOND);
            assert_eq!(way(&story), Some(Way::Home), "{code}");
        }
        story.is_in(3, now + 2 * SECOND);
        assert_eq!(way(&story), None);
    }

    #[test]
    fn an_action_may_be_told_after_the_state() {
        let now = Instant::now();
        for (wait, expected) in [(SECOND, Some(Way::Home)), (6 * SECOND, None)] {
            let mut story = locked(now);
            story.is_in(2, now);
            story.hears_of(Deed::of_the_home(Action::Unlock), now + wait);
            assert_eq!(way(&story), expected, "{wait:?}");
        }
        // The rest of it is of the same one.
        let mut story = locked(now);
        story.is_in(2, now);
        story.hears_of(Deed::of_the_home(Action::Unlock), now);
        story.is_in(3, now + SECOND);
        assert_eq!(way(&story), Some(Way::Home));
        // It is no reason for a state it does not lead to.
        let mut story = locked(now);
        story.is_in(3, now);
        story.hears_of(Deed::of_the_home(Action::Lock), now);
        assert_eq!(way(&story), None);
        story.is_in(4, now + SECOND);
        assert_eq!(way(&story), Some(Way::Home));
    }

    #[test]
    fn an_action_that_nothing_came_of_is_forgotten() {
        let now = Instant::now();
        let mut story = locked(now);
        story.hears_of(Deed::of_the_home(Action::Unlock), now);
        story.is_in(3, now + ALIVE + SECOND);
        assert_eq!(way(&story), None);

        let mut story = locked(now);
        story.hears_of(Deed::of_the_home(Action::Unlock), now);
        story.is_lost();
        story.is_in(1, now);
        story.is_in(3, now);
        assert_eq!(way(&story), None);
    }

    #[test]
    fn a_jam_is_of_whoever_wanted_to_lock() {
        let now = Instant::now();
        let mut story = locked(now);
        story.is_in(3, now);
        story.hears_of(Deed::of_the_home(Action::Lock), now);
        story.is_in(4, now + SECOND);
        story.is_in(254, now + SECOND);
        assert_eq!(way(&story), Some(Way::Home));
    }

    #[test]
    fn an_action_leads_to_what_it_is_for() {
        let states: Vec<u8> = (0..=u8::MAX).collect();
        let leads_to = |action| -> Vec<u8> {
            let deed = Deed::of_the_home(action);
            let states = states.iter().copied();
            states.filter(|code| deed.leads_to(*code)).collect()
        };
        for (action, expected) in [
            (Action::Unlock, &[2, 3, 254][..]),
            (Action::Lock, &[1, 4, 254]),
            (Action::FullLock, &[1, 4, 254]),
            (Action::Unlatch, &[2, 3, 5, 7, 254]),
            (Action::LockNGo, &[1, 2, 3, 4, 6, 254]),
            (Action::LockNGoUnlatch, &[1, 2, 3, 4, 5, 6, 7, 254]),
            (Action::RingToOpen, &[3]),
            (Action::RingToOpenOff, &[1]),
            (Action::Continuous, &[3]),
            (Action::ContinuousOff, &[1]),
        ] {
            assert_eq!(leads_to(action), expected, "{action:?}");
        }
    }
}
