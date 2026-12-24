// SPDX-License-Identifier: Apache-2.0
//! Security 0, class 0x98.
//!
//! Whoever wants to say something asks the other one for a number that is used
//! once. That costs three messages for each, so only devices have it that need
//! it and know nothing newer.

use std::fmt;
use std::time::{Duration, Instant};

use super::cipher::{Block, block, chained, feedback, is_same};
use super::key::Key;
use super::{NoChance, Way, chance};

/// The class and its commands.
pub const SECURITY_0: u8 = 0x98;
pub const NONCE_GET: u8 = 0x40;
pub const NONCE_REPORT: u8 = 0x80;
pub const MESSAGE: u8 = 0x81;
/// A message, and the wish for a number for the next one.
pub const MESSAGE_AND_GET: u8 = 0xC1;

/// Half of what encrypts a message: each of the two gives one.
pub type Half = [u8; 8];

/// How long a number is good for that the home has given.
const GOOD_FOR: Duration = Duration::from_secs(5);

/// The two parts of the key.
#[derive(Clone)]
pub struct Cloak {
    check: Block,
    hide: Block,
}

impl fmt::Debug for Cloak {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Cloak(…)")
    }
}

impl From<&Key> for Cloak {
    fn from(key: &Key) -> Self {
        Self {
            check: block(&key.0, [0x55; 16]),
            hide: block(&key.0, [0xAA; 16]),
        }
    }
}

/// What was in a message.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Part {
    /// In which half of which command this belongs; `None` for a whole one.
    half: Option<(u8, bool)>,
    octets: Vec<u8>,
}

impl Cloak {
    /// With the key that every device has before it gets that of its network.
    #[must_use]
    pub fn before_a_key() -> Self {
        Self::from(&Key([0; 16]))
    }

    /// The check value over a message.
    fn check(&self, header: u8, way: Way, start: Block, hidden: &[u8]) -> Half {
        let mut covered = start.to_vec();
        let length = u8::try_from(hidden.len()).unwrap_or(u8::MAX);
        covered.extend([header, way.from, way.to, length]);
        covered.extend(hidden);
        let mut check = [0; 8];
        check.copy_from_slice(&chained(&self.check, &covered)[..8]);
        check
    }

    /// Encrypt a command with the number the other one has given.
    ///
    /// # Errors
    /// The computer has no random numbers.
    pub fn seal(&self, way: Way, theirs: Half, plain: &[u8]) -> Result<Vec<u8>, NoChance> {
        Ok(self.seal_from(way, chance()?, theirs, plain))
    }

    /// The same with the number of the sender.
    fn seal_from(&self, way: Way, own: Half, theirs: Half, plain: &[u8]) -> Vec<u8> {
        let start = start(own, theirs);
        // The octet in front says that this is the whole command.
        let hidden = feedback(&self.hide, start, &[&[0], plain].concat());
        let check = self.check(MESSAGE, way, start, &hidden);
        let mut command = vec![SECURITY_0, MESSAGE];
        command.extend(own);
        command.extend(hidden);
        command.push(theirs[0]);
        command.extend(check);
        command
    }

    /// Read a message for which the home has given `ours`.
    #[must_use]
    pub fn open(&self, way: Way, ours: Half, command: &[u8]) -> Option<Part> {
        const IS_HALF: u8 = 0x10;
        const IS_SECOND: u8 = 0x20;
        let [SECURITY_0, MESSAGE | MESSAGE_AND_GET, rest @ ..] = command else {
            return None;
        };
        let (own, rest) = rest.split_first_chunk()?;
        let (rest, check) = rest.split_last_chunk::<8>()?;
        let (_, hidden) = rest.split_last()?;
        let start = start(*own, ours);
        // The original covers the first name of the command in every case.
        let is_right = [MESSAGE, command[1]]
            .iter()
            .any(|header| is_same(&self.check(*header, way, start, hidden), check));
        if !is_right {
            return None;
        }
        let mut octets = feedback(&self.hide, start, hidden);
        if octets.is_empty() {
            return None;
        }
        let about = octets.remove(0);
        Some(Part {
            half: (about & IS_HALF != 0).then_some((about & 0x0F, about & IS_SECOND != 0)),
            octets,
        })
    }
}

fn start(sender: Half, receiver: Half) -> Block {
    let mut start = [0; 16];
    start[..8].copy_from_slice(&sender);
    start[8..].copy_from_slice(&receiver);
    start
}

/// The number that a device gives for a message.
#[must_use]
pub fn reported(command: &[u8]) -> Option<Half> {
    match command {
        [SECURITY_0, NONCE_REPORT, half @ ..] => half.try_into().ok(),
        _ => None,
    }
}

/// The numbers that the home has given, and the halves of commands it waits
/// for the rest of.
#[derive(Default)]
pub struct Given {
    numbers: Vec<(u8, Half, Instant)>,
    halves: Vec<(u8, u8, Vec<u8>)>,
}

impl fmt::Debug for Given {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Given(…)")
    }
}

impl Given {
    /// A number for the next message of a device, as a command.
    ///
    /// # Errors
    /// The computer has no random numbers.
    pub fn number(&mut self, node: u8, now: Instant) -> Result<Vec<u8>, NoChance> {
        /// How many a home has given at a time, at most.
        const MOST: usize = 128;
        self.numbers.retain(|(.., at)| now < *at + GOOD_FOR);
        if self.numbers.len() >= MOST {
            self.numbers.remove(0);
        }
        // A message names it by its first octet alone.
        let mut half: Half = chance()?;
        while self.numbers.iter().any(|(_, given, _)| given[0] == half[0]) {
            half[0] = half[0].wrapping_add(1);
        }
        self.numbers.push((node, half, now));
        let mut command = vec![SECURITY_0, NONCE_REPORT];
        command.extend(half);
        Ok(command)
    }

    /// Read a message of a device, and give the command once it is whole. Each
    /// number is good for one message.
    pub fn read(
        &mut self,
        cloak: &Cloak,
        way: Way,
        command: &[u8],
        now: Instant,
    ) -> Option<Vec<u8>> {
        let name = *command.get(command.len().checked_sub(9)?)?;
        let is_it = |(node, half, at): &(u8, Half, Instant)| {
            *node == way.from && half[0] == name && now < *at + GOOD_FOR
        };
        let (_, ours, _) = *self.numbers.iter().find(|given| is_it(given))?;
        let part = cloak.open(way, ours, command)?;
        self.numbers.retain(|(node, ..)| *node != way.from);
        let Some((number, is_second)) = part.half else {
            return Some(part.octets);
        };
        let first = self
            .halves
            .iter()
            .position(|(node, ..)| *node == way.from)
            .map(|place| self.halves.swap_remove(place));
        if is_second {
            let (_, _, mut whole) = first.filter(|(_, first, _)| *first == number)?;
            whole.extend(part.octets);
            Some(whole)
        } else {
            self.halves.push((way.from, number, part.octets));
            None
        }
    }

    /// Forget what was for a device.
    pub fn forget(&mut self, node: u8) {
        self.numbers.retain(|(its, ..)| *its != node);
        self.halves.retain(|(its, ..)| *its != node);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Recorded, TestError, TestResult};
    use super::*;

    const HOME_ID: u32 = 0xC0FF_EE01;
    const THERE: Way = Way {
        home_id: HOME_ID,
        from: 1,
        to: 5,
    };
    const BACK: Way = Way {
        home_id: HOME_ID,
        from: 5,
        to: 1,
    };

    fn cloak() -> Result<Cloak, TestError> {
        Ok(Cloak::from(&Key(Recorded::read()?.key.array()?)))
    }

    #[test]
    fn it_is_encrypted_as_by_the_original() -> TestResult {
        let cloak = cloak()?;
        let messages = Recorded::read()?.zero;
        assert_eq!(messages.len(), 2);
        for recorded in messages {
            let ours = recorded.nonce.array()?;
            let sealed = recorded.message.sealed.0;
            let way = if recorded.message.from == 1 {
                THERE
            } else {
                BACK
            };
            let plain = recorded.message.plain.0;
            let part = cloak.open(way, ours, &sealed).ok_or("not read")?;
            assert_eq!((part.half, &part.octets), (None, &plain));
            let own = sealed[2..10].try_into()?;
            assert_eq!(cloak.seal_from(way, own, ours, &plain), sealed);

            for (way, ours) in [
                (Way { from: 9, ..way }, ours),
                (Way { to: 9, ..way }, ours),
                (way, [0; 8]),
            ] {
                assert_eq!(cloak.open(way, ours, &sealed), None);
            }
            for place in 2..sealed.len() {
                // The name of the number is not covered; the number is.
                let mut other = sealed.clone();
                other[place] ^= 1;
                let is_name = place == sealed.len() - 9;
                assert_eq!(cloak.open(way, ours, &other).is_some(), is_name, "{place}");
                assert_eq!(cloak.open(way, ours, &sealed[..place]), None);
            }
        }
        assert!(cloak.open(BACK, [0; 8], &[0x98, 0x40]).is_none());
        Ok(())
    }

    /// What a device sends that has got `number`.
    fn answer(number: &[u8], about: u8, plain: &[u8]) -> Result<Vec<u8>, TestError> {
        answer_from(BACK, number, about, plain)
    }

    fn answer_from(way: Way, number: &[u8], about: u8, plain: &[u8]) -> Result<Vec<u8>, TestError> {
        let cloak = cloak()?;
        let theirs = reported(number).ok_or("no number")?;
        let start = start([3; 8], theirs);
        let hidden = feedback(&cloak.hide, start, &[&[about], plain].concat());
        let check = cloak.check(MESSAGE_AND_GET, way, start, &hidden);
        Ok([
            &[SECURITY_0, MESSAGE_AND_GET][..],
            &[3; 8],
            &hidden,
            &theirs[..1],
            &check,
        ]
        .concat())
    }

    #[test]
    fn a_number_is_good_for_one_message_and_five_seconds() -> TestResult {
        let cloak = cloak()?;
        let mut given = Given::default();
        let now = Instant::now();
        let number = given.number(5, now)?;
        let message = answer(&number, 0, b"on")?;
        let foreign = Way { from: 6, ..BACK };
        assert_eq!(given.read(&cloak, foreign, &message, now), None);
        let other = answer_from(foreign, &number, 0, b"on")?;
        assert_eq!(given.read(&cloak, foreign, &other, now), None);
        assert_eq!(
            given.read(&cloak, BACK, &message, now),
            Some(b"on".to_vec())
        );
        assert_eq!(given.read(&cloak, BACK, &message, now), None);

        for (seconds, is_read) in [(4, true), (5, false)] {
            let message = answer(&given.number(5, now)?, 0, b"on")?;
            let later = now + Duration::from_secs(seconds);
            let read = given.read(&cloak, BACK, &message, later);
            assert_eq!(read.is_some(), is_read, "{seconds}");
        }
        let message = answer(&given.number(5, now)?, 0, b"on")?;
        given.forget(5);
        assert_eq!(given.read(&cloak, BACK, &message, now), None);
        assert_eq!(given.read(&cloak, BACK, &[0x98, 0x81], now), None);
        Ok(())
    }

    /// The first octet names a number, so that of no two may be the same.
    #[test]
    fn no_two_numbers_have_the_same_name() -> TestResult {
        let mut given = Given::default();
        let now = Instant::now();
        for _ in 0..300 {
            given.number(5, now)?;
        }
        let mut names: Vec<_> = given.numbers.iter().map(|(_, half, _)| half[0]).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 128);
        Ok(())
    }

    #[test]
    fn a_long_command_comes_in_two_halves() -> TestResult {
        let cloak = cloak()?;
        let now = Instant::now();
        // The halves with their numbers, and what the home understands.
        for (halves, expected) in [
            (vec![(0x13, "lo"), (0x33, "ng")], Some("long")),
            (vec![(0x13, "lo"), (0x34, "ng")], None),
            (vec![(0x33, "ng")], None),
            (vec![(0x12, "xx"), (0x13, "lo"), (0x33, "ng")], Some("long")),
            (vec![(0x13, "lo"), (0x33, "ng"), (0x33, "ng")], None),
        ] {
            let mut given = Given::default();
            let mut read = None;
            for (about, plain) in &halves {
                let message = answer(&given.number(5, now)?, *about, plain.as_bytes())?;
                read = given.read(&cloak, BACK, &message, now);
            }
            let expected = expected.map(|text| text.as_bytes().to_vec());
            assert_eq!(read, expected, "{halves:?}");
        }
        Ok(())
    }

    #[test]
    fn nothing_of_it_is_shown() {
        let shown = format!("{:?} {:?}", Cloak::before_a_key(), Given::default());
        assert_eq!(shown, "Cloak(…) Given(…)");
    }
}
