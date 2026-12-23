// SPDX-License-Identifier: Apache-2.0
//! The language of the reader, as the browser says it.

use cave_home_portal::label::Lang;
use hyper::HeaderMap;
use hyper::header::ACCEPT_LANGUAGE;

/// The language the reader likes best of those the pages have, and English if
/// there is none (RFC 9110, section 12.5.4). Of two that they like equally it
/// is the first.
pub fn of_reader(headers: &HeaderMap) -> Lang {
    let mut best = (Lang::En, 0.0);
    let values = headers.get_all(ACCEPT_LANGUAGE).iter();
    let ranges = values.filter_map(|value| value.to_str().ok());
    for range in ranges.flat_map(|value| value.split(',')) {
        let mut parts = range.split(';').map(str::trim);
        let language = parts.next().and_then(known);
        let weight = parts.next().map_or(Some(1.0), weight);
        if let (Some(language), Some(weight)) = (language, weight) {
            if weight > best.1 {
                best = (language, weight);
            }
        }
    }
    best.0
}

/// The language of the pages for a tag, `de` for `de-AT` as well.
fn known(tag: &str) -> Option<Lang> {
    let language = tag.split('-').next()?;
    [("tr", Lang::Tr), ("en", Lang::En), ("de", Lang::De)]
        .into_iter()
        .find_map(|(name, lang)| name.eq_ignore_ascii_case(language).then_some(lang))
}

/// How much it is liked, from `q=0` to `q=1` (RFC 9110, section 12.4.2).
fn weight(parameter: &str) -> Option<f32> {
    let weight = parameter.strip_prefix("q=")?.trim().parse().ok()?;
    (0.0..=1.0).contains(&weight).then_some(weight)
}

#[cfg(test)]
mod tests {
    use super::of_reader;
    use cave_home_portal::label::Lang;
    use hyper::HeaderMap;
    use hyper::header::{ACCEPT_LANGUAGE, HeaderValue};

    #[test]
    fn the_reader_gets_the_language_they_like_best() {
        for (accept_language, expected) in [
            ("tr", Lang::Tr),
            ("tr-TR,tr;q=0.9,en-US;q=0.8,en;q=0.7", Lang::Tr),
            ("de-AT", Lang::De),
            ("DE", Lang::De),
            ("en;q=0.5, de;q=0.8", Lang::De),
            ("fr-CH, fr;q=0.9, tr;q=0.8, *;q=0.5", Lang::Tr),
            ("de, tr", Lang::De),
            ("de;q=0, tr;q=0.1", Lang::Tr),
            // Nothing the pages have, and nothing at all.
            ("fi, ja;q=0.9", Lang::En),
            ("*", Lang::En),
            ("", Lang::En),
            // Not what a browser sends.
            ("de;q=nan, tr;q=0.1", Lang::Tr),
            ("de;q=7, tr;q=0.1", Lang::Tr),
            ("detox, trout", Lang::En),
            (";;;,,,;q=1", Lang::En),
        ] {
            let headers = HeaderMap::from_iter([(
                ACCEPT_LANGUAGE,
                HeaderValue::from_static(accept_language),
            )]);
            assert_eq!(of_reader(&headers), expected, "{accept_language}");
        }
        assert_eq!(of_reader(&HeaderMap::new()), Lang::En);
    }

    #[test]
    fn a_header_may_come_in_two_lines() {
        let mut headers = HeaderMap::new();
        headers.append(ACCEPT_LANGUAGE, HeaderValue::from_static("en;q=0.2"));
        headers.append(ACCEPT_LANGUAGE, HeaderValue::from_static("de;q=0.4"));
        assert_eq!(of_reader(&headers), Lang::De);
    }
}
