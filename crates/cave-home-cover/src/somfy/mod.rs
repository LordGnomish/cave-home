// SPDX-License-Identifier: Apache-2.0
//! The devices behind a Somfy box in the home.
//!
//! The box is a `TaHoma`, a `TaHoma` Switch or a Connexoon. Behind it are
//! awnings, blinds, shutters, curtains, pergolas, gates and garage doors, which
//! have the names of the app, and sensors for wind, sun and rain.
//!
//! The home speaks with the box in the house, with the local API that Somfy
//! calls the developer mode, and nothing goes through the internet.
//!
//! ```no_run
//! use cave_home_cover::somfy::{Somfy, SomfyConfig, Token};
//!
//! # async fn run(home: cave_home_hub::Home) -> Result<(), Box<dyn std::error::Error>> {
//! let token = Token::new("the token from the app").ok_or("no token")?;
//! let config = SomfyConfig::new("192.0.2.30", token, "/var/lib/cave-home");
//! let somfy = Somfy::start(&config, &home)?;
//! // … the awning is in `home.states()` a moment later
//! somfy.stop().await;
//! # Ok(())
//! # }
//! ```

mod connection;
mod failures;
mod kinds;
mod line;
mod names;
mod orders;
mod said;
mod stored;
mod things;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;
use thiserror::Error;

pub use connection::{Somfy, is_a_host};
pub use line::{PORT, Token};
pub(crate) use said::number;
pub use stored::FILE_NAME;
pub use things::{PLATFORM, Wish};

/// The settings of the connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SomfyConfig {
    /// Where the box is in the home network: an address or a name.
    pub host: String,
    pub port: u16,
    /// The token that the app has shown.
    pub token: Token,
    /// The data folder. The certificate of the box is remembered there in
    /// [`FILE_NAME`], and which device has which name of the settings.
    pub data_dir: PathBuf,
    /// What the household says of its devices, by their names in the app.
    pub wishes: BTreeMap<String, Wish>,
    /// How often and how soon something is done.
    pub pace: Pace,
}

impl SomfyConfig {
    /// The settings for the box at `host`.
    pub fn new(host: impl Into<String>, token: Token, data_dir: impl Into<PathBuf>) -> Self {
        Self {
            host: host.into(),
            port: PORT,
            token,
            data_dir: data_dir.into(),
            wishes: BTreeMap::new(),
            pace: Pace::default(),
        }
    }
}

/// How often and how soon something is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    /// How often the box is asked what has happened, and how often while a
    /// motor runs. Somfy asks for not more than once in a second.
    pub ask: Duration,
    pub ask_soon: Duration,
    /// The pause before a box that is away is tried again. Each one is twice as
    /// long as the one before, up to the longest.
    pub first_pause: Duration,
    pub longest_pause: Duration,
    /// The pause after the box has not taken a token that it took before, and for
    /// how long it is tried like that: a box that has just started can refuse a
    /// good one for a while.
    pub refused_soon: Duration,
    pub refused_patience: Duration,
    /// The pause after the box has not taken the token. It does not become
    /// right by trying it often, and a box that has seen a wrong one too often
    /// listens to nobody for a while.
    pub refused_pause: Duration,
    /// How long whoever gives an order waits for the first word about it.
    pub first_word: Duration,
    /// The pause before a busy box is given an order again, and how often that
    /// is done. Each pause is twice as long as the one before.
    pub busy_pause: Duration,
    pub busy_times: u32,
    /// After so long nobody waits any more for the end of an order.
    pub longest_run: Duration,
    /// After so long somebody looks at everything in any case.
    pub look_again: Duration,
    /// The same after a box has started anew: it knows only half of what it has
    /// at first.
    pub settle: Duration,
    /// How long a door or a gate with a single button may still be moving. The
    /// next press would stop it.
    pub one_button: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            // As Home Assistant (`UPDATE_INTERVAL_LOCAL`).
            ask: Duration::from_secs(5),
            ask_soon: Duration::from_secs(1),
            first_pause: Duration::from_secs(1),
            longest_pause: Duration::from_secs(60),
            refused_soon: Duration::from_secs(30),
            refused_patience: Duration::from_secs(10 * 60),
            refused_pause: Duration::from_secs(5 * 60),
            first_word: Duration::from_secs(3),
            busy_pause: Duration::from_millis(500),
            busy_times: 4,
            longest_run: Duration::from_secs(5 * 60),
            look_again: Duration::from_secs(60 * 60),
            settle: Duration::from_secs(60),
            one_button: Duration::from_secs(30),
        }
    }
}

/// How things are with the box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SomfyStatus {
    /// It has not answered yet since the start.
    Connecting,
    Connected,
    /// It does not answer. It is tried again and again.
    Away,
    /// What is at its address does not speak as such a box does.
    NoBox,
    /// It does not take the token at the moment, and has taken it before.
    NotYet,
    /// It does not take the token.
    NotSignedIn,
    /// What is at its address has another certificate: another box, or the same
    /// one after it was reset.
    OtherBox,
    /// The connection or the home has been stopped.
    Stopped,
}

impl SomfyStatus {
    /// What is the matter and what to do about it, `None` if there is nothing
    /// to do.
    #[must_use]
    pub const fn message(self) -> Option<&'static str> {
        match self {
            Self::Connecting | Self::Connected | Self::Stopped => None,
            Self::Away => Some(
                "your Somfy box does not answer — check that it has power, that its address is \
                 right, and that the developer mode is on in the TaHoma app",
            ),
            Self::NoBox => Some(
                "what is at the address of your Somfy box is something else — check the address",
            ),
            Self::NotYet => Some(
                "your Somfy box does not take the token at the moment — it can need a few minutes \
                 after a start, and your home tries it again",
            ),
            Self::NotSignedIn => Some(
                "your Somfy box does not take the token — make a new one in the TaHoma app, on \
                 the page about the developer mode, and write it into your settings",
            ),
            Self::OtherBox => Some(
                "this is not the Somfy box that your home knows, and it gets no token — if you \
                 have replaced or reset it, delete the file somfy.json in the data folder and \
                 start your home again",
            ),
        }
    }
}

/// Why the connection does not start.
#[derive(Debug, Error)]
pub enum SomfyError {
    /// What is remembered about the box in this file cannot be read.
    #[error(
        "the file `{}` about your Somfy box cannot be read ({reason}) — put a saved copy back, or \
         delete it: the next box that takes the token is then yours",
        path.display()
    )]
    Stored { path: PathBuf, reason: String },
    /// The address is none.
    #[error("`{0}` is no address of a Somfy box")]
    Address(String),
    /// There is no way to speak HTTPS on this computer.
    #[error("your Somfy box cannot be spoken to: {0}")]
    NoWay(String),
}
