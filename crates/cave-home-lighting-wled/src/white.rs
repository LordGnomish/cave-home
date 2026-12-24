// SPDX-License-Identifier: Apache-2.0
//! White that is made of a warm and a cold one.
//!
//! A strip is told how much white there is and how cold it is. Whoever mixes the
//! two themselves has to know how the strip does that, and whether its lights
//! have both. That is in its configuration (`/json/cfg`). What stands there, the
//! numbers of the kinds of lights and the way it mixes are from the client
//! library that Home Assistant uses (`LedConfig`, `split_white` and
//! `combine_white`, python-wled).

use serde_json::Value;
use std::ops::Range;

/// The kinds of lights with colors, a warm white and a cold one.
const WITH_BOTH: [u64; 4] = [28, 32, 34, 45];

/// The coldness in the middle, for no white at all.
const MIDDLE: u8 = 127;

/// How the lights of a device are connected, as far as its white depends on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wiring {
    /// It works out from a color how cold the white is, and nobody can say.
    is_from_color: bool,
    blend: i64,
    outputs: Vec<Output>,
}

/// The lights behind one another at one end of the device.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Output {
    lights: Range<u64>,
    has_both: bool,
}

impl Wiring {
    /// What stands about it in `text`, the configuration of a device.
    #[must_use]
    pub fn read(text: &[u8]) -> Option<Self> {
        let config: Value = serde_json::from_slice(text).ok()?;
        let lights = config.get("hw")?.get("led")?.as_object()?;
        let outputs = lights.get("ins").and_then(Value::as_array);
        let outputs = outputs.into_iter().flatten().filter(|one| one.is_object());
        let output = |one: &Value| {
            let number = |name| one.get(name).and_then(Value::as_u64).unwrap_or(0);
            let start = number("start");
            Output {
                lights: start..start.saturating_add(number("len")),
                has_both: WITH_BOTH.contains(&number("type")),
            }
        };
        Some(Self {
            is_from_color: lights.get("cr").and_then(Value::as_bool).unwrap_or(false),
            blend: lights.get("cb").and_then(Value::as_i64).unwrap_or(0),
            outputs: outputs.map(output).collect(),
        })
    }

    /// Whether all of these `lights` have a warm and a cold white next to their
    /// colors, and mix them as they are told. Of a matrix nobody knows which light
    /// is where, and so it is about all of them.
    #[must_use]
    pub fn is_mixed(&self, lights: &Range<u32>, is_matrix: bool) -> bool {
        let (first, end) = (u64::from(lights.start), u64::from(lights.end));
        let has_some = |output: &&Output| {
            is_matrix || (output.lights.start < end && first < output.lights.end)
        };
        let mut outputs = self.outputs.iter().filter(has_some).peekable();
        !self.is_from_color && outputs.peek().is_some() && outputs.all(|output| output.has_both)
    }

    /// How the two are mixed, in percent. More than 0 has both of them on in the
    /// middle, and less only one of them at each end.
    #[must_use]
    pub const fn blend(&self) -> i64 {
        self.blend
    }
}

/// How warm and how cold the lights are for `white`, from warm (0) to cold (255).
#[must_use]
pub fn split(white: u8, coldness: u8, blend: i64) -> (u8, u8) {
    // From -127 to 127 on the device.
    let blend = blend.clamp(-100, 100) * 127;
    let blend = (blend + if blend < 0 { -50 } else { 50 }) / 100;
    let coldness = i64::from(coldness);
    let (warm, cold) = if blend < 0 {
        let warm = (255 + blend - coldness) * 255 / (255 + 2 * blend);
        (warm, 255 - warm)
    } else {
        let end = 255 - blend;
        ((255 - coldness) * 255 / end, coldness * 255 / end)
    };
    let of_white = |part: i64| {
        let part = i64::from(white) * part.clamp(0, 255) / 255;
        u8::try_from(part).unwrap_or(u8::MAX)
    };
    (of_white(warm), of_white(cold))
}

/// The white, and how cold it is, that comes closest to these two. A device does
/// not have all of them.
#[must_use]
pub fn combine(warm: u8, cold: u8, blend: i64) -> (u8, u8) {
    if (warm, cold) == (0, 0) {
        return (0, MIDDLE);
    }
    let mut best = (0, MIDDLE);
    let mut closest = u16::MAX;
    for coldness in 0..=u8::MAX {
        let (full_warm, full_cold) = split(u8::MAX, coldness, blend);
        // It rounds down, so the next ones are worth a try as well.
        let near = [(warm, full_warm), (cold, full_cold)]
            .into_iter()
            .filter(|(_, full)| *full > 0)
            .flat_map(|(wanted, full)| {
                let white = i32::from(wanted) * 255 / i32::from(full);
                (white - 1..=white + 2).map(|white| white.clamp(0, 255))
            });
        for white in near {
            let white = u8::try_from(white).unwrap_or(u8::MAX);
            let (is_warm, is_cold) = split(white, coldness, blend);
            let away = u16::from(is_warm.abs_diff(warm)) + u16::from(is_cold.abs_diff(cold));
            if away < closest {
                closest = away;
                best = (white, coldness);
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the client library has it.
    #[test]
    fn white_is_split_as_a_strip_does_it() {
        for (white, coldness, blend, expected) in [
            (255, 0, 0, (255, 0)),
            (255, 255, 0, (0, 255)),
            (255, 127, 0, (128, 127)),
            (200, 100, 0, (121, 78)),
            (255, 127, 100, (255, 253)),
            (200, 60, 100, (200, 93)),
            (100, 128, 50, (66, 66)),
            (255, 127, -100, (255, 0)),
            (200, 60, -100, (200, 0)),
            (200, 130, -50, (95, 104)),
            // No strip has more than all of it.
            (90, 3, 1000, (90, 1)),
            (90, 250, -1000, (0, 90)),
        ] {
            assert_eq!(
                split(white, coldness, blend),
                expected,
                "{coldness} {blend}"
            );
        }
    }

    #[test]
    fn two_whites_become_the_one_that_is_closest() {
        for (warm, cold, blend, expected) in [
            (0, 0, 0, (0, 127)),
            (255, 0, 0, (255, 0)),
            (0, 255, 0, (255, 255)),
            (128, 127, 0, (255, 127)),
            (100, 50, 0, (150, 85)),
            (255, 255, 100, (255, 127)),
            (10, 200, 100, (200, 248)),
            (3, 250, 50, (250, 252)),
            (200, 0, -50, (200, 0)),
            // As much of both as that does not go: it is one of them.
            (255, 255, 0, (255, 0)),
            (100, 50, -100, (100, 0)),
        ] {
            assert_eq!(
                combine(warm, cold, blend),
                expected,
                "{warm} {cold} {blend}"
            );
        }
    }

    #[test]
    fn what_was_split_can_be_put_together() {
        for blend in [-100, -40, 0, 60, 100] {
            for white in (15..=255).step_by(24) {
                for coldness in (0..=255).step_by(15) {
                    let both = split(white, coldness, blend);
                    let (again, colder) = combine(both.0, both.1, blend);
                    assert_eq!(
                        split(again, colder, blend),
                        both,
                        "{white} {coldness} {blend}"
                    );
                }
            }
        }
    }
}
