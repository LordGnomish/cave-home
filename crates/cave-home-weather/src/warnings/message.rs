// SPDX-License-Identifier: Apache-2.0
//! Warnings as the German weather service sends them, and which of them count.
//!
//! The fields are those of its CAP profile 2.1.14
//! (<https://www.dwd.de/DE/leistungen/opendata/hilfe.html>, "Warnungen"), one
//! object for each warning. `dwdwfsapi` 1.2.0 (MIT), which Home Assistant asks
//! with, has shown what to make of them (`convert_warning_data`).

use serde_json::{Map, Value};
use std::collections::BTreeMap;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// The longest text of a warning. They have some hundred letters. A longer one is
/// left out as a whole: what the service has written is not changed.
const LONGEST: usize = 4096;

/// The colour of a warning that names none.
const BLACK: &str = "#000000";

/// One warning. Its texts are as they came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    /// A first word about severe weather to come, and not yet a warning.
    pub is_ahead: bool,
    /// 1 to 4.
    pub level: u8,
    /// Its number in the lists of the service, which are numbers for now.
    pub number: String,
    /// What it is about, `WIND` say. One can be about several things.
    pub about: Vec<String>,
    pub name: Option<String>,
    pub headline: Option<String>,
    pub description: Option<String>,
    pub instruction: Option<String>,
    /// Seconds. One without an end holds until the service takes it back.
    pub start: Option<i64>,
    pub end: Option<i64>,
    pub parameters: Option<BTreeMap<String, String>>,
    pub color: String,
}

/// The objects in the answer of the service. `None` if it is no such answer.
pub fn objects(bytes: &[u8]) -> Option<Vec<Map<String, Value>>> {
    let mut answer: Value = serde_json::from_slice(bytes).ok()?;
    let Value::Array(features) = answer.get_mut("features")?.take() else {
        return None;
    };
    let properties = features.into_iter().map(|mut feature| {
        let Value::Object(properties) = feature.get_mut("properties")?.take() else {
            return None;
        };
        Some(properties)
    });
    properties.collect()
}

/// The warnings in an answer, the highest first, and then in the order in which
/// they begin. `None` if it is no such answer.
pub fn read(bytes: &[u8]) -> Option<Vec<Warning>> {
    let mut warnings: Vec<Warning> = Vec::new();
    for properties in objects(bytes)? {
        let warning = warning(&properties);
        warnings.extend(warning.filter(|warning| !warnings.contains(warning)));
    }
    warnings.sort_by_key(|warning| (std::cmp::Reverse(warning.level), warning.start));
    Some(warnings)
}

/// `None` for a test, and for one that takes another back.
fn warning(properties: &Map<String, Value>) -> Option<Warning> {
    let word = |name: &str| {
        let word = properties.get(name).and_then(Value::as_str);
        word.unwrap_or_default().trim().to_ascii_uppercase()
    };
    let text = |name: &str| {
        let text = properties.get(name)?.as_str()?;
        (!text.trim().is_empty() && text.len() <= LONGEST).then(|| text.to_owned())
    };
    let second = |name: &str| {
        let moment = OffsetDateTime::parse(properties.get(name)?.as_str()?, &Rfc3339);
        moment.ok().map(OffsetDateTime::unix_timestamp)
    };
    let number = match properties.get("EC_II") {
        Some(Value::Number(number)) => number.to_string(),
        _ => word("EC_II"),
    };
    let about = word("EC_GROUP");
    let about = about.split([';', ',', ' ']).filter(|part| {
        let is_letter = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
        (1..=40).contains(&part.len()) && part.bytes().all(is_letter)
    });
    let about: Vec<String> = about.map(str::to_owned).collect();
    let is_test = word("STATUS") == "TEST"
        || about.iter().any(|part| part == "TEST")
        || matches!(number.as_str(), "98" | "99");
    let is_over = word("MSGTYPE") == "CANCEL" || word("RESPONSETYPE") == "ALLCLEAR";
    if is_test || is_over {
        return None;
    }
    Some(Warning {
        is_ahead: word("URGENCY") == "FUTURE",
        level: match word("SEVERITY").as_str() {
            "MODERATE" => 2,
            "SEVERE" => 3,
            "EXTREME" => 4,
            // There is a warning, whatever else it says.
            _ => 1,
        },
        number: number.chars().take(20).collect(),
        about,
        name: text("EVENT"),
        headline: text("HEADLINE"),
        description: text("DESCRIPTION"),
        instruction: text("INSTRUCTION"),
        start: second("ONSET"),
        end: second("EXPIRES"),
        parameters: parameters(text("PARAMETERNAME"), text("PARAMETERVALUE")),
        color: color(&word("EC_AREA_COLOR")).unwrap_or_else(|| BLACK.to_owned()),
    })
}

/// `gusts;wind direction` and `~55 [km/h];west`. Those of a district have commas
/// instead. A name can be there twice, and its last value counts.
fn parameters(names: Option<String>, values: Option<String>) -> Option<BTreeMap<String, String>> {
    let (names, values) = (names?, values?);
    let mark = if names.contains(',') { ',' } else { ';' };
    let pairs = names.split(mark).zip(values.split(mark));
    Some(
        pairs
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect(),
    )
}

/// `255 235 59`, as `#ffeb3b`.
fn color(text: &str) -> Option<String> {
    let mut parts = text.split_whitespace().map(|part| part.parse::<u8>().ok());
    let mut part = || parts.next().flatten();
    Some(format!("#{:02x}{:02x}{:02x}", part()?, part()?, part()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A warning in the form of the service, made up here, with `other` fields.
    fn one(other: Value) -> Value {
        let mut properties = json!({
            "STATUS": "Actual", "MSGTYPE": "Alert", "RESPONSETYPE": "Prepare",
            "EVENT": "STURMBÖEN", "URGENCY": "Immediate", "SEVERITY": "Moderate",
            "EC_II": "52", "EC_GROUP": "WIND", "EC_AREA_COLOR": "251 140 0",
            "ONSET": "2027-01-05T08:00:00Z", "EXPIRES": "2027-01-05T18:00:00+01:00",
            "HEADLINE": "Amtliche WARNUNG vor STURMBÖEN", "DESCRIPTION": "Es ist windig.",
            "INSTRUCTION": null,
            "PARAMETERNAME": "gusts;wind direction", "PARAMETERVALUE": "65-75 [km/h];west",
        });
        if let (Value::Object(all), Value::Object(other)) = (&mut properties, other) {
            all.extend(other);
        }
        json!({ "type": "Feature", "geometry": null, "properties": properties })
    }

    fn all(features: &[Value]) -> Result<Vec<Warning>, &'static str> {
        let answer = json!({ "type": "FeatureCollection", "features": features });
        read(answer.to_string().as_bytes()).ok_or("no answer")
    }

    fn only(other: Value) -> Result<Warning, &'static str> {
        all(&[one(other)])?.pop().ok_or("no warning")
    }

    #[test]
    fn a_warning() -> TestResult {
        let parameters = [("gusts", "65-75 [km/h]"), ("wind direction", "west")];
        let parameters = parameters.map(|(name, value)| (name.to_owned(), value.to_owned()));
        assert_eq!(
            only(json!({}))?,
            Warning {
                is_ahead: false,
                level: 2,
                number: "52".to_owned(),
                about: vec!["WIND".to_owned()],
                name: Some("STURMBÖEN".to_owned()),
                headline: Some("Amtliche WARNUNG vor STURMBÖEN".to_owned()),
                description: Some("Es ist windig.".to_owned()),
                instruction: None,
                start: Some(1_799_136_000),
                end: Some(1_799_168_400),
                parameters: Some(parameters.into()),
                color: "#fb8c00".to_owned(),
            }
        );
        Ok(())
    }

    #[test]
    fn levels() -> TestResult {
        for (severity, expected) in [
            (json!("Minor"), 1),
            (json!("MODERATE"), 2),
            (json!("Severe"), 3),
            (json!("Extreme"), 4),
            // It is a warning all the same.
            (json!("Unknown"), 1),
            (Value::Null, 1),
        ] {
            let level = only(json!({ "SEVERITY": severity }))?.level;
            assert_eq!(level, expected, "{severity}");
        }
        assert!(only(json!({ "URGENCY": "Future" }))?.is_ahead);
        Ok(())
    }

    /// Nobody is to do anything about a test, and what is over is no warning.
    #[test]
    fn tests_and_what_is_over() -> TestResult {
        for other in [
            json!({ "STATUS": "Test" }),
            json!({ "EC_GROUP": "TEST" }),
            json!({ "EC_II": "99" }),
            json!({ "EC_II": 98 }),
            json!({ "MSGTYPE": "Cancel" }),
            json!({ "MSGTYPE": "Update", "RESPONSETYPE": "AllClear" }),
        ] {
            assert_eq!(all(&[one(other.clone())])?, [], "{other}");
        }
        assert_eq!(all(&[one(json!({ "MSGTYPE": "Update" }))])?.len(), 1);
        Ok(())
    }

    /// The one that matters most is the first, and none is there twice.
    #[test]
    fn the_order() -> TestResult {
        let at = |severity: &str, onset: &str| one(json!({ "SEVERITY": severity, "ONSET": onset }));
        let warnings = all(&[
            at("Minor", "2027-01-05T06:00:00Z"),
            at("Severe", "2027-01-05T12:00:00Z"),
            at("Severe", "2027-01-05T09:00:00Z"),
            at("Minor", "2027-01-05T06:00:00Z"),
        ])?;
        let order: Vec<_> = warnings
            .iter()
            .map(|one| {
                (
                    one.level,
                    one.start.map(|start| (start - 1_799_128_800) / 3600),
                )
            })
            .collect();
        assert_eq!(order, [(3, Some(3)), (3, Some(6)), (1, Some(0))]);
        Ok(())
    }

    #[test]
    fn fields_that_say_nothing() -> TestResult {
        let warning = only(json!({
            "EVENT": " ", "EC_II": 7, "EC_GROUP": "THUNDERSTORM;WIND; ;<b>", "EC_AREA_COLOR": "1 2",
            "ONSET": "soon", "EXPIRES": null, "HEADLINE": 5, "DESCRIPTION": "x".repeat(LONGEST + 1),
            "PARAMETERNAME": "Windrichtung,Böen,Böen", "PARAMETERVALUE": "west,~55 [km/h]",
        }))?;
        assert_eq!((&warning.name, &warning.headline), (&None, &None));
        assert_eq!(warning.description, None, "half of it would be another one");
        assert_eq!((warning.start, warning.end), (None, None));
        assert_eq!(warning.number, "7");
        assert_eq!(warning.about, ["THUNDERSTORM", "WIND"]);
        assert_eq!(warning.color, BLACK);
        let parameters = warning.parameters.ok_or("none")?;
        assert_eq!(
            parameters.get("Böen").map(String::as_str),
            Some("~55 [km/h]")
        );
        assert_eq!(parameters.len(), 2);
        assert_eq!(only(json!({ "PARAMETERVALUE": null }))?.parameters, None);
        Ok(())
    }

    /// "No warning" is only what the service has said.
    #[test]
    fn what_is_no_answer() -> TestResult {
        assert_eq!(all(&[])?, []);
        for text in [
            "",
            "{}",
            "[]",
            "<ows:ExceptionReport/>",
            r#"{"features": null}"#,
            r#"{"features": [{"type": "Feature"}]}"#,
            r#"{"features": [{"properties": null}]}"#,
        ] {
            assert_eq!(read(text.as_bytes()), None, "{text}");
        }
        Ok(())
    }
}
