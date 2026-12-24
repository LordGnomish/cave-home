// SPDX-License-Identifier: Apache-2.0
//! The house of the tests with a home in it.

use crate::console::{
    ACCESS, Console, Identity, KEY, NAME, NETWORK, PASSWORD, PROTECT, TOKEN, Things,
};

use crate::support::{Scratch, TestError, TestResult, until_it_is, within};
use cave_home_hub::Home;
use cave_home_unifi::home::{AccessSettings, Device, NetworkSettings, Unifi, UnifiConfig};
use cave_home_unifi::{Credentials, Fingerprint};

pub use cave_home_unifi::testing::house::{
    EDDA, JONAS, MIRA, TELEVISION, VISITOR, doorbell, phone, picture, things, yard,
};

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
