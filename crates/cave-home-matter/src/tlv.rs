// SPDX-License-Identifier: Apache-2.0
//! Values as Matter writes them down (Matter core specification, appendix A).
//!
//! A message is read as a whole into a [`Value`] and then looked at. That
//! costs a little memory for each of them. In return whoever looks for
//! something in it cannot run over its end, and there is one place that has
//! to be right about what comes from the network.

use thiserror::Error;

/// How many levels deep values may be in each other. The deepest message of
/// the protocol has nine, and what a device keeps in its attributes adds a
/// few.
pub const MOST_LEVELS: usize = 24;

/// The name of a value inside another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    /// It has none, like everything in an array.
    Anonymous,
    /// A number that means something in this structure.
    Context(u8),
    /// A number that means the same everywhere in Matter.
    Common(u32),
    /// A number whose meaning the reader has to know from elsewhere.
    Implicit(u32),
    /// A maker, one of its lists, and a number on that.
    Full(u16, u16, u32),
}

/// One value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// A number that may be negative.
    Signed(i64),
    /// A number that is not.
    Unsigned(u64),
    Bool(bool),
    Float(f32),
    Double(f64),
    Text(String),
    Bytes(Vec<u8>),
    Null,
    /// Values with different names, in any order.
    Struct(Vec<(Tag, Self)>),
    /// Values without names.
    Array(Vec<Self>),
    /// Values in this order, with names or without.
    List(Vec<(Tag, Self)>),
}

/// The bytes are not a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("this is not a value: {0}")]
pub struct NotAValue(&'static str);

const SIGNED: u8 = 0x00;
const UNSIGNED: u8 = 0x04;
const FALSE: u8 = 0x08;
const TRUE: u8 = 0x09;
const FLOAT: u8 = 0x0A;
const DOUBLE: u8 = 0x0B;
const TEXT: u8 = 0x0C;
const BYTES: u8 = 0x10;
const NULL: u8 = 0x14;
const STRUCT: u8 = 0x15;
const ARRAY: u8 = 0x16;
const LIST: u8 = 0x17;
const END: u8 = 0x18;

impl Value {
    /// A structure of those of `fields` that are there, by their numbers.
    #[must_use]
    pub fn structure(fields: impl IntoIterator<Item = (u8, Option<Self>)>) -> Self {
        Self::Struct(numbered(fields))
    }

    /// A list of those of `fields` that are there, by their numbers.
    #[must_use]
    pub fn list(fields: impl IntoIterator<Item = (u8, Option<Self>)>) -> Self {
        Self::List(numbered(fields))
    }

    /// What is called `name` in here, if this is a structure or a list and has
    /// it.
    #[must_use]
    pub fn get(&self, name: u8) -> Option<&Self> {
        let (Self::Struct(fields) | Self::List(fields)) = self else {
            return None;
        };
        fields
            .iter()
            .find(|(tag, _)| *tag == Tag::Context(name))
            .map(|(_, value)| value)
    }

    /// The whole number this is, if it fits. Whether it was written as one that
    /// may be negative does not matter: devices differ in that.
    #[must_use]
    pub fn number<N: TryFrom<i128>>(&self) -> Option<N> {
        let number = match self {
            Self::Signed(number) => i128::from(*number),
            Self::Unsigned(number) => i128::from(*number),
            _ => return None,
        };
        N::try_from(number).ok()
    }

    /// The number this is, with a point in it or not.
    #[must_use]
    pub fn measure(&self) -> Option<f64> {
        match self {
            Self::Float(number) => Some(f64::from(*number)),
            Self::Double(number) => Some(*number),
            // What a device measures has less than 32 bits, or loses nothing
            // that a person would see.
            _ => self.number::<i32>().map(f64::from),
        }
    }

    #[must_use]
    pub const fn truth(&self) -> Option<bool> {
        match self {
            Self::Bool(truth) => Some(*truth),
            _ => None,
        }
    }

    #[must_use]
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text.as_str()),
            _ => None,
        }
    }

    #[must_use]
    pub fn bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(bytes) => Some(bytes.as_slice()),
            _ => None,
        }
    }

    /// What is in this array.
    #[must_use]
    pub fn items(&self) -> Option<&[Self]> {
        match self {
            Self::Array(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    /// The bytes of this value without a name.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(Tag::Anonymous, &mut out);
        out
    }

    /// The one value in `bytes`.
    ///
    /// # Errors
    /// It is not one, or not the only one.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, NotAValue> {
        let mut reader = Reader(bytes);
        let Some((Tag::Anonymous, value)) = reader.element(MOST_LEVELS)? else {
            return Err(NotAValue("it does not begin with one"));
        };
        if reader.0.is_empty() {
            Ok(value)
        } else {
            Err(NotAValue("there is something behind it"))
        }
    }

    fn write(&self, tag: Tag, out: &mut Vec<u8>) {
        match self {
            Self::Signed(number) => {
                let bytes = number.to_le_bytes();
                let size = if i8::try_from(*number).is_ok() {
                    0
                } else if i16::try_from(*number).is_ok() {
                    1
                } else if i32::try_from(*number).is_ok() {
                    2
                } else {
                    3
                };
                head(tag, SIGNED | size, out);
                out.extend(bytes.iter().take(1 << size));
            }
            Self::Unsigned(number) => sized(tag, UNSIGNED, *number, out),
            Self::Bool(truth) => head(tag, if *truth { TRUE } else { FALSE }, out),
            Self::Float(number) => {
                head(tag, FLOAT, out);
                out.extend(number.to_le_bytes());
            }
            Self::Double(number) => {
                head(tag, DOUBLE, out);
                out.extend(number.to_le_bytes());
            }
            Self::Text(text) => long(tag, TEXT, text.as_bytes(), out),
            Self::Bytes(bytes) => long(tag, BYTES, bytes, out),
            Self::Null => head(tag, NULL, out),
            Self::Struct(fields) => {
                head(tag, STRUCT, out);
                named(fields, out);
            }
            Self::Array(items) => {
                head(tag, ARRAY, out);
                for item in items {
                    item.write(Tag::Anonymous, out);
                }
                out.push(END);
            }
            Self::List(fields) => {
                head(tag, LIST, out);
                named(fields, out);
            }
        }
    }
}

fn numbered(fields: impl IntoIterator<Item = (u8, Option<Value>)>) -> Vec<(Tag, Value)> {
    fields
        .into_iter()
        .filter_map(|(name, value)| Some((Tag::Context(name), value?)))
        .collect()
}

/// Write what is in a structure or a list, and its end.
fn named(fields: &[(Tag, Value)], out: &mut Vec<u8>) {
    for (tag, value) in fields {
        value.write(*tag, out);
    }
    out.push(END);
}

/// Write the first byte of a value of the type `kind`, and its name.
fn head(tag: Tag, kind: u8, out: &mut Vec<u8>) {
    // Numbers up to 65535 have two bytes, others four.
    let mut number = |short: u8, before: &[u8], number: u32| {
        if let Ok(number) = u16::try_from(number) {
            out.push(short << 5 | kind);
            out.extend(before);
            out.extend(number.to_le_bytes());
        } else {
            out.push((short + 1) << 5 | kind);
            out.extend(before);
            out.extend(number.to_le_bytes());
        }
    };
    match tag {
        Tag::Anonymous => out.push(kind),
        Tag::Context(name) => out.extend([1 << 5 | kind, name]),
        Tag::Common(name) => number(2, &[], name),
        Tag::Implicit(name) => number(4, &[], name),
        Tag::Full(maker, list, name) => {
            let [a, b] = maker.to_le_bytes();
            let [c, d] = list.to_le_bytes();
            number(6, &[a, b, c, d], name);
        }
    }
}

/// Write a value of the type `kind` whose number, or length, is `number`.
fn sized(tag: Tag, kind: u8, number: u64, out: &mut Vec<u8>) {
    let size = if u8::try_from(number).is_ok() {
        0
    } else if u16::try_from(number).is_ok() {
        1
    } else if u32::try_from(number).is_ok() {
        2
    } else {
        3
    };
    head(tag, kind | size, out);
    out.extend(number.to_le_bytes().iter().take(1 << size));
}

fn long(tag: Tag, kind: u8, bytes: &[u8], out: &mut Vec<u8>) {
    // No machine has more bytes than fit in 64 bits.
    sized(tag, kind, bytes.len() as u64, out);
    out.extend(bytes);
}

/// What has not been read yet.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], NotAValue> {
        let (taken, rest) = self
            .0
            .split_at_checked(count)
            .ok_or(NotAValue("it ends too early"))?;
        self.0 = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], NotAValue> {
        let taken = self.take(N)?;
        taken.try_into().map_err(|_| NotAValue("it ends too early"))
    }

    /// The number in the next 1, 2, 4 or 8 bytes, as `size` is 0 to 3.
    fn unsigned(&mut self, size: u8) -> Result<u64, NotAValue> {
        Ok(match size {
            0 => u64::from(u8::from_le_bytes(self.array()?)),
            1 => u64::from(u16::from_le_bytes(self.array()?)),
            2 => u64::from(u32::from_le_bytes(self.array()?)),
            _ => u64::from_le_bytes(self.array()?),
        })
    }

    fn signed(&mut self, size: u8) -> Result<i64, NotAValue> {
        Ok(match size {
            0 => i64::from(i8::from_le_bytes(self.array()?)),
            1 => i64::from(i16::from_le_bytes(self.array()?)),
            2 => i64::from(i32::from_le_bytes(self.array()?)),
            _ => i64::from_le_bytes(self.array()?),
        })
    }

    /// The bytes behind their length.
    fn long(&mut self, size: u8) -> Result<&'a [u8], NotAValue> {
        let length = usize::try_from(self.unsigned(size)?);
        self.take(length.map_err(|_| NotAValue("it ends too early"))?)
    }

    fn tag(&mut self, form: u8) -> Result<Tag, NotAValue> {
        let number = |reader: &mut Self| -> Result<u32, NotAValue> {
            if form % 2 == 0 {
                Ok(u32::from(u16::from_le_bytes(reader.array()?)))
            } else {
                Ok(u32::from_le_bytes(reader.array()?))
            }
        };
        Ok(match form {
            0 => Tag::Anonymous,
            1 => {
                let [name] = self.array()?;
                Tag::Context(name)
            }
            2 | 3 => Tag::Common(number(self)?),
            4 | 5 => Tag::Implicit(number(self)?),
            _ => {
                let maker = u16::from_le_bytes(self.array()?);
                let list = u16::from_le_bytes(self.array()?);
                Tag::Full(maker, list, number(self)?)
            }
        })
    }

    /// The next value and its name, `None` for the end of what it is in. There
    /// may be `levels` more inside it.
    fn element(&mut self, levels: usize) -> Result<Option<(Tag, Value)>, NotAValue> {
        let [first] = self.array()?;
        if first == END {
            return Ok(None);
        }
        let (form, kind) = (first >> 5, first & 0x1F);
        let tag = self.tag(form)?;
        let size = kind & 0x3;
        let value = match kind {
            0x00..=0x03 => Value::Signed(self.signed(size)?),
            0x04..=0x07 => Value::Unsigned(self.unsigned(size)?),
            FALSE => Value::Bool(false),
            TRUE => Value::Bool(true),
            FLOAT => Value::Float(f32::from_le_bytes(self.array()?)),
            DOUBLE => Value::Double(f64::from_le_bytes(self.array()?)),
            0x0C..=0x0F => {
                let text = std::str::from_utf8(self.long(size)?);
                Value::Text(text.map_err(|_| NotAValue("a text is none"))?.to_owned())
            }
            0x10..=0x13 => Value::Bytes(self.long(size)?.to_vec()),
            NULL => Value::Null,
            STRUCT | ARRAY | LIST => {
                let levels = levels
                    .checked_sub(1)
                    .ok_or(NotAValue("it has too many levels"))?;
                self.inside(kind, levels)?
            }
            _ => return Err(NotAValue("there is no such type")),
        };
        Ok(Some((tag, value)))
    }

    /// What is in the structure, the array or the list that has just begun.
    fn inside(&mut self, kind: u8, levels: usize) -> Result<Value, NotAValue> {
        let mut fields = Vec::new();
        while let Some((tag, value)) = self.element(levels)? {
            let is_anonymous = tag == Tag::Anonymous;
            if (kind == STRUCT && is_anonymous) || (kind == ARRAY && !is_anonymous) {
                return Err(NotAValue("a name is missing, or is one too many"));
            }
            fields.push((tag, value));
        }
        Ok(match kind {
            STRUCT => Value::Struct(fields),
            ARRAY => Value::Array(fields.into_iter().map(|(_, value)| value).collect()),
            _ => Value::List(fields),
        })
    }
}

macro_rules! from_unsigned {
    ($($number:ty),*) => {$(
        impl From<$number> for Value {
            fn from(number: $number) -> Self {
                Self::Unsigned(u64::from(number))
            }
        }
    )*};
}
from_unsigned!(u8, u16, u32, u64);

impl From<bool> for Value {
    fn from(truth: bool) -> Self {
        Self::Bool(truth)
    }
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Self::Text(text.to_owned())
    }
}

impl From<&[u8]> for Value {
    fn from(bytes: &[u8]) -> Self {
        Self::Bytes(bytes.to_vec())
    }
}
