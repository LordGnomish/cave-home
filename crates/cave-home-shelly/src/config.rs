// SPDX-License-Identifier: Apache-2.0
//! The settings of the adapter.

use crate::{Address, Language};
use std::fmt;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

/// The settings of the adapter.
///
/// [`ShellyConfig::default`] listens to nobody and knows no device;
/// [`ShellyConfig::at_home`] is what a hub in a house wants.
#[derive(Debug, Clone, Default)]
pub struct ShellyConfig {
    /// The devices the hub is told about. One that is named twice counts once.
    pub devices: Vec<ShellyDevice>,
    /// The language of the names an entity gets behind that of its device.
    pub language: Language,
    pub pace: Pace,
    /// Where battery sensors of the second generation and later find the hub.
    /// Without it, they are in the home only while somebody keeps them awake.
    pub visitors: Option<SocketAddr>,
    /// Where devices of the first generation tell of changes. Without it, they
    /// are asked again and again.
    pub changes: Option<Changes>,
    /// The file in which the last words of the devices that sleep are kept, so
    /// that they are in the home at once after a restart.
    pub memory: Option<PathBuf>,
}

impl ShellyConfig {
    /// `devices` with everything that a hub in a house listens to: battery
    /// sensors at `ws://<hub>:8126/`, devices of the first generation at the
    /// address that all of them use.
    #[must_use]
    pub fn at_home(devices: Vec<ShellyDevice>) -> Self {
        Self {
            devices,
            visitors: Some((Ipv4Addr::UNSPECIFIED, VISITORS).into()),
            changes: Some(Changes::default()),
            ..Self::default()
        }
    }
}

/// Where a battery sensor finds the hub, unless it is told another place. Home
/// Assistant takes such devices at its own address, 8123.
const VISITORS: u16 = 8126;

/// Where a device of the first generation sends its messages (`CoIoT`), and
/// where it is asked for one.
pub const COIOT_PORT: u16 = 5683;

/// Where the hub hears of changes from devices of the first generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changes {
    /// The address of the hub for messages that are for it alone.
    pub listen: SocketAddr,
    /// The networks of the house in which the hub listens to messages that are
    /// for everybody, each by the address the hub has there. With none, the
    /// operating system chooses one.
    pub networks: Vec<Ipv4Addr>,
}

impl Default for Changes {
    fn default() -> Self {
        Self {
            listen: (Ipv4Addr::UNSPECIFIED, COIOT_PORT).into(),
            networks: Vec::new(),
        }
    }
}

/// A device the hub is told about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellyDevice {
    pub address: Address,
    /// Of the device, if it has one. It is not that of a Shelly account.
    pub password: Option<Password>,
    /// The device that has to be there, by the twelve digits and letters in its
    /// name (`shellyplus1-00005e005301`). With another one at this address the
    /// hub has nothing to do. Without it, whoever is there is welcome.
    pub mac: Option<String>,
    /// Where a device of the first generation is asked for its state. It is
    /// always the same but for one that is reached through another machine.
    pub coiot_port: u16,
}

impl From<Address> for ShellyDevice {
    fn from(address: Address) -> Self {
        Self {
            address,
            password: None,
            mac: None,
            coiot_port: COIOT_PORT,
        }
    }
}

/// How to sign in to a device. The name is nearly always `admin`; only devices
/// of the first generation can have another one.
#[derive(Clone, PartialEq, Eq)]
pub struct Password {
    pub user: String,
    pub secret: String,
}

impl Password {
    /// `secret`, with the name every device starts with.
    #[must_use]
    pub fn new(secret: impl Into<String>) -> Self {
        Self {
            user: "admin".to_owned(),
            secret: secret.into(),
        }
    }
}

/// Without the secret: it is not for the log.
impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Password")
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

/// How long the adapter waits for what.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    /// For an answer (`DEVICE_IO_TIMEOUT` of aioshelly).
    pub answer: Duration,
    /// From one look at a device that tells of changes by itself to the next.
    /// It shows that the device is there, and what it does not tell.
    pub look: Duration,
    /// The same for a device that does not tell of changes by itself.
    pub ask: Duration,
    /// The same for a blind that moves.
    pub moving: Duration,
    /// Until the settings of a device are read again after somebody has
    /// changed them: there may be more of it.
    pub settle: Duration,
    /// Before the second try. Each pause is twice as long as the one before.
    pub first_pause: Duration,
    /// No pause is longer.
    pub longest_pause: Duration,
    /// Before a password that was wrong is tried again. A device that has
    /// heard too many of them listens to nobody for a while.
    pub wrong_password: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            answer: Duration::from_secs(15),
            look: Duration::from_secs(30),
            ask: Duration::from_secs(5),
            moving: Duration::from_secs(1),
            settle: Duration::from_secs(2),
            first_pause: Duration::from_secs(1),
            longest_pause: Duration::from_secs(60),
            wrong_password: Duration::from_secs(300),
        }
    }
}

impl Pace {
    pub(crate) fn next_pause(&self, pause: Duration) -> Duration {
        (pause * 2).min(self.longest_pause)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pause_is_twice_as_long_as_the_one_before_and_never_too_long() {
        let pace = Pace::default();
        let mut pause = pace.first_pause;
        let mut pauses = Vec::new();
        for _ in 0..8 {
            pauses.push(pause.as_secs());
            pause = pace.next_pause(pause);
        }
        assert_eq!(pauses, [1, 2, 4, 8, 16, 32, 60, 60]);
    }

    #[test]
    fn a_hub_in_a_house_listens_to_everybody() -> Result<(), crate::NoAddress> {
        let device = ShellyDevice::from("192.0.2.20".parse::<Address>()?);
        let config = ShellyConfig::at_home(vec![device.clone()]);
        assert_eq!(config.devices, [device]);
        let visitors = config.visitors.map(|address| address.to_string());
        assert_eq!(visitors.as_deref(), Some("0.0.0.0:8126"));
        let changes = config.changes.map(|changes| changes.listen.to_string());
        assert_eq!(changes.as_deref(), Some("0.0.0.0:5683"));
        Ok(())
    }

    #[test]
    fn a_password_is_not_written_down() {
        let shown = format!("{:?}", Password::new("open sesame"));
        assert_eq!(shown, r#"Password { user: "admin", .. }"#);
    }
}
