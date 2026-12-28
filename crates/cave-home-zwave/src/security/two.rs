// SPDX-License-Identifier: Apache-2.0
//! Security 2, class 0x9F: how it agrees on a key, and how a message is
//! encrypted.
//!
//! Two devices make the same numbers from a beginning that both have added to,
//! and each message uses up one of them. So nothing can be said twice, and
//! nobody else can go on. If one has lost count, it says so and gives a new
//! beginning.

use std::fmt;
use std::time::{Duration, Instant};

use super::cipher::{Block, Numbers, cmac, seal, unseal};
use super::key::{Class, Key};
use super::label::{Label, Pin};
use super::{NoChance, Way, chance};

/// The class and its commands.
pub const SECURITY_2: u8 = 0x9F;
pub const NONCE_GET: u8 = 0x01;
pub const NONCE_REPORT: u8 = 0x02;
pub const MESSAGE: u8 = 0x03;

/// How many numbers a message may be ahead: as many before it were lost.
const AHEAD: usize = 5;
/// How long a message of the other one may cross with one of the home, so that
/// both have used the same number.
const CROSSING: Duration = Duration::from_millis(500);
/// The check value at the end of a message.
const CHECK: usize = 8;

/// What a message is encrypted with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Level {
    /// The key that two have only while one joins.
    Joining,
    /// That of a class.
    Of(Class),
}

/// The two parts of a key that a single message needs.
#[derive(Clone)]
pub struct Sealing {
    ccm: Block,
    personal: [u8; 32],
}

impl fmt::Debug for Sealing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Sealing(…)")
    }
}

impl Sealing {
    /// Three check values, each over the one before, `mark` and its number.
    fn from_seed(seed: &Block, mark: u8) -> Self {
        let step = |before: &[u8], number: u8| {
            let mut text = before.to_vec();
            text.extend([mark; 15]);
            text.push(number);
            cmac(seed, &text)
        };
        let ccm = step(&[], 1);
        let first = step(&ccm, 2);
        let second = step(&first, 3);
        Self {
            ccm,
            personal: pair(&first, &second),
        }
    }
}

impl From<&Key> for Sealing {
    fn from(key: &Key) -> Self {
        Self::from_seed(&key.0, 0x55)
    }
}

fn pair(first: &Block, second: &Block) -> [u8; 32] {
    let mut both = [0; 32];
    both[..16].copy_from_slice(first);
    both[16..].copy_from_slice(second);
    both
}

/// The home's half of an agreement on a key, for one device and once.
pub struct Offer {
    private: [u8; 32],
}

impl fmt::Debug for Offer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Offer(…)")
    }
}

impl Offer {
    /// A new one.
    ///
    /// # Errors
    /// The computer has no random numbers.
    pub fn new() -> Result<Self, NoChance> {
        chance().map(|private| Self { private })
    }

    /// What the device gets to see of it.
    #[must_use]
    pub fn public(&self) -> [u8; 32] {
        x25519_dalek::x25519(self.private, x25519_dalek::X25519_BASEPOINT_BYTES)
    }

    /// The key that both can work out now, and nobody else; `None` if the device
    /// has sent something that is no public key.
    #[must_use]
    pub fn agree(self, device: &[u8; 32]) -> Option<Sealing> {
        let shared = x25519_dalek::x25519(self.private, *device);
        if shared == [0; 32] {
            return None;
        }
        let mut text = shared.to_vec();
        text.extend(self.public());
        text.extend(device);
        Some(Sealing::from_seed(&cmac(&[0x33; 16], &text), 0x88))
    }
}

/// The public key of a device, as it says it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeviceKey(pub [u8; 32]);

impl DeviceKey {
    /// The whole key. A device that wants a number leaves out the first five
    /// digits, and only its label has them.
    #[must_use]
    pub fn with_pin(mut self, Pin(pin): Pin) -> [u8; 32] {
        self.0[..2].copy_from_slice(&pin.to_be_bytes());
        self.0
    }

    /// Whether it is that of the device with this label. The first five digits
    /// may be missing.
    #[must_use]
    pub fn belongs_to(&self, label: &Label) -> bool {
        let expected = label.octets();
        let is_left_out = self.0[..2] == [0, 0];
        self.0[2..16] == expected[2..] && (is_left_out || self.0[..2] == expected[..2])
    }
}

/// Why a message has not been understood.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unread {
    /// It has been read before.
    Again,
    /// It is damaged, or says something that has to be understood and is not.
    Damaged,
    /// It fits no number: the device has to hear a [`Session::report`].
    Lost,
    /// The same, although it begins with what the home has given: the device
    /// has another key.
    OtherKey,
}

/// Numbers that both have.
struct Shared {
    level: Level,
    numbers: Numbers,
    /// What the home has used last, and when.
    said: Option<([u8; 13], Instant)>,
}

impl Shared {
    fn new(level: Level, sealing: &Sealing, sender: &Block, receiver: &Block) -> Self {
        let seed = cmac(&[0x26; 16], &pair(sender, receiver));
        let mut text = vec![0x88; 32];
        text[15] = 0;
        text[31] = 1;
        let first = cmac(&seed, &text);
        text[..16].copy_from_slice(&first);
        text[31] = 2;
        let second = cmac(&seed, &text);
        Self {
            level,
            numbers: Numbers::new(&pair(&first, &second), &sealing.personal),
            said: None,
        }
    }
}

/// The next number for a message.
fn once(numbers: &mut Numbers) -> [u8; 13] {
    let mut once = [0; 13];
    once.copy_from_slice(&numbers.next()[..13]);
    once
}

/// How far the home and one device are with their numbers.
pub struct Session {
    /// The beginning that the home has given and the device has not used.
    ours: Option<Block>,
    /// The one that the device has given.
    theirs: Option<Block>,
    shared: Option<Shared>,
    /// The number of the last message of the home …
    sequence: u8,
    /// … of the last one that was read …
    read: Option<u8>,
    /// … and of the last one that was not encrypted or not understood.
    seen: Option<u8>,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Session(…)")
    }
}

impl Session {
    /// With nothing in common yet.
    ///
    /// # Errors
    /// The computer has no random numbers.
    pub fn new() -> Result<Self, NoChance> {
        let [sequence] = chance()?;
        Ok(Self {
            ours: None,
            theirs: None,
            shared: None,
            sequence,
            read: None,
            seen: None,
        })
    }

    /// Forget what both had in common. The numbering of the messages goes on.
    pub const fn forget(&mut self) {
        self.ours = None;
        self.theirs = None;
        self.shared = None;
    }

    const fn next_sequence(&mut self) -> u8 {
        self.sequence = self.sequence.wrapping_add(1);
        self.sequence
    }

    /// Whether the device has to be [asked](Self::ask) before something can be
    /// said to it.
    #[must_use]
    pub fn needs_nonce(&self, level: Level) -> bool {
        let has_shared = self
            .shared
            .as_ref()
            .is_some_and(|shared| shared.level == level);
        self.theirs.is_none() && !has_shared
    }

    /// Ask the device for a new beginning.
    pub fn ask(&mut self) -> Vec<u8> {
        vec![SECURITY_2, NONCE_GET, self.next_sequence()]
    }

    /// Give the device a new beginning. What both had is forgotten.
    ///
    /// # Errors
    /// The computer has no random numbers.
    pub fn report(&mut self) -> Result<Vec<u8>, NoChance> {
        /// "I have lost count of what you say to me alone."
        const LOST: u8 = 0x01;
        let ours: Block = chance()?;
        self.ours = Some(ours);
        self.shared = None;
        let mut command = vec![SECURITY_2, NONCE_REPORT, self.next_sequence(), LOST];
        command.extend(ours);
        Ok(command)
    }

    /// Whether the device asks for a new beginning, and has not asked the same
    /// before.
    pub fn is_asked(&mut self, command: &[u8]) -> bool {
        let [SECURITY_2, NONCE_GET, sequence, ..] = *command else {
            return false;
        };
        self.seen.replace(sequence) != Some(sequence)
    }

    /// Take the beginning that the device gives. `false` if there is none in
    /// what it says, or if it is no new one.
    pub fn take(&mut self, command: &[u8]) -> bool {
        const LOST: u8 = 0x01;
        let [SECURITY_2, NONCE_REPORT, sequence, flags, rest @ ..] = command else {
            return false;
        };
        let Some(theirs) = rest.first_chunk() else {
            return false;
        };
        if flags & LOST == 0 || self.seen.replace(*sequence) == Some(*sequence) {
            return false;
        }
        self.theirs = Some(*theirs);
        self.shared = None;
        true
    }

    /// Encrypt a command. `None` if the device has to be asked before.
    ///
    /// # Errors
    /// The computer has no random numbers.
    pub fn seal(
        &mut self,
        (level, sealing): (Level, &Sealing),
        way: Way,
        plain: &[u8],
        now: Instant,
    ) -> Result<Option<Vec<u8>>, NoChance> {
        if self.needs_nonce(level) {
            return Ok(None);
        }
        let mut open = vec![SECURITY_2, MESSAGE, self.next_sequence(), 0];
        if let Some(theirs) = self.theirs.take() {
            let own: Block = chance()?;
            open[3] = 0x01;
            open.extend([18, 0x40 | extension::BEGINNING]);
            open.extend(own);
            self.shared = Some(Shared::new(level, sealing, &own, &theirs));
        }
        Ok(self.shared.as_mut().map(|shared| {
            let once = once(&mut shared.numbers);
            shared.said = Some((once, now));
            let length = open.len() + plain.len() + CHECK;
            let covered = covered(way, length, &open[2..]);
            open.extend(seal(&sealing.ccm, &once, &covered, plain));
            open
        }))
    }

    /// Read what the device has encrypted with one of `keys`.
    ///
    /// # Errors
    /// It cannot be read. [`Unread`] says what to do.
    pub fn open(
        &mut self,
        keys: &[(Level, &Sealing)],
        way: Way,
        command: &[u8],
        now: Instant,
    ) -> Result<(Level, Vec<u8>), Unread> {
        let [SECURITY_2, MESSAGE, sequence, flags, rest @ ..] = command else {
            return Err(Unread::Damaged);
        };
        if self.read == Some(*sequence) || self.seen == Some(*sequence) {
            return Err(Unread::Again);
        }
        let extensions = if flags & 0x01 == 0 {
            Extensions::default()
        } else {
            Extensions::read(rest).ok_or(Unread::Damaged)?
        };
        let (_, sealed) = rest.split_at(extensions.length);
        if sealed.len() < CHECK {
            return Err(Unread::Damaged);
        }
        let covered = covered(
            way,
            command.len(),
            &command[2..command.len() - sealed.len()],
        );
        let read = match extensions.beginning {
            Some(sender) => self.begin(keys, &sender, &covered, sealed),
            None => self.go_on(keys, &covered, sealed, now),
        };
        let Some((level, mut plain)) = read else {
            self.seen = Some(*sequence);
            let has_begun = extensions.beginning.is_some() && self.ours.is_some();
            return Err(if has_begun {
                Unread::OtherKey
            } else {
                Unread::Lost
            });
        };
        self.read = Some(*sequence);
        if flags & 0x02 != 0 {
            let hidden = Extensions::read(&plain).ok_or(Unread::Damaged)?;
            plain.drain(..hidden.length);
        }
        Ok((level, plain))
    }

    /// Read the first message after the home has given a beginning.
    fn begin(
        &mut self,
        keys: &[(Level, &Sealing)],
        sender: &Block,
        covered: &[u8],
        sealed: &[u8],
    ) -> Option<(Level, Vec<u8>)> {
        let ours = self.ours?;
        keys.iter().find_map(|(level, sealing)| {
            let mut shared = Shared::new(*level, sealing, sender, &ours);
            let once = once(&mut shared.numbers);
            let plain = unseal(&sealing.ccm, &once, covered, sealed)?;
            self.shared = Some(shared);
            self.ours = None;
            self.theirs = None;
            Some((*level, plain))
        })
    }

    /// Read a message that goes on with the numbers both have.
    fn go_on(
        &mut self,
        keys: &[(Level, &Sealing)],
        covered: &[u8],
        sealed: &[u8],
        now: Instant,
    ) -> Option<(Level, Vec<u8>)> {
        let shared = self.shared.as_mut()?;
        let (level, sealing) = keys.iter().find(|(level, _)| *level == shared.level)?;
        let said = shared.said.take();
        if let Some((once, _)) = said.filter(|(_, at)| now < *at + CROSSING) {
            if let Some(plain) = unseal(&sealing.ccm, &once, covered, sealed) {
                return Some((*level, plain));
            }
        }
        let mut numbers = shared.numbers.clone();
        for _ in 0..AHEAD {
            let once = once(&mut numbers);
            if let Some(plain) = unseal(&sealing.ccm, &once, covered, sealed) {
                shared.numbers = numbers;
                return Some((*level, plain));
            }
        }
        None
    }
}

/// What a check value covers besides the message: who speaks to whom, in which
/// network, how long the whole command is, and what of it can be read.
fn covered(way: Way, length: usize, open: &[u8]) -> Vec<u8> {
    let mut covered = vec![way.from, way.to];
    covered.extend(way.home_id.to_be_bytes());
    covered.extend(u16::try_from(length).unwrap_or(u16::MAX).to_be_bytes());
    covered.extend(open);
    covered
}

/// What a message can carry besides a command.
mod extension {
    /// The half of the sender for new numbers.
    pub const BEGINNING: u8 = 1;
    /// The number for a group, the group, and that the sender has lost count of
    /// a group. The home reads what is said to it alone, and that is all of it:
    /// what is said to a group is said to each one as well.
    pub const FOR_GROUPS: std::ops::RangeInclusive<u8> = 2..=4;
}

#[derive(Default)]
struct Extensions {
    beginning: Option<Block>,
    /// How many octets they are.
    length: usize,
}

impl Extensions {
    /// Read them from the beginning of `octets`; `None` if they are damaged, or
    /// one has to be understood and is not.
    fn read(octets: &[u8]) -> Option<Self> {
        const MORE: u8 = 0x80;
        const HAS_TO_BE_UNDERSTOOD: u8 = 0x40;
        let mut read = Self::default();
        loop {
            let [length, kind, ..] = *octets.get(read.length..)? else {
                return None;
            };
            let end = read.length + usize::from(length);
            let body = octets.get(read.length + 2..end)?;
            match kind & 0x3F {
                extension::BEGINNING => read.beginning = Some(body.try_into().ok()?),
                kind if extension::FOR_GROUPS.contains(&kind) => {}
                _ if kind & HAS_TO_BE_UNDERSTOOD != 0 => return None,
                _ => {}
            }
            read.length = end;
            if kind & MORE == 0 {
                return Some(read);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Hex, Recorded, TestError, TestResult};
    use super::*;

    const LEVEL: Level = Level::Of(Class::AccessControl);
    const THERE: Way = Way {
        home_id: 0xC0FF_EE01,
        from: 1,
        to: 5,
    };
    const BACK: Way = Way {
        home_id: 0xC0FF_EE01,
        from: 5,
        to: 1,
    };

    fn sealing() -> Result<Sealing, TestError> {
        Ok(Sealing::from(&Key(Recorded::read()?.key.array()?)))
    }

    /// Two that have a beginning in common: the first may speak.
    struct Two {
        sealing: Sealing,
        home: Session,
        device: Session,
        now: Instant,
    }

    impl Two {
        fn new() -> Result<Self, TestError> {
            let mut two = Self {
                sealing: sealing()?,
                home: Session::new()?,
                device: Session::new()?,
                now: Instant::now(),
            };
            assert!(two.home.needs_nonce(LEVEL));
            let asked = two.home.ask();
            assert!(two.device.is_asked(&asked) && !two.device.is_asked(&asked));
            let given = two.device.report()?;
            assert!(two.home.take(&given));
            assert!(!two.home.needs_nonce(LEVEL));
            Ok(two)
        }

        fn say(&mut self, plain: &[u8]) -> Result<Vec<u8>, TestError> {
            let sealed = self
                .home
                .seal((LEVEL, &self.sealing), THERE, plain, self.now)?;
            sealed.ok_or_else(|| "no numbers".into())
        }

        fn hear(&mut self, command: &[u8]) -> Result<Vec<u8>, Unread> {
            let keys = [(LEVEL, &self.sealing)];
            let read = self.device.open(&keys, THERE, command, self.now);
            read.map(|(_, plain)| plain)
        }

        fn say_back(&mut self, plain: &[u8]) -> Result<Vec<u8>, TestError> {
            let sealed = self
                .device
                .seal((LEVEL, &self.sealing), BACK, plain, self.now)?;
            sealed.ok_or_else(|| "no numbers".into())
        }

        fn hear_back(&mut self, command: &[u8]) -> Result<Vec<u8>, Unread> {
            let keys = [(LEVEL, &self.sealing)];
            let read = self.home.open(&keys, BACK, command, self.now);
            read.map(|(_, plain)| plain)
        }
    }

    #[test]
    fn two_agree_on_the_same_key_as_with_the_original() -> TestResult {
        let recorded = Recorded::read()?;
        // The private keys that RFC 7748, section 6.1, prints.
        let private = Hex::of("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a")?;
        let offer = Offer {
            private: private.array()?,
        };
        assert_eq!(offer.public().to_vec(), recorded.home.0);
        let agreed = offer.agree(&recorded.device.array()?).ok_or("no key")?;
        assert_eq!(agreed.ccm.to_vec(), recorded.temporary.ccm.0);
        assert_eq!(agreed.personal.to_vec(), recorded.temporary.personal.0);

        let network = sealing()?;
        assert_eq!(network.ccm.to_vec(), recorded.network.ccm.0);
        assert_eq!(network.personal.to_vec(), recorded.network.personal.0);
        assert!(Offer::new()?.agree(&[0; 32]).is_none());
        Ok(())
    }

    #[test]
    fn what_the_original_has_encrypted_is_read() -> TestResult {
        let recorded = Recorded::read()?;
        let sealing = sealing()?;
        let keys = [(LEVEL, &sealing)];
        let now = Instant::now();
        // The home's side, and the device's.
        let (mut home, mut device) = (Session::new()?, Session::new()?);
        device.ours = Some(recorded.two.receiver.array()?);
        for message in recorded.two.messages {
            let sealed = &message.sealed.0;
            if message.from == 1 {
                let read = device.open(&keys, THERE, sealed, now);
                assert_eq!(read, Ok((LEVEL, message.plain.0.clone())));
                if home.shared.is_none() {
                    // It has used one number for this message.
                    let mut shared = Shared::new(
                        LEVEL,
                        &sealing,
                        &sealed[6..22].try_into()?,
                        &recorded.two.receiver.array()?,
                    );
                    once(&mut shared.numbers);
                    home.shared = Some(shared);
                    continue;
                }
                // And this crate writes the same.
                home.sequence = sealed[2].wrapping_sub(1);
                let own = home.seal((LEVEL, &sealing), THERE, &message.plain.0, now)?;
                assert_eq!(own.as_ref(), Some(sealed));
            } else {
                let read = home.open(&keys, BACK, sealed, now);
                assert_eq!(read, Ok((LEVEL, message.plain.0)));
                device
                    .shared
                    .as_mut()
                    .map(|shared| once(&mut shared.numbers));
            }
        }
        Ok(())
    }

    #[test]
    fn two_speak_and_nothing_counts_twice() -> TestResult {
        let mut two = Two::new()?;
        let first = two.say(b"one")?;
        assert_eq!(two.hear(&first), Ok(b"one".to_vec()));
        assert_eq!(two.hear(&first), Err(Unread::Again));
        let back = two.say_back(b"two")?;
        assert_eq!(two.hear_back(&back), Ok(b"two".to_vec()));
        // The same with another number in front has another check value.
        let mut changed = first;
        changed[2] = changed[2].wrapping_add(9);
        assert_eq!(two.hear(&changed), Err(Unread::Lost));
        Ok(())
    }

    #[test]
    fn who_speaks_to_whom_belongs_to_the_message() -> TestResult {
        let ways = [
            Way { from: 6, ..THERE },
            Way { to: 6, ..THERE },
            Way {
                home_id: 1,
                ..THERE
            },
        ];
        for way in ways {
            let mut two = Two::new()?;
            let sealed = two.say(b"one")?;
            let keys = [(LEVEL, &two.sealing)];
            let read = two.device.open(&keys, way, &sealed, two.now);
            assert_eq!(read, Err(Unread::OtherKey), "{way:?}");
        }
        Ok(())
    }

    #[test]
    fn four_lost_messages_do_no_harm_and_five_do() -> TestResult {
        for (lost, is_read) in [(4, true), (5, false)] {
            let mut two = Two::new()?;
            let first = two.say(b"first")?;
            assert!(two.hear(&first).is_ok());
            for _ in 0..lost {
                two.say(b"lost")?;
            }
            let sealed = two.say(b"last")?;
            let expected = if is_read {
                Ok(b"last".to_vec())
            } else {
                Err(Unread::Lost)
            };
            assert_eq!(two.hear(&sealed), expected, "{lost}");
        }
        Ok(())
    }

    #[test]
    fn a_device_that_has_lost_count_gets_a_new_beginning() -> TestResult {
        let mut two = Two::new()?;
        let sealed = two.say(b"one")?;
        two.device.forget();
        assert_eq!(two.hear(&sealed), Err(Unread::Lost));
        assert_eq!(two.hear(&sealed), Err(Unread::Again), "it is asked once");
        two.device = Session::new()?;
        let given = two.home.report()?;
        assert!(two.home.needs_nonce(LEVEL), "what both had is forgotten");
        assert!(two.device.take(&given));
        let given = two.device.report()?;
        assert!(two.home.take(&given));
        assert!(!two.home.take(&given), "it is not used a second time");
        let sealed = two.say(b"one")?;
        assert_eq!(two.hear(&sealed), Ok(b"one".to_vec()));
        Ok(())
    }

    /// A new beginning ends what was before it.
    #[test]
    fn what_was_said_before_a_new_beginning_does_not_count() -> TestResult {
        let mut two = Two::new()?;
        let first = two.say(b"first")?;
        assert!(two.hear(&first).is_ok());
        let late = two.say_back(b"late")?;
        let given = two.device.report()?;
        assert!(two.home.take(&given));
        assert_eq!(two.hear_back(&late), Err(Unread::Lost));
        Ok(())
    }

    /// Both have asked at the same time, and each has given a beginning.
    #[test]
    fn two_beginnings_that_cross_do_no_harm() -> TestResult {
        let mut two = Two::new()?;
        let given = two.home.report()?;
        assert!(two.device.take(&given));
        let sealed = two.say(b"one")?;
        assert_eq!(two.hear(&sealed), Ok(b"one".to_vec()));
        let back = two.say_back(b"two")?;
        assert_eq!(two.hear_back(&back), Ok(b"two".to_vec()));
        Ok(())
    }

    /// Both have used the same number, because they spoke at the same time.
    #[test]
    fn two_messages_that_cross_are_both_read() -> TestResult {
        for (pause, is_read) in [(0, true), (499, true), (500, false)] {
            let mut two = Two::new()?;
            let first = two.say(b"first")?;
            assert!(two.hear(&first).is_ok());
            let back = two.say_back(b"back")?;
            assert!(two.hear_back(&back).is_ok());
            let there = two.say(b"there")?;
            let back = two.say_back(b"again")?;
            two.now += Duration::from_millis(pause);
            let expected = if is_read {
                Ok(b"again".to_vec())
            } else {
                Err(Unread::Lost)
            };
            assert_eq!(two.hear_back(&back), expected, "{pause}");
            if is_read {
                assert_eq!(two.hear(&there), Ok(b"there".to_vec()));
                let next = two.say(b"next")?;
                assert_eq!(two.hear(&next), Ok(b"next".to_vec()));
            }
        }
        Ok(())
    }

    #[test]
    fn a_message_for_another_key_needs_a_new_beginning() -> TestResult {
        let mut two = Two::new()?;
        two.say(b"one")?;
        let other = Level::Of(Class::Unauthenticated);
        assert!(two.home.needs_nonce(other) && two.home.needs_nonce(Level::Joining));
        let sealed = two.home.seal((other, &two.sealing), THERE, b"x", two.now)?;
        assert_eq!(sealed, None);
        two.home.forget();
        assert!(two.home.needs_nonce(LEVEL));
        Ok(())
    }

    /// Of several keys, that one counts with which the message was encrypted.
    #[test]
    fn a_message_says_with_which_key_it_came() -> TestResult {
        let mut two = Two::new()?;
        let sealed = two.say(b"one")?;
        let other = Sealing::from(&Key([7; 16]));
        let own = two.sealing.clone();
        let keys = [(Level::Joining, &other), (LEVEL, &own)];
        let read = two.device.open(&keys, THERE, &sealed, two.now);
        assert_eq!(read, Ok((LEVEL, b"one".to_vec())));
        let sealed = two.say(b"two")?;
        let read = two.device.open(&keys, THERE, &sealed, two.now);
        assert_eq!(read, Ok((LEVEL, b"two".to_vec())));
        let sealed = two.say(b"three")?;
        let read = two.device.open(&keys[..1], THERE, &sealed, two.now);
        assert_eq!(read, Err(Unread::Lost));

        let mut two = Two::new()?;
        let sealed = two.say(b"one")?;
        let read = two.device.open(&keys[..1], THERE, &sealed, two.now);
        assert_eq!(read, Err(Unread::OtherKey));
        Ok(())
    }

    #[test]
    fn what_a_message_carries_besides() -> TestResult {
        let block = [9; 16];
        let mut beginning = vec![18, 0x41];
        beginning.extend(block);
        let mut more = vec![3, 0xC3, 7];
        more.extend(&beginning);
        for (octets, expected) in [
            (beginning.clone(), Some((Some(block), 18))),
            (more, Some((Some(block), 21))),
            (vec![2, 0x44, 1, 1], Some((None, 2))),
            // Nobody has to understand the first, and somebody the second.
            (vec![4, 0x05, 1, 1], Some((None, 4))),
            (vec![4, 0x45, 1, 1], None),
            (vec![17, 0x41, 1], None),
            (vec![3, 0x41, 1], None),
            (vec![2, 0x84], None),
            (vec![1, 0x04], None),
            (vec![0], None),
            (vec![], None),
        ] {
            let read = Extensions::read(&octets);
            let read = read.map(|read| (read.beginning, read.length));
            assert_eq!(read, expected, "{octets:?}");
        }

        // One that is encrypted stands before the command.
        let mut two = Two::new()?;
        let mut open = vec![SECURITY_2, MESSAGE, 1, 0x02];
        let first = two.say(b"one")?;
        assert!(two.hear(&first).is_ok());
        let plain = [&[19, 0x42][..], &[0; 17], b"one"].concat();
        let covered = covered(THERE, open.len() + plain.len() + CHECK, &open[2..]);
        let shared = two.home.shared.as_mut().ok_or("nothing in common")?;
        let once = once(&mut shared.numbers);
        open.extend(seal(&two.sealing.ccm, &once, &covered, &plain));
        assert_eq!(two.hear(&open), Ok(b"one".to_vec()));
        Ok(())
    }

    #[test]
    fn what_is_cut_off_is_damaged() -> TestResult {
        let mut two = Two::new()?;
        let sealed = two.say(b"")?;
        for length in 0..sealed.len() - 1 {
            let read = two.hear(&sealed[..length]);
            assert_eq!(read, Err(Unread::Damaged), "{length}");
        }
        assert_eq!(two.hear(&sealed), Ok(Vec::new()));
        for command in [&[0x9F][..], &[0x9F, 2, 1, 1, 5], &[0x9F, 2, 1, 1]] {
            assert!(!two.home.take(command) && !two.home.is_asked(command));
        }
        // It has lost count of what is said to a group, and of nothing else.
        let group = [&[0x9F, 2, 1, 2][..], &[0; 16]].concat();
        assert!(!two.home.take(&group));
        Ok(())
    }

    #[test]
    fn a_label_belongs_to_one_device() -> TestResult {
        let recorded = Recorded::read()?;
        let label: Label = recorded.label.digits.parse()?;
        let whole = DeviceKey(recorded.device.array()?);
        let mut left_out = whole;
        left_out.0[..2].fill(0);
        assert!(whole.belongs_to(&label) && left_out.belongs_to(&label));
        assert_eq!(left_out.with_pin(label.pin()), whole.0);
        for place in [0, 2, 15] {
            let mut other = whole;
            other.0[place] ^= 1;
            assert!(!other.belongs_to(&label), "{place}");
        }
        Ok(())
    }

    #[test]
    fn nothing_of_it_is_shown() -> TestResult {
        let shown = format!("{:?} {:?} {:?}", sealing()?, Offer::new()?, Session::new()?);
        assert_eq!(shown, "Sealing(…) Offer(…) Session(…)");
        Ok(())
    }
}
