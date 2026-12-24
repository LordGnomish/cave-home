// SPDX-License-Identifier: Apache-2.0
//! Which region a home wants to be warned for, and how the service is asked about
//! it. Nothing else about the home leaves the house, and not its place either.
//!
//! The four kinds of regions, and the order in which they are looked for, are
//! those of `dwdwfsapi` 1.2.0 (MIT, `__generate_query`).

use super::message::objects;
use crate::WeatherError;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;

/// No name of a region is longer.
const LONGEST: usize = 200;

/// Towns, districts, lakes and coasts: where the regions are, where their
/// warnings, and by which field.
const KINDS: [(&str, &str, &str); 4] = [
    ("Warngebiete_Gemeinden", "Warnungen_Gemeinden", "WARNCELLID"),
    (
        "Warngebiete_Kreise",
        "Warnungen_Landkreise",
        "GC_WARNCELLID",
    ),
    (
        "Warngebiete_Binnenseen",
        "Warnungen_Binnenseen",
        "WARNCELLID",
    ),
    ("Warngebiete_Kueste", "Warnungen_Kueste", "WARNCELLID"),
];

/// What is asked for about a warning. The shape of the region would be a hundred
/// times as much.
const FIELDS: &str = "STATUS,MSGTYPE,RESPONSETYPE,EVENT,URGENCY,SEVERITY,EC_II,EC_GROUP,\
                      EC_AREA_COLOR,ONSET,EXPIRES,HEADLINE,DESCRIPTION,INSTRUCTION,\
                      PARAMETERNAME,PARAMETERVALUE";

/// A region as a household writes it: its number in the lists of the German
/// weather service, or its name there.
#[derive(Clone, PartialEq, Eq)]
pub struct Region(String);

/// It says where the home is.
impl fmt::Debug for Region {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Region(..)")
    }
}

impl Region {
    /// # Errors
    /// `text` is empty, or longer than any name.
    pub fn new(text: &str) -> Result<Self, WeatherError> {
        let text = text.trim();
        let is_one = !text.is_empty() && text.len() <= LONGEST && !text.contains(char::is_control);
        is_one
            .then(|| Self(text.to_owned()))
            .ok_or(WeatherError::Region)
    }

    /// What the home tells its sensors by.
    pub(super) fn key(&self) -> String {
        self.0.to_lowercase()
    }

    /// The questions which region that is, one for each kind.
    pub(super) fn questions(&self, service: &Url) -> [Url; KINDS.len()] {
        let quoted = self.0.replace('\'', "''");
        let filter = if self.0.bytes().all(|byte| byte.is_ascii_digit()) {
            format!("WARNCELLID='{quoted}'")
        } else {
            format!("NAME='{quoted}' OR KURZNAME='{quoted}'")
        };
        KINDS.map(|(regions, ..)| question(service, regions, &filter, "WARNCELLID,NAME"))
    }

    /// The regions in the answer to the question about this `kind`. `None` if it
    /// is no such answer.
    pub(super) fn found(&self, kind: usize, bytes: &[u8]) -> Option<Vec<Area>> {
        let mut areas: Vec<Area> = Vec::new();
        for properties in objects(bytes)? {
            let id = match properties.get("WARNCELLID")? {
                Value::Number(id) => id.to_string(),
                Value::String(id) => id.clone(),
                _ => return None,
            };
            let name = properties.get("NAME")?.as_str()?.trim().to_owned();
            let is_number = !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit());
            if !is_number || Self::new(&name).is_err() {
                return None;
            }
            let area = Area { id, name, kind };
            if !areas.contains(&area) {
                areas.push(area);
            }
        }
        // Whoever writes the whole name means that one.
        let is_whole = |area: &&Area| area.name == self.0;
        if areas.iter().filter(is_whole).count() == 1 {
            areas.retain(|area| area.name == self.0);
        }
        Some(areas)
    }
}

/// A region that the service knows.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Area {
    /// Its number.
    pub id: String,
    pub name: String,
    /// Which of [`KINDS`].
    kind: usize,
}

impl Area {
    /// The question which warnings there are. `None` for a kind that nobody knows.
    pub fn question(&self, service: &Url) -> Option<Url> {
        let (_, warnings, field) = KINDS.get(self.kind)?;
        let filter = format!("{field}='{}'", self.id);
        Some(question(service, warnings, &filter, FIELDS))
    }
}

fn question(service: &Url, kind: &str, filter: &str, fields: &str) -> Url {
    let mut url = service.clone();
    url.query_pairs_mut()
        .append_pair("service", "WFS")
        .append_pair("version", "2.0.0")
        .append_pair("request", "GetFeature")
        .append_pair("typeName", &format!("dwd:{kind}"))
        .append_pair("propertyName", fields)
        .append_pair("outputFormat", "application/json")
        .append_pair("CQL_FILTER", filter);
    url
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn asked(url: &Url) -> HashMap<String, String> {
        url.query_pairs().into_owned().collect()
    }

    #[test]
    fn what_is_asked() -> TestResult {
        let service = Url::parse("https://example.org/ows")?;
        for (region, filter) in [
            ("711000101", "WARNCELLID='711000101'"),
            (" Iphofen ", "NAME='Iphofen' OR KURZNAME='Iphofen'"),
            // It stays a name, whatever is in it.
            (
                "O'x' OR '1'='1",
                "NAME='O''x'' OR ''1''=''1' OR KURZNAME='O''x'' OR ''1''=''1'",
            ),
        ] {
            let questions = Region::new(region)?.questions(&service);
            let kinds: Vec<_> = questions
                .iter()
                .map(|url| asked(url)["typeName"].clone())
                .collect();
            assert_eq!(
                kinds,
                [
                    "dwd:Warngebiete_Gemeinden",
                    "dwd:Warngebiete_Kreise",
                    "dwd:Warngebiete_Binnenseen",
                    "dwd:Warngebiete_Kueste"
                ]
            );
            for url in &questions {
                assert_eq!(asked(url)["CQL_FILTER"], filter);
                assert_eq!(url.host_str(), Some("example.org"));
            }
        }
        for (kind, name, filter) in [
            (0, "dwd:Warnungen_Gemeinden", "WARNCELLID='1'"),
            (1, "dwd:Warnungen_Landkreise", "GC_WARNCELLID='1'"),
            (3, "dwd:Warnungen_Kueste", "WARNCELLID='1'"),
        ] {
            let (id, area) = ("1".to_owned(), "x".to_owned());
            let area = Area {
                id,
                name: area,
                kind,
            };
            let question = area.question(&service).ok_or("no question")?;
            let asked = asked(&question);
            assert_eq!((&*asked["typeName"], &*asked["CQL_FILTER"]), (name, filter));
            assert!(!asked["propertyName"].contains("GEOM"));
        }
        Ok(())
    }

    #[test]
    fn regions_that_make_no_sense() {
        for wrong in ["", "  ", "a\nb", &"a".repeat(201)] {
            assert_eq!(Region::new(wrong), Err(WeatherError::Region), "{wrong:?}");
        }
        assert_eq!(format!("{:?}", Region::new("Iphofen")), "Ok(Region(..))");
    }

    #[test]
    fn what_is_found() -> TestResult {
        let answer = |regions: &[(&str, &str)]| {
            let one = |(id, name): &(&str, &str)| {
                format!(r#"{{"properties": {{"WARNCELLID": {id}, "NAME": "{name}"}}}}"#)
            };
            let regions: Vec<_> = regions.iter().map(one).collect();
            format!(r#"{{"features": [{}]}}"#, regions.join(","))
        };
        let found = |region: &str, regions: &[(&str, &str)]| {
            let found = Region::new(region)
                .ok()?
                .found(0, answer(regions).as_bytes())?;
            Some(found.into_iter().map(|area| area.id).collect::<Vec<_>>())
        };
        let two = [("1", "Stadt Neustadt"), ("2", "Neustadt")];
        assert_eq!(found("Neustadt", &two), Some(vec!["2".to_owned()]));
        assert_eq!(found("neustadt", &two).map(|all| all.len()), Some(2));
        assert_eq!(found("1", &two[..1]), Some(vec!["1".to_owned()]));
        assert_eq!(found("1", &[two[0], two[0]]).map(|all| all.len()), Some(1));
        assert_eq!(found("1", &[]), Some(Vec::new()));
        assert_eq!(found("1", &[("null", "x")]), None);
        assert_eq!(found("1", &[(r#""a'b""#, "x")]), None);
        assert_eq!(found("1", &[("1", "")]), None);
        Ok(())
    }
}
