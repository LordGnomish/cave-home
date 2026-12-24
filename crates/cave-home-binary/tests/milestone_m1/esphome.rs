// SPDX-License-Identifier: Apache-2.0
//! `esphome:`: a device that stands in `configuration.yaml` is on the page and in
//! the rules, and what is secret about it is nowhere.
//!
//! The device is simulated: it speaks the protocol over a socket of this
//! computer. No real one has been connected yet.

use crate::address::own_address;
use crate::browser::{Phone, tiles};
use crate::program::{Program, says};
use crate::scratch::Scratch;
use crate::support::{TestError, TestResult, within};
use cave_home_esphome::frame::{ApiFrame, FrameDecode};
use cave_home_esphome::messages::{
    BinarySensorStateResponse, DeviceInfoRequest, DeviceInfoResponse, DisconnectRequest,
    DisconnectResponse, HelloRequest, HelloResponse, ListEntitiesBinarySensorResponse,
    ListEntitiesDoneResponse, ListEntitiesRequest, ListEntitiesSwitchResponse,
    ListEntitiesTextResponse, Message, Numbered, SubscribeStatesRequest, SwitchCommandRequest,
    SwitchStateResponse, TextStateResponse,
};
use std::fs;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// 32 times the letter A, as the settings of a device would show it.
const KEY: &str = "QUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUE=";
const PASSWORD: &str = "seven-blue-chairs";
/// What the device says the password of the Wi-Fi for guests is.
const FOR_GUESTS: &str = "welcome-in-july";

const DOOR: u32 = 1;
const LAMP: u32 = 2;
const WIFI: u32 = 3;

/// What happens at the device.
#[derive(Debug, PartialEq, Eq)]
enum Event {
    /// The home has asked for its states.
    Heard,
    Lamp(bool),
    /// The home has said that it goes.
    Goodbye,
}

/// A garage with a door that says whether it is open, a lamp, and a text that is
/// a password.
struct Garage {
    address: SocketAddr,
    events: UnboundedReceiver<Event>,
    /// Opens and closes the door.
    door: UnboundedSender<bool>,
}

impl Garage {
    async fn plug_in() -> Result<Self, TestError> {
        let listener = TcpListener::bind((own_address(), 0)).await?;
        let address = listener.local_addr()?;
        let (tell, events) = unbounded_channel();
        let (door, doors) = unbounded_channel();
        tokio::spawn(async move {
            // The home connects once.
            let (stream, _) = listener.accept().await?;
            serve(stream, &tell, doors).await
        });
        Ok(Self {
            address,
            events,
            door,
        })
    }

    async fn event(&mut self) -> Result<Event, TestError> {
        let event = within("something at the garage", self.events.recv()).await?;
        event.ok_or_else(|| "the garage has lost the home".into())
    }
}

/// Send messages, each with its number.
async fn send(stream: &mut TcpStream, bodies: &[(u32, Vec<u8>)]) -> std::io::Result<()> {
    let frames = bodies.iter().cloned();
    let frames = frames.map(|(number, body)| ApiFrame::new(number, body).encode());
    let bytes: Vec<u8> = frames.flatten().collect();
    stream.write_all(&bytes).await
}

fn door_is(state: bool) -> (u32, Vec<u8>) {
    let door = BinarySensorStateResponse {
        key: DOOR,
        state,
        ..BinarySensorStateResponse::default()
    };
    door.body()
}

/// The side of the device, until the home hangs up.
async fn serve(
    mut stream: TcpStream,
    tell: &UnboundedSender<Event>,
    mut doors: UnboundedReceiver<bool>,
) -> Result<(), TestError> {
    let mut read = Vec::new();
    loop {
        while let FrameDecode::Frame { frame, consumed } = ApiFrame::decode(&read)? {
            read.drain(..consumed);
            let answer = answer(&frame, tell)?;
            send(&mut stream, &answer).await?;
        }
        tokio::select! {
            Some(is_open) = doors.recv() => send(&mut stream, &[door_is(is_open)]).await?,
            count = stream.read_buf(&mut read) => if count? == 0 {
                return Ok(());
            },
        }
    }
}

fn answer(
    frame: &ApiFrame,
    tell: &UnboundedSender<Event>,
) -> Result<Vec<(u32, Vec<u8>)>, TestError> {
    let lamp = |state| SwitchStateResponse {
        key: LAMP,
        state,
        device_id: 0,
        missing_state: false,
    };
    Ok(match frame.message_type {
        HelloRequest::NUMBER => {
            let hello = HelloResponse {
                api_version_major: 1,
                api_version_minor: 14,
                ..HelloResponse::default()
            };
            vec![hello.body()]
        }
        DeviceInfoRequest::NUMBER => {
            let info = DeviceInfoResponse {
                name: "garage".to_owned(),
                friendly_name: "Garage".to_owned(),
                mac_address: "00:00:5E:00:53:21".to_owned(),
                ..DeviceInfoResponse::default()
            };
            vec![info.body()]
        }
        ListEntitiesRequest::NUMBER => vec![
            ListEntitiesBinarySensorResponse {
                key: DOOR,
                name: "Door".to_owned(),
                ..ListEntitiesBinarySensorResponse::default()
            }
            .body(),
            ListEntitiesSwitchResponse {
                key: LAMP,
                name: "Lamp".to_owned(),
                ..ListEntitiesSwitchResponse::default()
            }
            .body(),
            ListEntitiesTextResponse {
                key: WIFI,
                name: "Guests".to_owned(),
                max_length: 63,
                // A password.
                mode: 1,
                ..ListEntitiesTextResponse::default()
            }
            .body(),
            ListEntitiesDoneResponse {}.body(),
        ],
        SubscribeStatesRequest::NUMBER => {
            tell.send(Event::Heard)?;
            let wifi = TextStateResponse {
                key: WIFI,
                state: FOR_GUESTS.to_owned(),
                ..TextStateResponse::default()
            };
            vec![wifi.body(), door_is(false), lamp(false).body()]
        }
        SwitchCommandRequest::NUMBER => {
            let command = SwitchCommandRequest::decode(&*frame.payload)?;
            assert_eq!(command.key, LAMP);
            tell.send(Event::Lamp(command.state))?;
            // It does what it is told, and says so.
            vec![lamp(command.state).body()]
        }
        DisconnectRequest::NUMBER => {
            tell.send(Event::Goodbye)?;
            vec![DisconnectResponse {}.body()]
        }
        _ => Vec::new(),
    })
}

/// Write `text` into the file `name` of the home, for its owner only.
fn write(folder: &Path, name: &str, text: &str) -> TestResult {
    let path = folder.join(name);
    fs::write(&path, text)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

/// What `cave-home check-config` says about the home in `folder`, on either way.
fn check(folder: &Path) -> Result<String, TestError> {
    let output = Command::new(env!("CARGO_BIN_EXE_cave-home"))
        .args(["check-config", "--data-dir"])
        .arg(folder)
        .output()?;
    Ok(String::from_utf8([output.stdout, output.stderr].concat())?)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_with_esphome_is_on_the_page_and_in_the_rules() -> TestResult {
    let scratch = Scratch::new()?;
    let folder = scratch.path();
    fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
    let mut garage = Garage::plug_in().await?;
    let (host, port) = (garage.address.ip(), garage.address.port());
    let settings = format!(
        "\
recorder:
esphome:
  - host: {host}
    port: {port}
    password: !secret garage
    mac: 00:00:5E:00:53:21
automation:
  - triggers:
      - trigger: state
        entity_id: binary_sensor.garage_door
        to: \"on\"
    actions:
      - action: switch.turn_on
        target:
          entity_id: switch.garage_lamp
"
    );
    write(folder, "configuration.yaml", &settings)?;
    write(folder, "secrets.yaml", &format!("garage: {PASSWORD}\n"))?;
    let checked = check(folder)?;
    assert!(checked.contains("is all right"), "{checked}");

    let home = Program::run(folder, &[]).await?;
    home.said("your home connects to your ESPHome device")?;
    assert_eq!(garage.event().await?, Event::Heard);
    let mut phone = Phone::new(home.page()?);
    phone.sign_in(&home.for_people()?).await?;
    let mut page = phone.leave_open().await?;
    phone.sees(&mut page, "Garage Lamp", "Off").await?;

    // Somebody opens the door, and the rule switches the lamp on.
    garage.door.send(true)?;
    assert_eq!(garage.event().await?, Event::Lamp(true));
    phone.sees(&mut page, "Garage Lamp", "On").await?;
    // Somebody else presses the button on the page.
    phone.press("Garage Lamp").await?;
    assert_eq!(garage.event().await?, Event::Lamp(false));
    phone.sees(&mut page, "Garage Lamp", "Off").await?;

    let shown = phone.home().await?;
    assert!(!shown.contains(FOR_GUESTS), "{shown}");
    let guests = tiles(&shown)
        .into_iter()
        .find(|tile| tile.name == "Garage Guests");
    assert!(guests.is_none_or(|tile| !tile.status.contains(FOR_GUESTS)));

    let printed = home.stop().await?.join("\n");
    // The device has heard that the home goes, and nothing after it.
    assert_eq!(garage.event().await?, Event::Goodbye);
    assert_eq!(within("the end", garage.events.recv()).await?, None);
    for secret in [PASSWORD, FOR_GUESTS] {
        assert!(!printed.contains(secret), "{printed}");
    }
    let names = says(&["devices", "--data-dir", &folder.to_string_lossy()])?;
    for id in ["binary_sensor.garage_door", "switch.garage_lamp"] {
        assert!(names.contains(id), "{id}: {names}");
    }
    // Neither the history nor anything else that the home has written has it.
    for file in fs::read_dir(folder)? {
        let path = file?.path();
        let bytes = if path.is_file() {
            fs::read(&path)?
        } else {
            continue;
        };
        let mut parts = bytes.windows(FOR_GUESTS.len());
        assert!(!parts.any(|part| part == FOR_GUESTS.as_bytes()), "{path:?}");
    }
    Ok(())
}

/// One mistake costs the devices with `ESPHome` and nothing else, and neither it
/// nor a device that does not take the key has it told.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_is_in_no_line_whatever_is_wrong() -> TestResult {
    let garage = Garage::plug_in().await?;
    let (host, port) = (garage.address.ip(), garage.address.port());
    let half = &KEY[..20];
    for (field, line) in [
        // The device has none, and hangs up.
        (
            format!("{{key: {KEY}}}"),
            "check that your home has the right key for it",
        ),
        (
            format!("{{key: {half}}}"),
            "line 4: `key` is not the key of an ESPHome device",
        ),
        (
            half.to_owned(),
            "line 4: `encryption` needs the key of the device below it",
        ),
        // The end of the quotes is missing.
        (format!("{{key: \"{half}}}"), "configuration.yaml, line"),
    ] {
        let scratch = Scratch::new()?;
        let folder = scratch.path();
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
        let settings =
            format!("esphome:\n  - host: {host}\n    port: {port}\n    encryption: {field}\n");
        write(folder, "configuration.yaml", &settings)?;
        let checked = check(folder)?;
        let mut home = Program::run(folder, &[]).await?;
        if home.said(line).is_err() {
            home.wait_for(line).await?;
        }
        let printed = home.stop().await?.join("\n");
        for said in [checked, printed] {
            assert!(!said.contains(half), "{field}: {said}");
        }
    }
    Ok(())
}
