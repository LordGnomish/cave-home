// SPDX-License-Identifier: Apache-2.0
//! What belongs to a Hue bridge. It needs no section: `cave-home hue pair` leaves
//! a file about the bridge in the data folder, and the home looks for it, also
//! while it runs.

use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading};
use crate::log::log_line;
use cave_home_finder::{Kind, Known};
use cave_home_hue::home::{HueConfig, HueDevices, HueStatus, Language, PairedBridge, StoredError};
use std::future::{Future, ready};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio::time::sleep;

pub struct Hue;

/// How often somebody looks how it is with the bridge.
const LOOK: Duration = Duration::from_secs(2);

pub struct Running {
    devices: Arc<HueDevices>,
    /// Tells of the bridge, and ends with it.
    watching: JoinHandle<()>,
}

impl Adapter for Hue {
    const NAME: &'static str = "your Hue bridge";
    /// The language of the names that sensors and buttons get.
    type Settings = Language;
    type Running = Running;

    fn read(_: &mut Reading, home: &HomeSettings) -> Option<Language> {
        Some(match word_of(home).as_str() {
            "de" => Language::German,
            "tr" => Language::Turkish,
            _ => Language::English,
        })
    }

    fn start(
        language: &Language,
        with: &With,
    ) -> impl Future<Output = Result<Running, NotNow>> + Send {
        ready(connect(*language, with))
    }

    /// A bridge that somebody has paired, also while the home runs. A home can
    /// have one, and another would take its place: so none is new any more.
    fn known(_: &Language, folder: &Path) -> Vec<Known> {
        let is_paired = PairedBridge::load(folder).is_ok();
        let every_bridge = is_paired.then(|| Known {
            kind: Some(Kind::HueBridge),
            ..Known::default()
        });
        every_bridge.into_iter().collect()
    }

    async fn stop(running: Running) {
        running.watching.abort();
        // It says that it was aborted, which is no news.
        let _ = running.watching.await;
        if let Some(devices) = Arc::into_inner(running.devices) {
            devices.stop().await;
        }
    }
}

/// The language of the home without its country, `de` for `de-AT`.
pub(super) fn word_of(home: &HomeSettings) -> String {
    let language = home.language.as_deref().unwrap_or_default();
    let language = language.split(['-', '_']).next().unwrap_or_default();
    language.to_ascii_lowercase()
}

fn connect(language: Language, with: &With) -> Result<Running, NotNow> {
    let config = HueConfig {
        data_dir: with.folder.clone(),
        language,
    };
    // The line comes first: what the bridge has to say follows it in the
    // log.
    let devices = PairedBridge::load(&with.folder).and_then(|_| {
        log_line("your home connects to your Hue bridge");
        HueDevices::start(&config, &with.home)
    });
    match devices {
        Ok(devices) => {
            let devices = Arc::new(devices);
            let watching = tokio::spawn(watch(devices.clone()));
            Ok(Running { devices, watching })
        }
        Err(StoredError::NotPaired) => Err(NotNow::Later(None)),
        Err(error) => Err(NotNow::Later(Some(error.to_string()))),
    }
}

/// Tells how it is with the bridge whenever that changes, in the words for the
/// person who can do something about it.
async fn watch(devices: Arc<HueDevices>) {
    let mut before = HueStatus::Connecting;
    loop {
        let now = devices.status();
        if now != before {
            // The log is in one language.
            if let Some(message) = now.message(Language::English) {
                log_line(message);
            } else if now == HueStatus::Connected && before != HueStatus::Connecting {
                log_line("your Hue bridge is there again");
            }
            before = now;
        }
        sleep(LOOK).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::home_with;

    #[test]
    fn the_names_are_in_the_language_of_the_home_if_the_bridge_has_it() -> std::io::Result<()> {
        for (language, expected) in [
            (None, Language::English),
            (Some("de"), Language::German),
            (Some("DE-at"), Language::German),
            (Some("tr_TR"), Language::Turkish),
            (Some("fr"), Language::English),
            (Some("den"), Language::English),
        ] {
            let home = HomeSettings {
                language: language.map(str::to_owned),
                ..HomeSettings::default()
            };
            let read = Hue::read(&mut home_with("")?, &home);
            assert_eq!(read, Some(expected), "{language:?}");
        }
        Ok(())
    }

    #[test]
    fn the_bridge_that_is_paired_is_nothing_new() -> Result<(), Box<dyn std::error::Error>> {
        let folder = std::env::temp_dir().join(format!("cave-home-paired-{}", std::process::id()));
        std::fs::create_dir_all(&folder)?;
        assert_eq!(Hue::known(&Language::English, &folder), []);
        let certificate = "ab".repeat(32);
        let content = format!(
            r#"{{"version": 1, "host": "192.0.2.21", "bridge_id": "02005eaa0001",
            "application_key": "example", "certificate": "{certificate}"}}"#
        );
        std::fs::write(folder.join("hue-bridge.json"), content)?;
        let known = Hue::known(&Language::English, &folder);
        std::fs::remove_dir_all(&folder)?;
        // A second one would take the place of the first.
        let expected = Known {
            kind: Some(Kind::HueBridge),
            ..Known::default()
        };
        assert_eq!(known, [expected]);
        Ok(())
    }
}
