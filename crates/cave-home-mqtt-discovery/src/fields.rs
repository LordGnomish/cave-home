// SPDX-License-Identifier: Apache-2.0
//! The fields of an announcement, read as Home Assistant reads them
//! (`helpers/config_validation.py` and `components/mqtt/util.py`): a text can
//! be a number, a number a text, and `yes` is true.
//!
//! What cannot be read that way is a [`Problem`], and the announcement is left
//! out as a whole. A field nobody knows does no harm.

use crate::template::{Fault, Template};
use crate::text;
use cave_home_mqtt::broker::topic::{valid_topic_filter, valid_topic_name};
use serde_json::{Map, Value};
use std::fmt;
use std::ops::RangeInclusive;

/// Why an announcement is left out: the rest of a sentence that begins with
/// what cannot be shown. It names what is ours, a field, and never what the
/// device has written there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// It is no list of names with values.
    NotReadable,
    /// It has more bytes than one can have.
    TooLong,
    /// It is a kind of thing the home does not have.
    Kind,
    /// It is a lock, and nobody has asked for those.
    Lock,
    /// This field has to be there.
    Missing(&'static str),
    /// This field has a value nobody can use.
    Value(&'static str),
    /// The template in this field cannot be read.
    BrokenTemplate(&'static str),
    /// The template in this field asks for something the hub does not have.
    UnknownInTemplate(&'static str),
    /// The template in this field is too long, or makes too much.
    LargeTemplate(&'static str),
    /// These two fields do not go together.
    NotTogether(&'static str, &'static str),
    /// It says something for all its parts that only one part can say.
    OnlyForParts,
    /// The device has no identifier and no connection.
    NoIdentity,
    /// Another announcement has the same id.
    SameId,
    /// The same thing was announced in another place.
    OtherPlace,
    /// The home knows the thing from this topic.
    KnownFrom(String),
    /// It names topics of a device that nobody else speaks for, or is that one and
    /// names topics of others.
    NotItsOwn,
    /// It listens to everything devices say.
    ListensToAll,
    /// Too many things, or too many of the device, listen with a wildcard.
    ListenersFull,
    /// The hub has failed at it.
    Failed,
    /// The device has as many things as one can have.
    DeviceFull,
    /// There is no room for as much as this device says, by what it is known by.
    NoRoom(Option<String>),
    /// The home has as many things, or devices, as there is room for.
    HomeFull,
}

impl Problem {
    /// What a person can do about it.
    pub const fn next_step(&self) -> &'static str {
        match self {
            Self::Lock => {
                "if you want it all the same, write `locks: true` below `mqtt:` in \
                 configuration.yaml"
            }
            Self::Kind | Self::Failed | Self::UnknownInTemplate(_) => {
                "look for an update of your home"
            }
            Self::SameId => "give each of them one of its own",
            Self::NotItsOwn => {
                "have the device called the same in all of its topics, or give it the sign-in \
                 that all others share"
            }
            Self::OtherPlace => "take the older one away if it has moved",
            Self::KnownFrom(_) => {
                "if it has moved, send an empty message to its old place, and if not, give it a \
                 `unique_id` of its own"
            }
            Self::NoRoom(_) => "have it say less about itself",
            Self::DeviceFull => "have it introduce fewer of them",
            Self::HomeFull => "take away what you do not need any more",
            _ => "look for an update of the device",
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotReadable => f.write_str("what it says about itself cannot be read"),
            Self::TooLong => f.write_str("it says more about itself than the hub reads"),
            Self::Kind => f.write_str("your home has nothing of this kind yet"),
            Self::Lock => f.write_str(
                "locks that introduce themselves have not been tried with a real one yet",
            ),
            Self::Missing(field) => write!(f, "it does not say its `{field}`"),
            Self::Value(field) => write!(f, "nobody can use what it says for `{field}`"),
            Self::BrokenTemplate(field) => {
                write!(f, "there is a mistake in its template `{field}`")
            }
            Self::UnknownInTemplate(field) => write!(
                f,
                "its template `{field}` asks for something your hub does not have"
            ),
            Self::LargeTemplate(field) => write!(f, "its template `{field}` is too large"),
            Self::NotTogether(one, other) => {
                write!(f, "its `{one}` does not go together with its `{other}`")
            }
            Self::OnlyForParts => {
                f.write_str("it says something for all its parts that only one part can say")
            }
            Self::NoIdentity => {
                f.write_str("its device has neither an identifier nor a connection")
            }
            Self::SameId => f.write_str("another one has the same `unique_id`"),
            Self::OtherPlace => f.write_str("it has introduced itself in another place already"),
            Self::KnownFrom(topic) => write!(
                f,
                "your home knows it from `{topic}`, and it stays with that one"
            ),
            Self::Failed => f.write_str("your hub cannot deal with it"),
            Self::NotItsOwn => f.write_str(
                "it names topics of another device, and one of the two has a sign-in of its own",
            ),
            Self::ListensToAll => f.write_str("it wants to hear everything your devices say"),
            Self::ListenersFull => f.write_str("too many parts listen to many topics at once"),
            Self::DeviceFull => f.write_str("its device has too many parts"),
            Self::NoRoom(_) => {
                f.write_str("your hub has no room left for all that it says about itself")
            }
            Self::HomeFull => f.write_str("there are more devices than your hub has room for"),
        }
    }
}

/// `value` as Python's `int` reads it: without what is behind the point.
fn to_whole(value: &Value) -> Option<i64> {
    match value {
        Value::String(text) => text::read_whole(text),
        Value::Bool(is) => Some(i64::from(*is)),
        Value::Number(number) => number.as_i64().or_else(|| text::whole(number.as_f64()?)),
        _ => None,
    }
}

/// The fields of an announcement, or of a part of one.
#[derive(Clone, Copy)]
pub struct Fields<'a>(pub &'a Map<String, Value>);

impl<'a> Fields<'a> {
    pub fn has(self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    pub fn get(self, name: &str) -> Option<&'a Value> {
        self.0.get(name)
    }

    /// Read the field `name` with `read` if it is there.
    fn read<T>(
        self,
        name: &'static str,
        read: impl FnOnce(&'a Value) -> Option<T>,
    ) -> Result<Option<T>, Problem> {
        self.get(name)
            .map(|value| read(value).ok_or(Problem::Value(name)))
            .transpose()
    }

    pub fn text(self, name: &'static str) -> Result<Option<String>, Problem> {
        self.read(name, text::json)
    }

    pub fn text_or(self, name: &'static str, default: &str) -> Result<String, Problem> {
        Ok(self.text(name)?.unwrap_or_else(|| default.to_owned()))
    }

    /// A text or nothing: `null` counts as if the field were not there.
    pub fn text_or_null(self, name: &'static str) -> Result<Option<String>, Problem> {
        if self.get(name).is_some_and(Value::is_null) {
            return Ok(None);
        }
        self.text(name)
    }

    /// A text, or `None` where there is to be none: `null`.
    pub fn text_unless_null(
        self,
        name: &'static str,
        default: &str,
    ) -> Result<Option<String>, Problem> {
        match self.get(name) {
            Some(Value::Null) => Ok(None),
            _ => self.text_or(name, default).map(Some),
        }
    }

    pub fn is(self, name: &'static str, default: bool) -> Result<bool, Problem> {
        let read = |value: &Value| match value {
            Value::Bool(is) => Some(*is),
            Value::Number(number) => number.as_f64().map(|number| number != 0.0),
            Value::String(text) => match text.to_lowercase().trim() {
                "1" | "true" | "yes" | "on" | "enable" => Some(true),
                "0" | "false" | "no" | "off" | "disable" => Some(false),
                _ => None,
            },
            _ => None,
        };
        Ok(self.read(name, read)?.unwrap_or(default))
    }

    pub fn number(self, name: &'static str) -> Result<Option<f64>, Problem> {
        let read = |value: &Value| match value {
            Value::String(text) => text::read_float(text),
            Value::Bool(is) => Some(f64::from(u8::from(*is))),
            value => value.as_f64(),
        };
        self.read(name, |value| {
            read(value).filter(|number| number.is_finite())
        })
    }

    /// A whole number from `least` on. What is behind a point does not count.
    pub fn count(self, name: &'static str, least: u32) -> Result<Option<u32>, Problem> {
        self.read(name, |value| {
            let count = u32::try_from(to_whole(value)?).ok();
            count.filter(|count| *count >= least)
        })
    }

    /// A whole number, if need be made of another one.
    pub fn made_whole(self, name: &'static str, default: i32) -> Result<i32, Problem> {
        let read = |value: &Value| i32::try_from(to_whole(value)?).ok();
        Ok(self.read(name, read)?.unwrap_or(default))
    }

    /// A whole number that is written as one.
    pub fn whole(self, name: &'static str, default: i32) -> Result<i32, Problem> {
        let read = |value: &Value| i32::try_from(value.as_i64()?).ok();
        Ok(self.read(name, read)?.unwrap_or(default))
    }

    /// A whole number in `range` that is written as one, if it is there.
    pub fn whole_in(
        self,
        name: &'static str,
        range: RangeInclusive<i32>,
    ) -> Result<Option<i32>, Problem> {
        self.read(name, |value| {
            let value = i32::try_from(value.as_i64()?).ok();
            value.filter(|value| range.contains(value))
        })
    }

    /// One of `known`, in small letters or not.
    pub fn one_of(
        self,
        name: &'static str,
        known: &[&'static str],
    ) -> Result<Option<&'static str>, Problem> {
        if self.get(name).is_some_and(Value::is_null) {
            return Ok(None);
        }
        self.read(name, |value| {
            let given = value.as_str()?.to_lowercase();
            known.iter().copied().find(|known| *known == given)
        })
    }

    /// The values in a list, or the one that stands there without a list.
    pub fn list(self, name: &str) -> Option<Vec<&'a Value>> {
        self.get(name).map(|value| match value {
            Value::Array(list) => list.iter().collect(),
            Value::Null => Vec::new(),
            one => vec![one],
        })
    }

    pub fn texts(self, name: &'static str) -> Result<Option<Vec<String>>, Problem> {
        self.list(name)
            .map(|list| {
                list.into_iter()
                    .map(|value| text::json(value).ok_or(Problem::Value(name)))
                    .collect()
            })
            .transpose()
    }

    pub fn template(self, name: &'static str) -> Result<Option<Template>, Problem> {
        self.template_with(name, &[])
    }

    /// A template that can use the names `own` as well.
    pub fn template_with(
        self,
        name: &'static str,
        own: &[&str],
    ) -> Result<Option<Template>, Problem> {
        let Some(text) = self.text(name)? else {
            return Ok(None);
        };
        Template::new(&text, own)
            .map(Some)
            .map_err(|fault| match fault {
                Fault::Broken => Problem::BrokenTemplate(name),
                Fault::Unknown => Problem::UnknownInTemplate(name),
                Fault::Large => Problem::LargeTemplate(name),
            })
    }

    /// Where the device says something.
    pub fn heard_on(self, name: &'static str) -> Result<Option<String>, Problem> {
        let topic = self.topic(name, valid_topic_filter)?;
        // No device needs all of it, and each message would go to it. Two
        // levels say what it is about: `+/+/gateway/sensor/+`.
        let is_about_all = |topic: &String| {
            let own = topic.split('/').filter(|level| !["+", "#"].contains(level));
            topic.starts_with(['#', '+']) && own.count() < 2
        };
        if topic.as_ref().is_some_and(is_about_all) {
            return Err(Problem::ListensToAll);
        }
        Ok(topic)
    }

    /// Where the device is told something.
    pub fn told_on(self, name: &'static str) -> Result<Option<String>, Problem> {
        self.topic(name, valid_topic_name)
    }

    fn topic(
        self,
        name: &'static str,
        is_valid: impl Fn(&str) -> bool,
    ) -> Result<Option<String>, Problem> {
        let is_text = |c: char| {
            let code = u32::from(c);
            !c.is_control()
                && !(0xfdd0..=0xfdef).contains(&code)
                && !matches!(code & 0xffff, 0xfffe | 0xffff)
        };
        self.read(name, |value| {
            text::json(value).filter(|topic| topic.chars().all(is_text) && is_valid(topic))
        })
    }

    /// The fields in the field `name`.
    pub fn fields(self, name: &'static str) -> Result<Option<Self>, Problem> {
        self.read(name, |value| value.as_object().map(Self))
    }
}

/// `value`, or the problem that the field `name` is not there.
pub fn needed<T>(name: &'static str, value: Option<T>) -> Result<T, Problem> {
    value.ok_or(Problem::Missing(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    type TestResult = Result<(), Problem>;

    fn with<T>(value: &Value, read: impl FnOnce(Fields<'_>) -> T) -> T {
        let map = Map::from_iter([("x".to_owned(), value.clone())]);
        read(Fields(&map))
    }

    #[test]
    fn values_are_read_as_voluptuous_reads_them() -> TestResult {
        assert_eq!(with(&json!(5), |f| f.text("x"))?.as_deref(), Some("5"));
        assert_eq!(with(&json!(1.0), |f| f.text("x"))?.as_deref(), Some("1.0"));
        assert_eq!(
            with(&json!(true), |f| f.text("x"))?.as_deref(),
            Some("True")
        );
        assert_eq!(with(&json!([]), |f| f.text("x")), Err(Problem::Value("x")));
        assert_eq!(
            with(&json!(null), |f| f.text("x")),
            Err(Problem::Value("x"))
        );
        assert_eq!(with(&json!(null), |f| f.text_or_null("x"))?, None);
        assert_eq!(with(&json!(null), |f| f.text_unless_null("x", "a"))?, None);
        assert!(with(&json!(" Yes "), |f| f.is("x", false))?);
        assert!(!with(&json!(0.0), |f| f.is("x", true))?);
        assert_eq!(
            with(&json!("maybe"), |f| f.is("x", true)),
            Err(Problem::Value("x"))
        );
        assert_eq!(with(&json!("7"), |f| f.count("x", 0))?, Some(7));
        assert_eq!(with(&json!(7.9), |f| f.count("x", 0))?, Some(7));
        assert_eq!(
            with(&json!("7.9"), |f| f.count("x", 0)),
            Err(Problem::Value("x"))
        );
        assert_eq!(
            with(&json!(-1), |f| f.count("x", 0)),
            Err(Problem::Value("x"))
        );
        assert_eq!(
            with(&json!(0), |f| f.count("x", 1)),
            Err(Problem::Value("x"))
        );
        assert_eq!(
            with(&json!("7"), |f| f.whole("x", 1)),
            Err(Problem::Value("x"))
        );
        assert_eq!(with(&json!("1.5"), |f| f.number("x"))?, Some(1.5));
        assert_eq!(
            with(&json!("nan"), |f| f.number("x")),
            Err(Problem::Value("x"))
        );
        assert_eq!(
            with(&json!("OUTLET"), |f| f.one_of("x", &["outlet"]))?,
            Some("outlet")
        );
        assert_eq!(
            with(&json!("a"), |f| f.texts("x"))?,
            Some(vec!["a".to_owned()])
        );
        Ok(())
    }

    #[test]
    fn a_topic_is_one_a_message_can_have() -> TestResult {
        let heard = |topic: &str| with(&json!(topic), |f| f.heard_on("x"));
        assert_eq!(heard("a/+/b/#")?.as_deref(), Some("a/+/b/#"));
        for all in ["#", "+", "+/state", "+/+"] {
            assert_eq!(heard(all), Err(Problem::ListensToAll), "{all}");
        }
        for broken in ["", "a/b#", "a+", "a\n", "a\u{0}", "a\u{ffff}", "#/a"] {
            assert_eq!(heard(broken), Err(Problem::Value("x")), "{broken:?}");
        }
        let told = |topic: &str| with(&json!(topic), |f| f.told_on("x"));
        assert_eq!(told("a/b")?.as_deref(), Some("a/b"));
        assert_eq!(told("a/+"), Err(Problem::Value("x")));
        Ok(())
    }
}
