// SPDX-License-Identifier: Apache-2.0
//! Cases that are drawn, where nobody can go through all of them.

/// Numbers that look like chance and are the same in every run (xorshift, 64
/// bits: Marsaglia, "Xorshift RNGs", 2003).
pub struct Drawn(u64);

impl Drawn {
    /// Another `seed` draws other numbers.
    pub const fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    pub const fn number(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// One of the numbers below `end`, which is not 0.
    pub const fn below(&mut self, end: u64) -> u64 {
        // The lowest bits look least like chance.
        (self.number() >> 11) % end
    }

    /// So many digits.
    pub fn digits(&mut self, count: usize) -> String {
        let digits = (0..count).map(|_| self.below(10).to_string());
        digits.collect()
    }
}
