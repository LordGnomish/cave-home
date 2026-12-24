// SPDX-License-Identifier: Apache-2.0
//! What somebody sends with a form of the pages.

use crate::limits::{LARGEST_FORM, TIME_FOR_A_FORM};
use hyper::Request;
use hyper::body::{Body, Bytes, Incoming};
use hyper::header::CONTENT_TYPE;
use std::future::poll_fn;
use std::pin::Pin;
use tokio::time::timeout;

/// The fields of a form, each with its value.
#[derive(Debug, PartialEq, Eq)]
pub struct Form(Vec<(String, String)>);

impl Form {
    /// The form in `request`. `None` if it is none of the pages: it has another
    /// type, is larger than [`LARGEST_FORM`], is not there within
    /// [`TIME_FOR_A_FORM`], or has something in it that no browser writes.
    pub async fn read(request: Request<Incoming>) -> Option<Self> {
        let kind = request.headers().get(CONTENT_TYPE)?.to_str().ok()?;
        let kind = kind.split(';').next()?.trim();
        if !kind.eq_ignore_ascii_case("application/x-www-form-urlencoded") {
            return None;
        }
        let content = timeout(TIME_FOR_A_FORM, content(request.into_body()));
        Self::from_text(&content.await.ok()??)
    }

    /// All of it, in the order in which it has come.
    pub fn fields(&self) -> &[(String, String)] {
        &self.0
    }

    /// The value of the field `name`, `None` if there is none or more than
    /// one.
    pub fn field(&self, name: &str) -> Option<&str> {
        let mut values = self.0.iter().filter(|(field, _)| field == name);
        let (_, value) = values.next()?;
        values.next().is_none().then_some(value)
    }

    /// All values of the field `name`, for one that can be there several times.
    pub fn values(&self, name: &str) -> Vec<&str> {
        let fields = self.0.iter().filter(|(field, _)| field == name);
        fields.map(|(_, value)| &**value).collect()
    }

    /// WHATWG URL, "application/x-www-form-urlencoded".
    fn from_text(text: &[u8]) -> Option<Self> {
        let pairs = text
            .split(|byte| *byte == b'&')
            .filter(|pair| !pair.is_empty());
        let fields = pairs.map(|pair| {
            let mut parts = pair.splitn(2, |byte| *byte == b'=');
            let name = decoded(parts.next()?)?;
            Some((name, decoded(parts.next().unwrap_or_default())?))
        });
        fields.collect::<Option<_>>().map(Self)
    }
}

/// All of `body`, `None` if it is larger than a form can be or ends too early.
async fn content<B>(mut body: B) -> Option<Vec<u8>>
where
    B: Body<Data = Bytes> + Unpin,
{
    // What the head has said about it.
    if usize::try_from(body.size_hint().lower()).ok()? > LARGEST_FORM {
        return None;
    }
    let mut content = Vec::new();
    while let Some(frame) = poll_fn(|context| Pin::new(&mut body).poll_frame(context)).await {
        if let Ok(data) = frame.ok()?.into_data() {
            if content.len() + data.len() > LARGEST_FORM {
                return None;
            }
            content.extend_from_slice(&data);
        }
    }
    Some(content)
}

/// `text` without what a browser has written for characters that mean
/// something in a form. `None` if it is not what a browser writes.
fn decoded(text: &[u8]) -> Option<String> {
    let mut decoded = Vec::with_capacity(text.len());
    let mut bytes = text.iter();
    while let Some(byte) = bytes.next() {
        decoded.push(match byte {
            b'+' => b' ',
            b'%' => {
                let mut digit = || char::from(*bytes.next()?).to_digit(16);
                let (high, low) = (digit()?, digit()?);
                u8::try_from(16 * high + low).ok()?
            }
            byte => *byte,
        });
    }
    String::from_utf8(decoded).ok()
}

#[cfg(test)]
mod tests {
    use super::Form;

    fn fields(text: &str) -> Option<Vec<(String, String)>> {
        Form::from_text(text.as_bytes()).map(|form| form.0)
    }

    fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        let pairs = expected.iter();
        pairs
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn a_form_is_read_the_way_a_browser_writes_it() {
        for (text, expected) in [
            ("a=1&b=2", &[("a", "1"), ("b", "2")][..]),
            ("name=Ay%C5%9Fe+%26+co%3D%2B", &[("name", "Ayşe & co=+")]),
            ("a=b=c", &[("a", "b=c")]),
            ("a=&=b&c&&", &[("a", ""), ("", "b"), ("c", "")]),
            ("", &[]),
        ] {
            assert_eq!(fields(text), Some(pairs(expected)), "{text}");
        }
    }

    #[test]
    fn what_no_browser_writes_is_no_form() {
        for text in ["a=%", "a=%4", "a=%zz", "a=%+1", "a=%ff", "a=1&b=%C5"] {
            assert_eq!(fields(text), None, "{text}");
        }
        assert_eq!(Form::from_text(b"a=\xff"), None);
    }

    #[test]
    fn a_field_that_is_there_twice_has_no_value() {
        let form = Form(pairs(&[("a", "1"), ("b", "2"), ("a", "1")]));
        assert_eq!(form.field("a"), None);
        assert_eq!(form.field("b"), Some("2"));
        assert_eq!(form.field("c"), None);
        assert_eq!(form.values("a"), ["1", "1"]);
        assert_eq!(form.values("c"), [""; 0]);
    }
}
