// SPDX-License-Identifier: Apache-2.0
//! The house of the tests: Mira and Jonas with their phones, Edda with a
//! tablet, a television, cameras at the front door and in the yard, and two
//! doors.

use crate::console::{ACCESS, Console, KEY, NAME, NETWORK, PASSWORD, PROTECT, TOKEN, Things};
use crate::console::{Identity, seconds_ago};
use crate::support::{Scratch, TestError, TestResult, until_it_is, within};
use cave_home_hub::Home;
use cave_home_unifi::home::{AccessSettings, Device, NetworkSettings, Unifi, UnifiConfig};
use cave_home_unifi::{Credentials, Fingerprint};
use serde_json::{Value, json};

pub const MIRA: &str = "00:00:5e:00:53:01";
pub const JONAS: &str = "00:00:5e:00:53:02";
pub const EDDA: &str = "00:00:5e:00:53:03";
pub const TELEVISION: &str = "00:00:5e:00:53:04";
pub const VISITOR: &str = "00:00:5e:00:53:05";

/// Whom the settings of the house name: a television and a visitor are there
/// as well, and nobody has asked them.
pub const FAMILY: [(&str, &str); 3] = [
    ("Mira's phone", MIRA),
    ("Jonas's phone", JONAS),
    ("Edda's tablet", EDDA),
];

/// Devices as the settings name them. One without an address is left out.
pub fn named(devices: &[(&str, &str)]) -> Vec<Device> {
    let devices = devices.iter();
    devices
        .filter_map(|(name, address)| {
            Some(Device {
                name: (*name).to_owned(),
                address: address.parse().ok()?,
            })
        })
        .collect()
}

/// A phone that was active a moment ago.
pub fn phone(address: &str, name: &str) -> Value {
    json!({
        "mac": address, "name": name, "hostname": name.to_lowercase().replace([' ', '\''], "-"),
        "ip": "192.0.2.51", "is_wired": false, "is_guest": false, "essid": "Kestrel",
        "ap_mac": "00:00:5e:00:53:f0", "last_seen": seconds_ago(1), "oui": "Example Phones",
        "authorized": true, "vlan": 0,
    })
}

/// A picture of nothing much: the first bytes of a JPEG and some more.
pub fn picture() -> Vec<u8> {
    [&[0xff, 0xd8, 0xff, 0xe0][..], &[7; 2000]].concat()
}

/// The doorbell, as the pages of the console know it.
pub fn doorbell() -> Value {
    json!({
        "id": "cam-door", "modelKey": "camera", "mac": "00005E005311", "name": "Front door",
        "type": "UVC Example Doorbell", "marketName": "Example Doorbell", "state": "CONNECTED",
        "firmwareVersion": "4.1.2", "isAdopted": true, "isAdoptedByOther": false,
        "isVideoReady": true, "isRecording": true, "isMotionDetected": false, "useGlobal": false,
        "micVolume": 80, "privacyZones": [],
        "recordingSettings": {"mode": "always", "enableMotionDetection": true},
        "smartDetectSettings": {"objectTypes": ["person", "vehicle"]},
        "featureFlags": {
            "isDoorbell": true, "hasPrivacyMask": true,
            "smartDetectTypes": ["person", "vehicle", "animal", "package"],
        },
    })
}

/// The camera in the yard, which recognises nothing.
pub fn yard() -> Value {
    let mut camera = doorbell();
    for (name, value) in [
        ("id", json!("cam-yard")),
        ("mac", json!("00005E005312")),
        ("name", json!("Yard")),
        ("type", json!("UVC Example")),
        ("isRecording", json!(false)),
        ("featureFlags", json!({"smartDetectTypes": []})),
    ] {
        camera[name] = value;
    }
    camera
}

fn door(id: &str, name: &str, position: &Value) -> Value {
    json!({
        "id": id, "name": name, "full_name": format!("House - Ground floor - {name}"),
        "floor_id": "floor-1", "type": "door", "is_bind_hub": true,
        "door_lock_relay_status": "lock", "door_position_status": position,
    })
}

pub fn things() -> Things {
    let family = [
        phone(MIRA, "Mira's phone"),
        phone(JONAS, "Jonas's phone"),
        phone(EDDA, "Edda's tablet"),
    ];
    let mut television = phone(TELEVISION, "Television");
    television["is_wired"] = json!(true);
    let mut visitor = phone(VISITOR, "Somebody's phone");
    visitor["is_guest"] = json!(true);
    let mut everybody = family.to_vec();
    everybody.extend([television, visitor]);
    Things {
        active: everybody.clone(),
        known: everybody,
        wifi: vec![
            json!({"_id": "wifi-1", "name": "Kestrel", "enabled": true, "x_passphrase": "a-secret"}),
            json!({"_id": "wifi-2", "name": "Kestrel guests", "enabled": true, "is_guest": true}),
        ],
        nvr: json!({"id": "nvr-1", "name": "Cellar", "mac": "00005E005310"}),
        cameras: vec![doorbell(), yard()],
        doors: vec![
            door("door-1", "Street door", &json!("close")),
            door("door-2", "Cellar door", &Value::Null),
        ],
        readers: vec![json!({"id": "00005e005321", "location_id": "door-1", "name": "Reader"})],
        picture: picture(),
    }
}

/// The house with a running console, home and adapter.
pub struct House {
    pub home: Home,
    pub console: Console,
    pub unifi: Unifi,
    pub scratch: Scratch,
}

impl House {
    /// With the name and the password of an account.
    pub async fn start() -> Result<Self, TestError> {
        Self::with(things(), |_| {}).await
    }

    /// With other things in it, or other settings.
    pub async fn with(
        things: Things,
        change: impl FnOnce(&mut UnifiConfig) + Send,
    ) -> Result<Self, TestError> {
        let scratch = Scratch::new()?;
        let console = Console::start(things).await?;
        let home = scratch.home()?;
        let mut config = config(&scratch, &console);
        change(&mut config);
        let unifi = Unifi::start(config, &home)?;
        Ok(Self {
            home,
            console,
            unifi,
            scratch,
        })
    }

    /// Wait until all three applications are there.
    pub async fn is_ready(&self) -> TestResult {
        for path in [NETWORK, PROTECT, ACCESS] {
            self.console.mind.is_heard(path).await?;
        }
        for (id, state) in [
            ("device_tracker.mira_s_phone", "home"),
            ("camera.front_door", "recording"),
            ("lock.street_door", "locked"),
        ] {
            until_it_is(&self.home, id, state).await?;
        }
        Ok(())
    }

    pub async fn stop(self) -> TestResult {
        within("the stop of the adapter", self.unifi.stop()).await?;
        within("the stop of the home", self.home.stop()).await??;
        self.console.stop().await?;
        Ok(())
    }
}

/// The settings for the console: everything it has.
pub fn config(scratch: &Scratch, console: &Console) -> UnifiConfig {
    let mut access = AccessSettings::new(TOKEN);
    // One port for everything. A console has two.
    access.port = console.address.port();
    let mut config = UnifiConfig::new(
        scratch.path(),
        console.address.to_string(),
        Credentials::password(NAME, PASSWORD),
    );
    config.network = Some(NetworkSettings {
        follow: named(&FAMILY),
        pausable: named(&FAMILY[2..]),
        ..NetworkSettings::default()
    });
    config.access = Some(access);
    config
}

/// With an API key instead of an account.
pub fn with_key(config: &mut UnifiConfig) {
    config.sign_in = Credentials::api_key(KEY);
}

pub fn fingerprint(identity: &Identity) -> Fingerprint {
    Fingerprint::of(&identity.certificate)
}
