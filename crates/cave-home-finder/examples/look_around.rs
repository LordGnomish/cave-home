// SPDX-License-Identifier: Apache-2.0
//! Looks around at home and prints what is there, until Ctrl-C.
//!
//! ```text
//! cargo run -p cave-home-finder --example look_around
//! cargo run -p cave-home-finder --example look_around -- eth0
//! ```
//!
//! With names of networks it only looks in these. It keeps its list in a
//! folder of its own, below the one for temporary files, and changes nothing
//! at the devices.

use cave_home_finder::{Change, Config, Finder, Found, Interfaces, Language, Place};
use std::io::{self, Write as _};
use std::time::Duration;

fn line(what: &str, device: &Found) -> String {
    let kind = device.kind.name(Language::English);
    let name = device.name.as_ref().map(|name| format!("\"{name}\""));
    let place = match &device.place {
        Place::Network(addresses) => addresses.first().map(ToString::to_string),
        Place::Stick(path) => Some(path.display().to_string()),
    };
    let place = place.map(|place| format!("at {place}"));
    let id = format!("known by {}", device.unique_id);
    let seen = (!device.kind.can_be_taken_in()).then(|| "only seen".to_owned());
    let parts: Vec<String> = [name, device.model.clone(), place, Some(id), seen]
        .into_iter()
        .flatten()
        .collect();
    format!("{what:<8} {kind}: {}", parts.join(", "))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut config = Config::new(std::env::temp_dir().join("cave-home-look-around"));
    let networks: Vec<String> = std::env::args().skip(1).collect();
    if !networks.is_empty() {
        config.interfaces = Interfaces::Only(networks);
    }
    let finder = Finder::start(config)?;
    let (there, mut changes) = finder.watch();
    let mut out = io::stdout();
    writeln!(out, "Looking around. Ctrl-C ends it.")?;
    for device in &there {
        writeln!(out, "{}", line("before:", device))?;
    }
    let mut troubles = Vec::new();
    let mut look = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            change = changes.next() => match change {
                Some(Change::Came(device)) => writeln!(out, "{}", line("here:", &device))?,
                Some(Change::Changed(device)) => writeln!(out, "{}", line("changed:", &device))?,
                Some(Change::Moved { found, .. }) => writeln!(out, "{}", line("moved:", &found))?,
                Some(Change::Gone(device)) => writeln!(out, "{}", line("gone:", &device))?,
                Some(Change::New(_)) => {}
                Some(Change::Missed) => writeln!(out, "(there was more than fits)")?,
                None => break,
            },
            _ = look.tick() => {
                let now = finder.troubles();
                for trouble in now.iter().filter(|trouble| !troubles.contains(*trouble)) {
                    writeln!(out, "{trouble}")?;
                }
                troubles = now;
            }
            _ = tokio::signal::ctrl_c() => break,
        }
    }
    finder.stop().await;
    Ok(())
}
