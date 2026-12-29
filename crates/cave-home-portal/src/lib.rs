// SPDX-License-Identifier: Apache-2.0
//! `cave-home-portal` — the Portal dashboard: view-model, layout engine and
//! pages (Charter §3 Lovelace-class dashboard; §6.3 grandma-friendly UX).
//!
//! This crate is the **pure UI** of the household dashboard: the navigation
//! tree, the typed card model, the auto-dashboard generator, the raw-state →
//! friendly-tile mapping, the Developer-view gate, the theme / responsive
//! model, and the pages made from all of it, as text. It is std-only and
//! depends on no other cave-home crate or network primitive, so it can be
//! unit-tested in isolation and reused by both the Portal web app and the
//! mobile companion.
//!
//! # What lives here (Phase 1 MVP, real + tested)
//! - [`area`] — Home → Areas (rooms) → Entities, the grandma-friendly
//!   navigation tree ("rooms over hierarchies", `docs/ui-language.md`).
//! - [`card`] — the typed Lovelace-class card model, including the
//!   developer-only card kinds.
//! - [`dashboard`] — [`dashboard::Dashboard`] / [`dashboard::View`], favourites
//!   and scenes, and the Developer-view gate ([`dashboard::Dashboard::for_mode`]).
//! - [`autogen`] — zero-config default dashboard generation from a [`area::Home`].
//! - [`viewmodel`] — raw entity state → a friendly, localised [`viewmodel::Tile`].
//! - [`control`] — what can be set on the page of a device: what it has said
//!   it can do, and nothing else.
//! - [`together`] — what is done to everything of one kind at once.
//! - [`moment`] — when something happened, in words.
//! - [`newcomer`] — what the hub has found and is not in the home yet.
//! - [`view_mode`] — the Resident vs Developer toggle (default Resident; hidden
//!   on mobile), Charter §6.3.
//! - [`theme`] — theme/branding + responsive breakpoint → column hints.
//! - [`palette`] — the colours of the pages, readable with any accent colour.
//! - [`label`] — the EN/DE/TR UI vocabulary, verified jargon-free.
//! - [`words`] — the sentences of the pages in the same three languages.
//! - [`page`] — the pages as HTML: the home, a room, a device, what is new, signing
//!   in and out, and the one for when something went wrong.
//! - [`live`] — the events that keep an open page up to date.
//! - [`serving`] — what a server has to know to send all this: addresses, form
//!   fields, headers, and the style sheet, colours, script and icon.
//!
//! # What is deferred (see `parity.manifest.toml` `[[unmapped]]`)
//! The drag-and-drop editor with its persistence is storage-bound and lands in
//! Phase 1b. The pages of the Developer view, the voice assistant, energy and
//! the camera have a model here and no HTML yet.
//!
//! cave-home-portal-server sends the pages and the events, checks who signs in
//! and follows the states of the home core.
//!
//! # Example: a zero-config dashboard, gated for a resident
//!
//! ```
//! use cave_home_portal::area::{Area, Domain, Entity, Home};
//! use cave_home_portal::autogen::auto_dashboard;
//! use cave_home_portal::label::Lang;
//! use cave_home_portal::view_mode::{Surface, ViewMode};
//!
//! let mut home = Home::new();
//! home.add_area(Area::new("living", "Living room", "sofa"));
//! home.add_entity(Entity::new("l1", "Ceiling light", Domain::Light, Some("living")));
//! home.add_entity(Entity::new("ev", "Evening", Domain::Scene, Some("living")));
//!
//! let dashboard = auto_dashboard(&home, Lang::En);
//! assert_eq!(dashboard.views.len(), 1);
//! assert_eq!(dashboard.views[0].title, "Living room");
//! assert_eq!(dashboard.scenes, vec!["ev".to_string()]);
//!
//! // Residents (the default) never see developer content.
//! let resident = dashboard.for_mode(ViewMode::resident(Surface::Portal));
//! assert!(!resident.has_developer_content());
//! ```
//!
//! # Example: its page
//!
//! ```
//! use cave_home_portal::area::{Area, Domain, Entity, Home};
//! use cave_home_portal::autogen::auto_dashboard;
//! use cave_home_portal::label::Lang;
//! use cave_home_portal::page::{DeviceSignIn, HomeView, Pages};
//! use cave_home_portal::theme::Theme;
//! use cave_home_portal::view_mode::ViewMode;
//! use cave_home_portal::viewmodel::EntityState;
//! use std::collections::HashMap;
//!
//! let mut home = Home::new();
//! home.add_area(Area::new("living", "Salon", "sofa"));
//! home.add_entity(Entity::new("light.l1", "Lamba", Domain::Light, Some("living")));
//! let states = HashMap::from([("light.l1".to_string(), EntityState::on_off("on"))]);
//!
//! let pages = Pages {
//!     theme: &Theme::default_in(Lang::Tr),
//!     lang: Lang::Tr,
//!     form_token: "from the server",
//!     alarms: &[],
//!     refused: None,
//! };
//! let html = pages.home(&HomeView {
//!     home: &home,
//!     dashboard: &auto_dashboard(&home, Lang::Tr),
//!     states: &states,
//!     mode: ViewMode::default(),
//!     has_energy: false,
//!     device_sign_in: DeviceSignIn {
//!         address: "192.0.2.10",
//!         name: "home",
//!         password_file: "device-sign-in.txt",
//!     },
//!     has_calendars: false,
//!     lists: &[],
//! });
//! assert!(html.contains("Lamba"));
//! assert!(html.contains("Kapat"), "a lamp that is on can be switched off");
//! ```
//!
//! `examples/page.rs` prints every page, to look at them in a browser.

#![forbid(unsafe_code)]

pub mod alarm;
pub mod area;
pub mod autogen;
pub mod card;
pub mod cluster;
pub mod control;
pub mod dashboard;
pub mod energy;
mod guard;
mod html;
pub mod hue;
mod icon;
pub mod jarvis;
pub mod label;
pub mod live;
pub mod metrics;
pub mod moment;
pub mod newcomer;
pub mod page;
pub mod palette;
pub mod player;
pub mod serving;
pub mod theme;
pub mod together;
pub mod trust;
pub mod unifi;
pub mod view_mode;
pub mod viewmodel;
pub mod warmth;
pub mod words;

pub use area::{Area, Domain, Entity, Home};
pub use autogen::auto_dashboard;
pub use card::Card;
pub use control::{Control, Wish};
pub use dashboard::{Dashboard, Favorite, View};
pub use energy::{
    BackupToggle, EnergyFlowView, EnergyMode, EnergyPage, FlowEdge, FlowNode, HistoryGraph,
    ModeOption, SocBar,
};
pub use hue::{HueBridgeStatus, HueLightRow, HuePage, HueSceneChip};
pub use jarvis::{Interaction, JarvisPage, MicStatus, UnderstoodBy};
pub use label::{Lang, Phrase};
pub use metrics::{MetricsPage, NodeUsageTile, WorkloadUsageTile};
pub use moment::Moment;
pub use page::{DeviceSignIn, DeviceView, Entry, HomeView, Pages, Problem};
pub use palette::{Colour, Palette};
pub use theme::{Breakpoint, Mode, Theme, ThemeError};
pub use view_mode::{Surface, ViewMode};
pub use viewmodel::{Action, ActionKind, EntityState, Tile, tile};
