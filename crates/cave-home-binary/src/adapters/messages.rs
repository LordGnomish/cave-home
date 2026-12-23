// SPDX-License-Identifier: Apache-2.0
//! What the home writes to the phones of the family. The people and the ways
//! stand in a file of their own, `notifications.yaml` ([`cave_home_notify`]): the
//! section `notify` of Home Assistant is about something else. The file is read
//! at the start, as `configuration.yaml` is.

use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading};
use crate::log::log_line;
use cave_home_configuration::Configuration;
use cave_home_notify::{Limits, Notifications, SETTINGS_FILE, SIGN_IN_FILE, Settings};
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

    fn read(reading: &mut Reading, _: &HomeSettings) -> Option<Wanted> {
        let folder = reading.folder().to_owned();
        match Settings::read(&folder) {
            Ok(settings) => settings.map(|settings| Wanted {
                settings,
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
