// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
// Copyright 2026 cave-home contributors
// Source: home-assistant-libs/aiohue@v4.8.1 aiohue/discovery.py (discover_nupnp)
// Source: home-assistant/core@2026.5.2 homeassistant/components/hue/config_flow.py (async_step_init, async_step_zeroconf)
//! Finding a Hue bridge, so that nobody has to look up its address.
//!
//! The home asks its own network ([`find_bridges`]). Hue knows the bridges of
//! a home as well, by the address the home has on the internet; it is asked
//! only when a person wants that ([`ask_hue_for_bridges`]).

use super::pairing::{About, PairingError, digits, look_at};
use super::words::Language;
use crate::discovery::{NupnpEntry, URL_NUPNP};
use crate::util::bridge_id;
use reqwest::Client;
use serde_json::Value;
use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use thiserror::Error;
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout_at};

pub mod mdns;

/// How long the home listens for answers.
pub const LISTEN: Duration = Duration::from_secs(3);

/// How long Hue has for its answer, and how long that can be.
const HUE_LIMIT: Duration = Duration::from_secs(10);
const LONGEST_LIST: usize = 64 * 1024;

/// The most places that are looked at, and how long all of that can take. A home
/// has one bridge or two.
pub const MOST: usize = 16;
pub const LIMIT: Duration = Duration::from_secs(10);

/// The model of the round bridge, which has nothing this hub could talk to.
const ROUND: &str = "BSB001";

/// The port of a bridge that is not named in its address.
const PORT: u16 = 443;

/// A bridge that has answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundBridge {
    /// Its address, for [`PairedBridge::pair`](super::PairedBridge::pair).
    pub host: String,
    /// Its id, 12 small hexadecimal digits. The last six of them are printed
    /// on the bridge.
    pub bridge_id: String,
    /// It cannot be used: it is a round one, or needs an update.
    /// [`PairingError::TooOld`] has the words for it.
    pub is_too_old: bool,
}

impl FoundBridge {
    /// The last six digits of its id, which are printed on it.
    #[must_use]
    pub fn digits(&self) -> &str {
        digits(&self.bridge_id)
    }
}

/// Why no bridge was found.
#[derive(Debug, Error)]
pub enum FindError {
    #[error("no Hue bridge has answered")]
    NothingFound,
    #[error("Hue does not say which bridges there are")]
    HueNotReachable,
}

impl FindError {
    /// What is the matter and what to do about it.
    #[must_use]
    pub const fn message(&self, language: Language) -> &'static str {
        language.of(match self {
            Self::NothingFound => [
                "No Hue bridge was found. Check that it has power and is connected to the same \
                 home network as your hub.",
                "Es wurde keine Hue Bridge gefunden. Prüfe, ob sie Strom hat und mit demselben \
                 Heimnetz verbunden ist wie dein Hub.",
                "Hue Bridge bulunamadı. Elektriği var mı ve hub'ınla aynı ev ağına bağlı mı, \
                 kontrol et.",
            ],
            Self::HueNotReachable => [
                "Hue could not be asked just now. Check your internet connection, or look up the \
                 address of your bridge in the Hue app.",
                "Hue konnte gerade nicht gefragt werden. Prüfe deine Internetverbindung oder sieh \
                 in der Hue-App nach der Adresse deiner Bridge.",
                "Hue'ya şu anda sorulamadı. İnternet bağlantını kontrol et ya da Hue \
                 uygulamasından Bridge'inin adresine bak.",
            ],
        })
    }
}

/// Where a bridge is said to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heard {
    pub ip: IpAddr,
    pub port: u16,
    pub bridge_id: Option<String>,
    pub model: Option<String>,
}

impl Heard {
    pub fn host(&self) -> String {
        if self.port == PORT {
            self.ip.to_string()
        } else {
            SocketAddr::new(self.ip, self.port).to_string()
        }
    }

    /// Its id in the form the home has it in, `None` if it says none.
    pub fn id(&self) -> Option<String> {
        self.bridge_id.as_deref().and_then(bridge_id)
    }
}

/// The bridges in the home network. It takes some seconds, and nothing leaves
/// the home for it.
///
/// Only bridges that have answered themselves are among them, in the order of
/// their addresses. The network is the one this computer reaches others by if
/// it has several.
///
/// # Errors
/// [`FindError::NothingFound`]
pub async fn find_bridges() -> Result<Vec<FoundBridge>, FindError> {
    let heard = mdns::ask(mdns::EVERYBODY, LISTEN).await;
    among(heard.map_err(|_| FindError::NothingFound)?).await
}

/// The same, by asking Hue on the internet (`discovery.meethue.com`), for a
/// network in which the bridges do not hear the question of the hub.
///
/// Hue then learns that somebody at the internet address of this home looks
/// for a bridge. So this is only for when a person has said that they want it.
///
/// # Errors
/// [`FindError`]
pub async fn ask_hue_for_bridges() -> Result<Vec<FoundBridge>, FindError> {
    let client = Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| FindError::HueNotReachable)?;
    among(directory(&client, URL_NUPNP).await?).await
}

/// The list Hue has at `url`.
pub async fn directory(client: &Client, url: &str) -> Result<Vec<Heard>, FindError> {
    let failed = |_| FindError::HueNotReachable;
    let request = client.get(url).timeout(HUE_LIMIT).send();
    let mut answer = request
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(failed)?;
    let mut text = Vec::new();
    while let Some(chunk) = answer.chunk().await.map_err(failed)? {
        text.extend_from_slice(&chunk);
        if text.len() > LONGEST_LIST {
            return Err(FindError::HueNotReachable);
        }
    }
    let list: Vec<Value> = serde_json::from_slice(&text).map_err(|_| FindError::HueNotReachable)?;
    let entries = list.into_iter().filter_map(|entry| {
        let port = entry["port"].as_u64();
        let port = port.and_then(|port| u16::try_from(port).ok());
        let entry: NupnpEntry = serde_json::from_value(entry).ok()?;
        Some(Heard {
            // An address and nothing else: it is Hue who says it.
            ip: entry.internal_ip_address.parse().ok()?,
            port: port.unwrap_or(PORT),
            bridge_id: entry.id,
            model: None,
        })
    });
    Ok(entries.collect())
}

/// Those of `heard` that are bridges, by what they say themselves.
pub async fn among(heard: Vec<Heard>) -> Result<Vec<FoundBridge>, FindError> {
    let mut looking = JoinSet::new();
    for heard in heard.into_iter().take(MOST) {
        looking.spawn(async move {
            let host = heard.host();
            let (bridge_id, is_too_old) = match look_at(&host).await {
                Ok(About { bridge_id, is_new }) => (bridge_id, !is_new),
                // The round one does not even answer.
                Err(PairingError::NotFound) if heard.model.as_deref() == Some(ROUND) => {
                    (heard.id()?, true)
                }
                Err(_) => return None,
            };
            Some(FoundBridge {
                host,
                bridge_id,
                is_too_old,
            })
        });
    }
    let mut found: Vec<FoundBridge> = Vec::new();
    let until = Instant::now() + LIMIT;
    while let Ok(Some(looked)) = timeout_at(until, looking.join_next()).await {
        found.extend(looked.ok().flatten());
    }
    found.sort_by(|one, other| (&one.host, &one.bridge_id).cmp(&(&other.host, &other.bridge_id)));
    // One with a cable that is in the Wi-Fi as well has two addresses.
    let mut ids = BTreeSet::new();
    found.retain(|bridge| ids.insert(bridge.bridge_id.clone()));
    if found.is_empty() {
        Err(FindError::NothingFound)
    } else {
        Ok(found)
    }
}
