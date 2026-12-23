// SPDX-License-Identifier: Apache-2.0
//! What several tests need.

use crate::TestResult;
use crate::device::{DIGITS, Device, Memory};
use cave_home_hub::{Home, HomeConfig};
use cave_home_matter::discovery::Network;
use cave_home_matter::home::{Language, Matter, MatterConfig};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// A folder of its own for a test, which goes with it.
pub struct Folder(PathBuf);

impl Folder {
    pub fn new() -> TestResult<Self> {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-matter-home-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // Left over from an earlier process with the same number, if at all.
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// How long a test waits for something that has to happen. It is long, because
/// all tests run at the same time on a computer that may have little to spare.
const PATIENCE: Duration = Duration::from_secs(30);

/// A home with its Matter devices, in a network that the test makes.
pub struct House {
    pub home: Home,
    pub matter: Matter,
    pub network: Network,
    folder: Folder,
}

impl House {
    pub async fn new() -> TestResult<Self> {
        Self::in_folder(Folder::new()?, Network::by_hand(), Language::English).await
    }

    pub async fn speaking(language: Language) -> TestResult<Self> {
        Self::in_folder(Folder::new()?, Network::by_hand(), language).await
    }

    async fn in_folder(folder: Folder, network: Network, language: Language) -> TestResult<Self> {
        let home = Home::start(HomeConfig {
            data_dir: folder.path().to_owned(),
        })?;
        let config = MatterConfig {
            language,
            network: Some(network.clone()),
            listen: Some("127.0.0.1:0".parse()?),
            patience: Duration::from_secs(2),
            ..MatterConfig::new(folder.path())
        };
        let matter = Matter::start(config, home.clone()).await?;
        Ok(Self {
            home,
            matter,
            network,
            folder,
        })
    }

    /// A house with one device, which is in the home already.
    pub async fn with(memory: Memory) -> TestResult<(Self, Device)> {
        let house = Self::new().await?;
        let device = Device::start(memory, &house.network).await?;
        house.matter.add(DIGITS).await?;
        Ok((house, device))
    }

    /// The hub starts again in the folder it had before.
    pub async fn again(folder: Folder, network: Network) -> TestResult<Self> {
        Self::in_folder(folder, network, Language::English).await
    }

    /// Stop the hub, and start it again. The network goes on.
    pub async fn restart(self) -> TestResult<Self> {
        let (folder, network) = self.stop().await?;
        Self::again(folder, network).await
    }

    pub async fn stop(self) -> TestResult<(Folder, Network)> {
        self.matter.stop().await;
        self.home.stop().await?;
        Ok((self.folder, self.network))
    }

    pub fn state(&self, entity_id: &str) -> Option<String> {
        self.home.states().get(entity_id).map(|state| state.state)
    }

    /// An attribute of an entity, `null` if it has none of this name.
    pub fn attribute(&self, entity_id: &str, name: &str) -> serde_json::Value {
        let state = self.home.states().get(entity_id);
        let value = state.and_then(|state| state.attributes.get(name).cloned());
        value.unwrap_or_default()
    }

    /// The ids of everything in the home.
    pub fn entities(&self) -> Vec<String> {
        let all = self.home.states().all(None);
        all.into_iter().map(|state| state.entity_id).collect()
    }

    /// Wait until `entity_id` is in `state`.
    pub async fn is(&self, entity_id: &str, state: &str) -> TestResult {
        self.until(|house| house.home.states().is_state(entity_id, state))
            .await
            .map_err(|_| {
                let now = self.home.states().get(entity_id);
                format!("`{entity_id}` is not `{state}` but {now:?}").into()
            })
    }

    /// Wait until `is_so`.
    pub async fn until(&self, is_so: impl Fn(&Self) -> bool + Sync) -> TestResult {
        until(|| is_so(self)).await
    }

    pub async fn call(&self, service: &str, data: serde_json::Value) -> TestResult {
        let (domain, service) = service.split_once('.').ok_or("no service")?;
        let services = self.home.services();
        let called = services.call(domain, service, Some(data), None, false);
        called.await.map(|_| ()).map_err(Into::into)
    }
}

/// Wait until `is_so`.
pub async fn until(is_so: impl Fn() -> bool) -> TestResult {
    let end = Instant::now() + PATIENCE;
    while !is_so() {
        if Instant::now() > end {
            return Err("it has not happened".into());
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    Ok(())
}
