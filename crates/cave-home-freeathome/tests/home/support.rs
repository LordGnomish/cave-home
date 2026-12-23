// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a data folder, a home with an access point, and a
//! limit on every wait.

use crate::point::{AccessPoint, PASSWORD, USER};
use cave_home_freeathome::{Credentials, FreeAtHome, FreeAtHomeConfig, FreeAtHomeStatus, Pace};
use cave_home_hub::{Home, HomeConfig, ListenerHandle};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects one to be quick unless it
/// says so.
pub const WAIT: Duration = Duration::from_secs(60);

/// Take `step`, or fail the test when it is not done within [`WAIT`].
pub async fn within<F: Future>(step: F) -> Result<F::Output, TestError> {
    tokio::time::timeout(WAIT, step)
        .await
        .map_err(|_| format!("not within {} seconds", WAIT.as_secs()).into())
}

/// Tells the folders of one test process apart.
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A new, empty folder, removed when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> std::io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-freeathome-test-{}-{number}", std::process::id());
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

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The pace of the tests: short pauses, and long limits where nothing is to
/// happen by itself.
pub fn quick() -> Pace {
    Pace {
        first_pause: Duration::from_millis(20),
        longest_pause: Duration::from_millis(200),
        look_soon: Duration::from_millis(20),
        look_gap: Duration::from_millis(50),
        patience: Duration::from_millis(300),
        ..Pace::default()
    }
}

/// The settings for `point` and the folder `folder`.
pub fn config(point: &AccessPoint, folder: &Path, pace: Pace) -> FreeAtHomeConfig {
    let credentials = Credentials::new(USER, PASSWORD);
    let config = FreeAtHomeConfig::new(point.address.to_string(), credentials, folder);
    FreeAtHomeConfig { pace, ..config }
}

/// A home that is connected with an access point.
pub struct House {
    pub point: AccessPoint,
    pub home: Home,
    pub free_at_home: FreeAtHome,
    pub folder: Scratch,
}

impl House {
    /// Everything there, and known to the home.
    pub async fn start() -> Result<Self, TestError> {
        Self::with(AccessPoint::start().await?, quick()).await
    }

    pub async fn with(point: AccessPoint, pace: Pace) -> Result<Self, TestError> {
        let folder = Scratch::new()?;
        Self::again(point, folder, pace).await
    }

    /// The hub starts in a folder that was there before.
    pub async fn again(point: AccessPoint, folder: Scratch, pace: Pace) -> Result<Self, TestError> {
        let home = Home::start(HomeConfig {
            data_dir: folder.path().to_owned(),
        })?;
        let free_at_home = FreeAtHome::start(&config(&point, folder.path(), pace), &home)?;
        let house = Self {
            point,
            home,
            free_at_home,
            folder,
        };
        house.until_it_is(FreeAtHomeStatus::Connected).await?;
        house
            .until("the things are there", || {
                house.free_at_home.status() != FreeAtHomeStatus::Connected
                    || !house.home.entities().list().is_empty()
            })
            .await?;
        Ok(house)
    }

    pub async fn stop(self) -> TestResult {
        within(self.free_at_home.stop()).await?;
        within(self.home.stop()).await??;
        Ok(())
    }

    /// Wait until `is_so`.
    pub async fn until(&self, what: &str, is_so: impl Fn() -> bool) -> TestResult {
        let waiting = async {
            while !is_so() {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        };
        within(waiting).await.map_err(|error| {
            let states: Vec<String> = self
                .home
                .states()
                .all(None)
                .into_iter()
                .map(|state| format!("{}={}", state.entity_id, state.state))
                .collect();
            format!("{what}: {error}; {}", states.join(" ")).into()
        })
    }

    pub async fn until_it_is(&self, status: FreeAtHomeStatus) -> TestResult {
        let what = format!("free@home is {status:?}");
        self.until(&what, || self.free_at_home.status() == status)
            .await
    }

    /// Wait until the entity `id` is in `state`.
    pub async fn until_state(&self, id: &str, state: &str) -> TestResult {
        self.until(&format!("{id} is {state}"), || self.state(id) == state)
            .await
    }

    /// Wait until the attribute `name` of `id` has this value.
    pub async fn until_has(&self, id: &str, name: &str, value: &Value) -> TestResult {
        let what = format!("{id} has {name} {value}");
        self.until(&what, || self.attribute(id, name) == *value)
            .await
    }

    /// Wait until everything that was said before is in the home: a lamp that
    /// no test looks at says something as well.
    pub async fn until_heard(&self) -> TestResult {
        let id = "switch.garden_pump";
        let other = if self.state(id) == "on" { "0" } else { "1" };
        self.point.says("Garden pump", 256, other)?;
        let state = if other == "1" { "on" } else { "off" };
        self.until_state(id, state).await
    }

    /// The state of `id`, nothing if there is no such entity.
    pub fn state(&self, id: &str) -> String {
        let state = self.home.states().get(id);
        state.map(|state| state.state).unwrap_or_default()
    }

    pub fn attribute(&self, id: &str, name: &str) -> Value {
        let state = self.home.states().get(id);
        state
            .and_then(|state| state.attributes.get(name).cloned())
            .unwrap_or_default()
    }

    /// The attributes of `id` called `names`.
    pub fn attributes(&self, id: &str, names: &[&str]) -> Value {
        let named = names.iter();
        named
            .map(|name| ((*name).to_owned(), self.attribute(id, name)))
            .collect::<serde_json::Map<_, _>>()
            .into()
    }

    /// The name of the room `id` is in, nothing if it is in none.
    pub fn room(&self, id: &str) -> String {
        let area = self.home.entities().area_of(id);
        area.map(|area| area.name).unwrap_or_default()
    }

    /// Call `domain.service` for `id`, with what else there is in `data`.
    pub async fn call(&self, service: &str, id: &str, mut data: Value) -> TestResult {
        let (domain, service) = service.split_once('.').ok_or("no service")?;
        if data.is_null() {
            data = json!({});
        }
        data["entity_id"] = json!(id);
        let services = self.home.services();
        within(services.call(domain, service, Some(data), None, false)).await??;
        Ok(())
    }

    /// The same, for a call that has to fail. Returns why it does.
    pub async fn refused(&self, service: &str, id: &str, data: Value) -> Result<String, TestError> {
        match self.call(service, id, data).await {
            Ok(()) => Err(format!("{service} for {id} was taken").into()),
            Err(error) => Ok(error.to_string()),
        }
    }
}

/// The states an entity goes through, from now on.
pub struct Changes {
    seen: Arc<Mutex<Vec<String>>>,
    _listening: ListenerHandle,
}

impl Changes {
    pub fn of(home: &Home, id: &str) -> Self {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (write, id) = (seen.clone(), id.to_owned());
        let listening = home.bus().async_listen_dyn(
            "state_changed",
            Arc::new(move |event| {
                if event.data["entity_id"] == json!(id) {
                    let state = event.data["new_state"]["state"].as_str();
                    write.lock().push(state.unwrap_or("removed").to_owned());
                }
            }),
        );
        Self {
            seen,
            _listening: listening,
        }
    }

    pub fn so_far(&self) -> Vec<String> {
        self.seen.lock().clone()
    }
}
