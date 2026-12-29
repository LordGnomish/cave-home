// SPDX-License-Identifier: Apache-2.0
//! What all of these tests need.

use cave_home_configuration::{Configuration, Findings};
use cave_home_groups::{Config, Groups, platform, sections};
use cave_home_hub::{
    Attributes, BoxFuture, Command, Control, ControlError, Home, HomeConfig, ListenerHandle,
    NewEntity,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// A folder of its own for each test, removed when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> std::io::Result<Self> {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-groups-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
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

/// What is in the file `text`, or everything that is wrong with it.
pub fn read(text: &str) -> Result<Config, Vec<String>> {
    let error = |error: std::io::Error| vec![error.to_string()];
    let folder = Scratch::new().map_err(error)?;
    std::fs::write(folder.path().join("configuration.yaml"), text).map_err(error)?;
    let file = Configuration::read(folder.path());
    let told = |problems: Vec<cave_home_configuration::Problem>| -> Vec<String> {
        problems.iter().map(ToString::to_string).collect()
    };
    let file = file.map_err(told)?.unwrap_or_default();
    let (mut config, found) = (Config::default(), Findings::default());
    for section in &file.sections {
        let node = section
            .content
            .as_ref()
            .map_err(|error| told(error.clone()))?;
        if section.name == "group" {
            config.read_groups(&[node], &found);
        }
        for item in node
            .items()
            .iter()
            .filter(|item| platform(item) == Some("group"))
        {
            if section.name == "notify" {
                config.read_messages(item, &found);
            } else if sections().contains(&section.name.as_str()) {
                config.read_platform(&section.name, item, &found);
            }
        }
    }
    config.finish(&Config::default(), &found);
    let (problems, _) = found.finish();
    if problems.is_empty() {
        Ok(config)
    } else {
        Err(told(problems))
    }
}

/// What the devices have been asked for, in this order.
#[derive(Clone, Default)]
pub struct Diary(Arc<Mutex<Vec<(String, Command)>>>);

impl Diary {
    pub fn take(&self) -> Vec<(String, Command)> {
        let mut asked = {
            let mut own = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *own)
        };
        asked.sort_by(|one, other| one.0.cmp(&other.0));
        asked
    }
}

struct Device(String, Diary);

impl Control for Device {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let mut asked = self.1.0.lock().unwrap_or_else(PoisonError::into_inner);
        asked.push((self.0.clone(), command));
        drop(asked);
        Box::pin(std::future::ready(Ok(())))
    }
}

/// The calls of services in a home (`call_service`), one after the other.
pub struct Heard {
    calls: Arc<Mutex<Vec<Value>>>,
    _listening: ListenerHandle,
}

impl Heard {
    fn of(home: &Home) -> Self {
        let calls: Arc<Mutex<Vec<Value>>> = Arc::default();
        let heard = calls.clone();
        let listener = home.bus().async_listen_dyn(
            "call_service",
            Arc::new(move |event| {
                let mut heard = heard.lock().unwrap_or_else(PoisonError::into_inner);
                heard.push(event.data.clone());
            }),
        );
        Self {
            calls,
            _listening: listener,
        }
    }

    /// What has been heard since the last look.
    pub fn take(&self) -> Vec<Value> {
        std::mem::take(&mut *self.calls.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// A home with groups and with devices that note what they are asked for.
pub struct Lived {
    pub home: Home,
    pub groups: Groups,
    pub diary: Diary,
    pub heard: Heard,
    scratch: Scratch,
}

impl Lived {
    /// A home with these `members`, each with its state and its attributes, and
    /// the groups in `text`.
    pub fn new(text: &str, members: &Value) -> Result<Self, TestError> {
        Self::with(text, members, Scratch::new()?)
    }

    fn with(text: &str, members: &Value, scratch: Scratch) -> Result<Self, TestError> {
        let data_dir = scratch.path().to_owned();
        let home = Home::start(HomeConfig { data_dir })?;
        let diary = Diary::default();
        for (id, state) in members.as_object().ok_or("no members")? {
            becomes(&home, &diary, id, state)?;
        }
        let config = read(text).map_err(|problems| problems.join("\n"))?;
        let groups = Groups::start(config, &home)?;
        Ok(Self {
            heard: Heard::of(&home),
            home,
            groups,
            diary,
            scratch,
        })
    }

    pub async fn restart(self, text: &str, members: &Value) -> Result<Self, TestError> {
        self.groups.stop();
        self.home.stop().await?;
        Self::with(text, members, self.scratch)
    }

    pub async fn stop(self) -> TestResult {
        self.groups.stop();
        Ok(self.home.stop().await?)
    }

    /// The member `id` says this from now on.
    pub fn becomes(&self, id: &str, state: &str, attributes: &Value) -> TestResult {
        let state = json!({"state": state, "attributes": attributes});
        becomes(&self.home, &self.diary, id, &state)
    }

    pub async fn call(&self, service: &str, data: Value) -> Result<(), String> {
        let (domain, name) = service.split_once('.').ok_or("no service")?;
        let services = self.home.services();
        let called = services.call(domain, name, Some(data), None, false).await;
        called.map(drop).map_err(|error| error.to_string())
    }

    pub fn state(&self, id: &str) -> Option<String> {
        self.home.states().get(id).map(|state| state.state)
    }

    pub fn attribute(&self, id: &str, name: &str) -> Value {
        let state = self.home.states().get(id);
        let value = state.and_then(|state| state.attributes.get(name).cloned());
        value.unwrap_or_default()
    }
}

/// Have `id` in `home` with this `state`, as its adapter reports it.
fn becomes(home: &Home, diary: &Diary, id: &str, state: &Value) -> TestResult {
    let (domain, name) = id.split_once('.').ok_or("no id")?;
    if home
        .states()
        .get(id)
        .is_none_or(|state| state.attributes.contains_key("restored"))
    {
        let entity = NewEntity {
            platform: "test".to_owned(),
            unique_id: name.to_owned(),
            domain: domain.to_owned(),
            name: name.to_owned(),
            device: None,
        };
        let device = Device(id.to_owned(), diary.clone());
        home.add_entity(entity, Some(Arc::new(device)))?;
    }
    let attributes: Attributes = state["attributes"]
        .as_object()
        .map(|all| all.clone().into_iter().collect())
        .unwrap_or_default();
    // One that cannot be reached still says what it can do.
    let word = state["state"].as_str().ok_or("no state")?;
    home.report(
        id,
        if word == "unavailable" {
            "unknown"
        } else {
            word
        },
        attributes,
    )?;
    if word == "unavailable" {
        home.set_available(id, false)?;
    }
    Ok(())
}
