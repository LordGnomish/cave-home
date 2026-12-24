// SPDX-License-Identifier: Apache-2.0
//! What both kinds of security are made of, on top of AES-128.

use aes::Aes128;
use aes::cipher::consts::{U8, U13};
use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockEncrypt as _, KeyInit as _};
use ccm::Ccm;
use ccm::aead::{Aead as _, Payload};

pub type Block = [u8; 16];

/// AES-CCM as Security 2 has it: 13 octets that are used once, and a check
/// value of 8.
type Sealer = Ccm<Aes128, U8, U13>;

/// One block, encrypted.
pub fn block(key: &Block, block: Block) -> Block {
    let mut block = GenericArray::from(block);
    Aes128::new(key.into()).encrypt_block(&mut block);
    block.into()
}

fn xor(block: &mut Block, with: &[u8]) {
    for (octet, with) in block.iter_mut().zip(with) {
        *octet ^= with;
    }
}

/// AES-CMAC, RFC 4493.
pub fn cmac(key: &Block, message: &[u8]) -> Block {
    /// The block for the end, "`Generate_Subkey`".
    const fn double(block: Block) -> Block {
        let number = u128::from_be_bytes(block);
        let carry = if number >> 127 == 1 { 0x87 } else { 0 };
        ((number << 1) ^ carry).to_be_bytes()
    }
    let whole = double(block(key, [0; 16]));
    let at_the_end = message.len().saturating_sub(1) / 16 * 16;
    let (blocks, end) = message.split_at(at_the_end);
    let mut state = [0; 16];
    for part in blocks.chunks(16) {
        xor(&mut state, part);
        state = block(key, state);
    }
    xor(&mut state, end);
    if end.len() == 16 {
        xor(&mut state, &whole);
    } else {
        state[end.len()] ^= 0x80;
        xor(&mut state, &double(whole));
    }
    block(key, state)
}

/// Encrypt `plain`, with a check value over it and over `open`.
pub fn seal(key: &Block, once: &[u8; 13], open: &[u8], plain: &[u8]) -> Vec<u8> {
    let payload = Payload {
        msg: plain,
        aad: open,
    };
    // It refuses only what is longer than 64 KiB.
    Sealer::new(key.into())
        .encrypt(once.into(), payload)
        .unwrap_or_default()
}

/// Decrypt what [`seal`] has made; `None` if it is not that.
pub fn unseal(key: &Block, once: &[u8; 13], open: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    let payload = Payload {
        msg: sealed,
        aad: open,
    };
    Sealer::new(key.into()).decrypt(once.into(), payload).ok()
}

/// The numbers two devices make alike from the same beginning: `CTR_DRBG` with
/// AES-128 and without a derivation function, NIST SP 800-90A, 10.2.1.
#[derive(Clone)]
pub struct Numbers {
    key: Block,
    counter: u128,
}

impl Numbers {
    pub fn new(entropy: &[u8; 32], personal: &[u8; 32]) -> Self {
        let mut numbers = Self {
            key: [0; 16],
            counter: 0,
        };
        let mut seed = *entropy;
        for (octet, with) in seed.iter_mut().zip(personal) {
            *octet ^= with;
        }
        numbers.update(&seed);
        numbers
    }

    fn block(&mut self) -> Block {
        self.counter = self.counter.wrapping_add(1);
        block(&self.key, self.counter.to_be_bytes())
    }

    fn update(&mut self, with: &[u8; 32]) {
        let (mut key, mut counter) = (self.block(), self.block());
        xor(&mut key, &with[..16]);
        xor(&mut counter, &with[16..]);
        self.key = key;
        self.counter = u128::from_be_bytes(counter);
    }

    pub fn next(&mut self) -> Block {
        let block = self.block();
        self.update(&[0; 32]);
        block
    }
}

/// AES-128 in output feedback mode, NIST SP 800-38A, 6.4: the same for both
/// directions.
pub fn feedback(key: &Block, start: Block, data: &[u8]) -> Vec<u8> {
    let mut state = start;
    let mut result = data.to_vec();
    for part in result.chunks_mut(16) {
        state = block(key, state);
        for (octet, with) in part.iter_mut().zip(state) {
            *octet ^= with;
        }
    }
    result
}

/// The last block of `data` in cipher block chaining mode, filled up with
/// zeros.
pub fn chained(key: &Block, data: &[u8]) -> Block {
    data.chunks(16).fold([0; 16], |mut state, part| {
        xor(&mut state, part);
        block(key, state)
    })
}

/// Whether both are the same. It takes as long for every answer.
pub fn is_same(one: &[u8], other: &[u8]) -> bool {
    let differ = one
        .iter()
        .zip(other)
        .fold(0, |differ, (one, other)| differ | (one ^ other));
    one.len() == other.len() && std::hint::black_box(differ) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 4493, section 4.
    #[test]
    fn check_values_are_those_of_the_rfc() {
        const KEY: Block = 0x2b7e_1516_28ae_d2a6_abf7_1588_09cf_4f3c_u128.to_be_bytes();
        const MESSAGE: [u128; 4] = [
            0x6bc1_bee2_2e40_9f96_e93d_7e11_7393_172a,
            0xae2d_8a57_1e03_ac9c_9eb7_6fac_45af_8e51,
            0x30c8_1c46_a35c_e411_e5fb_c119_1a0a_52ef,
            0xf69f_2445_df4f_9b17_ad2b_417b_e66c_3710,
        ];
        let message: Vec<u8> = MESSAGE.iter().flat_map(|part| part.to_be_bytes()).collect();
        for (length, expected) in [
            (0, 0xbb1d_6929_e959_3728_7fa3_7d12_9b75_6746_u128),
            (16, 0x070a_16b4_6b4d_4144_f79b_dd9d_d04a_287c),
            (40, 0xdfa6_6747_de9a_e630_30ca_3261_1497_c827),
            (64, 0x51f0_bebf_7e3b_9d92_fc49_7417_7936_3cfe),
        ] {
            let value = cmac(&KEY, &message[..length]);
            assert_eq!(u128::from_be_bytes(value), expected, "{length}");
        }
    }

    #[test]
    fn what_was_changed_is_not_decrypted() {
        let sealed = seal(&[1; 16], &[2; 13], &[3], &[4, 5]);
        assert_eq!(sealed.len(), 10);
        assert_eq!(unseal(&[1; 16], &[2; 13], &[3], &sealed), Some(vec![4, 5]));
        assert_eq!(unseal(&[1; 16], &[2; 13], &[4], &sealed), None);
        let mut other = sealed;
        other[9] ^= 1;
        assert_eq!(unseal(&[1; 16], &[2; 13], &[3], &other), None);
        assert_eq!(unseal(&[1; 16], &[2; 13], &[3], &[]), None);
    }

    #[test]
    fn the_same_is_as_long_and_has_the_same_octets() {
        assert!(is_same(&[1, 2], &[1, 2]));
        assert!(!is_same(&[1, 2], &[1, 3]) && !is_same(&[1, 2], &[1]));
    }
}
