// SPDX-License-Identifier: Apache-2.0
//! A home with devices that are not there, to try the Portal in a browser.
//!
//! ```sh
//! cargo run -p cave-home-portal-server --example portal -- /tmp/home 127.0.0.1:8123
//! ```
//!
//! The first argument is the data folder, the second where to listen. The
//! program says which file has the sign-in. With `empty` as a third argument
//! the home has no device yet.
//!
//! The lamps and the plug do what the page asks for. What else happens at home
//! is a line on the standard input:
//!
//! | line | what happens |
//! |---|---|
//! | `report light.sofa on` | somebody switches the lamp at the wall |
//! | `report sensor.power 0.4 {"unit_of_measurement":"kW"}` | it measures something |
//! | `lose light.sofa` | the lamp has no power any more |
//! | `add switch Fan` | a new plug is there |
//! | `rename light.sofa Reading lamp` | somebody gives the lamp another name |
//! | `remove light.sofa` | the lamp has left the home |
//! | `stop` | the program ends, as with Ctrl-D |

use cave_home_hub::{
    Attributes, BoxFuture, Command, Control, ControlError, Home, HomeConfig, NewEntity,
};
use cave_home_portal_server::{DeviceAccess, Log, PortalConfig, PreparedPortal};
use std::error::Error;
use std::sync::{Arc, OnceLock};
use tokio::io::{AsyncBufReadExt, BufReader, stdin};
use tokio::net::TcpListener;

/// A device: its kind, name, state and attributes.
type Device = (&'static str, &'static str, &'static str, &'static str);

/// The rooms, and what is in them.
const ROOMS: [(&str, &[Device]); 3] = [
    (
        "Living room",
        &[
            ("light", "Ceiling", "on", "{}"),
            ("light", "Sofa", "off", "{}"),
            (
                "sensor",
                "Temperature",
                "21.4",
                "{\"unit_of_measurement\":\"°C\"}",
            ),
        ],
    ),
    (
        "Kitchen",
        &[
            ("light", "Worktop", "off", "{}"),
            ("switch", "Coffee machine", "off", "{}"),
            ("sensor", "Power", "0.4", "{\"unit_of_measurement\":\"kW\"}"),
        ],
    ),
    (
        "Hall",
        &[
            ("light", "Stairs", "unavailable", "{}"),
            ("binary_sensor", "Front door", "off", "{}"),
        ],
    ),
];

/// A device that does what it is asked for.
struct Obedient {
    home: Home,
    id: OnceLock<String>,
}

impl Control for Obedient {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let state = match command {
            Command::TurnOn(_) => "on",
            Command::TurnOff(_) => "off",
            _ => return Box::pin(std::future::ready(Err(ControlError::NotSupported))),
        };
        let id = self.id.get().map_or("", String::as_str);
        let reported = self.home.report(id, state, Attributes::new());
        let done = reported.map_err(|error| ControlError::Unreachable(error.to_string()));
        Box::pin(std::future::ready(done))
    }
}

/// Add a device. Returns its id.
fn add(home: &Home, domain: &str, name: &str) -> Result<String, Box<dyn Error>> {
    let device = Arc::new(Obedient {
        home: home.clone(),
        id: OnceLock::new(),
    });
    let entity = NewEntity {
        platform: "example".to_owned(),
        unique_id: format!("{domain} {name}"),
        domain: domain.to_owned(),
        name: name.to_owned(),
        device: None,
    };
    let id = home.add_entity(entity, Some(device.clone()))?;
    let _ = device.id.set(id.clone());
    Ok(id)
}

fn furnish(home: &Home) -> Result<(), Box<dyn Error>> {
    for (room, devices) in ROOMS {
        // They are there already when the folder is not new.
        let rooms = home.areas().list().into_iter();
        let known = rooms.into_iter().find(|area| area.name == room);
        let area = known.map_or_else(|| home.areas().create(room), Ok)?;
        for (domain, name, state, attributes) in devices {
            let id = add(home, domain, name)?;
            home.entities().set_area(&id, Some(&area.id))?;
            home.report(&id, state, serde_json::from_str(attributes)?)?;
        }
    }
    Ok(())
}

/// Do what one line says.
fn happens(home: &Home, line: &str) -> Result<(), Box<dyn Error>> {
    let mut words = line.trim().splitn(3, ' ');
    let mut word = || words.next().unwrap_or_default();
    let (what, which, rest) = (word(), word(), word());
    match what {
        "report" => {
            let (state, attributes) = rest.split_once(' ').unwrap_or((rest, "{}"));
            home.report(which, state, serde_json::from_str(attributes)?)?;
        }
        "lose" => home.set_available(which, false)?,
        "add" => {
            let id = add(home, which, rest)?;
            home.report(&id, "off", Attributes::new())?;
        }
        "rename" => drop(home.entities().rename(which, Some(rest))?),
        "remove" => home.remove_entity(which)?,
        _ => return Err("see the top of examples/portal.rs".into()),
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut arguments = std::env::args().skip(1);
    let data_dir = arguments.next().ok_or("where are the files of the home?")?;
    let address = arguments.next().ok_or("where should it listen?")?;
    let is_empty = arguments.next().as_deref() == Some("empty");

    let portal = PreparedPortal::prepare(PortalConfig {
        data_dir: data_dir.clone().into(),
        name: None,
        device_sign_in: DeviceAccess {
            address: "192.0.2.10".to_owned(),
            name: "home".to_owned(),
            password_file: "device-sign-in.txt".to_owned(),
        },
        log: Log::new(|line| println!("log: {line}")),
    })?;
    let listener = TcpListener::bind(&address).await?;
    let home = Home::start(HomeConfig {
        data_dir: data_dir.into(),
    })?;
    if !is_empty {
        furnish(&home)?;
    }
    println!("the sign-in is in {}", portal.sign_in().path().display());
    println!("the home is at http://{}", listener.local_addr()?);

    let portal = portal.start(listener, home.clone());
    let end = async {
        let mut lines = BufReader::new(stdin()).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if line.trim() == "stop" {
                break;
            }
            match happens(&home, &line) {
                Ok(()) => println!("done"),
                Err(error) => println!("no: {error}"),
            }
        }
    };
    portal.run_until(end).await?;
    home.stop().await?;
    println!("the home has stopped");
    Ok(())
}
