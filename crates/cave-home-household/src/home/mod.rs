// SPDX-License-Identifier: Apache-2.0
//! The lists of a home that runs: what to buy, and what to do.
//!
//! [`Lists::start`] adds a `todo.…` for each of them, as Home Assistant has it.
//! Its state is how many entries are left. People and rules change a list with
//! five services:
//!
//! | `todo.` | |
//! |---|---|
//! | `add_item` | `item`, and if somebody likes `description` and `due_date` or `due_datetime` |
//! | `update_item` | the `item`, by its name or its id, and what is to be different: `rename`, `status`, or a field from above, which goes with `null` |
//! | `remove_item` | one `item` or several |
//! | `remove_completed_items` | |
//! | `get_items` | answers with the entries, of one `status` or of all |
//!
//! ```no_run
//! use cave_home_household::home::{ListConfig, Lists, ListsConfig};
//! use cave_home_hub::Home;
//!
//! # async fn run(home: Home) -> Result<(), Box<dyn std::error::Error>> {
//! let shopping = ListConfig {
//!     id: "shopping".to_owned(),
//!     name: "Shopping".to_owned(),
//! };
//! let lists = Lists::start(ListsConfig { lists: vec![shopping] }, home).await?;
//! // … and before the home stops:
//! lists.stop().await;
//! # Ok(())
//! # }
//! ```
//!
//! Each list is a file in the folder of the home, `lists/<id>.json`, which nobody
//! else can read. It is written anew with each change before the change counts,
//! and it stays when somebody takes the list out of the settings. A file that
//! cannot be read is not written over: its list is not available then.
//!
//! # Upstream
//! `homeassistant/components/todo/` (`services.py`, `entity.py`) and
//! `homeassistant/components/local_todo/todo.py` of Home Assistant 2026.12.3. Its
//! file is an iCalendar; this one has the same entries in a form of its own.

mod config;
mod error;
mod item;
mod lists;
mod service;
mod shelf;

pub use config::{ListConfig, ListsConfig};
pub use error::ListsError;
pub use lists::Lists;

/// The name of this adapter, and the domain of its entities.
const PLATFORM: &str = "todo";
