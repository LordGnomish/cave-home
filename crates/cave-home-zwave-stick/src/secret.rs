// SPDX-License-Identifier: Apache-2.0
//! How the devices behind the imitated stick encrypt. It is written once more
//! here, and not taken from `cave-home-zwave`: if both had the same mistake,
//! they would understand each other. node-zwave-js 15.34.1 has let such devices
//! join as well.

use aes::Aes128;
use aes::cipher::{BlockEncrypt as _, KeyInit as _};
use ccm::aead::{AeadInPlace as _, generic_array::GenericArray};
use ccm::consts::{U8, U13};
use cmac::{Cmac, Mac as _};

pub type Block = [u8; 16];

pub fn random<const N: usize>() -> [u8; N] {
    let mut octets = [0; N];
    // Without random numbers the devices all say the same, and tests fail.
    let _ = getrandom::fill(&mut octets);
    octets
}

fn check(key: &Block, parts: &[&[u8]]) -> Block {
    let mut check = <Cmac<Aes128> as cmac::Mac>::new(key.into());
    for part in parts {
        check.update(part);
    }
    check.finalize().into_bytes().into()
}

fn block(key: &Block, block: Block) -> Block {
    let mut block = block.into();
    Aes128::new(key.into()).encrypt_block(&mut block);
    block.into()
}

/// A key as it is used: for the message, and for the numbers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Pair {
    message: Block,
    numbers: [Block; 2],
}

impl Pair {
    fn derive(key: &Block, mark: u8) -> Self {
        let mark = [mark; 15];
        let message = check(key, &[&mark, &[1]]);
        let first = check(key, &[&message, &mark, &[2]]);
        let second = check(key, &[&first, &mark, &[3]]);
        Self {
            message,
            numbers: [first, second],
        }
    }

    pub fn of(key: &Block) -> Self {
        Self::derive(key, 0x55)
    }

    /// What the device has in common with the home before it has a key.
    pub fn agreed(private: [u8; 32], home: [u8; 32]) -> Self {
        let own = x25519_dalek::x25519(private, x25519_dalek::X25519_BASEPOINT_BYTES);
        let shared = x25519_dalek::x25519(private, home);
        Self::derive(&check(&[0x33; 16], &[&shared, &home, &own]), 0x88)
    }
}

/// The numbers that a device and the home go through together.
#[derive(Clone, Debug)]
pub struct Row {
    pub pair: Pair,
    key: Block,
    at: u128,
}

impl Row {
    pub fn new(pair: Pair, sender: &Block, receiver: &Block) -> Self {
        let seed = check(&[0x26; 16], &[sender, receiver]);
        let mark = [0x88; 15];
        let first = check(&seed, &[&mark, &[0], &mark, &[1]]);
        let second = check(&seed, &[&first, &mark, &[2]]);
        let mut row = Self {
            pair,
            key: [0; 16],
            at: 0,
        };
        let mix = |place: usize, entropy: Block| {
            u128::from_be_bytes(entropy) ^ u128::from_be_bytes(pair.numbers[place])
        };
        row.turn(mix(0, first), mix(1, second));
        row
    }

    fn step(&mut self) -> Block {
        self.at = self.at.wrapping_add(1);
        block(&self.key, self.at.to_be_bytes())
    }

    fn turn(&mut self, key: u128, at: u128) {
        let next = u128::from_be_bytes(self.step()) ^ key;
        self.at = u128::from_be_bytes(self.step()) ^ at;
        self.key = next.to_be_bytes();
    }

    fn next(&mut self) -> [u8; 13] {
        let number = self.step();
        self.turn(0, 0);
        std::array::from_fn(|place| number[place])
    }
}

type Ccm = ccm::Ccm<Aes128, U8, U13>;

fn about(from: u8, to: u8, home_id: u32, length: usize, open: &[u8]) -> Vec<u8> {
    let [.., high, low] = length.to_be_bytes();
    [&[from, to][..], &home_id.to_be_bytes(), &[high, low], open].concat()
}

/// Encrypt; `open` is the message up to its secret part, without its class and
/// number.
pub fn hide(
    row: &mut Row,
    (from, to, home_id): (u8, u8, u32),
    open: &[u8],
    plain: &[u8],
) -> Vec<u8> {
    let about = about(from, to, home_id, 2 + open.len() + plain.len() + 8, open);
    let mut text = plain.to_vec();
    let number = row.next();
    let check = Ccm::new(&row.pair.message.into())
        .encrypt_in_place_detached(&number.into(), &about, &mut text)
        .unwrap_or_default();
    text.extend(check);
    text
}

/// Decrypt with the next number, or one of the four after it.
pub fn show(
    row: &mut Row,
    (from, to, home_id): (u8, u8, u32),
    open: &[u8],
    secret: &[u8],
) -> Option<Vec<u8>> {
    let about = about(from, to, home_id, 2 + open.len() + secret.len(), open);
    let (text, check) = secret.split_at_checked(secret.len().checked_sub(8)?)?;
    let mut ahead = row.clone();
    for _ in 0..5 {
        let number = ahead.next();
        let mut text = text.to_vec();
        let read = Ccm::new(&row.pair.message.into()).decrypt_in_place_detached(
            &number.into(),
            &about,
            &mut text,
            GenericArray::from_slice(check),
        );
        if read.is_ok() {
            *row = ahead;
            return Some(text);
        }
    }
    None
}

/// Security 0: the same for both directions.
fn stream(key: &Block, start: &Block, text: &[u8]) -> Vec<u8> {
    let key = block(key, [0xAA; 16]);
    let mut state = *start;
    let mut result = Vec::new();
    for part in text.chunks(16) {
        state = block(&key, state);
        result.extend(part.iter().zip(state).map(|(octet, with)| octet ^ with));
    }
    result
}

fn old_check(key: &Block, start: &Block, (from, to): (u8, u8), text: &[u8]) -> Vec<u8> {
    let key = block(key, [0x55; 16]);
    let [.., length] = text.len().to_be_bytes();
    let whole = [start, &[0x81, from, to, length][..], text].concat();
    let mut state = [0; 16];
    for part in whole.chunks(16) {
        for (octet, with) in state.iter_mut().zip(part) {
            *octet ^= with;
        }
        state = block(&key, state);
    }
    state[..8].to_vec()
}

fn start(sender: [u8; 8], receiver: [u8; 8]) -> Block {
    std::array::from_fn(|place| {
        if place < 8 {
            sender[place]
        } else {
            receiver[place - 8]
        }
    })
}

/// A message of Security 0, with the number that the other one has given.
pub fn hide_old(key: &Block, way: (u8, u8), receiver: [u8; 8], plain: &[u8]) -> Vec<u8> {
    let sender = random();
    let start = start(sender, receiver);
    let text = stream(key, &start, &[&[0], plain].concat());
    let check = old_check(key, &start, way, &text);
    [&[0x98, 0x81][..], &sender, &text, &receiver[..1], &check].concat()
}

pub fn show_old(key: &Block, way: (u8, u8), receiver: [u8; 8], command: &[u8]) -> Option<Vec<u8>> {
    let sender = *command.get(2..)?.first_chunk()?;
    let text = command.get(10..command.len().checked_sub(9)?)?;
    let start = start(sender, receiver);
    if old_check(key, &start, way, text) != command[command.len() - 8..] {
        return None;
    }
    Some(stream(key, &start, text).split_off(1))
}
