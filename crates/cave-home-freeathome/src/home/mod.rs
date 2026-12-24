// SPDX-License-Identifier: Apache-2.0
//! A free@home system in the home: its lamps, blinds, thermostats, sensors and
//! wall switches with the names and rooms of the free@home app.
//!
//! ```no_run
//! use cave_home_freeathome::{Credentials, FreeAtHome, FreeAtHomeConfig};
//!
//! # async fn run(home: cave_home_hub::Home) -> Result<(), Box<dyn std::error::Error>> {
//! let config = FreeAtHomeConfig::new(
//!     "192.0.2.10",
//!     Credentials::new("the name on the page about the local API", "the password"),
//!     "/var/lib/cave-home",
//! );
//! let free_at_home = FreeAtHome::start(&config, &home)?;
//! // … the lamps are in `home.states()` a moment later
//! free_at_home.stop().await;
//! # Ok(())
//! # }
//! ```

mod connection;
mod shown;
mod stored;
mod things;
mod time;
mod way;
mod words;

use crate::auth::Credentials;
use crate::config::without_sign_in;
use crate::tls::Fingerprint;
use cave_home_free_home::Lang;
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;
use words::in_language;

pub use connection::FreeAtHome;
pub use stored::FILE_NAME;

/// Where the sentences of this adapter are in the log.
const LOG: &str = "cave_home_freeathome";

/// The settings of the connection.
#[derive(Clone, PartialEq, Eq)]
pub struct FreeAtHomeConfig {
    /// Where the access point is in the home network: an address or a name,
    /// with a port behind a colon if it is another one than that of HTTPS.
    pub address: String,
    /// The name is the one the free@home app shows on the page about the local
    /// API.
    pub credentials: Credentials,
    /// The certificate the access point has to have. `None` is the one it had
    /// at the first connection. One that is given is remembered from then on.
    pub certificate: Option<Fingerprint>,
    /// The data folder. The certificate is remembered there in [`FILE_NAME`].
    pub data_dir: PathBuf,
    /// The language of the names that a sensor or a wall switch gets.
    pub language: Lang,
    /// Whether the door openers are in the home. They have not been tried with
    /// what a real one says (ADR-016), so somebody has to ask for them. As long as
    /// nobody has said anything, those stay that the home has from before.
    pub locks: Option<bool>,
    /// How often and how soon something is done.
    pub pace: Pace,
}

impl fmt::Debug for FreeAtHomeConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FreeAtHomeConfig")
            .field("address", &without_sign_in(&self.address))
            .field("credentials", &self.credentials)
            .field("certificate", &self.certificate)
            .field("data_dir", &self.data_dir)
            .field("language", &self.language)
            .field("locks", &self.locks)
            .field("pace", &self.pace)
            .finish()
    }
}

impl FreeAtHomeConfig {
    /// The settings for the access point at `address`, in English and without
    /// door openers.
    pub fn new(
        address: impl Into<String>,
        credentials: Credentials,
        data_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            address: address.into(),
            credentials,
            certificate: None,
            data_dir: data_dir.into(),
            language: Lang::En,
            locks: None,
            pace: Pace::default(),
        }
    }
}

/// How often and how soon something is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    /// The pause before the access point is tried again. Each one is twice as
    /// long as the one before, up to the longest.
    pub first_pause: Duration,
    pub longest_pause: Duration,
    /// After so much silence the access point is asked whether it is still
    /// there, and three times as much is the end of the connection.
    pub ping: Duration,
    /// So soon somebody looks at everything when a device is new or has
    /// changed, and so long after the last time at the earliest.
    pub look_soon: Duration,
    pub look_gap: Duration,
    /// After so long somebody looks at everything in any case.
    pub look_again: Duration,
    /// How long something may be missing before it is removed from the home.
    pub patience: Duration,
    /// So long after a connection is made, the access point may say once more
    /// what it has said before.
    pub repeats: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            first_pause: Duration::from_secs(1),
            longest_pause: Duration::from_secs(60),
            ping: Duration::from_secs(20),
            look_soon: Duration::from_millis(500),
            look_gap: Duration::from_secs(10),
            look_again: Duration::from_secs(15 * 60),
            // It is not on the page any more then, and until then it is
            // unavailable. The home remembers its name and its room if it comes
            // back later.
            patience: Duration::from_secs(60 * 60),
            // As long as `local-abbfreeathome` waits (`WS_PRIMING_SECONDS`,
            // `api.py`).
            repeats: Duration::from_secs(60),
        }
    }
}

/// How things are with the access point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreeAtHomeStatus {
    /// It has not answered yet since the start.
    Connecting,
    Connected,
    /// It does not answer. It is tried again and again.
    Away,
    /// It does not take the name or the password.
    NotSignedIn,
    /// What is at its address has another certificate: another device, or the
    /// access point after it was reset.
    OtherAccessPoint,
    /// The connection or the home has been stopped.
    Stopped,
}

impl FreeAtHomeStatus {
    /// What is the matter and what to do about it, `None` if there is nothing
    /// to do. The connection itself says none of this in the log.
    #[must_use]
    pub const fn message(self, language: Lang) -> Option<&'static str> {
        let texts = match self {
            Self::Connecting | Self::Connected | Self::Stopped => return None,
            Self::Away => [
                "Your free@home system is not responding. Check that its central unit has power \
                 and is connected to your home network, and that the local API is switched on in \
                 the settings of the free@home app.",
                "Dein free@home-System antwortet nicht. Prüfe, ob die Zentrale Strom hat und mit \
                 deinem Heimnetz verbunden ist und ob die lokale API in den Einstellungen der \
                 free@home-App eingeschaltet ist.",
                "free@home sistemin yanıt vermiyor. Merkezinin elektriği var mı, ev ağına bağlı \
                 mı ve free@home uygulamasının ayarlarında yerel API açık mı, kontrol et.",
            ],
            Self::NotSignedIn => [
                "Your free@home system does not accept the name or the password. Check both: the \
                 name is in the settings of the free@home app, on the page about the local API.",
                "Dein free@home-System nimmt den Namen oder das Passwort nicht an. Prüfe beides: \
                 Der Name steht in den Einstellungen der free@home-App auf der Seite zur lokalen \
                 API.",
                "free@home sistemin adı ya da şifreyi kabul etmiyor. İkisini de kontrol et: Ad, \
                 free@home uygulamasının ayarlarında, yerel API sayfasında yazar.",
            ],
            Self::OtherAccessPoint => [
                "This is not the free@home system that you added. If you have replaced or reset \
                 it, add it again.",
                "Das ist nicht das free@home-System, das du hinzugefügt hast. Hast du es ersetzt \
                 oder zurückgesetzt, füge es neu hinzu.",
                "Bu, eklediğin free@home sistemi değil. Onu değiştirdiysen ya da sıfırladıysan \
                 yeniden ekle.",
            ],
        };
        Some(in_language(language, texts))
    }
}
