// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a home with a clock of the test, and its lists.

use cave_home_household::home::{ListConfig, Lists, ListsConfig};
use cave_home_hub::{Home, HomeConfig, TestClock};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use time::macros::datetime;

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Tells the folders of one test process apart.
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A new, empty folder, removed when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> std::io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-lists-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The file of `todo.shopping`.
    pub fn file(&self) -> PathBuf {
        self.0.join("lists/shopping.json")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn list(id: &str, name: &str) -> ListConfig {
    ListConfig {
        id: id.to_owned(),
        name: name.to_owned(),
    }
}

/// A home with `todo.shopping`, on 5 January 2027 at nine in Istanbul.
pub struct Rig {
    pub home: Home,
    pub lists: Lists,
    pub hands: TestClock,
    /// The last one: the home is gone when its folder goes.
    pub scratch: Scratch,
}

impl Rig {
    pub async fn new() -> Result<Self, TestError> {
        Self::with(Scratch::new()?, vec![list("shopping", "Shopping")]).await
    }

    pub async fn with(scratch: Scratch, lists: Vec<ListConfig>) -> Result<Self, TestError> {
        Self::in_zone("Europe/Istanbul", scratch, lists).await
    }

    pub async fn in_zone(
        zone: &str,
        scratch: Scratch,
        lists: Vec<ListConfig>,
    ) -> Result<Self, TestError> {
        let (home, hands) = home_by(zone, &scratch)?;
        let lists = Lists::start(ListsConfig { lists }, home.clone()).await?;
        Ok(Self {
            home,
            lists,
            hands,
            scratch,
        })
    }

    /// Call the service `todo.<name>` for `todo.shopping`.
    pub async fn call(&self, name: &str, data: Value) -> Result<(), String> {
        self.call_for("todo.shopping", name, data).await
    }

    pub async fn call_for(&self, id: &str, name: &str, mut data: Value) -> Result<(), String> {
        data["entity_id"] = json!(id);
        let services = self.home.services();
        let done = services.call("todo", name, Some(data), None, false).await;
        done.map(drop).map_err(|error| error.to_string())
    }

    /// What `todo.get_items` answers for `todo.shopping`.
    pub async fn items_with(&self, mut data: Value) -> Result<Vec<Value>, String> {
        data["entity_id"] = json!("todo.shopping");
        let services = self.home.services();
        let answer = services.call("todo", "get_items", Some(data), None, true);
        let answer = answer.await.map_err(|error| error.to_string())?;
        let answer = answer.ok_or("no answer")?;
        let items = answer["todo.shopping"]["items"].as_array();
        items.cloned().ok_or_else(|| format!("no items: {answer}"))
    }

    pub async fn items(&self) -> Result<Vec<Value>, String> {
        self.items_with(json!({})).await
    }

    /// The name and the status of each entry.
    pub async fn names(&self) -> Result<Vec<(String, bool)>, String> {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let items = self.items().await?;
        let names = items.iter();
        Ok(names
            .map(|item| (text(&item["summary"]), item["status"] == "completed"))
            .collect())
    }

    pub fn state(&self, id: &str) -> Option<String> {
        self.home.states().get(id).map(|state| state.state)
    }

    /// Stop, and give back the folder.
    pub async fn stop(self) -> Result<Scratch, TestError> {
        self.lists.stop().await;
        self.home.stop().await?;
        Ok(self.scratch)
    }
}

pub fn home_in(zone: &str, scratch: &Scratch) -> Result<Home, TestError> {
    home_by(zone, scratch).map(|(home, _)| home)
}

fn home_by(zone: &str, scratch: &Scratch) -> Result<(Home, TestClock), TestError> {
    let config = HomeConfig {
        data_dir: scratch.path().to_owned(),
    };
    let hands = TestClock::at(datetime!(2027-01-05 6:00 UTC));
    let clock = hands.clock().in_zone(zone)?;
    Ok((Home::prepare(config)?.with_clock(clock).start(), hands))
}
