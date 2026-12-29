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
//! All of them do what the page asks for: a lamp at once, and what has a motor
//! takes its time. The code of the lock and of the alarm is 2580. What else happens at home is a
//! line on the standard input:
//!
//! | line | what happens |
//! |---|---|
//! | `report light.sofa on` | somebody switches the lamp at the wall |
//! | `report sensor.power 0.4 {"unit_of_measurement":"kW"}` | it measures something |
//! | `report binary_sensor.smoke_in_the_kitchen on {"device_class":"smoke"}` | there is smoke |
//! | `lose light.sofa` | the lamp has no power any more |
//! | `add switch Fan` | a new plug is there |
//! | `rename light.sofa Reading lamp` | somebody gives the lamp another name |
//! | `room light.sofa Attic` | the lamp is in another room, a new one perhaps |
//! | `remove light.sofa` | the lamp has left the home |
//! | `stop` | the program ends, as with Ctrl-D |

use cave_home_hub::command::{
    Alarm, Climate, Code, Color, Cover, Fan, Lock, MediaPlayer, Percent, Temperature, TurnOn,
};
use cave_home_hub::{
    Attributes, BoxFuture, Command, Control, ControlError, DeviceInfo, Home, HomeConfig, NewEntity,
};
use cave_home_portal_server::{DeviceAccess, Log, PortalConfig, PreparedPortal};
use serde_json::json;
use std::error::Error;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader, stdin};
use tokio::net::TcpListener;
use tokio::time::sleep;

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
                "scene",
                "Coming home",
                "unknown",
                r#"{"entity_id":["light.sofa","cover.garage_door"],"opens":["cover.garage_door"]}"#,
            ),
            // It can do everything there is a control for.
            (
                "light",
                "Floor lamp",
                "on",
                r#"{"supported_color_modes":["color_temp","hs"],"supported_features":4,
                    "min_color_temp_kelvin":2000,"max_color_temp_kelvin":6500,
                    "effect_list":["Candle","Fireplace","Sunset"],
                    "color_mode":"hs","hs_color":[28,82],"brightness":153}"#,
            ),
            (
                "cover",
                "Blind",
                "open",
                r#"{"device_class":"blind","current_position":60,"current_tilt_position":50}"#,
            ),
            (
                "climate",
                "Heating",
                "heat",
                r#"{"supported_features":17,"current_temperature":20.6,"temperature":21.5,
                    "max_temp":30,"target_temp_step":0.5,"hvac_modes":["heat","off"],
                    "preset_modes":["none","eco","away","sleep"],"preset_mode":"none",
                    "hvac_action":"heating"}"#,
            ),
            (
                "media_player",
                "Radio",
                "playing",
                r#"{"supported_features":22973,"volume_level":0.35,"is_volume_muted":false,
                    "source":"Radio","source_list":["Radio","Bluetooth","Record player"],
                    "media_content_type":"music","media_title":"Rain on the roof",
                    "media_artist":"The Invented Quartet"}"#,
            ),
            (
                "sensor",
                "Temperature",
                "21.4",
                r#"{"unit_of_measurement":"°C"}"#,
            ),
        ],
    ),
    (
        "Kitchen",
        &[
            ("light", "Worktop", "off", "{}"),
            (
                "fan",
                "Ceiling fan",
                "on",
                r#"{"supported_features":57,"percentage":66,"percentage_step":33.333333333333336,
                    "preset_modes":["auto","sleep"],"preset_mode":null}"#,
            ),
            ("switch", "Coffee machine", "off", "{}"),
            // It takes every wish and does nothing.
            (
                "light",
                "Stubborn lamp",
                "off",
                r#"{"supported_color_modes":["brightness"]}"#,
            ),
            (
                "binary_sensor",
                "Smoke in the kitchen",
                "off",
                r#"{"device_class":"smoke"}"#,
            ),
            ("sensor", "Power", "0.4", r#"{"unit_of_measurement":"kW"}"#),
        ],
    ),
    (
        "Hall",
        &[
            ("light", "Stairs", "unavailable", "{}"),
            (
                "binary_sensor",
                "Front door",
                "off",
                r#"{"device_class":"door"}"#,
            ),
            (
                "lock",
                "Entrance",
                "locked",
                r#"{"code_format":"^\\d{4}$"}"#,
            ),
            (
                "cover",
                "Garage door",
                "closed",
                r#"{"device_class":"garage","supported_features":11}"#,
            ),
            (
                "binary_sensor",
                "Hall motion",
                "off",
                r#"{"device_class":"motion"}"#,
            ),
            (
                "sensor",
                "Hall temperature",
                "18.6",
                r#"{"unit_of_measurement":"°C"}"#,
            ),
            (
                "sensor",
                "Hall battery",
                "87",
                r#"{"unit_of_measurement":"%"}"#,
            ),
        ],
    ),
];

/// What is in no room.
const EVERYWHERE: Device = (
    "alarm_control_panel",
    "House",
    "disarmed",
    r#"{"supported_features":63,"code_format":"number","code_arm_required":true}"#,
);

/// What these three are parts of: one small box on the wall.
const ONE_BOX: [&str; 3] = ["Hall motion", "Hall temperature", "Hall battery"];

/// What the radio plays, and by whom.
const TRACKS: [(&str, &str); 3] = [
    ("Morning in the garden", "Nobody's Band"),
    ("Rain on the roof", "The Invented Quartet"),
    ("Slow train", "Nobody's Band"),
];

/// What somebody has to type for the lock.
const CODE: &str = "2580";

/// The lamp that does nothing.
const STUBBORN: &str = "light.stubborn_lamp";

/// How long a blind needs for a twentieth of its way.
const A_LITTLE: Duration = Duration::from_millis(300);

/// A device that does what it is asked for.
struct Obedient(Arc<Known>);

/// What such a device knows.
struct Known {
    home: Home,
    id: OnceLock<String>,
    /// How often it was asked to move. Whoever moves it stops when there is a
    /// newer wish.
    wishes: AtomicU32,
}

impl Known {
    /// Say how it is: `state`, and what `change` does to what it said before.
    fn report(
        &self,
        state: &str,
        change: impl FnOnce(&mut Attributes),
    ) -> Result<(), ControlError> {
        let id = self.id.get().map_or("", String::as_str);
        let before = self.home.states().get(id);
        let mut attributes = before.map(|state| state.attributes).unwrap_or_default();
        change(&mut attributes);
        let reported = self.home.report(id, state, attributes);
        reported.map_err(|error| ControlError::Unreachable(error.to_string()))
    }

    fn shine(&self, wanted: TurnOn) -> Result<(), ControlError> {
        self.report("on", |says| {
            let can_dim = says.contains_key("supported_color_modes");
            let level = wanted.brightness.map_or(153, u8::from);
            if can_dim && (wanted.brightness.is_some() || !says.contains_key("brightness")) {
                says.insert("brightness".to_owned(), json!(level));
            }
            let looks = match wanted.color {
                Some(Color::Hs(hue, saturation)) => {
                    Some(("hs", "hs_color", json!([hue, saturation])))
                }
                Some(Color::Kelvin(kelvin)) => {
                    Some(("color_temp", "color_temp_kelvin", json!(kelvin)))
                }
                _ => None,
            };
            if let Some((mode, name, value)) = looks {
                says.insert("color_mode".to_owned(), json!(mode));
                says.insert(name.to_owned(), value);
                says.remove("effect");
            }
            if let Some(effect) = wanted.effect {
                says.insert("effect".to_owned(), json!(effect));
            }
        })
    }

    /// Where a part of a cover is, from 0 to 100.
    fn place(&self, part: &str) -> u64 {
        let id = self.id.get().map_or("", String::as_str);
        let state = self.home.states().get(id);
        let place = state
            .as_ref()
            .and_then(|state| state.attributes.get(part)?.as_u64());
        let is_closed = state.is_some_and(|state| state.state == "closed");
        place.unwrap_or(if is_closed { 0 } else { 100 })
    }

    fn is_at(&self, place: u64, moves: Option<&str>) -> Result<(), ControlError> {
        let rests = if place == 0 { "closed" } else { "open" };
        self.report(moves.unwrap_or(rests), |says| {
            // A garage door does not say how far it is open.
            if says.contains_key("current_position") {
                says.insert("current_position".to_owned(), json!(place));
            }
        })
    }

    fn cover(self: Arc<Self>, wanted: Cover) -> Result<(), ControlError> {
        let end = match wanted {
            Cover::Open => 100,
            Cover::Close => 0,
            Cover::Position(percent) => u64::from(percent.get()),
            Cover::Stop | Cover::StopTilt => {
                self.wishes.fetch_add(1, Ordering::SeqCst);
                return self.is_at(self.place("current_position"), None);
            }
            // Slats are quick.
            Cover::OpenTilt => return self.turn(100),
            Cover::CloseTilt => return self.turn(0),
            Cover::TiltPosition(percent) => return self.turn(percent.get()),
        };
        let wish = self.wishes.fetch_add(1, Ordering::SeqCst) + 1;
        let mut place = self.place("current_position");
        let moves = if end > place { "opening" } else { "closing" };
        self.is_at(place, Some(moves))?;
        tokio::spawn(async move {
            while place != end {
                sleep(A_LITTLE).await;
                if self.wishes.load(Ordering::SeqCst) != wish {
                    return;
                }
                place = if end > place {
                    (place + 5).min(end)
                } else {
                    place.saturating_sub(5).max(end)
                };
                let moves = (place != end).then_some(moves);
                let _ = self.is_at(place, moves);
            }
        });
        Ok(())
    }

    fn lock(self: Arc<Self>, wanted: Lock, code: Option<&Code>) -> Result<(), ControlError> {
        let id = self.id.get().map_or("", String::as_str);
        let state = self.home.states().get(id);
        let wants_one = state.is_some_and(|state| state.attributes.contains_key("code_format"));
        if wants_one && code.map(Code::as_str) != Some(CODE) {
            return Err(ControlError::Unsuitable("that is not the code".to_owned()));
        }
        let (moves, rests) = match wanted {
            Lock::Lock => ("locking", "locked"),
            Lock::Unlock | Lock::Open => ("unlocking", "unlocked"),
        };
        self.report(moves, |_| {})?;
        tokio::spawn(async move {
            sleep(4 * A_LITTLE).await;
            let _ = self.report(rests, |_| {});
        });
        Ok(())
    }

    /// Whoever leaves has five seconds.
    fn alarm(self: Arc<Self>, wanted: Alarm, code: Option<&Code>) -> Result<(), ControlError> {
        if wanted != Alarm::Trigger && code.map(Code::as_str) != Some(CODE) {
            return Err(ControlError::Unsuitable(Code::UNSUITABLE.to_owned()));
        }
        let rests = match wanted {
            Alarm::Disarm => "disarmed",
            Alarm::ArmHome => "armed_home",
            Alarm::ArmAway => "armed_away",
            Alarm::ArmNight => "armed_night",
            Alarm::ArmVacation => "armed_vacation",
            Alarm::ArmCustom => "armed_custom_bypass",
            Alarm::Trigger => "triggered",
        };
        let wish = self.wishes.fetch_add(1, Ordering::SeqCst) + 1;
        if matches!(wanted, Alarm::Disarm | Alarm::Trigger) {
            return self.report(rests, |_| {});
        }
        self.report("arming", |_| {})?;
        tokio::spawn(async move {
            sleep(Duration::from_secs(5)).await;
            if self.wishes.load(Ordering::SeqCst) == wish {
                let _ = self.report(rests, |_| {});
            }
        });
        Ok(())
    }

    /// A thermostat that never gets anywhere: how warm it is stays.
    fn climate(&self, wanted: Climate) -> Result<(), ControlError> {
        let id = self.id.get().map_or("", String::as_str);
        let state = self.home.states().get(id).map(|state| state.state);
        let mut mode = state.unwrap_or_default();
        let new = match wanted {
            Climate::Temperature { to, .. } => match to {
                Temperature::To(to) => vec![("temperature", json!(to))],
                Temperature::Between(low, high) => vec![
                    ("target_temp_low", json!(low)),
                    ("target_temp_high", json!(high)),
                ],
            },
            Climate::Mode(wanted) => {
                wanted.word().clone_into(&mut mode);
                Vec::new()
            }
            Climate::Preset(one) => vec![("preset_mode", json!(one))],
            Climate::FanMode(one) => vec![("fan_mode", json!(one))],
            _ => return Err(ControlError::NotSupported),
        };
        self.report(&mode, |says| {
            for (name, value) in new {
                says.insert(name.to_owned(), value);
            }
            let degrees = |name: &str| says.get(name).and_then(serde_json::Value::as_f64);
            let is_cold = degrees("current_temperature") < degrees("temperature");
            let does = if is_cold && mode == "heat" {
                "heating"
            } else {
                "idle"
            };
            says.insert("hvac_action".to_owned(), json!(does));
        })
    }

    /// A programme says itself how fast, and a speed ends the programme.
    fn blow(&self, wanted: Fan) -> Result<(), ControlError> {
        let (state, speed, programme) = match wanted {
            Fan::Off => ("off", Some(0), None),
            Fan::Speed(speed) => ("on", Some(speed.get()), None),
            Fan::Preset(one) => ("on", None, Some(one)),
            Fan::On { speed, preset } => ("on", speed.map(Percent::get), preset),
            _ => return Err(ControlError::NotSupported),
        };
        self.report(state, |says| {
            let was_off = says.get("percentage") == Some(&json!(0));
            let speed = speed.or_else(|| was_off.then_some(33));
            if let Some(speed) = speed {
                says.insert("percentage".to_owned(), json!(speed));
            }
            says.insert("preset_mode".to_owned(), json!(programme));
        })
    }

    fn play(&self, wanted: MediaPlayer) -> Result<(), ControlError> {
        let id = self.id.get().map_or("", String::as_str);
        let before = self.home.states().get(id);
        let is = before.as_ref().map_or("", |state| &*state.state);
        let does = match wanted {
            MediaPlayer::On | MediaPlayer::Play | MediaPlayer::Next | MediaPlayer::Previous => {
                "playing"
            }
            MediaPlayer::Pause => "paused",
            MediaPlayer::Stop => "idle",
            MediaPlayer::Off => "off",
            _ => is,
        };
        self.report(does, |says| {
            let title = says.get("media_title").cloned().unwrap_or_default();
            let now = TRACKS.iter().position(|(track, _)| title == *track);
            let to = |by| TRACKS[(now.unwrap_or_default() + by) % TRACKS.len()];
            let new = match wanted {
                MediaPlayer::Next => {
                    let (title, artist) = to(1);
                    vec![
                        ("media_title", json!(title)),
                        ("media_artist", json!(artist)),
                    ]
                }
                MediaPlayer::Previous => {
                    let (title, artist) = to(TRACKS.len() - 1);
                    vec![
                        ("media_title", json!(title)),
                        ("media_artist", json!(artist)),
                    ]
                }
                MediaPlayer::Volume(level) => vec![("volume_level", json!(level))],
                MediaPlayer::Mute(is_silent) => vec![("is_volume_muted", json!(is_silent))],
                MediaPlayer::Source(source) => vec![("source", json!(source))],
                _ => Vec::new(),
            };
            for (name, value) in new {
                says.insert(name.to_owned(), value);
            }
        })
    }

    fn turn(&self, slats: u8) -> Result<(), ControlError> {
        let id = self.id.get().map_or("", String::as_str);
        let state = self.home.states().get(id).map(|state| state.state);
        self.report(&state.unwrap_or_default(), |says| {
            says.insert("current_tilt_position".to_owned(), json!(slats));
        })
    }
}

impl Control for Obedient {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            if self.0.id.get().is_some_and(|id| id == STUBBORN) {
                return Ok(());
            }
            match command {
                Command::Activate(_) => self.0.report("2026-12-24T18:00:00+00:00", |_| {}),
                Command::TurnOn(wanted) => self.0.shine(wanted),
                Command::TurnOff(_) => self.0.report("off", |_| {}),
                Command::Cover(wanted) => self.0.clone().cover(wanted),
                Command::Climate(wanted) => self.0.climate(wanted),
                Command::Fan(wanted) => self.0.blow(wanted),
                Command::MediaPlayer(wanted) => self.0.play(wanted),
                Command::Alarm(alarm, code) => self.0.clone().alarm(alarm, code.as_ref()),
                Command::Lock(wanted, code) => self.0.clone().lock(wanted, code.as_ref()),
                _ => Err(ControlError::NotSupported),
            }
        })
    }
}

/// Add a device. Returns its id.
fn add(home: &Home, domain: &str, name: &str) -> Result<String, Box<dyn Error>> {
    let known = Arc::new(Known {
        home: home.clone(),
        id: OnceLock::new(),
        wishes: AtomicU32::new(0),
    });
    let one_box = ONE_BOX.contains(&name).then(|| DeviceInfo {
        identifiers: vec![("example".to_owned(), "box in the hall".to_owned())],
        ..DeviceInfo::default()
    });
    let entity = NewEntity {
        platform: "example".to_owned(),
        unique_id: format!("{domain} {name}"),
        domain: domain.to_owned(),
        name: name.to_owned(),
        device: one_box,
    };
    let id = home.add_entity(entity, Some(Arc::new(Obedient(known.clone()))))?;
    let _ = known.id.set(id.clone());
    Ok(id)
}

/// Have the device `id` in the room called `room`. It is there already when the
/// folder is not new.
fn place(home: &Home, id: &str, room: &str) -> Result<(), Box<dyn Error>> {
    let known = home.areas().list().into_iter();
    let known = known.into_iter().find(|area| area.name == room);
    let area = known.map_or_else(|| home.areas().create(room), Ok)?;
    home.entities().set_area(id, Some(&area.id))?;
    Ok(())
}

fn furnish(home: &Home) -> Result<(), Box<dyn Error>> {
    let (domain, name, state, attributes) = EVERYWHERE;
    let id = add(home, domain, name)?;
    home.report(&id, state, serde_json::from_str(attributes)?)?;
    for (room, devices) in ROOMS {
        for (domain, name, state, attributes) in devices {
            let id = add(home, domain, name)?;
            place(home, &id, room)?;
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
        "room" => place(home, which, rest)?,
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
