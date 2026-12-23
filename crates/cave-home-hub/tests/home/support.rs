// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a data folder, a home, and what a device family's
//! adapter would say about a lamp.

use cave_home_hub::{Attributes, DeviceInfo, Home, HomeConfig, NewEntity};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Tells the folders of one test process apart.
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A new, empty folder below the system's folder for temporary files, removed
/// when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> std::io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-hub-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // Left over from an earlier process with the same number, if at all.
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The settings of a home that has its data in this folder.
    pub fn config(&self) -> HomeConfig {
        HomeConfig {
            data_dir: self.0.clone(),
        }
    }

    /// Start a home that has its data in this folder.
    pub fn home(&self) -> Result<Home, TestError> {
        Ok(Home::start(self.config())?)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An entity of the platform `test`.
pub fn entity(domain: &str, unique_id: &str, name: &str) -> NewEntity {
    NewEntity {
        platform: "test".to_owned(),
        unique_id: unique_id.to_owned(),
        domain: domain.to_owned(),
        name: name.to_owned(),
        device: None,
    }
}

/// The device that the platform `test` knows as `id`.
pub fn device(id: &str) -> DeviceInfo {
    DeviceInfo {
        identifiers: vec![("test".to_owned(), id.to_owned())],
        ..DeviceInfo::default()
    }
}

/// Attributes of a state.
pub fn attributes<const N: usize>(pairs: [(&str, Value); N]) -> Attributes {
    pairs
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}
