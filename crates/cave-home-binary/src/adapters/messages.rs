// SPDX-License-Identifier: Apache-2.0
//! What the home writes to the phones of the family. The people and the ways
//! stand in a file of their own, `notifications.yaml` ([`cave_home_notify`]): the
//! section `notify` of Home Assistant is about something else. The file is read
//! at the start, as `configuration.yaml` is.

use super::{Adapter, NotNow, With, house};
use crate::configuration::{HomeSettings, Reading};
use crate::log::log_line;
use cave_home_configuration::Configuration;
use cave_home_notify::{Lang, Limits, Notifications, SETTINGS_FILE, SIGN_IN_FILE, Settings};
use std::path::Path;
use tokio::net::TcpListener;

pub struct Messages;

/// The port the app is answered on unless the address in the file has another
/// one, that of the documentation of ntfy for a server at home.
const USUAL_PORT: u16 = 2586;

pub struct Wanted {
    settings: Settings,
    port: u16,
}

impl Adapter for Messages {
    const NAME: &'static str = "the messages to your phones";
    type Settings = Wanted;
    type Running = Notifications;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<Wanted> {
        let folder = reading.folder().to_owned();
        let language = match house::language(home) {
            cave_home_energy::Lang::De => Lang::De,
            cave_home_energy::Lang::Tr => Lang::Tr,
            cave_home_energy::Lang::En => Lang::En,
        };
        match Settings::read(&folder) {
            Ok(settings) => settings.map(|settings| Wanted {
                settings: settings.in_language(language),
                port: port(&folder).unwrap_or(USUAL_PORT),
            }),
            Err(error) => {
                reading.other_file(SETTINGS_FILE, &error.to_string());
                None
            }
        }
    }

    async fn start(wanted: &Wanted, with: &With) -> Result<Notifications, NotNow> {
        let port = wanted.port;
        let listener = TcpListener::bind((with.address.as_str(), port)).await;
        let listener = listener.map_err(|error| {
            NotNow::Later(Some(format!(
                "network port {port} cannot be used ({error}) — stop the other program that uses \
                 it, or write another one behind `address` in {SETTINGS_FILE}"
            )))
        })?;
        let (settings, limits) = (wanted.settings.clone(), Limits::default());
        let started = Notifications::start(&with.home, &with.folder, settings, listener, limits);
        let running = started
            .await
            .map_err(|error| NotNow::Later(Some(error.to_string())))?;
        let cameras = with.cameras.clone();
        running.pictures_from(Box::new(move |camera| {
            let cameras = cameras.clone();
            Box::pin(async move { cameras.picture(camera).await })
        }));
        // The family deletes that file when everybody has it in their app.
        let sign_in = with.folder.join(SIGN_IN_FILE);
        let sign_in = if sign_in.exists() {
            format!(", and what to enter there is in {}", sign_in.display())
        } else {
            String::new()
        };
        log_line(&format!(
            "your home writes to the phones of your family: the app finds it at port \
             {port}{sign_in}"
        ));
        Ok(running)
    }

    /// How the messages travel.
    fn advice(wanted: &Wanted, _: &Path) -> Option<String> {
        let remarks = wanted.settings.remarks();
        (!remarks.is_empty()).then(|| remarks.join("\n"))
    }

    async fn stop(running: Notifications) {
        running.stop().await;
    }
}

/// The port in the address that the family types into the app.
fn port(folder: &Path) -> Option<u16> {
    let file = Configuration::read_as(folder, SETTINGS_FILE).ok()??;
    let address = file.sections.iter().find(|one| one.name == "address")?;
    let address = address.content.as_ref().ok()?.to_text().ok()?;
    // An address with encryption is that of something in front of the home.
    let host = address.trim().strip_prefix("http://")?.split('/').next()?;
    host.rsplit_once(':')?.1.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both the family and the home need to know it, and it stands there once.
    #[test]
    fn the_port_is_that_of_the_address() -> std::io::Result<()> {
        let folder = std::env::temp_dir().join(format!("cave-home-port-{}", std::process::id()));
        std::fs::create_dir_all(&folder)?;
        for (text, expected) in [
            ("address: http://192.0.2.7:8080\n", Some(8080)),
            ("address: \"http://[2001:db8::7]:8080/\"\n", Some(8080)),
            ("address: http://hub\n", None),
            // Something with a certificate stands in front of the home.
            ("address: https://home.example.org:8443\n", None),
            ("people: []\n", None),
        ] {
            std::fs::write(folder.join(SETTINGS_FILE), text)?;
            assert_eq!(port(&folder), expected, "{text}");
        }
        std::fs::remove_dir_all(&folder)
    }
}
