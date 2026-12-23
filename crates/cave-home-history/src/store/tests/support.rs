// SPDX-License-Identifier: Apache-2.0
//! What the tests of the store share.

pub type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Numbers that look random and are the same in every run (xorshift64*).
#[derive(Debug, Clone)]
pub struct Dice(u64);

impl Dice {
    pub const fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub const fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// One of `0..sides`.
    pub fn below(&mut self, sides: i64) -> i64 {
        i64::try_from(self.next() >> 1).unwrap_or(0) % sides.max(1)
    }

    /// One of `0..len`, to choose something from a list.
    pub fn index(&mut self, len: usize) -> usize {
        let sides = i64::try_from(len).unwrap_or(i64::MAX);
        usize::try_from(self.below(sides)).unwrap_or(0)
    }

    /// Whether something happens that happens once in `times`.
    pub fn once_in(&mut self, times: i64) -> bool {
        self.below(times) == 0
    }
}
