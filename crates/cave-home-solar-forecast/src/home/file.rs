// SPDX-License-Identifier: Apache-2.0
//! The file in which a household describes its roofs.
//!
//! It is YAML, and its fields have the names that users of Home Assistant know
//! from its forecast (`components/forecast_solar/strings.json`, release
//! 2026.5.2):
//!
//! ```yaml
//! latitude: 52.5
//! longitude: 13.4
//! roofs:
//!   - modules_power: 6200    # in watts, as it says on the panels
//!     declination: 30        # 0 lies flat, 90 stands upright
//!     azimuth: 180           # 0 north, 90 east, 180 south, 270 west
//! ```

use crate::{ArrayError, PvArray, Site};
use granit_parser::{Event, Parser};
use std::fmt;

/// The longest file that is read. A house with a hundred roofs needs less.
pub const MAX_BYTES: usize = 64 * 1024;

/// How many blocks can stand inside one another.
const MAX_DEPTH: usize = 8;

/// How much of what the panels make reaches the house, when the household does
/// not say.
///
/// 14 % get lost in the wires, the inverter and the
/// dust. That is what the calculator of the European Commission begins with
/// (PVGIS, <https://re.jrc.ec.europa.eu/pvg_tools/en/>; its manual says so).
pub const USUAL_EFFICIENCY: f64 = 0.86;

/// The roofs of a house, and what else its file says.
#[derive(Debug, Clone, PartialEq)]
pub struct Roofs {
    pub site: Site,
    pub roofs: Vec<PvArray>,
    /// The sensors for how much of the sky clouds will cover, in percent.
    /// Without them the forecast is that of a clear sky.
    pub clouds_today: Option<String>,
    pub clouds_tomorrow: Option<String>,
    /// The sensors that count what the roofs really make.
    pub production: Vec<String>,
}

/// Something a person has to change in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// Counted from 1.
    pub line: usize,
    pub what: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.what)
    }
}

impl std::error::Error for Problem {}

#[derive(Debug, Clone)]
struct Node {
    line: usize,
    value: Value,
}

#[derive(Debug, Clone)]
enum Value {
    Text(String),
    List(Vec<Node>),
    Fields(Vec<(usize, String, Node)>),
}

/// No roof has less than this. Whoever writes less means kilowatts.
const LEAST_WATTS: f64 = 50.0;

/// A block that is not complete.
struct Open {
    node: Node,
    /// The name of the field whose value comes next.
    name: Option<(usize, String)>,
}

fn problem(line: usize, what: impl Into<String>) -> Problem {
    Problem {
        line,
        what: what.into(),
    }
}

/// The text as a tree, `None` if there is nothing in it.
fn tree(text: &str) -> Result<Option<Node>, Problem> {
    if text.len() > MAX_BYTES {
        return Err(problem(1, "the file is too long"));
    }
    let mut open: Vec<Open> = Vec::new();
    let mut root = None;
    let mut documents = 0;
    for event in Parser::new_from_str(text) {
        let (event, span) = event
            .map_err(|error| problem(error.marker().line(), "this is no YAML from here on"))?;
        let line = span.start.line();
        let begin = |value| Open {
            node: Node { line, value },
            name: None,
        };
        let complete = match event {
            Event::DocumentStart { .. } => {
                documents += 1;
                if documents > 1 {
                    return Err(problem(line, "a second text begins here"));
                }
                continue;
            }
            Event::SequenceStart { .. } => {
                open.push(begin(Value::List(Vec::new())));
                None
            }
            Event::MappingStart { .. } => {
                open.push(begin(Value::Fields(Vec::new())));
                None
            }
            Event::Scalar { value, .. } => Some(Node {
                line,
                value: Value::Text(value.into_owned()),
            }),
            Event::SequenceEnd { .. } | Event::MappingEnd { .. } => {
                open.pop().map(|open| open.node)
            }
            Event::Alias { .. } | Event::UnresolvedAlias { .. } => {
                return Err(problem(line, "write this out: `*` is not understood here"));
            }
            _ => continue,
        };
        if open.len() > MAX_DEPTH {
            return Err(problem(line, "too many blocks stand inside one another"));
        }
        let Some(node) = complete else {
            continue;
        };
        let Some(place) = open.last_mut() else {
            root = Some(node);
            continue;
        };
        match (&mut place.node.value, place.name.take(), node) {
            (Value::List(list), _, node) => list.push(node),
            (Value::Fields(fields), Some((line, name)), node) => fields.push((line, name, node)),
            (
                _,
                None,
                Node {
                    line,
                    value: Value::Text(name),
                },
            ) => place.name = Some((line, name)),
            (_, _, node) => return Err(problem(node.line, "a name is expected here")),
        }
    }
    Ok(root)
}

/// Reads the fields of one block, and knows what is wrong with them.
struct Block<'a> {
    line: usize,
    fields: &'a [(usize, String, Node)],
}

impl<'a> Block<'a> {
    fn of(node: &'a Node, known: &[&str]) -> Result<Self, Problem> {
        let Value::Fields(fields) = &node.value else {
            let names = known.join("`, `");
            return Err(problem(node.line, format!("`{names}` are expected here")));
        };
        for (place, (line, name, _)) in fields.iter().enumerate() {
            if !known.contains(&name.as_str()) {
                let names = known.join("`, `");
                let what = format!("`{name}` is not known here; there is `{names}`");
                return Err(problem(*line, what));
            }
            if fields[..place].iter().any(|(_, before, _)| before == name) {
                return Err(problem(*line, format!("`{name}` is there twice")));
            }
        }
        Ok(Self {
            line: node.line,
            fields,
        })
    }

    fn get(&self, name: &str) -> Option<&'a Node> {
        let mut fields = self.fields.iter();
        fields
            .find(|(_, field, _)| field == name)
            .map(|(_, _, node)| node)
    }

    fn number(&self, name: &str) -> Result<Option<(usize, f64)>, Problem> {
        let Some(node) = self.get(name) else {
            return Ok(None);
        };
        let number = match &node.value {
            Value::Text(text) => text.trim().parse::<f64>().ok(),
            _ => None,
        };
        let number = number.filter(|number| number.is_finite());
        let number = number.map(|number| Some((node.line, number)));
        number.ok_or_else(|| problem(node.line, format!("`{name}` is a number")))
    }

    fn needed(&self, name: &str) -> Result<(usize, f64), Problem> {
        let missing = || problem(self.line, format!("`{name}` is missing"));
        self.number(name)?.ok_or_else(missing)
    }

    fn sensor(&self, name: &str) -> Result<Option<String>, Problem> {
        self.get(name).map(sensor).transpose()
    }
}

fn sensor(node: &Node) -> Result<String, Problem> {
    let text = match &node.value {
        Value::Text(text) => text.trim(),
        _ => "",
    };
    let is_sensor = text
        .strip_prefix("sensor.")
        .is_some_and(|name| !name.is_empty());
    if is_sensor {
        Ok(text.to_owned())
    } else {
        let what = "a sensor is expected here, `sensor.roof_total_energy` say";
        Err(problem(node.line, what))
    }
}

impl Roofs {
    /// Read the text of the file.
    ///
    /// # Errors
    /// The first thing a person has to change in it.
    pub fn from_text(text: &str) -> Result<Self, Problem> {
        Self::read(text, None)
    }

    /// The same for a home that knows its place: `latitude` and `longitude` are
    /// not in the text.
    ///
    /// # Errors
    /// The first thing a person has to change in it.
    pub fn from_text_at(text: &str, site: Site) -> Result<Self, Problem> {
        Self::read(text, Some(site))
    }

    fn read(text: &str, site: Option<Site>) -> Result<Self, Problem> {
        let root = tree(text)?.ok_or_else(|| problem(1, "there is nothing in the file"))?;
        let known = ["roofs", "clouds", "production", "latitude", "longitude"];
        let known = &known[..if site.is_some() { 3 } else { 5 }];
        let house = Block::of(&root, known)?;
        let site = site.map_or_else(|| place(&house), Ok)?;

        let missing = || problem(root.line, "`roofs` is missing");
        let roofs = house.get("roofs").ok_or_else(missing)?;
        let roofs = match &roofs.value {
            Value::List(list) if !list.is_empty() => list.iter().map(roof),
            _ => return Err(problem(roofs.line, "a list of roofs is expected here")),
        };
        let clouds = house.get("clouds");
        let clouds = clouds.map(|node| Block::of(node, &["today", "tomorrow"]));
        let clouds = clouds.transpose()?;
        let cloud = |name| clouds.as_ref().map(|clouds| clouds.sensor(name));
        let production = match house.get("production") {
            None => Vec::new(),
            Some(node) => match &node.value {
                Value::List(list) => list.iter().map(sensor).collect::<Result<_, _>>()?,
                _ => vec![sensor(node)?],
            },
        };
        for (place, sensor) in production.iter().enumerate() {
            if production[..place].contains(sensor) {
                let what = format!("`{sensor}` is there twice, and would be counted twice");
                let line = house.get("production").map_or(1, |node| node.line);
                return Err(problem(line, what));
            }
        }
        Ok(Self {
            site,
            roofs: roofs.collect::<Result<_, _>>()?,
            clouds_today: cloud("today").transpose()?.flatten(),
            clouds_tomorrow: cloud("tomorrow").transpose()?.flatten(),
            production,
        })
    }
}

/// Where the house is, by its file.
fn place(house: &Block<'_>) -> Result<Site, Problem> {
    let (north, latitude) = house.needed("latitude")?;
    let (east, longitude) = house.needed("longitude")?;
    let wrong = |line| move |error: crate::ForecastError| problem(line, error.to_string());
    Site::new(latitude, 0.0).map_err(wrong(north))?;
    Site::new(latitude, longitude).map_err(wrong(east))
}

fn roof(node: &Node) -> Result<PvArray, Problem> {
    let known = [
        "name",
        "modules_power",
        "declination",
        "azimuth",
        "efficiency",
    ];
    let roof = Block::of(node, &known)?;
    let (line, power) = roof.needed("modules_power")?;
    if (0.0..LEAST_WATTS).contains(&power) {
        let what = "`modules_power` is in watts: write 6200 for 6.2 kilowatts";
        return Err(problem(line, what));
    }
    if power < 0.0 {
        return Err(problem(line, "`modules_power` is more than 0"));
    }
    let within = |(line, value): (usize, f64), most: f64, what: &str| {
        let is_right = (0.0..=most).contains(&value);
        is_right.then_some(value).ok_or_else(|| problem(line, what))
    };
    let declination = within(
        roof.needed("declination")?,
        90.0,
        "`declination` is from 0 for flat to 90 for upright",
    )?;
    let azimuth = within(
        roof.needed("azimuth")?,
        360.0,
        "`azimuth` is a direction from 0 to 360, 180 for south",
    )?;
    let efficiency = roof.number("efficiency")?;
    let efficiency = efficiency.map_or(Ok(USUAL_EFFICIENCY), |given| {
        within(given, 1.0, "`efficiency` is from 0 to 1, 0.86 say")
    })?;
    let wrong = |error: ArrayError| problem(roof.line, error.to_string());
    PvArray::new(power / 1000.0, declination, azimuth, efficiency).map_err(wrong)
}
