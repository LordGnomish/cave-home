// SPDX-License-Identifier: Apache-2.0
//! What there is in the house, from the text of a `knx.yaml`.
//!
//! The bus knows groups and no lamps. Which group switches which lamp is what a
//! person writes down, the way users of Home Assistant know it
//! (<https://www.home-assistant.io/integrations/knx/>). [`from_text`] turns that
//! text into an [`Installation`], or into the list of everything a person has to
//! change in it. It opens no file.
//!
//! ```
//! use cave_home_knx::installation;
//!
//! let text = r#"
//! knx:
//!   light:
//!     - name: "Stairs"
//!       address: "1/0/9"
//!       state_address: "1/1/9"
//! "#;
//! let names = installation::from_text(text)
//!     .map(|house| house.things().map(|thing| thing.name.to_owned()).collect::<Vec<_>>());
//! assert_eq!(names, Ok(vec!["Stairs".to_owned()]));
//!
//! let problems = installation::from_text(&text.replace("name", "nmae"));
//! let first = problems.err().and_then(|problems| problems.into_iter().next());
//! assert_eq!(
//!     first.map(|problem| problem.to_string()).as_deref(),
//!     Some("line 4, light 1: `nmae` is not a field of a light; did you mean `name`?")
//! );
//! ```
//!
//! # What is taken
//!
//! `light`, `switch`, `cover`, `climate`, `sensor`, `binary_sensor` and `scene`,
//! one of each or a list, with or without the line `knx:` above them. The fields
//! are those of Home Assistant, in the release that `parity.manifest.toml` names.
//! A field for an address takes one or a list: the first one is spoken to and
//! asked, the others are only listened to.
//!
//! | | |
//! |---|---|
//! | `light` | `address`, `state_address`, `brightness_address`, `brightness_state_address`, `color_temperature_address`, `color_temperature_state_address`, `color_temperature_mode`, `min_kelvin`, `max_kelvin`, and one of these: `color_address`, `rgbw_address` or `xyy_address`, each with its `…_state_address`; `hue_address` with `saturation_address` and both states; `individual_colors` with `red`, `green`, `blue` and perhaps `white`; `sync_state` |
//! | `switch` | `address`, `state_address`, `invert`, `respond_to_read`, `device_class`, `sync_state` |
//! | `cover` | `move_long_address`, `move_short_address`, `stop_address`, `position_address`, `position_state_address`, `angle_address`, `angle_state_address`, `travelling_time_down`, `travelling_time_up`, `invert_updown`, `invert_position`, `invert_angle`, `device_class`, `sync_state` |
//! | `climate` | everything about temperatures, the modes, on and off, humidity and what the valve does; `sync_state`; not the fan and its direction |
//! | `sensor` | `state_address`, `type`, `sync_state`, `device_class`, `state_class`, `unit_of_measurement` |
//! | `binary_sensor` | `state_address`, `invert`, `sync_state`, `reset_after`, `device_class` |
//! | `scene` | `address`, `scene_number` |
//!
//! Everything has a `name`, because that is what the household sees, or the name of
//! its `device`.
//!
//! # What is not taken
//!
//! A slip is a [`Problem`], and with one there is no installation: a lamp that
//! is missing without a word is worse than a message. What Home Assistant can
//! do and a home here cannot do yet is a [`Note`], and the rest of the file
//! works: a thermostat that has a fan in the file heats without it.

mod problem;
mod read;
mod thing;
mod yaml;

pub use problem::{Expected, Note, NoteKind, Part, Problem, ProblemKind, ThingName, Unreadable};
pub(crate) use thing::{
    Climate, Colors, Cover, Dimmer, Entity, Groups, Kind, Light, Sync, White, WhiteForm,
};

/// The longest text that is read.
pub const MAX_BYTES: usize = 1024 * 1024;

/// The most problems that are told: more is not a list somebody works through.
const MAX_PROBLEMS: usize = 1000;

/// Everything a `knx.yaml` describes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Installation {
    pub(crate) entities: Vec<Entity>,
    /// What is not used, by line.
    pub notes: Vec<Note>,
}

/// Where a line of the text is for whoever has nothing but the text.
fn in_the_file(line: usize) -> String {
    format!("line {line} of the file")
}

/// One thing in an [`Installation`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thing<'a> {
    /// What it is in the home: `light`, `cover`.
    pub domain: &'static str,
    pub name: &'a str,
    /// What the home tells it by from others of its domain: its addresses, put
    /// together as Home Assistant does it.
    pub unique_id: String,
    /// The line it starts in, counted from 1.
    pub line: usize,
    /// Where a person finds it ([`Installation::is_from`]).
    pub place: String,
}

impl Installation {
    /// Everything in it, in the order of the kinds above.
    pub fn things(&self) -> impl Iterator<Item = Thing<'_>> {
        self.entities.iter().map(|entity| Thing {
            domain: entity.kind.part().domain(),
            name: &entity.name,
            unique_id: entity.kind.unique_id(),
            line: entity.line,
            place: entity.place.clone(),
        })
    }

    /// The text comes from somewhere else, one or several files say. `place` says
    /// where a line of the text is there, `configuration.yaml, line 12` for
    /// example. What the home says about a thing later on names that place.
    pub fn is_from(&mut self, place: impl Fn(usize) -> String) {
        for entity in &mut self.entities {
            entity.place = place(entity.line);
        }
    }
}

/// Read `text`. An empty text is an empty house.
///
/// # Errors
/// Everything that is wrong with the text, by line; never an empty list.
pub fn from_text(text: &str) -> Result<Installation, Vec<Problem>> {
    let mut reader = read::Reader::default();
    if text.len() > MAX_BYTES {
        reader.tell(1, ProblemKind::TooLong);
    } else {
        match yaml::read(text) {
            Ok(root) => reader.file(&root),
            Err((line, kind)) => reader.tell(line, kind),
        }
    }
    reader.finish()
}

/// A piece of the text for a message: in one line, and not longer than a person
/// reads.
fn cut(text: &str) -> String {
    const LONGEST: usize = 60;
    let mut piece: String = text
        .chars()
        .take(LONGEST)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if text.chars().nth(LONGEST).is_some() {
        piece.push('…');
    }
    piece
}
