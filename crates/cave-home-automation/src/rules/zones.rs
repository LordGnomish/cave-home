// SPDX-License-Identifier: Apache-2.0
//! Zones from the text of a file: the block `zone:` of a `configuration.yaml`
//! (<https://www.home-assistant.io/integrations/zone/>).
//!
//! Where a school or a place of work is says a lot about a family. So no
//! problem repeats a number of a place that stands in the text: it may end in
//! a log.

use crate::place::Circle;

use super::cut;
use super::findings::{Findings, Read};
use super::problem::{Expected, Found, Part, ProblemKind};
use super::reader::{Reader, Shape, Spot};
use super::values::number;
use super::yaml::{Document, Node, Value};
use super::{Note, Problem, readable};

/// The radius of a zone that does not say it, in metres (`DEFAULT_RADIUS`,
/// `components/zone/__init__.py`, release 2026.5.2).
pub const DEFAULT_RADIUS: f64 = 100.0;

/// The zones of a text, and what there is to say about it.
#[derive(Debug, Clone)]
pub struct ZoneFile {
    /// In the order of the text.
    pub zones: Vec<Zone>,
    pub notes: Vec<Note>,
}

/// A zone as it stands in a text.
#[derive(Debug, Clone, PartialEq)]
pub struct Zone {
    pub name: String,
    pub circle: Circle,
    /// Somebody who is there is not said to be there. Only rules ask for it.
    pub is_passive: bool,
}

const ZONE: Shape = Shape {
    part: Part::Zone,
    fields: &["name", "latitude", "longitude", "radius", "passive"],
    older: &[],
    no_effect: &["icon"],
    not_yet: &[],
};

/// Reads `text` as the zones of a home: a list of them, with `zone:` in front
/// or without. An empty text has none. With `zone:` there can be other blocks
/// in the text, and nobody looks at them.
///
/// # Errors
/// Everything that is wrong with the text, by line; never an empty list.
pub fn zones_from_text(text: &str) -> Result<ZoneFile, Vec<Problem>> {
    let mut found = Findings::default();
    let document = readable(text, &mut found)?;
    let zones = zones(&document, &mut found);
    let notes = found.finish(&[])?;
    Ok(ZoneFile { zones, notes })
}

fn zones(document: &Document, found: &mut Findings) -> Vec<Zone> {
    let Some(root) = &document.root else {
        return Vec::new();
    };
    let mut reader = Reader::new(found);
    // `zone 2:` is a second block for Home Assistant.
    let is_block = |name: &str| name == "zone" || name.starts_with("zone ");
    let mut blocks = Vec::new();
    if let Value::Fields(fields) = &root.value {
        blocks.extend(fields.iter().filter(|field| is_block(&field.name)));
    }
    let blocks: Vec<Spot<'_>> = if blocks.is_empty() {
        vec![Spot {
            name: "zone",
            at: root.at,
            node: root,
        }]
    } else {
        blocks.into_iter().map(Spot::from).collect()
    };
    let nodes = blocks.into_iter().flat_map(Reader::items);
    nodes.filter_map(|node| reader.zone(node).ok()).collect()
}

impl Reader<'_> {
    fn zone(&mut self, node: &Node) -> Read<Zone> {
        if !self.is_part(node, Part::Zone) {
            return Err(Findings::told_before());
        }
        let given = self.given(node, &ZONE);
        let name = self.need(&given, "name").and_then(|field| {
            let spot = Spot::from(field);
            let name = self.text(spot)?.trim().to_owned();
            if name.is_empty() {
                return Err(self.empty(spot));
            }
            Ok(name)
        });
        let mut degrees = |name, last: f64, expected| {
            let spot = Spot::from(self.need(&given, name)?);
            self.quiet_number(spot, -last..=last, expected)
        };
        let latitude = degrees("latitude", 90.0, Expected::Latitude);
        let longitude = degrees("longitude", 180.0, Expected::Longitude);
        let radius = given.get("radius").map_or(Ok(DEFAULT_RADIUS), |field| {
            self.quiet_number(field.into(), 0.0..=f64::MAX, Expected::Metres)
        });
        let is_passive = given
            .get("passive")
            .map_or(Ok(false), |field| self.yes_or_no(field.into()));
        Ok(Zone {
            name: name?,
            circle: Circle {
                latitude: latitude?,
                longitude: longitude?,
                radius: radius?,
            },
            is_passive: is_passive?,
        })
    }

    /// A number in `range`. What stands there instead is not repeated.
    fn quiet_number(
        &mut self,
        spot: Spot<'_>,
        range: std::ops::RangeInclusive<f64>,
        expected: Expected,
    ) -> Read<f64> {
        let found = match &spot.node.value {
            Value::Unusable => return Err(Findings::told_before()),
            Value::Nothing => Found::Nothing,
            Value::Text { text, .. } => {
                if let Some(number) = number(text).filter(|number| range.contains(number)) {
                    return Ok(number);
                }
                Found::Hidden
            }
            _ => Found::Hidden,
        };
        let field = cut(spot.name);
        let problem = ProblemKind::WrongValue {
            field,
            expected,
            found,
        };
        Err(self.tell(spot.at, problem))
    }
}
