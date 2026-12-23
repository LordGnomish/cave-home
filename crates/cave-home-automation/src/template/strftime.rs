// SPDX-License-Identifier: Apache-2.0
//! Dates in the words of a format: `%H:%M`, as `strftime` and `strptime` of
//! Python have it, with the English names of days and months.

use time::{Date, Month, PrimitiveDateTime, Time, UtcOffset};

use super::dates::{Stamp, Zone, offset_in, offset_text};
use crate::clock::Clock;

const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// The hour of a clock with twelve of them.
const fn of_twelve(hour: u8) -> u8 {
    match hour % 12 {
        0 => 12,
        hour => hour,
    }
}

/// `stamp` as `format` says. What Python does not know stays as it is.
pub fn strftime(stamp: &Stamp, format: &str) -> String {
    let mut text = String::new();
    let mut signs = format.chars().peekable();
    while let Some(sign) = signs.next() {
        if sign != '%' {
            text.push(sign);
            continue;
        }
        let padding = signs.next_if(|c| matches!(c, '-' | '_' | '0'));
        let Some(field) = signs.next() else {
            text.push('%');
            break;
        };
        let shown = field_of(stamp, field, padding);
        text.push_str(&shown.unwrap_or_else(|| {
            let padding = padding.map(String::from).unwrap_or_default();
            format!("%{padding}{field}")
        }));
    }
    text
}

fn field_of(stamp: &Stamp, field: char, padding: Option<char>) -> Option<String> {
    let (date, time) = (stamp.wall.date(), stamp.wall.time());
    let number = |number: u32, width: usize| match padding {
        Some('-') => number.to_string(),
        Some('_') => format!("{number:width$}"),
        _ => format!("{number:0width$}"),
    };
    let day_name = DAYS[usize::from(date.weekday().number_days_from_monday())];
    let month_name = MONTHS[usize::from(u8::from(date.month())) - 1];
    let part = |format: &str| Some(strftime(stamp, format));
    Some(match field {
        'Y' => date.year().to_string(),
        'C' => number(date.year().unsigned_abs() / 100, 2),
        'y' => number(date.year().unsigned_abs() % 100, 2),
        'G' => date.to_iso_week_date().0.to_string(),
        'm' => number(u8::from(date.month()).into(), 2),
        'd' => number(date.day().into(), 2),
        'e' => format!("{:2}", date.day()),
        'j' => number(date.ordinal().into(), 3),
        'H' => number(time.hour().into(), 2),
        'k' => format!("{:2}", time.hour()),
        'I' => number(of_twelve(time.hour()).into(), 2),
        'l' => format!("{:2}", of_twelve(time.hour())),
        'M' => number(time.minute().into(), 2),
        'S' => number(time.second().into(), 2),
        'f' => format!("{:06}", time.microsecond()),
        'p' => if time.hour() < 12 { "AM" } else { "PM" }.to_owned(),
        'P' => if time.hour() < 12 { "am" } else { "pm" }.to_owned(),
        'A' => day_name.to_owned(),
        'a' => day_name[..3].to_owned(),
        'B' => month_name.to_owned(),
        'b' | 'h' => month_name[..3].to_owned(),
        'u' => date.weekday().number_from_monday().to_string(),
        'w' => date.weekday().number_days_from_sunday().to_string(),
        'U' => number(date.sunday_based_week().into(), 2),
        'W' => number(date.monday_based_week().into(), 2),
        'V' => number(date.iso_week().into(), 2),
        's' => stamp.moment().unix_timestamp().to_string(),
        'z' => stamp
            .offset()
            .map(|offset| offset_text(offset).replace(':', ""))
            .unwrap_or_default(),
        'Z' => match stamp.offset() {
            None => String::new(),
            Some(offset) if offset.is_utc() => "UTC".to_owned(),
            Some(offset) => stamp
                .zone_name()
                .unwrap_or_else(|| format!("UTC{}", offset_text(offset))),
        },
        'c' => return part("%a %b %e %H:%M:%S %Y"),
        'x' | 'D' => return part("%m/%d/%y"),
        'X' | 'T' => return part("%H:%M:%S"),
        'R' => return part("%H:%M"),
        'r' => return part("%I:%M:%S %p"),
        'F' => return part("%Y-%m-%d"),
        'n' => "\n".to_owned(),
        't' => "\t".to_owned(),
        '%' => "%".to_owned(),
        _ => return None,
    })
}

/// The point in time in `text`, if it is written as `format` says.
pub fn strptime(text: &str, format: &str, clock: &Clock) -> Option<Stamp> {
    let mut read = Reading {
        rest: text,
        year: 1900,
        month: 1,
        day: 1,
        ordinal: None,
        hour: 0,
        is_afternoon: None,
        minute: 0,
        second: 0,
        micro: 0,
        offset: None,
    };
    let mut signs = format.chars();
    while let Some(sign) = signs.next() {
        if sign.is_whitespace() {
            read.rest = read.rest.trim_start();
        } else if sign == '%' {
            read.field(signs.next()?)?;
        } else {
            read.rest = read.rest.strip_prefix(sign)?;
        }
    }
    read.stamp(clock)
}

/// What has been read of a date so far.
struct Reading<'t> {
    rest: &'t str,
    year: i32,
    month: u8,
    day: u8,
    ordinal: Option<u16>,
    hour: u8,
    is_afternoon: Option<bool>,
    minute: u8,
    second: u8,
    micro: u32,
    offset: Option<UtcOffset>,
}

impl Reading<'_> {
    /// Up to `most` digits.
    fn digits(&mut self, most: usize) -> Option<&str> {
        let bytes = self.rest.bytes().take(most);
        let count = bytes.take_while(u8::is_ascii_digit).count();
        let (digits, rest) = self.rest.split_at(count);
        self.rest = rest;
        (count > 0).then_some(digits)
    }

    fn number(&mut self) -> Option<u8> {
        self.digits(2)?.parse().ok()
    }

    /// The place of one of `names`, or of its first three letters.
    fn name(&mut self, names: &[&str], is_short: bool) -> Option<u8> {
        let (place, length) = names.iter().enumerate().find_map(|(place, name)| {
            let name = if is_short { &name[..3] } else { name };
            let start = self.rest.get(..name.len())?;
            start
                .eq_ignore_ascii_case(name)
                .then_some((place, name.len()))
        })?;
        self.rest = &self.rest[length..];
        u8::try_from(place).ok()
    }

    fn field(&mut self, field: char) -> Option<()> {
        match field {
            'Y' => {
                let digits = self.digits(4).filter(|digits| digits.len() == 4)?;
                self.year = digits.parse().ok()?;
            }
            'y' => {
                let year: i32 = self.number()?.into();
                self.year = if year < 69 { 2000 + year } else { 1900 + year };
            }
            'm' => self.month = self.number()?,
            'd' => self.day = self.number()?,
            'H' => self.hour = self.number()?,
            'I' => {
                self.hour = self.number().filter(|hour| (1..=12).contains(hour))? % 12;
                self.is_afternoon = self.is_afternoon.or(Some(false));
            }
            'M' => self.minute = self.number()?,
            'S' => self.second = self.number()?,
            'f' => {
                let digits = format!("{:0<6}", self.digits(6)?);
                self.micro = digits.parse().ok()?;
            }
            'j' => self.ordinal = Some(self.digits(3)?.parse().ok()?),
            'p' => self.is_afternoon = Some(self.name(&["AM", "PM"], false)? == 1),
            'A' => {
                self.name(&DAYS, false)?;
            }
            'a' => {
                self.name(&DAYS, true)?;
            }
            'B' => self.month = self.name(&MONTHS, false)? + 1,
            'b' => self.month = self.name(&MONTHS, true)? + 1,
            'z' => {
                let is_part = |c: char| c.is_ascii_digit() || matches!(c, '+' | '-' | ':' | 'Z');
                let end = self.rest.find(|c| !is_part(c)).unwrap_or(self.rest.len());
                let (offset, rest) = self.rest.split_at(end);
                self.offset = Some(offset_in(offset)?);
                self.rest = rest;
            }
            'T' => {
                for (index, field) in ['H', 'M', 'S'].into_iter().enumerate() {
                    if index > 0 {
                        self.rest = self.rest.strip_prefix(':')?;
                    }
                    self.field(field)?;
                }
            }
            '%' => self.rest = self.rest.strip_prefix('%')?,
            _ => return None,
        }
        Some(())
    }

    fn stamp(self, clock: &Clock) -> Option<Stamp> {
        if !self.rest.is_empty() {
            return None;
        }
        let date = match self.ordinal {
            Some(ordinal) => Date::from_ordinal_date(self.year, ordinal),
            None => {
                let month = Month::try_from(self.month).ok()?;
                Date::from_calendar_date(self.year, month, self.day)
            }
        };
        let hour = match self.is_afternoon {
            Some(true) if self.hour < 12 => self.hour + 12,
            _ => self.hour,
        };
        let time = Time::from_hms_micro(hour, self.minute, self.second, self.micro).ok()?;
        let mut stamp = Stamp::without_zone(PrimitiveDateTime::new(date.ok()?, time), clock);
        stamp.zone = self.offset.map_or(Zone::None, Zone::Fixed);
        Some(stamp)
    }
}
