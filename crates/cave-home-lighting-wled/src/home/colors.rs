// SPDX-License-Identifier: Apache-2.0
//! White from warm to cold: in Kelvin in the home, and from 0 to 255 for most
//! strips.

/// The coldest and the warmest white, in Kelvin. A strip does not know which
/// ones it has; these are those of Home Assistant (`components/wled/const.py`).
pub const WARMEST: u16 = 2000;
pub const COLDEST: u16 = 6535;

/// The white of a strip in Kelvin, for what it calls it: from 0 to 255, or in
/// Kelvin already.
pub fn kelvin(said: u16) -> u16 {
    if said > u16::from(u8::MAX) {
        return said;
    }
    let span = u32::from(COLDEST - WARMEST);
    let above = u32::from(said) * span / u32::from(u8::MAX);
    WARMEST + u16::try_from(above).unwrap_or(0)
}

/// What a strip calls the white of `kelvin`, if it calls the one it has now
/// `now`.
pub fn temperature(kelvin: u16, now: Option<u16>) -> u16 {
    let kelvin = kelvin.clamp(WARMEST, COLDEST);
    if now.is_some_and(|now| now > u16::from(u8::MAX)) {
        return kelvin;
    }
    let above = u32::from(kelvin - WARMEST) * u32::from(u8::MAX);
    u16::try_from(above / u32::from(COLDEST - WARMEST)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn white_goes_from_warm_to_cold() {
        assert_eq!((kelvin(0), kelvin(255)), (2000, 6535));
        assert_eq!(kelvin(127), 4258);
        assert_eq!(kelvin(3000), 3000);
        assert_eq!(
            (temperature(2000, None), temperature(6535, Some(3))),
            (0, 255)
        );
        assert_eq!(
            (temperature(1, None), temperature(u16::MAX, None)),
            (0, 255)
        );
        assert_eq!(temperature(4000, Some(127)), 112);
        assert_eq!(temperature(4000, Some(2700)), 4000);
        assert_eq!(temperature(1000, Some(2700)), 2000);
    }
}
