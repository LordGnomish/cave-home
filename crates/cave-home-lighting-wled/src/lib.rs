//! `cave-home-lighting-wled` — light strips with WLED in cave-home (ADR-014).
//!
//! Two parts. The first one is what a strip says and understands, without a
//! network:
//!
//! - [`message`] — what a strip says: how it is, what it is, its effects,
//!   palettes, presets and playlists.
//! - [`change`] — what it is told.
//! - [`white`] — how it makes a white of a warm and a cold one.
//! - [`color`], [`segment`], [`state`], [`command`] — a model of the state for
//!   somebody who works one out: colors, white from warm to cold, segments, the
//!   nightlight, commands that are checked against their limits.
//! - [`effect`], [`label`], [`command::headline`] — words for the household in
//!   English, German and Turkish.
//!
//! The second one is `home`, behind the feature `home`, which is on by
//! default: the adapter that puts strips into the running home (ADR-035). A
//! strip has a light for each of its segments there, its palettes, presets,
//! playlists and its night light. It follows what somebody does in the app, and
//! is switched by the services of the home and by its automations.
//!
//! # Clean room (Charter §6.1 / ADR-014)
//!
//! The messages are from the public documentation of WLED, and a few facts about
//! them from the client library that Home Assistant uses (MIT). The source of
//! WLED was not read. `SOURCES.md` lists the pages and the files, and what was
//! read in Home Assistant about the behaviour in the home.
//! `parity.manifest.toml` says what is missing.
//!
//! # Example
//!
//! ```
//! use cave_home_lighting_wled::{Command, Lang, Rgb, Segment, State};
//! use cave_home_lighting_wled::command::headline;
//!
//! // A strip with one 30-LED segment.
//! let mut light = State::default();
//! light.segments = vec![Segment::solid(0, 0, 30, Rgb::WHITE).expect("valid range")];
//!
//! // "Make it warm white at 60%."
//! let warm = Rgb::new(255, 220, 180);
//! let light = Command::SetSegmentColor { segment: 0, color: warm }
//!     .apply(&light)
//!     .expect("segment 0 exists");
//! let light = Command::SetBrightness(153).apply(&light).expect("valid");
//!
//! assert_eq!(headline("Living-room", &light, Lang::En),
//!            "Living-room lights are warm white at 60%");
//!
//! // `kelvin_to_rgb` gives the byte colour for a colour temperature.
//! let amber = cave_home_lighting_wled::color::kelvin_to_rgb(2700);
//! assert_eq!(amber.r, 255); // warm temperatures are red-saturated
//!
//! // The state round-trips the documented WLED JSON shape.
//! let json = light.to_json();
//! assert_eq!(State::from_json(&json).expect("decode"), light);
//! ```

pub mod change;
pub mod color;
pub mod command;
pub mod effect;
#[cfg(feature = "home")]
pub mod home;
pub mod json;
pub mod label;
pub mod message;
pub mod segment;
pub mod state;
pub mod white;

pub use color::{Hsv, Rgb, Rgbw, kelvin_to_rgb};
pub use command::{Command, CommandError, headline};
pub use effect::{EFFECTS, Effect, PALETTES, Palette, effect_name};
pub use label::Lang;
pub use segment::Segment;
pub use state::{Nightlight, State};
