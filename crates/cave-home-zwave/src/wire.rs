// SPDX-License-Identifier: Apache-2.0
//! Reading a body octet by octet, and the lists that are written as bits.

use crate::error::{ZwaveError, ZwaveResult};

/// The octets of a command after its class and its number.
#[derive(Clone, Copy)]
pub(super) struct Body<'a> {
    octets: &'a [u8],
    read: usize,
}

impl<'a> Body<'a> {
    /// The class and the number of the command, which stand before the body.
    const HEADER: usize = 2;

    pub(super) const fn new(octets: &'a [u8]) -> Self {
        Self { octets, read: 0 }
    }

    /// What has not been read yet.
    pub(super) fn rest(&self) -> &'a [u8] {
        self.octets.get(self.read..).unwrap_or_default()
    }

    /// The same, if there is anything.
    pub(super) fn some(&self) -> ZwaveResult<&'a [u8]> {
        let mut ahead = *self;
        ahead.octet()?;
        Ok(self.rest())
    }

    /// The next octet, if there is one.
    pub(super) fn if_any(&mut self) -> Option<u8> {
        let octet = self.octets.get(self.read).copied()?;
        self.read += 1;
        Some(octet)
    }

    /// The next octet, which has to be there.
    pub(super) fn octet(&mut self) -> ZwaveResult<u8> {
        self.octets(1).map(|octets| octets[0])
    }

    /// The next `count` octets, which have to be there.
    pub(super) fn octets(&mut self, count: usize) -> ZwaveResult<&'a [u8]> {
        let end = self.read + count;
        let octets = self
            .octets
            .get(self.read..end)
            .ok_or(ZwaveError::Truncated {
                need: Self::HEADER + end,
                got: Self::HEADER + self.octets.len(),
            })?;
        self.read = end;
        Ok(octets)
    }
}

/// The numbers whose bits are set; the lowest bit of the first octet stands for
/// `first`.
pub(super) fn numbers_of(mask: &[u8], first: u8) -> Vec<u8> {
    (first..=u8::MAX)
        .zip(
            mask.iter()
                .flat_map(|octet| (0..8).map(move |bit| octet >> bit & 1 == 1)),
        )
        .filter_map(|(number, set)| set.then_some(number))
        .collect()
}

/// The bits for `numbers`, in as few octets as hold them and in one at least.
/// A number below `first` has no bit.
pub(super) fn mask_of(numbers: &[u8], first: u8) -> Vec<u8> {
    let mut mask = vec![0];
    for place in numbers
        .iter()
        .filter_map(|number| number.checked_sub(first))
    {
        let octet = usize::from(place / 8);
        if mask.len() <= octet {
            mask.resize(octet + 1, 0);
        }
        mask[octet] |= 1 << (place % 8);
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_and_numbers_are_the_same_list() {
        for (mask, first, numbers) in [
            (vec![0x1B], 1, vec![1, 2, 4, 5]),
            (vec![0x02, 0x14], 0, vec![1, 10, 12]),
            (vec![0x00], 1, vec![]),
        ] {
            assert_eq!(numbers_of(&mask, first), numbers);
            assert_eq!(mask_of(&numbers, first), mask);
        }
        assert_eq!(mask_of(&[0, 1], 1), [0x01], "nothing stands for zero here");
        assert_eq!(numbers_of(&[0xFF; 40], 0).len(), 256);
    }

    #[test]
    fn a_body_that_ends_too_early_says_how_long_it_should_be() -> ZwaveResult<()> {
        let mut body = Body::new(&[1, 2, 3]);
        assert_eq!(body.octet()?, 1);
        assert_eq!(
            body.octets(3),
            Err(ZwaveError::Truncated { need: 6, got: 5 })
        );
        assert_eq!(body.rest(), [2, 3], "nothing is lost when it was too short");
        assert_eq!(
            (body.if_any(), body.if_any(), body.if_any()),
            (Some(2), Some(3), None)
        );
        Ok(())
    }
}
