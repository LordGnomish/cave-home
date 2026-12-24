// SPDX-License-Identifier: Apache-2.0
//! A device that can join, and that wants to speak so that nobody else
//! understands it.

use std::collections::{BTreeMap, VecDeque};

use crate::secret::{Block, Pair, Row, hide, hide_old, random, show, show_old};

/// The bits of the keys.
pub const UNAUTHENTICATED: u8 = 0x01;
pub const AUTHENTICATED: u8 = 0x02;
pub const ACCESS_CONTROL: u8 = 0x04;
pub const LEGACY: u8 = 0x80;

/// Something a device does otherwise than it should.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Oddity {
    /// It goes silent when it hears this command of Security 2 or 0.
    SilentAt(u8),
    /// It says about its wishes, as they are in the command.
    Wishes([u8; 4]),
    /// It repeats other keys than it was told.
    Repeats(u8),
    /// It repeats in the open which keys it was told.
    InTheOpen,
    /// It asks for this key.
    AsksFor(u8),
    /// It gives up when it hears this command.
    GivesUpAt(u8),
    /// It says this command of Security 2 or 0 in the open, and nothing else.
    Opens(u8),
    /// It shows with another key than the new one that this one works.
    ProvesNothing,
    /// It does not say at the end that all is done.
    EndsOtherwise,
    /// It says something else before it answers.
    Chats,
}

/// How a command was said to a device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Said {
    Open,
    /// With the key of this bit.
    With(u8),
}

/// A device.
#[derive(Clone, Debug)]
pub struct Device {
    /// Basic, general and special class.
    pub kind: [u8; 3],
    /// What it says that it knows when it joins …
    pub classes: Vec<u8>,
    /// … and what it says when nobody else can read it.
    pub sealed: Vec<u8>,
    /// The keys it asks for.
    pub wants: u8,
    pub oddity: Option<Oddity>,
    /// Its half of the first key. The number on its label is the beginning of
    /// the other half.
    private: [u8; 32],
    /// The keys it has got, by their bits.
    pub keys: BTreeMap<u8, Block>,
    /// The commands it has understood that are not about keys.
    pub understood: Vec<(Said, Vec<u8>)>,
    /// Why the home has given up, as it has said it.
    pub told: Option<u8>,
    /// How often the home has said that a new beginning is needed.
    pub beginnings: u32,

    granted: u8,
    agreed: Option<Pair>,
    row: Option<Row>,
    own: Option<Block>,
    homes: Option<Block>,
    sequence: u8,
    /// What it wants to say once the home has given it a beginning.
    waiting: VecDeque<(Pair, Vec<u8>)>,
    /// The same for Security 0.
    old_own: Option<[u8; 8]>,
    old_waiting: VecDeque<Vec<u8>>,
}

/// The two ends and the network: from, to, number of the home.
type Way = (u8, u8, u32);

impl Device {
    /// A device of a kind that knows these classes and asks for these keys.
    #[must_use]
    pub fn new(kind: [u8; 3], classes: &[u8], wants: u8) -> Self {
        Self {
            kind,
            classes: classes.to_vec(),
            sealed: vec![0x25],
            wants,
            oddity: None,
            private: random(),
            keys: BTreeMap::new(),
            understood: Vec::new(),
            told: None,
            beginnings: 0,
            granted: 0,
            agreed: None,
            row: None,
            own: None,
            homes: None,
            sequence: 0x10,
            waiting: VecDeque::new(),
            old_own: None,
            old_waiting: VecDeque::new(),
        }
    }

    fn public(&self) -> [u8; 32] {
        x25519_dalek::x25519(self.private, x25519_dalek::X25519_BASEPOINT_BYTES)
    }

    /// The number on its label.
    #[must_use]
    pub fn label(&self) -> String {
        let groups: Vec<_> = self.public()[..16]
            .chunks(2)
            .map(|pair| format!("{:05}", u16::from_be_bytes([pair[0], pair[1]])))
            .collect();
        groups.join("-")
    }

    /// The two numbers by which it asks to be let in and is let in.
    pub(crate) fn names(&self) -> ([u8; 4], [u8; 4]) {
        let key = self.public();
        (
            [key[8] | 0xC0, key[9], key[10], key[11] & 0xFE],
            [key[12] & 0x3F, key[13], key[14], key[15] | 1],
        )
    }

    /// Its best key.
    fn best(&self) -> Option<(u8, Pair)> {
        [ACCESS_CONTROL, AUTHENTICATED, UNAUTHENTICATED]
            .into_iter()
            .find_map(|bit| self.keys.get(&bit).map(|key| (bit, Pair::of(key))))
    }

    /// It loses power, and has forgotten where it was.
    pub const fn loses_count(&mut self) {
        self.row = None;
        self.own = None;
        self.homes = None;
    }

    /// Everything is forgotten, as when it leaves a network.
    pub(crate) fn begins_anew(&mut self) {
        self.keys.clear();
        self.agreed = None;
        self.waiting.clear();
        self.old_waiting.clear();
        self.loses_count();
    }

    const fn next(&mut self) -> u8 {
        self.sequence = self.sequence.wrapping_add(1);
        self.sequence
    }

    /// Say something so that nobody else can read it, with the best key.
    pub(crate) fn say(&mut self, plain: &[u8], way: Way) -> Vec<Vec<u8>> {
        if let Some((_, pair)) = self.best() {
            return self.whisper(pair, plain.to_vec(), way);
        }
        if self.keys.contains_key(&LEGACY) {
            self.old_waiting.push_back(plain.to_vec());
            return vec![vec![0x98, 0x40]];
        }
        vec![plain.to_vec()]
    }

    fn whisper(&mut self, pair: Pair, plain: Vec<u8>, way: Way) -> Vec<Vec<u8>> {
        if matches!(self.oddity, Some(Oddity::Opens(number)) if plain.get(1) == Some(&number)) {
            return vec![plain];
        }
        let fits = self.row.as_ref().is_some_and(|row| row.pair == pair);
        if !fits && self.homes.is_none() {
            self.waiting.push_back((pair, plain));
            return vec![vec![0x9F, 0x01, self.next()]];
        }
        let mut open = vec![self.next(), 0];
        if let Some(homes) = self.homes.take() {
            let own = random();
            open[1] = 1;
            open.extend([18, 0x41]);
            open.extend(own);
            self.row = Some(Row::new(pair, &own, &homes));
        }
        let Some(row) = &mut self.row else {
            return Vec::new();
        };
        let secret = hide(row, way, &open, &plain);
        vec![[&[0x9F, 0x03][..], &open, &secret].concat()]
    }

    /// What it answers to a command. `way` is the way of the answer.
    pub(crate) fn hear(&mut self, command: &[u8], way: Way) -> Vec<Vec<u8>> {
        match command {
            [0x9F, 0x01, ..] => vec![self.give_a_beginning()],
            [0x9F, 0x02, _, _, homes @ ..] => {
                self.homes = homes.try_into().ok();
                self.row = None;
                self.beginnings += 1;
                match self.waiting.pop_front() {
                    Some((pair, plain)) => self.whisper(pair, plain, way),
                    None => Vec::new(),
                }
            }
            [0x9F, 0x03, body @ ..] => self.read(body, way),
            [0x98, 0x40] => {
                let own = random();
                self.old_own = Some(own);
                vec![[&[0x98, 0x80][..], &own].concat()]
            }
            [0x98, 0x80, homes @ ..] => self.old_whisper(homes, way),
            [0x98, 0x81, ..] => self.old_read(command, way),
            command => self.understand(Said::Open, command, way),
        }
    }

    fn give_a_beginning(&mut self) -> Vec<u8> {
        let own: Block = random();
        self.own = Some(own);
        self.row = None;
        [&[0x9F, 0x02, self.next(), 1][..], &own].concat()
    }

    fn read(&mut self, body: &[u8], (own, home, home_id): Way) -> Vec<Vec<u8>> {
        let there = (home, own, home_id);
        let mut plain = None;
        let pairs: Vec<_> = self
            .keys
            .iter()
            .filter(|(bit, _)| **bit != LEGACY)
            .map(|(bit, key)| (Said::With(*bit), Pair::of(key)))
            .chain(self.agreed.map(|pair| (Said::With(0), pair)))
            .collect();
        let with = |pair: Pair| {
            let found = pairs.iter().find(|(_, other)| *other == pair);
            found.map_or(Said::With(0), |(said, _)| *said)
        };
        if let ([_, 1, 18, 0x41, rest @ ..], Some(own)) = (body, self.own) {
            if let Some((sender, secret)) = rest.split_first_chunk() {
                for (said, pair) in &pairs {
                    let mut row = Row::new(*pair, sender, &own);
                    if let Some(text) = show(&mut row, there, &body[..20], secret) {
                        plain = Some((*said, text));
                        self.row = Some(row);
                        self.own = None;
                        self.homes = None;
                        break;
                    }
                }
            }
        } else if let ([_, 0, secret @ ..], Some(row)) = (body, &mut self.row) {
            let pair = row.pair;
            plain = show(row, there, &body[..2], secret).map(|text| (with(pair), text));
        }
        match plain {
            Some((said, text)) => self.understand(said, &text, (own, home, home_id)),
            None => vec![self.give_a_beginning()],
        }
    }

    fn old_whisper(&mut self, homes: &[u8], (own, home, _): Way) -> Vec<Vec<u8>> {
        let key = self.keys.get(&LEGACY).copied().unwrap_or_default();
        match (self.old_waiting.pop_front(), homes.try_into()) {
            (Some(plain), Ok(homes)) => vec![hide_old(&key, (own, home), homes, &plain)],
            _ => Vec::new(),
        }
    }

    fn old_read(&mut self, command: &[u8], way: Way) -> Vec<Vec<u8>> {
        // Before it has a key, that is all zeros.
        let key = self.keys.get(&LEGACY).copied().unwrap_or_default();
        let number = self.old_own.take();
        let plain = number.and_then(|own| show_old(&key, (way.1, way.0), own, command));
        plain.map_or_else(Vec::new, |plain| {
            self.understand(Said::With(LEGACY), &plain, way)
        })
    }

    fn understand(&mut self, said: Said, command: &[u8], way: Way) -> Vec<Vec<u8>> {
        if let [class @ (0x9F | 0x98), number, ..] = *command {
            match self.oddity {
                Some(Oddity::SilentAt(at)) if at == number => return Vec::new(),
                Some(Oddity::GivesUpAt(at)) if at == number => {
                    return vec![vec![0x9F, 0x07, 0x06]];
                }
                _ if class == 0x98 => return self.old_keys(said, command, way),
                _ => return self.new_keys(said, command, way),
            }
        }
        self.understood.push((said, command.to_vec()));
        // A lamp says how it is when it is asked.
        let mut answers = match self.oddity {
            // Anybody could say this.
            Some(Oddity::Chats) => vec![vec![0x25, 0x03, 0x00]],
            _ => Vec::new(),
        };
        match (command, said) {
            ([0x25, 0x02], Said::Open) => answers.push(vec![0x25, 0x03, 0xFF]),
            ([0x25, 0x02], Said::With(_)) => answers.extend(self.say(&[0x25, 0x03, 0xFF], way)),
            _ => return Vec::new(),
        }
        answers
    }

    fn new_keys(&mut self, said: Said, command: &[u8], way: Way) -> Vec<Vec<u8>> {
        match (command, said, self.agreed) {
            ([0x9F, 0x07, reason], ..) => {
                self.told = Some(*reason);
                Vec::new()
            }
            ([0x9F, 0x04], Said::Open, _) => {
                self.begins_anew();
                let wishes = match self.oddity {
                    Some(Oddity::Wishes(wishes)) => wishes,
                    _ => [0, 0x02, 0x01, self.wants],
                };
                vec![[&[0x9F, 0x05][..], &wishes].concat()]
            }
            ([0x9F, 0x06, 0, 0x02, 0x01, granted], Said::Open, _) => {
                self.granted = *granted;
                let mut key = self.public();
                if granted & (AUTHENTICATED | ACCESS_CONTROL) != 0 {
                    key[..2].fill(0);
                }
                vec![[&[0x9F, 0x08, 0][..], &key].concat()]
            }
            ([0x9F, 0x08, 1, home @ ..], Said::Open, _) => {
                let Ok(home) = home.try_into() else {
                    return Vec::new();
                };
                let pair = Pair::agreed(self.private, home);
                self.agreed = Some(pair);
                let repeated = match self.oddity {
                    Some(Oddity::Repeats(other)) => other,
                    _ => self.granted,
                };
                let echo = vec![0x9F, 0x06, 0x01, 0x02, 0x01, repeated];
                if self.oddity == Some(Oddity::InTheOpen) {
                    return vec![echo];
                }
                self.whisper(pair, echo, way)
            }
            ([0x9F, 0x05, flags, 0x02, 0x01, wants], Said::With(0), Some(pair))
                if flags & 0x01 != 0 && *wants == self.wants =>
            {
                self.ask_for_a_key(pair, way)
            }
            ([0x9F, 0x0A, bit, key @ ..], Said::With(0), Some(_)) => {
                let Ok(key) = key.try_into() else {
                    return Vec::new();
                };
                self.keys.insert(*bit, key);
                let with = match (self.oddity, self.agreed) {
                    (Some(Oddity::ProvesNothing), Some(agreed)) => agreed,
                    _ => Pair::of(&key),
                };
                self.whisper(with, vec![0x9F, 0x0B], way)
            }
            ([0x9F, 0x0C, 0x02], Said::With(0), Some(pair)) => {
                if self.granted & !self.got() != 0 {
                    return self.ask_for_a_key(pair, way);
                }
                let says = u8::from(self.oddity != Some(Oddity::EndsOtherwise));
                let done = self.whisper(pair, vec![0x9F, 0x0C, says], way);
                self.agreed = None;
                done
            }
            ([0x9F, 0x0D], Said::With(bit), None)
                if self.best().is_some_and(|(best, _)| best == bit) =>
            {
                let list = [&[0x9F, 0x0E][..], &self.sealed].concat();
                let mut answers = match self.oddity {
                    Some(Oddity::Chats) => self.say(&[0x25, 0x03, 0x00], way),
                    _ => Vec::new(),
                };
                answers.extend(self.say(&list, way));
                answers
            }
            _ => Vec::new(),
        }
    }

    fn got(&self) -> u8 {
        self.keys.keys().fold(0, |got, bit| got | bit)
    }

    fn ask_for_a_key(&mut self, pair: Pair, way: Way) -> Vec<Vec<u8>> {
        let missing = self.granted & !self.got();
        let next = [ACCESS_CONTROL, AUTHENTICATED, UNAUTHENTICATED, LEGACY]
            .into_iter()
            .find(|bit| missing & bit != 0);
        let bit = match self.oddity {
            Some(Oddity::AsksFor(bit)) => bit,
            _ => next.unwrap_or(0),
        };
        self.whisper(pair, vec![0x9F, 0x09, bit], way)
    }

    fn old_keys(&mut self, said: Said, command: &[u8], way: Way) -> Vec<Vec<u8>> {
        match (command, said) {
            ([0x98, 0x04, _], Said::Open) => {
                self.begins_anew();
                vec![vec![0x98, 0x05, 0]]
            }
            ([0x98, 0x06, key @ ..], Said::With(LEGACY)) if self.keys.is_empty() => {
                if let Ok(key) = key.try_into() {
                    self.keys.insert(LEGACY, key);
                }
                if self.oddity == Some(Oddity::Opens(0x07)) {
                    return vec![vec![0x98, 0x07]];
                }
                self.say(&[0x98, 0x07], way)
            }
            ([0x98, 0x02], Said::With(LEGACY)) => {
                let list = [&[0x98, 0x03, 0][..], &self.sealed].concat();
                self.say(&list, way)
            }
            _ => Vec::new(),
        }
    }
}
