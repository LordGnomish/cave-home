// SPDX-License-Identifier: Apache-2.0
//! A small, std-only JSON value tree.
//!
//! This crate is the Kubernetes apiserver *decision core* and deliberately
//! avoids pulling in a serialization framework: the REST/patch/selector logic
//! operates on an in-memory value tree, not on the wire. `Value` models the
//! object graph an apiserver manipulates (merge-patch, field selectors, label
//! maps) without any external dependency. [`Value::parse`] (recursive-descent,
//! RFC 8259) and [`Value::to_json_string`] together form the JSON wire codec the
//! HTTP transport reads request bodies with and writes responses with.
//!
//! Behavioural reference: the JSON object model used throughout the Kubernetes
//! API conventions and RFC 7396 (JSON Merge Patch) / RFC 6902 (JSON Patch).

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};

use crate::num::{f64_to_i64, i64_to_f64};

/// A JSON value. Objects use a `BTreeMap` so iteration/serialization is
/// deterministic (important for stable test assertions and stable diffs).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Value {
    /// JSON `null`.
    #[default]
    Null,
    /// JSON boolean.
    Bool(bool),
    /// JSON number. Kubernetes never needs more than an `f64` of range for the
    /// fields the decision core inspects; integers round-trip exactly up to
    /// 2^53 which covers every count/port/version we model.
    Number(f64),
    /// JSON string.
    String(String),
    /// JSON array.
    Array(Vec<Self>),
    /// JSON object (sorted keys).
    Object(BTreeMap<String, Self>),
}

impl Value {
    /// Build an empty object.
    #[must_use]
    pub const fn object() -> Self {
        Self::Object(BTreeMap::new())
    }

    /// Borrow as object map.
    #[must_use]
    pub const fn as_object(&self) -> Option<&BTreeMap<String, Self>> {
        match self {
            Self::Object(m) => Some(m),
            _ => None,
        }
    }

    /// Mutably borrow as object map.
    #[must_use]
    pub const fn as_object_mut(&mut self) -> Option<&mut BTreeMap<String, Self>> {
        match self {
            Self::Object(m) => Some(m),
            _ => None,
        }
    }

    /// Borrow as string.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    /// Borrow as array.
    #[must_use]
    pub fn as_array(&self) -> Option<&[Self]> {
        match self {
            Self::Array(a) => Some(a.as_slice()),
            _ => None,
        }
    }

    /// Borrow as bool.
    #[must_use]
    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// True for JSON null.
    #[must_use]
    pub const fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// Look up a key on an object.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Self> {
        self.as_object().and_then(|m| m.get(key))
    }

    /// Resolve a dotted path (`a.b.c`) against nested objects. Returns `None`
    /// at the first non-object/missing segment. Used by field selectors.
    #[must_use]
    pub fn pointer(&self, path: &str) -> Option<&Self> {
        let mut cur = self;
        for seg in path.split('.') {
            cur = cur.get(seg)?;
        }
        Some(cur)
    }

    /// Set `key` to `value` on an object, creating object-ness if needed is
    /// **not** done here — caller must ensure self is an object.
    pub fn insert(&mut self, key: impl Into<String>, value: Self) {
        if let Self::Object(m) = self {
            m.insert(key.into(), value);
        }
    }

    /// How many bytes of memory this takes, as an upper estimate: a number is a
    /// whole value here, and a map has room for some entries as soon as it has
    /// one. So it can be many times what the text has.
    #[must_use]
    pub fn weight(&self) -> usize {
        weight::OF_A_VALUE + self.weight_of_parts()
    }

    /// What it takes besides the value itself.
    fn weight_of_parts(&self) -> usize {
        match self {
            Self::Null | Self::Bool(_) | Self::Number(_) => 0,
            Self::String(text) => weight::of_text(text.len()),
            Self::Array(items) => items.iter().map(Self::weight).sum(),
            Self::Object(entries) => {
                let parts = entries
                    .iter()
                    .map(|(key, value)| weight::of_text(key.len()) + value.weight_of_parts());
                weight::of_entries(entries.len()) + parts.sum::<usize>()
            }
        }
    }

    /// Render to a canonical, compact JSON string (sorted keys). This is for
    /// diagnostics, stable diffing and tests — not a negotiated wire codec.
    #[must_use]
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        // write! into a String is infallible; ignore the formatting Result.
        let _ = self.write_json(&mut out);
        out
    }

    fn write_json(&self, out: &mut String) -> fmt::Result {
        match self {
            Self::Null => out.write_str("null"),
            Self::Bool(true) => out.write_str("true"),
            Self::Bool(false) => out.write_str("false"),
            Self::Number(n) => {
                if n.fract() == 0.0 && n.is_finite() && n.abs() < 9e15 {
                    write!(out, "{}", f64_to_i64(*n))
                } else if n.is_finite() && !(1e-7..=1e21).contains(&n.abs()) {
                    // Up to 308 zeros otherwise.
                    write!(out, "{n:e}")
                } else if n.is_finite() {
                    write!(out, "{n}")
                } else {
                    // JSON has no NaN/Inf; emit null to stay valid.
                    out.write_str("null")
                }
            }
            Self::String(s) => write_json_string(s, out),
            Self::Array(a) => {
                out.write_char('[')?;
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        out.write_char(',')?;
                    }
                    v.write_json(out)?;
                }
                out.write_char(']')
            }
            Self::Object(m) => {
                out.write_char('{')?;
                for (i, (k, v)) in m.iter().enumerate() {
                    if i > 0 {
                        out.write_char(',')?;
                    }
                    write_json_string(k, out)?;
                    out.write_char(':')?;
                    v.write_json(out)?;
                }
                out.write_char('}')
            }
        }
    }
}

/// What the parts of a [`Value`] take in memory.
mod weight {
    use super::Value;

    /// A value without its parts.
    pub(super) const OF_A_VALUE: usize = size_of::<Value>();

    /// The most entries of a map that are together in one piece of memory, and
    /// the fewest in one of several (`std::collections::BTreeMap`, "B = 6").
    const MOST: usize = 11;
    const FEWEST: usize = 5;

    /// Such a piece, which has room for all of them from the beginning, with
    /// what holds the pieces together.
    const OF_A_PIECE: usize = MOST * (size_of::<String>() + OF_A_VALUE) + 128;

    /// The letters of a text, and what a piece of memory costs besides.
    pub(super) const fn of_text(length: usize) -> usize {
        if length == 0 { 0 } else { length + 16 }
    }

    /// So many entries of a map, without the letters of their names and the
    /// parts of their values.
    pub(super) const fn of_entries(count: usize) -> usize {
        let pieces = match count {
            0 => 0,
            1..=MOST => 1,
            _ => count.div_ceil(FEWEST),
        };
        pieces * OF_A_PIECE
    }
}

fn write_json_string(s: &str, out: &mut String) -> fmt::Result {
    out.write_char('"')?;
    for c in s.chars() {
        match c {
            '"' => out.write_str("\\\"")?,
            '\\' => out.write_str("\\\\")?,
            '\n' => out.write_str("\\n")?,
            '\r' => out.write_str("\\r")?,
            '\t' => out.write_str("\\t")?,
            c if (c as u32) < 0x20 => write!(out, "\\u{:04x}", c as u32)?,
            c => out.write_char(c)?,
        }
    }
    out.write_char('"')
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Self::String(s.to_string())
    }
}
impl From<String> for Value {
    fn from(s: String) -> Self {
        Self::String(s)
    }
}
impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Self::Bool(b)
    }
}
impl From<i64> for Value {
    fn from(n: i64) -> Self {
        Self::Number(i64_to_f64(n))
    }
}
impl From<f64> for Value {
    fn from(n: f64) -> Self {
        Self::Number(n)
    }
}

/// A JSON parse failure: a human-readable reason plus the byte offset at which
/// it was detected. Kept deliberately small (std-only) — the transport layer
/// maps it to a `BadRequest` status.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JsonError {
    /// What went wrong.
    pub message: String,
    /// Byte offset into the input where the error was detected.
    pub offset: usize,
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "invalid JSON at offset {}: {}",
            self.offset, self.message
        )
    }
}

impl std::error::Error for JsonError {}

/// Parse a JSON document into a [`Value`].
///
/// A recursive-descent parser over the documented JSON grammar (RFC 8259), with
/// no external dependency — the apiserver decision core deserializes request
/// bodies into the same value tree the REST/patch/selector logic operates on.
/// Trailing non-whitespace content after the top-level value is rejected.
///
/// # Errors
/// Returns [`JsonError`] for any malformed input (bad token, unterminated
/// string, trailing garbage, empty input, …).
pub fn parse(input: &str) -> std::result::Result<Value, JsonError> {
    let mut p = Parser {
        bytes: input.as_bytes(),
        pos: 0,
        depth: 0,
    };
    p.skip_ws();
    let v = p.parse_value()?;
    p.skip_ws();
    if p.pos != p.bytes.len() {
        return Err(p.err("unexpected trailing characters"));
    }
    Ok(v)
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
    /// How many arrays and objects are open.
    depth: usize,
}

impl Parser<'_> {
    fn err(&self, message: &str) -> JsonError {
        JsonError {
            message: message.to_string(),
            offset: self.pos,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if b == b' ' || b == b'\t' || b == b'\n' || b == b'\r' {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_value(&mut self) -> std::result::Result<Value, JsonError> {
        match self.peek() {
            Some(b'{') => self.one_deeper(Self::parse_object),
            Some(b'[') => self.one_deeper(Self::parse_array),
            Some(b'"') => Ok(Value::String(self.parse_string()?)),
            Some(b't' | b'f') => self.parse_bool(),
            Some(b'n') => self.parse_null(),
            Some(b'-' | b'0'..=b'9') => self.parse_number(),
            _ => Err(self.err("expected a JSON value")),
        }
    }

    /// Read an array or an object, as deep as [`ValueParser`] goes.
    fn one_deeper(
        &mut self,
        read: impl FnOnce(&mut Self) -> std::result::Result<Value, JsonError>,
    ) -> std::result::Result<Value, JsonError> {
        if self.depth >= ValueParser::MAX_DEPTH {
            return Err(self.err("nesting too deep"));
        }
        self.depth += 1;
        let value = read(self);
        self.depth -= 1;
        value
    }

    fn expect_lit(&mut self, lit: &str, value: Value) -> std::result::Result<Value, JsonError> {
        let end = self.pos + lit.len();
        if self.bytes.get(self.pos..end) == Some(lit.as_bytes()) {
            self.pos = end;
            Ok(value)
        } else {
            Err(self.err("invalid literal"))
        }
    }

    fn parse_null(&mut self) -> std::result::Result<Value, JsonError> {
        self.expect_lit("null", Value::Null)
    }

    fn parse_bool(&mut self) -> std::result::Result<Value, JsonError> {
        if self.peek() == Some(b't') {
            self.expect_lit("true", Value::Bool(true))
        } else {
            self.expect_lit("false", Value::Bool(false))
        }
    }

    fn parse_number(&mut self) -> std::result::Result<Value, JsonError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let slice = &self.bytes[start..self.pos];
        if slice.is_empty() || slice == b"-" {
            return Err(self.err("invalid number"));
        }
        // The slice is ASCII digits/sign/dot/exp by construction → valid UTF-8.
        let text = std::str::from_utf8(slice).map_err(|_| self.err("invalid number"))?;
        let n: f64 = text.parse().map_err(|_| JsonError {
            message: "number out of range".to_string(),
            offset: start,
        })?;
        Ok(Value::Number(n))
    }

    fn parse_string(&mut self) -> std::result::Result<String, JsonError> {
        // Opening quote.
        debug_assert_eq!(self.peek(), Some(b'"'));
        self.pos += 1;
        let mut out = String::new();
        loop {
            match self.peek() {
                None => return Err(self.err("unterminated string")),
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.pos += 1;
                    match self.peek() {
                        Some(b'"') => out.push('"'),
                        Some(b'\\') => out.push('\\'),
                        Some(b'/') => out.push('/'),
                        Some(b'n') => out.push('\n'),
                        Some(b't') => out.push('\t'),
                        Some(b'r') => out.push('\r'),
                        Some(b'b') => out.push('\u{0008}'),
                        Some(b'f') => out.push('\u{000C}'),
                        Some(b'u') => {
                            let cp = self.parse_unicode_escape()?;
                            out.push(cp);
                            continue;
                        }
                        _ => return Err(self.err("invalid escape")),
                    }
                    self.pos += 1;
                }
                Some(_) => {
                    // Everything up to the next quote or backslash, as in
                    // `ValueParser::parse_string`.
                    let rest = &self.bytes[self.pos..];
                    let end = rest.iter().position(|b| matches!(b, b'"' | b'\\'));
                    let plain = &rest[..end.unwrap_or(rest.len())];
                    let text = std::str::from_utf8(plain).map_err(|_| self.err("invalid UTF-8"))?;
                    out.push_str(text);
                    self.pos += plain.len();
                }
            }
        }
    }

    fn parse_hex4(&mut self) -> std::result::Result<u32, JsonError> {
        // pos is at the 'u'; advance past it then read 4 hex digits.
        self.pos += 1;
        let end = self.pos + 4;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or_else(|| self.err("truncated \\u escape"))?;
        let text = std::str::from_utf8(slice).map_err(|_| self.err("bad \\u escape"))?;
        let cp = u32::from_str_radix(text, 16).map_err(|_| self.err("bad \\u hex"))?;
        self.pos = end;
        Ok(cp)
    }

    fn parse_unicode_escape(&mut self) -> std::result::Result<char, JsonError> {
        let hi = self.parse_hex4()?;
        // Surrogate pair: high surrogate followed by \uXXXX low surrogate.
        if (0xD800..=0xDBFF).contains(&hi) {
            if self.peek() == Some(b'\\') && self.bytes.get(self.pos + 1) == Some(&b'u') {
                self.pos += 1; // consume backslash; parse_hex4 consumes the 'u'
                let lo = self.parse_hex4()?;
                if (0xDC00..=0xDFFF).contains(&lo) {
                    let c = 0x1_0000 + ((hi - 0xD800) << 10) + (lo - 0xDC00);
                    return char::from_u32(c).ok_or_else(|| self.err("invalid surrogate pair"));
                }
            }
            return Err(self.err("unpaired high surrogate"));
        }
        char::from_u32(hi).ok_or_else(|| self.err("invalid \\u code point"))
    }

    fn parse_array(&mut self) -> std::result::Result<Value, JsonError> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Value::Array(items));
        }
        loop {
            self.skip_ws();
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Value::Array(items));
                }
                _ => return Err(self.err("expected ',' or ']' in array")),
            }
        }
    }

    fn parse_object(&mut self) -> std::result::Result<Value, JsonError> {
        self.pos += 1; // '{'
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Value::Object(map));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(self.err("expected string key in object"));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(self.err("expected ':' after key"));
            }
            self.pos += 1;
            self.skip_ws();
            let value = self.parse_value()?;
            map.insert(key, value);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Value::Object(map));
                }
                _ => return Err(self.err("expected ',' or '}' in object")),
            }
        }
    }
}

/// Build a `Value::Object` from key/value pairs.
#[must_use]
pub fn obj<const N: usize>(pairs: [(&str, Value); N]) -> Value {
    let mut m = BTreeMap::new();
    for (k, v) in pairs {
        m.insert(k.to_string(), v);
    }
    Value::Object(m)
}

/// Why a JSON document could not be parsed. Carries the byte offset of the
/// first problem so callers can render a `400` with a useful message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// Input ended while a value/string/container was still open.
    UnexpectedEof,
    /// A character that cannot begin or continue the current production.
    Unexpected {
        /// Byte offset of the offending character.
        pos: usize,
        /// The character found.
        found: char,
    },
    /// A numeric token that is not valid JSON (e.g. `1.` or `--3`).
    InvalidNumber(String),
    /// An unrecognised `\` escape, or a malformed `\uXXXX` sequence.
    InvalidEscape,
    /// Non-whitespace bytes followed a complete top-level value.
    TrailingData(usize),
    /// Nesting exceeded [`ValueParser::MAX_DEPTH`] (a depth guard against hostile
    /// deeply-nested input).
    TooDeep,
    /// It would take more memory than it may ([`Value::parse_within`]).
    TooLarge,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEof => f.write_str("unexpected end of JSON input"),
            Self::Unexpected { pos, found } => {
                write!(f, "unexpected character {found:?} at byte {pos}")
            }
            Self::InvalidNumber(s) => write!(f, "invalid JSON number {s:?}"),
            Self::InvalidEscape => f.write_str("invalid JSON string escape"),
            Self::TrailingData(pos) => write!(f, "trailing data after JSON value at byte {pos}"),
            Self::TooDeep => f.write_str("JSON nesting too deep"),
            Self::TooLarge => f.write_str("this takes too much memory"),
        }
    }
}

impl std::error::Error for ParseError {}

impl Value {
    /// Parse a complete JSON document into a [`Value`].
    ///
    /// A hand-written recursive-descent parser over the [RFC 8259] grammar with
    /// a fixed nesting limit. It is the read half of the apiserver wire codec:
    /// the write half is [`Value::to_json_string`]. No external dependency.
    ///
    /// [RFC 8259]: https://www.rfc-editor.org/rfc/rfc8259
    ///
    /// # Errors
    /// A [`ParseError`] pinpointing the first malformed token, trailing data,
    /// or excessive nesting.
    pub fn parse(input: &str) -> Result<Self, ParseError> {
        Self::parse_within(input, usize::MAX)
    }

    /// [`Self::parse`] for a value whose [`Self::weight`] is `most` at most. It
    /// stops where it would become more, so that no more memory is taken.
    ///
    /// # Errors
    /// As [`Self::parse`], and [`ParseError::TooLarge`].
    pub fn parse_within(input: &str, most: usize) -> Result<Self, ParseError> {
        let mut p = ValueParser::new(input, most);
        p.add(weight::OF_A_VALUE)?;
        p.skip_ws();
        let value = p.parse_value(0)?;
        p.skip_ws();
        if p.pos != p.bytes.len() {
            return Err(ParseError::TrailingData(p.pos));
        }
        Ok(value)
    }
}

/// Cursor over the input bytes. JSON structural characters are all ASCII, so we
/// scan bytes and only decode UTF-8 for string contents.
struct ValueParser<'a> {
    bytes: &'a [u8],
    pos: usize,
    /// How much the rest may weigh.
    room: usize,
}

impl<'a> ValueParser<'a> {
    /// Maximum container nesting depth. Others stop at 128 (`serde_json`), and
    /// there are some more around an object in a list, a table or an event.
    const MAX_DEPTH: usize = 100;

    const fn new(input: &'a str, room: usize) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
            room,
        }
    }

    /// Count something that weighs so much.
    fn add(&mut self, weight: usize) -> Result<(), ParseError> {
        self.room = self.room.checked_sub(weight).ok_or(ParseError::TooLarge)?;
        Ok(())
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<Value, ParseError> {
        match self.peek().ok_or(ParseError::UnexpectedEof)? {
            b'n' => self.parse_lit("null", Value::Null),
            b't' => self.parse_lit("true", Value::Bool(true)),
            b'f' => self.parse_lit("false", Value::Bool(false)),
            b'"' => Ok(Value::String(self.parse_string()?)),
            b'[' => self.parse_array(depth),
            b'{' => self.parse_object(depth),
            b'-' | b'0'..=b'9' => self.parse_number(),
            other => Err(ParseError::Unexpected {
                pos: self.pos,
                found: other as char,
            }),
        }
    }

    fn parse_lit(&mut self, lit: &str, value: Value) -> Result<Value, ParseError> {
        let end = self.pos + lit.len();
        if self.bytes.get(self.pos..end) == Some(lit.as_bytes()) {
            self.pos = end;
            Ok(value)
        } else if self.pos >= self.bytes.len() {
            Err(ParseError::UnexpectedEof)
        } else {
            Err(ParseError::Unexpected {
                pos: self.pos,
                found: self.bytes[self.pos] as char,
            })
        }
    }

    fn parse_number(&mut self) -> Result<Value, ParseError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while matches!(
            self.peek(),
            Some(b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
        ) {
            self.pos += 1;
        }
        let tok = std::str::from_utf8(&self.bytes[start..self.pos]).unwrap_or("");
        // Reject the leniencies Rust's f64 parser allows but JSON forbids, then
        // delegate the numeric value to the standard library.
        if tok.is_empty() || tok.ends_with(['.', 'e', 'E', '+', '-']) {
            return Err(ParseError::InvalidNumber(tok.to_string()));
        }
        tok.parse::<f64>()
            .map(Value::Number)
            .map_err(|_| ParseError::InvalidNumber(tok.to_string()))
    }

    fn parse_string(&mut self) -> Result<String, ParseError> {
        debug_assert_eq!(self.peek(), Some(b'"'));
        self.pos += 1; // opening quote
        let mut out = String::new();
        loop {
            let b = self.peek().ok_or(ParseError::UnexpectedEof)?;
            match b {
                b'"' => {
                    self.pos += 1;
                    self.add(weight::of_text(out.len()))?;
                    return Ok(out);
                }
                b'\\' => {
                    self.pos += 1;
                    self.parse_escape(&mut out)?;
                }
                // A raw control char (< 0x20) is illegal in a JSON string.
                0x00..=0x1F => {
                    return Err(ParseError::Unexpected {
                        pos: self.pos,
                        found: b as char,
                    });
                }
                _ => {
                    // Everything up to the next byte that means something is
                    // taken at once. These are ASCII, so none of them is a part
                    // of another character.
                    let rest = &self.bytes[self.pos..];
                    let means_something = |b: &u8| matches!(b, b'"' | b'\\' | 0x00..=0x1F);
                    let end = rest.iter().position(means_something);
                    let plain = &rest[..end.unwrap_or(rest.len())];
                    let text = std::str::from_utf8(plain).map_err(|_| ParseError::InvalidEscape)?;
                    out.push_str(text);
                    self.pos += plain.len();
                }
            }
        }
    }

    fn parse_escape(&mut self, out: &mut String) -> Result<(), ParseError> {
        let e = self.peek().ok_or(ParseError::UnexpectedEof)?;
        self.pos += 1;
        let ch = match e {
            b'"' => '"',
            b'\\' => '\\',
            b'/' => '/',
            b'b' => '\u{0008}',
            b'f' => '\u{000C}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => return self.parse_unicode_escape(out),
            _ => return Err(ParseError::InvalidEscape),
        };
        out.push(ch);
        Ok(())
    }

    fn parse_unicode_escape(&mut self, out: &mut String) -> Result<(), ParseError> {
        let hi = self.read_hex4()?;
        // Surrogate pair: a high surrogate must be followed by `\uXXXX` low one.
        if (0xD800..=0xDBFF).contains(&hi) {
            if self.bytes.get(self.pos) != Some(&b'\\')
                || self.bytes.get(self.pos + 1) != Some(&b'u')
            {
                return Err(ParseError::InvalidEscape);
            }
            self.pos += 2;
            let lo = self.read_hex4()?;
            if !(0xDC00..=0xDFFF).contains(&lo) {
                return Err(ParseError::InvalidEscape);
            }
            let c = 0x1_0000 + ((hi - 0xD800) << 10) + (lo - 0xDC00);
            out.push(char::from_u32(c).ok_or(ParseError::InvalidEscape)?);
        } else {
            out.push(char::from_u32(hi).ok_or(ParseError::InvalidEscape)?);
        }
        Ok(())
    }

    fn read_hex4(&mut self) -> Result<u32, ParseError> {
        let slice = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or(ParseError::UnexpectedEof)?;
        let s = std::str::from_utf8(slice).map_err(|_| ParseError::InvalidEscape)?;
        let v = u32::from_str_radix(s, 16).map_err(|_| ParseError::InvalidEscape)?;
        self.pos += 4;
        Ok(v)
    }

    fn parse_array(&mut self, depth: usize) -> Result<Value, ParseError> {
        if depth >= Self::MAX_DEPTH {
            return Err(ParseError::TooDeep);
        }
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Value::Array(items));
        }
        loop {
            self.skip_ws();
            self.add(weight::OF_A_VALUE)?;
            items.push(self.parse_value(depth + 1)?);
            self.skip_ws();
            match self.peek().ok_or(ParseError::UnexpectedEof)? {
                b',' => self.pos += 1,
                b']' => {
                    self.pos += 1;
                    return Ok(Value::Array(items));
                }
                other => {
                    return Err(ParseError::Unexpected {
                        pos: self.pos,
                        found: other as char,
                    });
                }
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<Value, ParseError> {
        if depth >= Self::MAX_DEPTH {
            return Err(ParseError::TooDeep);
        }
        self.pos += 1; // '{'
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Value::Object(map));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return match self.peek() {
                    Some(c) => Err(ParseError::Unexpected {
                        pos: self.pos,
                        found: c as char,
                    }),
                    None => Err(ParseError::UnexpectedEof),
                };
            }
            let count = map.len();
            self.add(weight::of_entries(count + 1) - weight::of_entries(count))?;
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return match self.peek() {
                    Some(c) => Err(ParseError::Unexpected {
                        pos: self.pos,
                        found: c as char,
                    }),
                    None => Err(ParseError::UnexpectedEof),
                };
            }
            self.pos += 1; // ':'
            self.skip_ws();
            let value = self.parse_value(depth + 1)?;
            map.insert(key, value);
            self.skip_ws();
            match self.peek().ok_or(ParseError::UnexpectedEof)? {
                b',' => self.pos += 1,
                b'}' => {
                    self.pos += 1;
                    return Ok(Value::Object(map));
                }
                other => {
                    return Err(ParseError::Unexpected {
                        pos: self.pos,
                        found: other as char,
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

    #[test]
    fn parse_primitives() -> TestResult {
        assert_eq!(Value::parse("null")?, Value::Null);
        assert_eq!(Value::parse("true")?, Value::Bool(true));
        assert_eq!(Value::parse("false")?, Value::Bool(false));
        assert_eq!(Value::parse("42")?, Value::Number(42.0));
        assert_eq!(Value::parse("-3.5e2")?, Value::Number(-350.0));
        assert_eq!(Value::parse("\"hi\"")?, Value::from("hi"));
        Ok(())
    }

    #[test]
    fn parse_string_escapes() -> TestResult {
        assert_eq!(
            Value::parse(r#""a\"b\nc\t\\""#)?,
            Value::from("a\"b\nc\t\\")
        );
        assert_eq!(Value::parse(r#""Aé""#)?, Value::from("Aé"));
        // surrogate pair → 😀
        assert_eq!(Value::parse(r#""😀""#)?, Value::from("😀"));
        Ok(())
    }

    /// An object can be as large as 3 MiB, and nearly all of it one string:
    /// a file in a `ConfigMap`, for example.
    #[test]
    fn the_time_for_a_string_grows_like_its_length() -> TestResult {
        let text = "\u{fc}x\u{1f600}".repeat(200_000);
        let begun = std::time::Instant::now();
        let value = Value::parse(&format!("\"{text}\\n{text}\""))?;
        // A few milliseconds, or seconds on a very busy computer. If it grew
        // like the square of the length it would be minutes.
        assert!(begun.elapsed().as_secs() < 20, "{:?}", begun.elapsed());
        assert_eq!(value, Value::from(format!("{text}\n{text}")));
        Ok(())
    }

    #[test]
    fn parse_array_and_object_with_whitespace() -> TestResult {
        let v = Value::parse("  [1, 2, 3]  ")?;
        assert_eq!(
            v,
            Value::Array(vec![
                Value::from(1_i64),
                Value::from(2_i64),
                Value::from(3_i64)
            ])
        );
        let o = Value::parse("{\n  \"b\": 2,\n  \"a\": \"x\"\n}")?;
        assert_eq!(o, obj([("a", Value::from("x")), ("b", Value::from(2_i64))]));
        Ok(())
    }

    #[test]
    fn parse_nested_pod_roundtrips_through_serialize() -> TestResult {
        let src = r#"{"apiVersion":"v1","kind":"Pod","metadata":{"name":"nginx","namespace":"default"},"spec":{"containers":[{"image":"nginx:latest","name":"web"}]}}"#;
        let v = Value::parse(src)?;
        // canonical re-serialization must round-trip exactly (keys already sorted).
        assert_eq!(v.to_json_string(), src);
        assert_eq!(
            v.pointer("metadata.name").and_then(Value::as_str),
            Some("nginx")
        );
        assert_eq!(
            v.pointer("spec.containers")
                .and_then(Value::as_array)
                .map(<[_]>::len),
            Some(1)
        );
        Ok(())
    }

    #[test]
    fn parse_rejects_garbage() {
        assert!(Value::parse("").is_err());
        assert!(Value::parse("{").is_err());
        assert!(Value::parse("[1,]").is_err());
        assert!(Value::parse("nul").is_err());
        assert!(Value::parse("{\"a\":1} trailing").is_err());
        assert!(Value::parse("\"unterminated").is_err());
    }

    #[test]
    fn parse_empty_containers() -> TestResult {
        assert_eq!(Value::parse("[]")?, Value::Array(vec![]));
        assert_eq!(Value::parse("{}")?, Value::object());
        Ok(())
    }

    #[test]
    fn pointer_resolves_nested() {
        let v = obj([("a", obj([("b", Value::from("x"))]))]);
        assert_eq!(v.pointer("a.b").and_then(Value::as_str), Some("x"));
        assert!(v.pointer("a.c").is_none());
        assert!(v.pointer("z").is_none());
    }

    #[test]
    fn to_json_string_sorts_keys_and_quotes() {
        let v = obj([("b", Value::from(2_i64)), ("a", Value::from("hi"))]);
        assert_eq!(v.to_json_string(), r#"{"a":"hi","b":2}"#);
    }

    #[test]
    fn integers_render_without_decimal() {
        assert_eq!(Value::from(42_i64).to_json_string(), "42");
        assert_eq!(Value::from(1.5_f64).to_json_string(), "1.5");
    }

    #[test]
    fn string_escaping() {
        assert_eq!(Value::from("a\"b\nc").to_json_string(), r#""a\"b\nc""#);
    }

    // --- parser (request-body decode) ---------------------------------------

    #[test]
    fn parse_literals() -> TestResult {
        assert_eq!(parse("null")?, Value::Null);
        assert_eq!(parse("true")?, Value::Bool(true));
        assert_eq!(parse("false")?, Value::Bool(false));
        Ok(())
    }

    #[test]
    fn parse_numbers() -> TestResult {
        assert_eq!(parse("42")?, Value::from(42_i64));
        assert_eq!(parse("-7")?, Value::from(-7_i64));
        assert_eq!(parse("1.5")?, Value::from(1.5_f64));
        assert_eq!(parse("1e3")?, Value::from(1000.0_f64));
        assert_eq!(parse("-2.5e-1")?, Value::from(-0.25_f64));
        Ok(())
    }

    #[test]
    fn parse_strings_with_escapes() -> TestResult {
        assert_eq!(parse(r#""hi""#)?, Value::from("hi"));
        assert_eq!(parse(r#""a\"b\nc""#)?, Value::from("a\"b\nc"));
        assert_eq!(parse(r#""A""#)?, Value::from("A"));
        assert_eq!(parse(r#""tab\there""#)?, Value::from("tab\there"));
        Ok(())
    }

    #[test]
    fn parse_array_and_object_nested() -> TestResult {
        let v = parse(r#"{"a":[1,2,{"b":true}],"c":null}"#)?;
        assert_eq!(
            v.pointer("a").and_then(Value::as_array).map(<[_]>::len),
            Some(3)
        );
        assert_eq!(v.pointer("c"), Some(&Value::Null));
        // index 2 of array is an object {b:true}
        let third = &v
            .pointer("a")
            .and_then(Value::as_array)
            .ok_or("a is not an array")?[2];
        assert_eq!(third.pointer("b"), Some(&Value::Bool(true)));
        Ok(())
    }

    #[test]
    fn parse_ignores_surrounding_whitespace() -> TestResult {
        assert_eq!(parse("  \n\t {\r\n }  ")?, Value::object());
        Ok(())
    }

    #[test]
    fn parse_round_trips_to_json_string() -> TestResult {
        for raw in [
            r#"{"apiVersion":"v1","kind":"Pod","metadata":{"name":"nginx","namespace":"default"},"spec":{"replicas":3}}"#,
            r"[1,2,3]",
            r#"{"nested":{"deep":{"x":[true,false,null]}}}"#,
        ] {
            let v = parse(raw)?;
            let s = v.to_json_string();
            let v2 = parse(&s)?;
            assert_eq!(v, v2, "round-trip for {raw}");
        }
        Ok(())
    }

    #[test]
    fn parse_rejects_trailing_garbage() {
        assert!(parse("{} junk").is_err());
        assert!(parse("123 456").is_err());
    }

    #[test]
    fn parse_rejects_unterminated_and_malformed() {
        assert!(parse(r#""no end"#).is_err());
        assert!(parse("{\"a\":}").is_err());
        assert!(parse("[1,]").is_err());
        assert!(parse("").is_err());
        assert!(parse("tru").is_err());
    }

    // --- pinned number conversions ------------------------------------------

    #[test]
    fn number_rendering_is_pinned_for_integral_fractional_and_special_values() {
        let cases: [(f64, &str); 17] = [
            (0.0, "0"),
            (-0.0, "0"),
            (42.0, "42"),
            (-7.0, "-7"),
            (1e15, "1000000000000000"),
            (-1e15, "-1000000000000000"),
            (8_999_999_999_999_999.0, "8999999999999999"),
            (-8_999_999_999_999_999.0, "-8999999999999999"),
            // From 9e15 on the value is written by `f64`'s `Display`.
            (9e15, "9000000000000000"),
            (1e16, "10000000000000000"),
            (1e21, "1000000000000000000000"),
            (1.5, "1.5"),
            (-0.25, "-0.25"),
            (1e-7, "0.0000001"),
            (f64::NAN, "null"),
            (f64::INFINITY, "null"),
            (f64::NEG_INFINITY, "null"),
        ];
        for (number, expected) in cases {
            assert_eq!(
                Value::Number(number).to_json_string(),
                expected,
                "number {number:?}"
            );
        }
    }

    #[test]
    fn integers_become_the_nearest_float_ties_to_even() -> TestResult {
        let cases: [(i64, f64); 12] = [
            (0, 0.0),
            (1, 1.0),
            (-1, -1.0),
            (42, 42.0),
            (-86_400, -86_400.0),
            (9_007_199_254_740_992, 9_007_199_254_740_992.0),
            // 2^53 + 1 is halfway between two floats: the even one is below.
            (9_007_199_254_740_993, 9_007_199_254_740_992.0),
            (9_007_199_254_740_994, 9_007_199_254_740_994.0),
            // 2^53 + 3 is halfway again: the even one is above.
            (9_007_199_254_740_995, 9_007_199_254_740_996.0),
            (-9_007_199_254_740_993, -9_007_199_254_740_992.0),
            (i64::MAX, 9_223_372_036_854_775_808.0),
            (i64::MIN, -9_223_372_036_854_775_808.0),
        ];
        for (integer, expected) in cases {
            let Value::Number(number) = Value::from(integer) else {
                return Err(format!("{integer} did not become a number").into());
            };
            assert_eq!(number.to_bits(), expected.to_bits(), "integer {integer}");
        }
        // Beyond 9e15 the float is written by `Display` (shortest digits that
        // read back as the same `f64`), not as the original integer.
        assert_eq!(
            Value::from(i64::MAX).to_json_string(),
            "9223372036854776000"
        );
        assert_eq!(
            Value::from(i64::MIN).to_json_string(),
            "-9223372036854776000"
        );
        // The same holds for parsed documents: 2^53 + 1 comes back as 2^53.
        assert_eq!(
            parse("9007199254740993")?.to_json_string(),
            "9007199254740992"
        );
        assert_eq!(
            Value::parse("-9007199254740993")?.to_json_string(),
            "-9007199254740992"
        );
        Ok(())
    }

    // --- how much memory an object takes --------------------------------------

    #[test]
    fn the_weight_of_a_value_is_that_of_its_parts() -> TestResult {
        let weight = |text: &str| Ok::<_, ParseError>(Value::parse(text)?.weight());
        let nothing = weight("null")?;
        assert_eq!(weight("true")?, nothing);
        assert_eq!(weight("[]")?, nothing);
        assert_eq!(weight("{}")?, nothing);
        assert!(weight("\"\"")? >= nothing);
        assert_eq!(weight("\"aaaa\"")? + 6, weight("\"aaaaaaaaaa\"")?);
        // A number is short on its way and is a whole value here.
        let (one, many) = (weight("[0]")?, weight(&format!("[0{}]", ",0".repeat(999)))?);
        assert_eq!(many - one, 999 * nothing);
        // An entry has a name, and a map has room for some of them at once.
        assert!(weight(r#"{"a":0}"#)? > 11 * (nothing + size_of::<String>()));
        assert!(weight(r#"[{"a":0},{"a":0}]"#)? > 2 * weight(r#"{"a":0}"#)?);
        let entries = |count: usize| {
            let entries = (0..count).map(|number| (format!("{number:04}"), Value::Null));
            Value::Object(entries.collect()).weight()
        };
        assert!(entries(1000) >= 1000 * (nothing + size_of::<String>() + 4));
        assert!(entries(1000) > entries(999));
        Ok(())
    }

    /// What is too large is not made at all.
    #[test]
    fn an_object_is_read_up_to_a_weight_and_not_further() -> TestResult {
        let many = (0..100).map(|number| format!(r#""k{number:03}":[{number}]"#));
        let many = format!("{{{}}}", many.collect::<Vec<_>>().join(","));
        for text in [
            "0",
            r#""text""#,
            r#"[1,[2,{"a":"b","c":{"d":null}}],"e"]"#,
            &many,
        ] {
            let value = Value::parse(text)?;
            let weight = value.weight();
            assert_eq!(Value::parse_within(text, weight)?, value, "{text}");
            assert_eq!(
                Value::parse_within(text, weight - 1),
                Err(ParseError::TooLarge),
                "{text}"
            );
        }
        Ok(())
    }

    /// A few letters are not to become hundreds in the answer.
    #[test]
    fn a_number_is_not_written_much_longer_than_it_was_sent() -> TestResult {
        for (sent, written) in [
            ("1e300", "1e300"),
            ("-1.5e300", "-1.5e300"),
            ("1e-300", "1e-300"),
            ("1e22", "1e22"),
        ] {
            let value = Value::parse(sent)?;
            assert_eq!(value.to_json_string(), written);
            assert_eq!(Value::parse(written)?, value);
        }
        Ok(())
    }

    // --- the second reader ----------------------------------------------------

    /// As `the_time_for_a_string_grows_like_its_length`.
    #[test]
    fn the_second_reader_takes_as_long_as_the_first() -> TestResult {
        let text = "\u{fc}x\u{1f600}".repeat(200_000);
        let begun = std::time::Instant::now();
        let value = parse(&format!("\"{text}\\n{text}\""))?;
        assert!(begun.elapsed().as_secs() < 20, "{:?}", begun.elapsed());
        assert_eq!(value, Value::from(format!("{text}\n{text}")));
        Ok(())
    }

    #[test]
    fn the_second_reader_goes_as_deep_as_the_first() {
        let nested = |depth: usize| "[".repeat(depth) + &"]".repeat(depth);
        for (depth, is_read) in [(100, true), (101, false), (100_000, false)] {
            assert_eq!(Value::parse(&nested(depth)).is_ok(), is_read, "{depth}");
            assert_eq!(parse(&nested(depth)).is_ok(), is_read, "{depth}");
        }
    }
}
