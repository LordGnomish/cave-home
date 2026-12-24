// SPDX-License-Identifier: Apache-2.0
//! What a lamp makes of telegrams, one after the other, and what it says.

use super::ms;
use crate::home::light::Lamp;
use crate::home::thing::{Refusal, Thing, Voice, Wish};
use crate::installation::{self, Kind};
use crate::telegram::{GroupTelegram, Payload};
use crate::{GroupAddress, GroupService, IndividualAddress};
use cave_home_hub::command::Color;
use serde_json::{Value, json};
use std::num::NonZeroU8;
use tokio::time::Instant;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A lamp with these fields. The addresses for commands start with 1/0 here, and
/// those for states with 1/1.
struct Bench {
    lamp: Lamp,
    now: Instant,
}

impl Bench {
    fn new(fields: &str) -> Result<Self, String> {
        let text = format!("light: {{name: Lamp, {fields}}}");
        let installation = installation::from_text(&text).map_err(|all| format!("{all:?}"))?;
        let entity = installation.entities.into_iter().next();
        match entity.map(|entity| entity.kind) {
            Some(Kind::Light(light)) => Ok(Self {
                lamp: Lamp::new(*light),
                now: Instant::now(),
            }),
            other => Err(format!("{other:?}")),
        }
    }

    /// Somebody says `payload` to `group`. Whether the home hears of it at once.
    fn says(&mut self, group: &str, payload: Payload) -> Result<bool, crate::KnxError> {
        let telegram = GroupTelegram {
            source: IndividualAddress::from_raw(0x1101),
            destination: GroupAddress::parse(group)?,
            service: GroupService::Write,
            payload,
        };
        Ok(self.lamp.hear(&telegram, Voice::Other, self.now).is_news)
    }

    fn turns(&mut self, group: &str, is_on: bool) -> Result<bool, crate::KnxError> {
        self.says(group, Payload::Small(u8::from(is_on)))
    }

    fn tells(&mut self, group: &str, bytes: &[u8]) -> Result<bool, crate::KnxError> {
        self.says(group, Payload::Bytes(bytes.to_vec()))
    }

    fn state(&self) -> Option<String> {
        self.lamp.shown(self.now).0
    }

    fn shows(&self, name: &str) -> Value {
        let attributes = self.lamp.shown(self.now).1;
        attributes.get(name).cloned().unwrap_or_default()
    }

    /// What it sends to go on like this: the groups and the bytes.
    fn goes_on(
        &mut self,
        color: Option<Color>,
        brightness: Option<u8>,
    ) -> Result<Vec<(String, Payload)>, Refusal> {
        let brightness = brightness.and_then(NonZeroU8::new);
        let say = self.lamp.wish(&Wish::On { brightness, color }, self.now)?;
        let say = say.into_iter();
        Ok(say.map(|say| (say.to.to_string(), say.value)).collect())
    }
}

fn sent(all: &[Told<'_>]) -> Vec<(String, Payload)> {
    let all = all.iter();
    all.map(|(group, bytes)| ((*group).to_owned(), Payload::Bytes(bytes.to_vec())))
        .collect()
}

/// A group and what is told there.
type Told<'a> = (&'a str, &'a [u8]);

const DIMMERS: &str = "individual_colors: {red: {brightness_address: 1/0/1}, green: \
                       {brightness_address: 1/0/2}, blue: {brightness_address: 1/0/3}}";
const WARM: [u8; 2] = [0x0b, 0xb8];

/// The home hears of a color when it is complete.
#[test]
fn three_dimmers_are_one_color() -> TestResult {
    let mut bench = Bench::new(DIMMERS)?;
    let start = bench.now;
    assert_eq!(bench.lamp.next_at(start), None);
    assert!(!bench.tells("1/0/1", &[9])?);
    assert!(!bench.tells("1/0/2", &[9])?);
    assert!(bench.tells("1/0/3", &[9])?);
    assert_eq!(bench.lamp.next_at(start), None);
    // Only one of them has changed.
    bench.now = start + ms(1000);
    assert!(!bench.tells("1/0/1", &[7])?);
    bench.now += ms(50);
    assert!(!bench.tells("1/0/1", &[8])?);
    let due = start + ms(1200);
    assert_eq!(bench.lamp.next_at(bench.now), Some(due));
    assert_eq!(bench.lamp.due(due), Vec::new());
    assert_eq!(bench.lamp.next_at(due), None);
    assert_eq!(bench.shows("brightness"), 9);
    // Nothing is due for a bus that is gone.
    assert!(!bench.tells("1/0/1", &[7])?);
    bench.lamp.forget(bench.now);
    assert_eq!(bench.lamp.next_at(due), None);
    assert_eq!(bench.state(), None);
    Ok(())
}

#[test]
fn a_lamp_of_dimmers_is_on_if_one_of_them_is() -> TestResult {
    let mut bench = Bench::new(DIMMERS)?;
    bench.tells("1/0/1", &[0])?;
    assert_eq!(bench.state().as_deref(), Some("off"));
    bench.tells("1/0/2", &[1])?;
    assert_eq!(bench.state().as_deref(), Some("on"));
    Ok(())
}

/// The switch for all of them has the last word.
#[test]
fn a_switch_for_all_dimmers() -> TestResult {
    let mut bench = Bench::new(&format!("address: 1/0/9, state_address: 1/1/9, {DIMMERS}"))?;
    bench.tells("1/0/1", &[9])?;
    assert_eq!(bench.state().as_deref(), Some("on"));
    bench.turns("1/1/9", false)?;
    assert_eq!(bench.state().as_deref(), Some("off"));
    Ok(())
}

/// Each with a switch of its own; that of green tells how it is.
#[test]
fn dimmers_with_switches() -> TestResult {
    let mut bench = Bench::new(
        "individual_colors: {red: {address: 1/0/1, brightness_address: 1/0/2}, green: {address: \
         1/0/3, state_address: 1/1/3, brightness_address: 1/0/4}, blue: {brightness_address: \
         1/0/5}}",
    )?;
    bench.tells("1/0/2", &[255])?;
    bench.tells("1/0/4", &[255])?;
    bench.tells("1/0/5", &[255])?;
    bench.turns("1/0/1", false)?;
    bench.turns("1/1/3", true)?;
    assert_eq!(bench.shows("rgb_color"), json!([0, 255, 255]));
    // Red goes on with a brightness, and green says itself whether it is on.
    bench.tells("1/0/2", &[255])?;
    bench.turns("1/1/3", false)?;
    bench.tells("1/0/4", &[255])?;
    assert_eq!(bench.shows("rgb_color"), json!([255, 0, 255]));
    bench.lamp.forget(bench.now);
    bench.tells("1/0/4", &[255])?;
    bench.tells("1/0/5", &[255])?;
    bench.tells("1/0/2", &[9])?;
    assert_eq!(bench.shows("brightness"), 255);
    assert_eq!(bench.shows("rgb_color"), json!([9, 255, 255]));
    Ok(())
}

/// Without groups that tell a state, whatever is said last counts, also if it is
/// the same as before.
#[test]
fn what_is_said_last_is_chosen() -> TestResult {
    let (red, point) = ([255, 0, 0], [0x80, 0, 0x66, 0x66, 200, 3]);
    let colors: [(&str, &str, &[u8]); 2] = [
        ("color_address", "rgb", &red),
        ("xyy_address", "xy", &point),
    ];
    for (field, mode, color) in colors {
        let mut bench = Bench::new(&format!(
            "address: 1/0/1, color_temperature_address: 1/0/2, {field}: 1/0/3"
        ))?;
        bench.turns("1/0/1", true)?;
        assert_eq!(bench.shows("color_mode"), "color_temp");
        for _ in 0..2 {
            bench.tells("1/0/3", color)?;
            assert_eq!(bench.shows("color_mode"), mode);
            bench.tells("1/0/2", &WARM)?;
            assert_eq!(bench.shows("color_mode"), "color_temp");
            assert_eq!(bench.shows("color_temp_kelvin"), 3000);
            assert_eq!(bench.shows("rgb_color"), json!([255, 177, 110]));
        }
    }
    Ok(())
}

/// A state that is told again, by a lamp that does so every few minutes, chooses
/// nothing.
#[test]
fn a_state_that_is_told_again_chooses_nothing() -> TestResult {
    let (red, point) = ([255, 0, 0], [0x80, 0, 0x66, 0x66, 200, 3]);
    let colors: [(&str, &str, &[u8]); 2] = [("color", "rgb", &red), ("xyy", "xy", &point)];
    for (field, mode, color) in colors {
        let mut bench = Bench::new(&format!(
            "address: 1/0/1, color_temperature_address: 1/0/2, color_temperature_state_address: \
             1/1/2, {field}_address: 1/0/3, {field}_state_address: 1/1/3"
        ))?;
        bench.turns("1/0/1", true)?;
        bench.tells("1/1/3", color)?;
        assert_eq!(bench.shows("color_mode"), mode);
        bench.tells("1/1/2", &WARM)?;
        assert_eq!(bench.shows("color_mode"), "color_temp");
        bench.tells("1/1/3", color)?;
        assert_eq!(bench.shows("color_mode"), "color_temp");
    }
    Ok(())
}

/// The brightness in a color says nothing about the color, and one part of it is
/// enough to choose it.
#[test]
fn parts_of_a_color() -> TestResult {
    let white = "address: 1/0/1, color_temperature_address: 1/0/2";
    let mut bench = Bench::new(&format!("{white}, xyy_address: 1/0/3"))?;
    bench.tells("1/0/3", &[0x80, 0, 0x66, 0x66, 200, 3])?;
    // Only the point.
    bench.tells("1/0/3", &[0x40, 0, 0x66, 0x66, 9, 2])?;
    assert_eq!(bench.shows("brightness"), 200);
    bench.tells("1/0/2", &WARM)?;
    bench.tells("1/0/3", &[0, 0, 0, 0, 9, 1])?;
    assert_eq!(bench.shows("color_mode"), "color_temp");

    let mut bench = Bench::new(&format!(
        "{white}, brightness_address: 1/0/5, hue_address: 1/0/3, saturation_address: 1/0/4"
    ))?;
    bench.turns("1/0/1", true)?;
    bench.tells("1/0/4", &[255])?;
    assert_eq!(bench.shows("color_mode"), "hs");
    assert_eq!(bench.shows("hs_color"), Value::Null);

    let mut bench = Bench::new(&format!("{white}, {DIMMERS}").replace("1/0/1, c", "1/0/9, c"))?;
    bench.turns("1/0/9", true)?;
    bench.tells("1/0/3", &[1])?;
    assert_eq!(bench.shows("color_mode"), "rgb");
    Ok(())
}

/// Some lamps say so while they show a color.
#[test]
fn a_white_of_nothing_is_none() -> TestResult {
    let mut bench = Bench::new("address: 1/0/1, color_temperature_address: 1/0/2")?;
    bench.tells("1/0/2", &[0, 0])?;
    // Nor does a lamp that is off show one.
    bench.turns("1/0/1", true)?;
    assert_eq!(bench.shows("color_temp_kelvin"), Value::Null);
    bench.tells("1/0/2", &WARM)?;
    assert_eq!(bench.shows("color_temp_kelvin"), 3000);
    bench.turns("1/0/1", false)?;
    assert_eq!(bench.shows("color_temp_kelvin"), Value::Null);
    assert_eq!(bench.shows("hs_color"), Value::Null);
    Ok(())
}

/// With a brightness of its own, a color is told and shown as it is.
#[test]
fn a_color_and_a_brightness() -> TestResult {
    let both = "address: 1/0/1, brightness_address: 1/0/2";
    let mut bench = Bench::new(&format!("{both}, color_address: 1/0/3"))?;
    bench.turns("1/0/1", true)?;
    bench.tells("1/0/3", &[10, 20, 0])?;
    assert_eq!(bench.shows("rgb_color"), json!([10, 20, 0]));
    // A color that is black is no lamp that is off.
    bench.tells("1/0/3", &[0, 0, 0])?;
    assert_eq!(bench.state().as_deref(), Some("on"));

    // One that is dark goes on in white.
    let mut bench = Bench::new("address: 1/0/1, color_address: 1/0/3")?;
    bench.tells("1/0/3", &[0, 0, 0])?;
    bench.turns("1/0/1", true)?;
    assert_eq!(bench.shows("rgb_color"), json!([0, 0, 0]));
    let white = sent(&[("1/0/3", &[7, 7, 7])]);
    assert_eq!(bench.goes_on(None, Some(7)), Ok(white));

    let mut bench = Bench::new(&format!("{both}, xyy_address: 1/0/3"))?;
    let xy = Some(Color::Xy(0.5, 0.4));
    assert_eq!(
        bench.goes_on(xy, Some(9)),
        Ok(sent(&[
            ("1/0/3", &[0x80, 0, 0x66, 0x66, 0, 2]),
            ("1/0/2", &[9]),
        ]))
    );
    Ok(())
}

/// To the nearest step there is on the bus.
#[test]
fn a_hue_and_a_saturation() -> TestResult {
    let mut bench = Bench::new(
        "address: 1/0/1, brightness_address: 1/0/2, hue_address: 1/0/3, saturation_address: 1/0/4",
    )?;
    let color = Some(Color::Hs(359.9, 49.6));
    let expected = sent(&[("1/0/3", &[255]), ("1/0/4", &[128]), ("1/0/2", &[9])]);
    assert_eq!(bench.goes_on(color, Some(9)), Ok(expected));
    Ok(())
}

/// A lamp that nobody knows to be on is switched on, unless what it is told does
/// that.
#[test]
fn switched_on_if_need_be() -> TestResult {
    let on = ("1/0/1".to_owned(), Payload::Small(1));
    let (red, xy) = (Color::Rgb(255, 0, 0), Color::Xy(0.5, 0.4));
    let point = [0x80, 0, 0x66, 0x66, 0, 2];
    let mut bench = Bench::new("address: 1/0/1, xyy_address: 1/0/3")?;
    let mut expected = sent(&[("1/0/3", &point)]);
    expected.push(on);
    assert_eq!(bench.goes_on(Some(xy), None), Ok(expected));
    bench.turns("1/0/1", true)?;
    let expected = sent(&[("1/0/3", &point)]);
    assert_eq!(bench.goes_on(Some(xy), None), Ok(expected));

    // The brightness is in the color: that of last time, and all of it if it was
    // dark.
    let mut bench = Bench::new("address: 1/0/1, state_address: 1/1/1, color_address: 1/0/3")?;
    for (told, brightness) in [(100, 100), (0, 255)] {
        bench.tells("1/0/3", &[0, 0, told])?;
        let expected = sent(&[("1/0/3", &[brightness, 0, 0])]);
        assert_eq!(bench.goes_on(Some(red), None), Ok(expected));
        // Only the lamp itself says that it is on.
        assert_eq!(bench.state(), None);
    }
    Ok(())
}

/// What cannot be is refused, and nothing is sent.
#[test]
fn colors_it_has_not() -> TestResult {
    let mut bench = Bench::new("address: 1/0/1, color_address: 1/0/3")?;
    for color in [
        Color::Kelvin(3000),
        Color::Xy(0.5, 0.4),
        Color::Rgbw(1, 2, 3, 4),
    ] {
        let refused = bench.goes_on(Some(color), None);
        assert_eq!(refused, Err(Refusal::NotSupported));
    }
    // It can be heard, and not told.
    let mut bench = Bench::new("address: 1/0/1, color_state_address: 1/1/3")?;
    let refused = bench.goes_on(Some(Color::Rgb(1, 2, 3)), None);
    assert_eq!(refused, Err(Refusal::NotSupported));
    Ok(())
}

/// Nothing of what was known is shown after the bus was gone.
#[test]
fn colors_are_forgotten() -> TestResult {
    let kinds: [(&str, &[Told<'_>]); 4] = [
        ("color_address: 1/0/3", &[("1/0/3", &[1, 2, 3])]),
        ("xyy_address: 1/0/3", &[("1/0/3", &[1, 0, 1, 0, 9, 3])]),
        (
            "brightness_address: 1/0/2, hue_address: 1/0/3, saturation_address: 1/0/4",
            &[("1/0/3", &[1]), ("1/0/4", &[1])],
        ),
        ("color_temperature_address: 1/0/3", &[("1/0/3", &WARM)]),
    ];
    for (fields, telegrams) in kinds {
        let mut bench = Bench::new(&format!("address: 1/0/1, {fields}"))?;
        for (group, bytes) in telegrams {
            bench.tells(group, bytes)?;
        }
        bench.turns("1/0/1", true)?;
        assert_ne!(bench.shows("hs_color"), Value::Null, "{fields}");
        bench.lamp.forget(bench.now);
        assert_eq!(bench.state(), None);
        bench.turns("1/0/1", true)?;
        // One half of a color is none.
        if let [_, (group, bytes)] = telegrams {
            bench.tells(group, bytes)?;
        }
        assert_eq!(bench.shows("hs_color"), Value::Null, "{fields}");
        assert_eq!(bench.shows("brightness"), Value::Null, "{fields}");
    }
    Ok(())
}
