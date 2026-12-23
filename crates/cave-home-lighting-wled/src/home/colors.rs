// SPDX-License-Identifier: Apache-2.0
//! Colors with and without white, as Home Assistant turns one into the other
//! (`color_rgb_to_rgbw`, `color_rgbw_to_rgb`, `util/color.py`, release
//! 2026.5.2), and white from warm to cold.

/// The coldest and the warmest white, in Kelvin. A strip does not know which
/// ones it has; these are those of Home Assistant (`components/wled/const.py`).
pub const WARMEST: u16 = 2000;
pub const COLDEST: u16 = 6535;

/// The color `rgb` for a strip that has white lights as well: they do what red,
/// green and blue have in common.
pub fn with_white([red, green, blue]: [u8; 3]) -> [u8; 4] {
    let white = red.min(green).min(blue);
    let color = [red - white, green - white, blue - white, white];
    as_bright(color.map(u16::from), red.max(green).max(blue))
}

/// The color `rgbw` for a strip without white lights, and for the eye.
pub fn without_white([red, green, blue, white]: [u8; 4]) -> [u8; 3] {
    let color = [red, green, blue].map(|part| u16::from(part) + u16::from(white));
    as_bright(color, red.max(green).max(blue).max(white))
}

/// `color` with `brightest` as its largest part.
fn as_bright<const N: usize>(color: [u16; N], brightest: u8) -> [u8; N] {
    let most = color.iter().copied().max().map_or(0, u32::from);
    color.map(|part| {
        let part = (u32::from(part) * u32::from(brightest) + most / 2).checked_div(most);
        part.and_then(|part| u8::try_from(part).ok()).unwrap_or(0)
    })
}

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
    fn white_lights_do_what_the_colors_have_in_common() {
        assert_eq!(with_white([255, 255, 255]), [0, 0, 0, 255]);
        assert_eq!(with_white([255, 0, 0]), [255, 0, 0, 0]);
        assert_eq!(with_white([255, 128, 128]), [253, 0, 0, 255]);
        assert_eq!(with_white([0, 0, 0]), [0; 4]);
    }

    #[test]
    fn a_strip_without_white_mixes_it() {
        assert_eq!(without_white([0, 0, 0, 200]), [200, 200, 200]);
        assert_eq!(without_white([255, 0, 0, 0]), [255, 0, 0]);
        assert_eq!(without_white([255, 0, 0, 255]), [255, 128, 128]);
        assert_eq!(without_white([0; 4]), [0; 3]);
    }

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
