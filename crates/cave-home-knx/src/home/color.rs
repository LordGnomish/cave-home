// SPDX-License-Identifier: Apache-2.0
//! The colors and whites of a lamp, in each of the ways KNX has for them.
//!
//! How a color is told and shown is as in Home Assistant
//! (`components/knx/light.py`, release 2026.5.2) and in xknx
//! (`xknx/devices/light.py`, MIT).

use super::point::{
    Content, Heard, Point, Say, bit, byte, percent, say_bit, say_byte, say_percent,
};
use crate::GroupAddress;
use crate::dpt::{dpt5, dpt9, dpt232, dpt242, dpt251};
use crate::installation::{Colors, Dimmer, White, WhiteForm};
use crate::telegram::{GroupTelegram, Payload};
use cave_home_hub::color as convert;
use cave_home_hub::command::Color;
use std::time::Duration;
use tokio::time::Instant;

/// How long the dimmers of one lamp may take until all have told the home. What
/// is between two colors is none that anybody has chosen.
const TOGETHER: Duration = Duration::from_millis(200);

/// What a telegram means for the color.
pub struct News {
    pub heard: Heard,
    /// Somebody has chosen it: the lamp has this color, and not a white, or the
    /// other way round.
    pub is_chosen: bool,
}

/// Hear `telegram`, and find out whether it chooses a value.
fn choose<T: Copy + PartialEq>(point: &mut Point<T>, telegram: &GroupTelegram) -> News {
    let before = point.value;
    let heard = point.hear(telegram);
    // A state that is told again chooses nothing.
    let is_new = point.state().is_none() || point.value != before;
    let is_chosen = !heard.check.is_empty() || (heard.news() && is_new);
    News { heard, is_chosen }
}

/// The whites of a lamp, from warm to cold.
pub struct Whites {
    point: Point<u16>,
    form: WhiteForm,
    pub least: u16,
    pub most: u16,
}

impl Whites {
    pub fn new(white: White) -> Self {
        let White {
            address,
            state,
            form,
            least,
            most,
        } = white;
        let read = match form {
            WhiteForm::Whole => |payload: &Payload| match payload {
                Payload::Bytes(bytes) => crate::dpt::dpt7::decode(bytes).ok(),
                _ => None,
            },
            WhiteForm::Decimal => |payload: &Payload| match payload {
                Payload::Bytes(bytes) => {
                    let kelvin = dpt9::decode(bytes).ok()?;
                    (0.0..65536.0).contains(&kelvin).then_some(kelvin as u16)
                }
                _ => None,
            },
            WhiteForm::Part => |payload: &Payload| byte(payload).map(u16::from),
        };
        Self {
            point: Point::new(address, state, read),
            form,
            least,
            most,
        }
    }

    pub fn groups(&self) -> impl Iterator<Item = GroupAddress> + '_ {
        self.point.groups()
    }

    pub fn state(&self) -> Option<GroupAddress> {
        self.point.state()
    }

    pub fn hear(&mut self, telegram: &GroupTelegram) -> News {
        choose(&mut self.point, telegram)
    }

    pub fn kelvin(&self) -> Option<u32> {
        let value = self.point.value?;
        let kelvin = match self.form {
            WhiteForm::Whole | WhiteForm::Decimal => value.into(),
            WhiteForm::Part => {
                let way = u32::from(self.most - self.least);
                u32::from(self.least) + u32::from(value) * way / 255
            }
        };
        // Some lamps say so while they show a color.
        (kelvin > 0).then_some(kelvin)
    }

    /// `None` if it can only be heard.
    pub fn say(&self, kelvin: u32) -> Option<Say> {
        let to = self.point.target()?;
        let kelvin = kelvin.clamp(self.least.into(), self.most.into());
        let value = match self.form {
            WhiteForm::Whole => Payload::Bytes((kelvin as u16).to_be_bytes().to_vec()),
            WhiteForm::Decimal => Payload::Bytes(dpt9::encode(f64::from(kelvin)).ok()?.to_vec()),
            WhiteForm::Part => {
                let [least, most] = [self.least, self.most].map(f64::from);
                let part = (f64::from(kelvin) - least) / (most - least);
                say_byte((part * 255.0).round_ties_even() as u8)
            }
        };
        Some(Say::write(to, value))
    }

    pub const fn forget(&mut self) {
        self.point.value = None;
    }
}

/// One dimmer of several.
struct One {
    switch: Point<bool>,
    brightness: Point<u8>,
}

impl One {
    fn new(dimmer: Dimmer) -> Self {
        Self {
            switch: Point::new(dimmer.address, dimmer.state, bit),
            brightness: Point::new(dimmer.brightness, dimmer.brightness_state, byte),
        }
    }

    /// How bright it burns.
    fn value(&self) -> Option<u8> {
        if self.switch.value == Some(false) {
            return Some(0);
        }
        self.brightness.value
    }

    fn say_value(&self, value: u8) -> Option<Say> {
        let to = self.brightness.target()?;
        Some(Say::write(to, say_byte(value)))
    }

    fn turn(&self, is_on: bool) -> Option<Say> {
        let value = if is_on { u8::MAX } else { 0 };
        let by_value = || self.say_value(value);
        let switch = self.switch.target();
        switch.map_or_else(by_value, |to| Some(Say::write(to, say_bit(is_on))))
    }

    fn hear(&mut self, telegram: &GroupTelegram) -> News {
        let switch = choose(&mut self.switch, telegram);
        let brightness = choose(&mut self.brightness, telegram);
        if brightness.heard.news() && self.switch.state().is_none() {
            self.switch.value = self.brightness.value.map(|brightness| brightness > 0);
        }
        News {
            heard: switch.heard.and(brightness.heard),
            is_chosen: switch.is_chosen || brightness.is_chosen,
        }
    }
}

type Parts = [Option<u8>; 4];

/// The groups, and what was told there.
enum Way {
    /// Red, green and blue together, perhaps with white.
    Together {
        point: Point<Parts>,
        parts: Parts,
        has_white: bool,
    },
    Each {
        dimmers: Vec<One>,
        /// Those that have told something since the home was told.
        heard: Vec<usize>,
        tell_at: Option<Instant>,
    },
    Xyy {
        point: Point<dpt242::Xyy>,
        color: Option<(f64, f64)>,
        brightness: Option<u8>,
    },
    HueAndSaturation {
        /// In degrees.
        hue: Point<u16>,
        /// In percent.
        saturation: Point<u8>,
    },
}

pub struct Paint(Way);

/// The color a lamp has, in all the ways the home shows it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shade {
    pub hs: (f64, f64),
    pub rgb: (u8, u8, u8),
    pub xy: (f64, f64),
    pub rgbw: Option<[u8; 4]>,
}

impl Shade {
    fn of_rgb(rgb: (u8, u8, u8)) -> Self {
        let (red, green, blue) = rgb;
        Self {
            hs: convert::rgb_to_hs(red, green, blue),
            rgb,
            xy: convert::rgb_to_xy(red, green, blue),
            rgbw: None,
        }
    }

    fn of_hs(hue: f64, saturation: f64) -> Self {
        Self {
            hs: (hue, saturation),
            rgb: convert::hs_to_rgb(hue, saturation),
            xy: convert::hs_to_xy(hue, saturation),
            rgbw: None,
        }
    }

    pub fn of_white(kelvin: u32) -> Self {
        let (hue, saturation) = convert::kelvin_to_hs(kelvin);
        Self::of_hs(hue, saturation)
    }
}

fn read_rgb(payload: &Payload) -> Option<Parts> {
    let Payload::Bytes(bytes) = payload else {
        return None;
    };
    let [red, green, blue] = dpt232::decode(bytes).ok()?;
    Some([Some(red), Some(green), Some(blue), None])
}

fn read_rgbw(payload: &Payload) -> Option<Parts> {
    let Payload::Bytes(bytes) = payload else {
        return None;
    };
    dpt251::decode(bytes).ok().map(|color| color.0)
}

fn read_xyy(payload: &Payload) -> Option<dpt242::Xyy> {
    let Payload::Bytes(bytes) = payload else {
        return None;
    };
    dpt242::decode(bytes).ok()
}

/// One byte for the whole circle, in whole degrees.
fn degrees(payload: &Payload) -> Option<u16> {
    Some(dpt5::decode_angle(byte(payload)?).round_ties_even() as u16)
}

/// `value` at a `brightness` below the full one.
const fn dimmed(value: u8, brightness: u8) -> u8 {
    (value as u16 * brightness as u16 / 255) as u8
}

impl Paint {
    pub fn new(colors: Colors) -> Self {
        let together = |address, state, has_white| Way::Together {
            point: Point::new(address, state, if has_white { read_rgbw } else { read_rgb }),
            parts: [None; 4],
            has_white,
        };
        Self(match colors {
            Colors::Rgb { address, state } => together(address, state, false),
            Colors::Rgbw { address, state } => together(address, state, true),
            Colors::Xyy { address, state } => Way::Xyy {
                point: Point::new(address, state, read_xyy),
                color: None,
                brightness: None,
            },
            Colors::HueAndSaturation {
                hue,
                hue_state,
                saturation,
                saturation_state,
            } => Way::HueAndSaturation {
                hue: Point::new(hue, hue_state, degrees),
                saturation: Point::new(saturation, saturation_state, percent),
            },
            Colors::Each(dimmers) => Way::Each {
                dimmers: dimmers.into_iter().map(One::new).collect(),
                heard: Vec::new(),
                tell_at: None,
            },
        })
    }

    /// What Home Assistant calls it (`ColorMode`).
    pub fn mode(&self) -> &'static str {
        match &self.0 {
            Way::Xyy { .. } => "xy",
            Way::HueAndSaturation { .. } => "hs",
            _ if self.count() == 4 => "rgbw",
            _ => "rgb",
        }
    }

    pub fn has_white(&self) -> bool {
        self.mode() == "rgbw"
    }

    /// How many parts the color has.
    fn count(&self) -> usize {
        match &self.0 {
            Way::Together { has_white, .. } => 3 + usize::from(*has_white),
            Way::Each { dimmers, .. } => dimmers.len(),
            Way::Xyy { .. } | Way::HueAndSaturation { .. } => 0,
        }
    }

    pub fn groups(&self) -> Vec<GroupAddress> {
        match &self.0 {
            Way::Together { point, .. } => point.groups().collect(),
            Way::Xyy { point, .. } => point.groups().collect(),
            Way::HueAndSaturation { hue, saturation } => {
                hue.groups().chain(saturation.groups()).collect()
            }
            Way::Each { dimmers, .. } => {
                let groups = dimmers
                    .iter()
                    .flat_map(|one| one.switch.groups().chain(one.brightness.groups()));
                groups.collect()
            }
        }
    }

    /// The groups that tell it.
    pub fn states(&self) -> Vec<GroupAddress> {
        match &self.0 {
            Way::Together { point, .. } => point.state().into_iter().collect(),
            Way::Xyy { point, .. } => point.state().into_iter().collect(),
            Way::HueAndSaturation { hue, saturation } => {
                hue.state().into_iter().chain(saturation.state()).collect()
            }
            Way::Each { dimmers, .. } => {
                let states = dimmers
                    .iter()
                    .flat_map(|one| one.switch.state().into_iter().chain(one.brightness.state()));
                states.collect()
            }
        }
    }

    pub fn hear(&mut self, telegram: &GroupTelegram, now: Instant) -> News {
        match &mut self.0 {
            Way::Together { point, parts, .. } => {
                let before = *parts;
                let mut news = choose(point, telegram);
                if let (true, Some(told)) = (news.heard.news(), point.value) {
                    // A part that is not told stays.
                    for (part, told) in parts.iter_mut().zip(told) {
                        *part = told.or(*part);
                    }
                    news.is_chosen = point.state().is_none() || *parts != before;
                }
                news
            }
            Way::Xyy {
                point,
                color,
                brightness,
            } => {
                let before = *color;
                let mut news = choose(point, telegram);
                if let (true, Some(told)) = (news.heard.news(), point.value) {
                    *color = told.point.or(*color);
                    *brightness = told.brightness.or(*brightness);
                    let is_new = point.state().is_none() || *color != before;
                    news.is_chosen = told.point.is_some() && is_new;
                }
                news
            }
            Way::HueAndSaturation { hue, saturation } => {
                let hue = choose(hue, telegram);
                let saturation = choose(saturation, telegram);
                News {
                    heard: hue.heard.and(saturation.heard),
                    is_chosen: hue.is_chosen || saturation.is_chosen,
                }
            }
            Way::Each {
                dimmers,
                heard: told,
                tell_at,
            } => {
                let mut heard = Heard::default();
                let mut is_chosen = false;
                for (place, one) in dimmers.iter_mut().enumerate() {
                    let news = one.hear(telegram);
                    if news.heard.news() && !told.contains(&place) {
                        told.push(place);
                    }
                    heard = heard.and(news.heard);
                    is_chosen |= news.is_chosen;
                }
                if heard.news() {
                    if told.len() == dimmers.len() {
                        told.clear();
                        *tell_at = None;
                    } else {
                        heard.is_news = false;
                        tell_at.get_or_insert(now + TOGETHER);
                    }
                }
                News { heard, is_chosen }
            }
        }
    }

    pub const fn next_at(&self) -> Option<Instant> {
        match &self.0 {
            Way::Each { tell_at, .. } => *tell_at,
            _ => None,
        }
    }

    /// The home is told now.
    pub fn is_told(&mut self) {
        if let Way::Each { heard, tell_at, .. } = &mut self.0 {
            heard.clear();
            *tell_at = None;
        }
    }

    /// Red, green, blue and perhaps white, as they are on the bus, if all are
    /// known.
    fn parts(&self) -> Option<Vec<u8>> {
        match &self.0 {
            Way::Together { parts, .. } => parts.iter().take(self.count()).copied().collect(),
            Way::Each { dimmers, .. } => dimmers.iter().map(One::value).collect(),
            Way::Xyy { .. } | Way::HueAndSaturation { .. } => None,
        }
    }

    /// The brightness that is in the color.
    pub fn brightness(&self) -> Option<u8> {
        match &self.0 {
            Way::Xyy { brightness, .. } => *brightness,
            _ => self.parts()?.into_iter().max(),
        }
    }

    /// Whether one of several dimmers burns.
    pub fn is_on(&self) -> Option<bool> {
        let Way::Each { dimmers, .. } = &self.0 else {
            return None;
        };
        let mut known = dimmers.iter().filter_map(|one| {
            let is_bright = one.brightness.value.map(|brightness| brightness > 0);
            one.switch.value.or(is_bright)
        });
        let first = known.next()?;
        Some(first || known.any(|is_on| is_on))
    }

    /// Its parts without the brightness, unless the lamp `has_brightness` of its
    /// own.
    fn bright_parts(&self, has_brightness: bool) -> Option<Vec<u8>> {
        let parts = self.parts()?;
        let most = parts.iter().copied().max().unwrap_or(0);
        if has_brightness {
            return Some(parts);
        }
        // Black stays black: nothing by nothing is 0 as a byte.
        let scaled = parts.into_iter().map(|part| {
            let part = f64::from(part) * 255.0 / f64::from(most);
            part.round_ties_even() as u8
        });
        Some(scaled.collect())
    }

    pub fn shade(&self, has_brightness: bool) -> Option<Shade> {
        match &self.0 {
            Way::Xyy { color, .. } => {
                let (x, y) = (*color)?;
                Some(Shade {
                    hs: convert::xy_to_hs(x, y),
                    rgb: convert::xy_to_rgb(x, y),
                    xy: (x, y),
                    rgbw: None,
                })
            }
            Way::HueAndSaturation { hue, saturation } => {
                Some(Shade::of_hs(hue.value?.into(), saturation.value?.into()))
            }
            _ => match self.bright_parts(has_brightness)?[..] {
                [red, green, blue] => Some(Shade::of_rgb((red, green, blue))),
                [red, green, blue, white] => {
                    let shade = Shade::of_rgb(convert::rgbw_to_rgb(red, green, blue, white));
                    let rgbw = Some([red, green, blue, white]);
                    Some(Shade { rgbw, ..shade })
                }
                _ => None,
            },
        }
    }

    /// What to send for `color`. The brightness goes with it, unless the lamp
    /// `has_brightness` of its own. `None` if it cannot have this color.
    pub fn say(
        &self,
        color: Color,
        brightness: Option<u8>,
        has_brightness: bool,
    ) -> Option<Vec<Say>> {
        match (&self.0, color) {
            (Way::Xyy { point, .. }, Color::Xy(x, y)) => {
                let color = dpt242::Xyy {
                    point: Some((x, y)),
                    brightness: brightness.filter(|_| !has_brightness),
                };
                say_xyy(point, color)
            }
            (Way::HueAndSaturation { hue, saturation }, Color::Hs(degrees, part)) => {
                let angle = degrees / 360.0 * 255.0;
                let part = part.round_ties_even() as u8;
                Some(vec![
                    Say::write(hue.target()?, say_byte(angle.round_ties_even() as u8)),
                    Say::write(saturation.target()?, say_percent(part)),
                ])
            }
            (_, Color::Rgb(red, green, blue)) if self.count() == 3 => {
                self.say_parts(&[red, green, blue], brightness, has_brightness)
            }
            (_, Color::Rgbw(red, green, blue, white)) if self.count() == 4 => {
                self.say_parts(&[red, green, blue, white], brightness, has_brightness)
            }
            _ => None,
        }
    }

    fn say_parts(
        &self,
        color: &[u8],
        brightness: Option<u8>,
        has_brightness: bool,
    ) -> Option<Vec<Say>> {
        let brightness = if has_brightness {
            u8::MAX
        } else {
            let current = || self.brightness().filter(|brightness| *brightness > 0);
            brightness.or_else(current).unwrap_or(u8::MAX)
        };
        let color: Vec<u8> = color.iter().map(|part| dimmed(*part, brightness)).collect();
        match (&self.0, &color[..]) {
            (Way::Each { dimmers, .. }, values) => {
                let say = dimmers.iter().zip(values);
                say.map(|(one, value)| one.say_value(*value)).collect()
            }
            (Way::Together { point, .. }, [red, green, blue]) => {
                let bytes = dpt232::encode([*red, *green, *blue]);
                Some(vec![Say::write(
                    point.target()?,
                    Payload::Bytes(bytes.into()),
                )])
            }
            (Way::Together { point, .. }, [red, green, blue, white]) => {
                let color = dpt251::Rgbw::all([*red, *green, *blue, *white]);
                let bytes = dpt251::encode(color);
                Some(vec![Say::write(
                    point.target()?,
                    Payload::Bytes(bytes.into()),
                )])
            }
            _ => None,
        }
    }

    /// What to send for a brightness that is in the color: the color it has, or
    /// white if nobody knows it.
    pub fn dim(&self, brightness: u8) -> Option<Vec<Say>> {
        if let Way::Xyy { point, .. } = &self.0 {
            let color = dpt242::Xyy {
                point: None,
                brightness: Some(brightness),
            };
            return say_xyy(point, color);
        }
        let parts = self.bright_parts(false);
        let parts = parts.filter(|parts| parts.iter().any(|part| *part > 0));
        let parts = parts.or_else(|| match self.count() {
            3 => Some(vec![255; 3]),
            4 => Some(vec![0, 0, 0, 255]),
            _ => None,
        })?;
        self.say_parts(&parts, Some(brightness), false)
    }

    /// Each dimmer on or off, for a lamp without a switch for all of them.
    pub fn turn(&self, is_on: bool) -> Option<Vec<Say>> {
        match &self.0 {
            Way::Each { dimmers, .. } => dimmers.iter().map(|one| one.turn(is_on)).collect(),
            _ => None,
        }
    }

    pub fn forget(&mut self) {
        self.is_told();
        match &mut self.0 {
            Way::Together { point, parts, .. } => {
                point.value = None;
                *parts = [None; 4];
            }
            Way::Xyy {
                point,
                color,
                brightness,
            } => {
                point.value = None;
                *color = None;
                *brightness = None;
            }
            Way::HueAndSaturation { hue, saturation } => {
                hue.value = None;
                saturation.value = None;
            }
            Way::Each { dimmers, .. } => {
                for one in dimmers {
                    one.switch.value = None;
                    one.brightness.value = None;
                }
            }
        }
    }
}

fn say_xyy(point: &Point<dpt242::Xyy>, color: dpt242::Xyy) -> Option<Vec<Say>> {
    let bytes = dpt242::encode(color).ok()?;
    // The point and the brightness can come one after the other.
    let content = match (color.point, color.brightness) {
        (Some(_), None) => Content::Color,
        (None, Some(_)) => Content::Brightness,
        _ => Content::Whole,
    };
    let to = point.target()?;
    Some(vec![Say::some(content, to, Payload::Bytes(bytes.into()))])
}
