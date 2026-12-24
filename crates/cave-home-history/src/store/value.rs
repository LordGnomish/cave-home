// SPDX-License-Identifier: Apache-2.0
//! What the store keeps: states, and what is known about an entity.

use crate::num::i64_to_f64;
use std::fmt;
use std::sync::Arc;

/// The largest whole number up to which an `f64` has every one.
const EXACT: u64 = 1 << 53;

/// Powers of ten, which an `f64` has exactly. As many decimals as here can be
/// kept.
const TENS: [f64; 16] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15,
];

/// A number a device has said, with as many decimals as it has said:
/// `21.50` is written as `21.50` again.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Number(Parts);

/// How a number is kept.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Parts {
    /// 21.50 is 2150 with two decimals.
    Decimal { digits: i64, decimals: u8 },
    /// One that has more digits than that can hold. Always finite.
    Float(f64),
}

impl Number {
    /// `digits` with the decimal point before the last `decimals` of them.
    /// Where that has no place it is the nearest number that has.
    #[must_use]
    pub fn decimal(digits: i64, decimals: u8) -> Self {
        if digits.unsigned_abs() <= EXACT && usize::from(decimals) < TENS.len() {
            Self(Parts::Decimal { digits, decimals })
        } else {
            Self::from(i64_to_f64(digits) / 10_f64.powi(i32::from(decimals)))
        }
    }

    /// The number that `text` is, `None` if it is none. A text that would not
    /// be the same number again, as `007` or a telephone number, is a word.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let unsigned = text.strip_prefix('-').unwrap_or(text);
        let digits = unsigned.bytes().take_while(u8::is_ascii_digit).count();
        let (whole, rest) = unsigned.split_at(digits);
        if whole.is_empty() || (whole.len() > 1 && whole.starts_with('0')) {
            return None;
        }
        let decimals = rest.strip_prefix('.').unwrap_or("");
        if rest.starts_with('.') && !decimals.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        let is_plain = decimals.bytes().all(|b| b.is_ascii_digit());
        if rest.is_empty() || (rest.starts_with('.') && is_plain) {
            if let Some(exact) = Self::exact(text, whole, decimals) {
                return Some(exact);
            }
            // A whole number that would lose its last digits.
            if rest.is_empty() {
                return None;
            }
        }
        // Letters other than the `e` of a power of ten make it a word.
        let of_a_number = |b: u8| matches!(b, b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-');
        let value: f64 = text.bytes().all(of_a_number).then(|| text.parse().ok())??;
        value.is_finite().then(|| Self::from(value))
    }

    /// The number that something has measured and says as `text`, `None` if it
    /// is none: also `+5`, `05`, `.5` and `5.`, and with spaces around it, as
    /// Home Assistant reads them. It is not written like that again.
    #[must_use]
    pub fn measured(text: &str) -> Option<Self> {
        let text = text.trim();
        let (sign, unsigned) = text.strip_prefix('-').map_or_else(
            || ("", text.strip_prefix('+').unwrap_or(text)),
            |unsigned| ("-", unsigned),
        );
        let digits = unsigned.bytes().take_while(u8::is_ascii_digit).count();
        let (whole, rest) = unsigned.split_at(digits);
        let has_decimals = rest
            .strip_prefix('.')
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
        if whole.is_empty() && !has_decimals {
            return None;
        }
        let whole = match whole.trim_start_matches('0') {
            "" => "0",
            whole => whole,
        };
        let rest = if has_decimals {
            rest
        } else {
            rest.strip_prefix('.').unwrap_or(rest)
        };
        let usual = format!("{sign}{whole}{rest}");
        // One with very many digits is as good as it can be.
        let nearest = || {
            let is_whole = rest.is_empty();
            is_whole.then(|| usual.parse::<f64>().ok())?.map(Self::from)
        };
        Self::parse(&usual).or_else(nearest)
    }

    fn exact(text: &str, whole: &str, decimals: &str) -> Option<Self> {
        let digits: i64 = format!("{whole}{decimals}").parse().ok()?;
        let is_negative = text.starts_with('-');
        // There is no whole number that is less than nothing by nothing.
        if digits.unsigned_abs() > EXACT || (is_negative && digits == 0) {
            return None;
        }
        let digits = if is_negative { -digits } else { digits };
        let decimals = u8::try_from(decimals.len()).ok()?;
        (usize::from(decimals) < TENS.len()).then_some(Self(Parts::Decimal { digits, decimals }))
    }

    /// `value` with `decimals` decimals at most, which takes less room.
    #[must_use]
    pub fn rounded(value: f64, decimals: u8) -> Self {
        let tens = TENS.get(usize::from(decimals)).copied();
        let digits = tens.map(|tens| (value * tens).round());
        match digits {
            Some(digits) if digits.abs() < 1e15 => Self(Parts::Decimal {
                digits: crate::num::f64_to_i64(digits),
                decimals,
            }),
            _ => Self::from(value),
        }
    }

    #[must_use]
    pub fn value(self) -> f64 {
        match self.0 {
            Parts::Decimal { digits, decimals } => {
                i64_to_f64(digits) / TENS.get(usize::from(decimals)).copied().unwrap_or(1.0)
            }
            Parts::Float(value) => value,
        }
    }

    /// How many decimals it has, `None` for one that is kept as an `f64`.
    #[must_use]
    pub const fn decimals(self) -> Option<u8> {
        match self.0 {
            Parts::Decimal { decimals, .. } => Some(decimals),
            Parts::Float(_) => None,
        }
    }

    pub(crate) const fn parts(self) -> Parts {
        self.0
    }
}

/// One that is not finite is no number of a device, and is 0.
impl From<f64> for Number {
    fn from(value: f64) -> Self {
        Self(Parts::Float(if value.is_finite() { value } else { 0.0 }))
    }
}

impl fmt::Display for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Parts::Decimal {
                digits,
                decimals: 0,
            } => write!(f, "{digits}"),
            Parts::Decimal { digits, decimals } => {
                let sign = if digits < 0 { "-" } else { "" };
                let tens = 10_u64.pow(u32::from(decimals));
                let digits = digits.unsigned_abs();
                let width = usize::from(decimals);
                write!(f, "{sign}{}.{:0width$}", digits / tens, digits % tens)
            }
            Parts::Float(value) => write!(f, "{value}"),
        }
    }
}

/// What an entity was at a time.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// From here on nobody knows: the hub was off, or the entity was removed.
    Nothing,
    /// What a sensor has measured.
    Number(Number),
    /// `on`, `open`, `unavailable`.
    Word(Arc<str>),
}

impl Value {
    #[must_use]
    pub const fn number(&self) -> Option<Number> {
        match self {
            Self::Number(number) => Some(*number),
            Self::Nothing | Self::Word(_) => None,
        }
    }
}

/// The state in the words of the device; nothing for [`Value::Nothing`].
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Nothing => Ok(()),
            Self::Number(number) => number.fmt(f),
            Self::Word(word) => f.write_str(word),
        }
    }
}

/// A state and since when it was: milliseconds since 1970 in UTC, as every
/// time of the store.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub at: i64,
    pub value: Value,
}

/// What a graph needs to know about an entity besides its states.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Description {
    /// What the entity was called.
    pub name: Option<Arc<str>>,
    /// `°C`
    pub unit: Option<Arc<str>>,
    /// `temperature`
    pub device_class: Option<Arc<str>>,
    /// `measurement`, `total` or `total_increasing`. The last two are meters.
    pub state_class: Option<Arc<str>>,
}

/// One change to write down.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub entity_id: Arc<str>,
    pub at: i64,
    pub value: Value,
    /// What is known about the entity from then on, `None` if that is what was
    /// known before.
    pub description: Option<Arc<Description>>,
}

/// Between the id of an entity and the name of an attribute that has a
/// history of its own: `light.hall#brightness`. No entity has it in its id.
pub const OF: char = '#';

/// The attribute by which a meter says when it began again.
pub const LAST_RESET: &str = "last_reset";

/// The attribute of an `event` that says what happened: `single`, `double`.
pub const EVENT_TYPE: &str = "event_type";

/// The id under which the attribute `name` of an entity is kept.
#[must_use]
pub fn part(entity_id: &str, name: &str) -> String {
    format!("{entity_id}{OF}{name}")
}

/// The id of the entity and the name of the attribute that `id` is of.
#[must_use]
pub fn split(id: &str) -> (&str, Option<&str>) {
    id.split_once(OF)
        .map_or((id, None), |(entity, name)| (entity, Some(name)))
}

/// An entity that has another id from now on, or none: then it is taken out.
/// Its attributes go with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    pub from: Arc<str>,
    pub to: Option<Arc<str>>,
    /// The files with a lower number are from before that.
    pub before: u64,
}

impl Move {
    /// Whether it is about `id`.
    pub fn concerns(&self, id: &str) -> bool {
        split(id).0 == &*self.from
    }

    /// What `id` is called now, `None` if it is gone.
    pub fn now(&self, id: &Arc<str>) -> Option<Arc<str>> {
        if !self.concerns(id) {
            return Some(id.clone());
        }
        let to = self.to.as_ref()?;
        Some(
            split(id)
                .1
                .map_or_else(|| to.clone(), |name| part(to, name).into()),
        )
    }
}
