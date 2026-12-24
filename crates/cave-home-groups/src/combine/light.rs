// SPDX-License-Identifier: Apache-2.0
//! Several lamps as one: as bright and of the colour that they have together.

use super::{Members, Mode, Shown, attributes, average, features_of, most_of, on_or_off, whole};
use cave_home_hub::Attributes;
use cave_home_hub::color::{self, Whites};
use cave_home_hub::feature::light::{EFFECT, FLASH, TRANSITION};
use serde_json::{Value, json};

/// The ways to show a colour.
const COLORED: [&str; 5] = ["hs", "xy", "rgb", "rgbw", "rgbww"];

/// What a lamp says that has not said what it can.
const WARMEST: u32 = 2000;
const COLDEST: u32 = 6500;

pub fn light(members: &Members<'_>, mode: Mode) -> Shown {
    let lit = members.0.iter().filter(|one| one.state == "on").copied();
    let lit = Members(lit.collect());
    let state = || mode.of(members.0.iter().map(|one| one.state == "on"));
    let is_on = members.are_known(mode).then(state);

    let modes = modes(members);
    let has = |mode: &str| modes.iter().any(|known| known == mode);
    let is_colored = COLORED.iter().any(|mode| has(mode));
    let is_white = has("color_temp");
    let is_dimmed = is_colored || is_white || has("brightness") || has("white");
    let features = members.0.iter().map(|one| features_of(one));
    let features = features.fold(0, |all, one| all | one);
    let features = features & u64::from(EFFECT | FLASH | TRANSITION);

    let whites = Whites {
        warmest: kelvin(members, "min_color_temp_kelvin", f64::min).unwrap_or(WARMEST),
        coldest: kelvin(members, "max_color_temp_kelvin", f64::max).unwrap_or(COLDEST),
    };
    let mut shown = attributes([
        ("supported_features", Some(json!(features))),
        ("supported_color_modes", Some(json!(modes))),
        ("icon", Some(json!("mdi:lightbulb-group"))),
        (
            "min_color_temp_kelvin",
            is_white.then(|| json!(whites.warmest)),
        ),
        (
            "max_color_temp_kelvin",
            is_white.then(|| json!(whites.coldest)),
        ),
    ]);
    let has_effects = features & u64::from(EFFECT) != 0;
    if has_effects {
        let effects = effects(members);
        if !effects.is_empty() {
            shown.insert("effect_list".to_owned(), json!(effects));
        }
    }
    if is_on == Some(true) {
        let color_mode = color_mode(&lit, &modes);
        let is_bright = !matches!(color_mode.as_str(), "onoff" | "unknown");
        shown.extend(attributes([
            ("effect", lit.most("effect").filter(|_| has_effects)),
            (
                "brightness",
                lit.mean("brightness").filter(|_| is_dimmed && is_bright),
            ),
            (
                "color_temp_kelvin",
                lit.mean("color_temp_kelvin")
                    .filter(|_| is_white && color_mode == "color_temp"),
            ),
        ]));
        if is_colored || is_white {
            shown.extend(colors(&lit, &color_mode, whites));
        }
        shown.insert("color_mode".to_owned(), json!(color_mode));
    }
    Shown {
        is_available: members.is_available(),
        state: is_on.map(on_or_off),
        attributes: shown,
    }
}

/// The warmest or the coldest white that any of them has said.
fn kelvin(members: &Members<'_>, name: &str, of_two: fn(f64, f64) -> f64) -> Option<u32> {
    let numbers = members.numbers(name).into_iter();
    numbers.reduce(of_two).map(kelvins)
}

fn kelvins(number: f64) -> u32 {
    u32::try_from(whole(number)).unwrap_or_default()
}

/// All the ways in which any of them can be asked for a colour. Whoever can do
/// more can be switched and dimmed as well, and does not say so.
fn modes(members: &Members<'_>) -> Vec<String> {
    let mut modes: Vec<String> = Vec::new();
    for list in members.values("supported_color_modes") {
        let words = list.as_array().into_iter().flatten();
        modes.extend(words.filter_map(Value::as_str).map(str::to_owned));
    }
    modes.sort_unstable();
    modes.dedup();
    for least in ["onoff", "brightness"] {
        if modes.len() > 1 {
            modes.retain(|mode| mode != least);
        }
    }
    if modes.is_empty() {
        modes.push("onoff".to_owned());
    }
    modes
}

/// The effects of all of them. The one that is none comes first.
fn effects(members: &Members<'_>) -> Vec<String> {
    let mut effects: Vec<String> = Vec::new();
    for list in members.values("effect_list") {
        let words = list.as_array().into_iter().flatten();
        effects.extend(words.filter_map(Value::as_str).map(str::to_owned));
    }
    effects.sort_unstable();
    effects.dedup();
    if let Some(place) = effects.iter().position(|effect| effect == "None") {
        let none = effects.remove(place);
        effects.insert(0, none);
    }
    effects
}

/// The way in which most of those that are `lit` show their colour. One that
/// says more goes before one that is only dimmed, and that before one that is
/// only on.
fn color_mode(lit: &Members<'_>, modes: &[String]) -> String {
    let all = lit.values("color_mode");
    if all.is_empty() {
        return "unknown".to_owned();
    }
    let is = |value: &Value, word: &str| value.as_str() == Some(word);
    let is_least = |value: &Value| is(value, "onoff") || is(value, "brightness");
    let more: Vec<&Value> = all.iter().copied().filter(|mode| !is_least(mode)).collect();
    if let Some(most) = most_of(&more).and_then(Value::as_str) {
        return most.to_owned();
    }
    let known = |word: &str| modes.iter().any(|mode| mode == word);
    let least = ["brightness", "onoff"].into_iter();
    let mut least = least.filter(|word| known(word) && all.iter().any(|mode| is(mode, word)));
    let first = modes.first().map_or("unknown", String::as_str);
    least.next().unwrap_or(first).to_owned()
}

/// The numbers of the colour `name`, in the middle of all that are `lit`.
fn numbers<const N: usize>(lit: &Members<'_>, name: &str) -> Option<[f64; N]> {
    let read = |value: &Value| -> Option<[f64; N]> {
        let numbers: Option<Vec<f64>> = value.as_array()?.iter().map(Value::as_f64).collect();
        numbers?.try_into().ok()
    };
    let all = lit.values(name).into_iter();
    let all: Vec<[f64; N]> = all.filter_map(read).collect();
    if let [only] = all.as_slice() {
        return Some(*only);
    }
    let mut middle = [0.0; N];
    for (place, value) in middle.iter_mut().enumerate() {
        let column: Vec<f64> = all.iter().map(|one| one[place]).collect();
        *value = average(&column);
    }
    (!all.is_empty()).then_some(middle)
}

/// The hue in the middle of all, which is on a circle, and the saturation.
fn hue_and_saturation(lit: &Members<'_>) -> Option<(f64, f64)> {
    let [_, saturation] = numbers::<2>(lit, "hs_color")?;
    let hues = lit.values("hs_color").into_iter();
    let hues: Vec<f64> = hues.filter_map(|value| value.get(0)?.as_f64()).collect();
    if let [only] = hues.as_slice() {
        return Some((*only, saturation));
    }
    let turned = |part: fn(f64) -> f64| hues.iter().map(|hue| part(hue.to_radians())).sum::<f64>();
    let hue = turned(f64::sin).atan2(turned(f64::cos)).to_degrees();
    Some((hue.rem_euclid(360.0), saturation))
}

/// `number` as a channel of a lamp, without what is behind the point.
fn channel(number: f64) -> u8 {
    u8::try_from(whole(number).clamp(0, 255)).unwrap_or(u8::MAX)
}

fn rounded(number: f64, digits: usize) -> f64 {
    // As Python does it: the text with so many digits, read again.
    format!("{number:.digits$}").parse().unwrap_or(number)
}

/// The colour in every form, from the one of `mode`.
fn colors(lit: &Members<'_>, mode: &str, whites: Whites) -> Attributes {
    let of_rgb = |(red, green, blue): (u8, u8, u8)| {
        let (hue, saturation) = color::rgb_to_hs(red, green, blue);
        let (x, y) = color::rgb_to_xy(red, green, blue);
        attributes([
            ("hs_color", Some(json!([hue, saturation]))),
            ("rgb_color", Some(json!([red, green, blue]))),
            ("xy_color", Some(json!([x, y]))),
        ])
    };
    let of_hs = |hue: f64, saturation: f64| {
        let (red, green, blue) = color::hs_to_rgb(hue, saturation);
        let (x, y) = color::hs_to_xy(hue, saturation);
        let hs = [rounded(hue, 3), rounded(saturation, 3)];
        attributes([
            ("hs_color", Some(json!(hs))),
            ("rgb_color", Some(json!([red, green, blue]))),
            ("xy_color", Some(json!([x, y]))),
        ])
    };
    let found = match mode {
        "hs" => hue_and_saturation(lit).map(|(hue, saturation)| of_hs(hue, saturation)),
        "xy" => numbers(lit, "xy_color").map(|[x, y]| {
            let (hue, saturation) = color::xy_to_hs(x, y);
            let (red, green, blue) = color::xy_to_rgb(x, y);
            attributes([
                ("hs_color", Some(json!([hue, saturation]))),
                ("rgb_color", Some(json!([red, green, blue]))),
                ("xy_color", Some(json!([rounded(x, 6), rounded(y, 6)]))),
            ])
        }),
        "rgb" => {
            numbers(lit, "rgb_color").map(|numbers: [f64; 3]| of_rgb(numbers.map(channel).into()))
        }
        "rgbw" => numbers(lit, "rgbw_color").map(|numbers: [f64; 4]| {
            let [red, green, blue, white] = numbers.map(channel);
            let mut shown = of_rgb(color::rgbw_to_rgb(red, green, blue, white));
            let color = json!([red, green, blue, white]);
            shown.insert("rgbw_color".to_owned(), color);
            shown
        }),
        "rgbww" => numbers(lit, "rgbww_color").map(|numbers: [f64; 5]| {
            let [red, green, blue, cold, warm] = numbers.map(channel);
            let rgb = color::rgbww_to_rgb(red, green, blue, cold, warm, whites);
            let mut shown = of_rgb(rgb);
            let color = json!([red, green, blue, cold, warm]);
            shown.insert("rgbww_color".to_owned(), color);
            shown
        }),
        "color_temp" => lit.mean("color_temp_kelvin").and_then(|kelvin| {
            let (hue, saturation) = color::kelvin_to_hs(kelvins(kelvin.as_f64()?));
            Some(of_hs(hue, saturation))
        }),
        _ => None,
    };
    found.unwrap_or_default()
}
