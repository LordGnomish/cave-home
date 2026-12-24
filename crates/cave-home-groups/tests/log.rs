// SPDX-License-Identifier: Apache-2.0
//! What is in the log about groups that nobody can go on with, in a process of
//! its own: whoever listens there hears every home of the process.

use cave_home_configuration::{Configuration, Findings};
use cave_home_groups::{Config, Groups};
use cave_home_hub::{Home, HomeConfig};
use serde_json::json;
use std::fmt::{self, Write as _};
use std::sync::{Arc, Mutex, PoisonError};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

/// Everything that the groups log.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    fn lines(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

struct Message<'a>(&'a mut String);

impl Visit for Message<'_> {
    fn record_debug(&mut self, _: &Field, value: &dyn fmt::Debug) {
        let _ = write!(self.0, "{value:?}");
    }
}

impl Subscriber for Log {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target() == "cave_home_groups"
    }
    fn event(&self, event: &Event<'_>) {
        let mut line = String::new();
        event.record(&mut Message(&mut line));
        let mut log = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        log.push(line);
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

/// A chain that nobody has seen in the file is one line at the start, and none
/// for whatever happens later.
#[tokio::test]
async fn a_chain_without_end_is_told_once() -> TestResult {
    let log = Log::default();
    tracing::subscriber::set_global_default(log.clone())?;
    let name = format!("cave-home-groups-log-{}", std::process::id());
    let folder = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder)?;
    let old = (1..=300).map(|number| {
        let inner = match number {
            1 => "light.a".to_owned(),
            _ => format!("group.l_{}", number - 1),
        };
        format!("  l_{number}: {{entities: {inner}}}\n")
    });
    let text = format!("group:\n{}", old.collect::<String>());
    std::fs::write(folder.join("configuration.yaml"), text)?;
    let file = Configuration::read(&folder);
    let file = file
        .map_err(|told| format!("{told:?}"))?
        .unwrap_or_default();
    let mut config = Config::default();
    for section in &file.sections {
        let node = section
            .content
            .as_ref()
            .map_err(|told| format!("{told:?}"))?;
        config.read_groups(&[node], &Findings::default());
    }

    let data_dir = folder.join("home");
    let home = Home::start(HomeConfig { data_dir })?;
    let groups = Groups::start(config, &home)?;
    let expected = "`group.l_21` is left out, and every group that it is in: a home takes 20 \
                    groups in one another at most";
    assert_eq!(log.lines(), [expected]);
    let services = home.services();
    let set = json!({"object_id": "other", "entities": ["light.a"]});
    services
        .call("group", "set", Some(set), None, false)
        .await?;
    assert_eq!(log.lines(), [expected]);
    groups.stop();
    home.stop().await?;
    std::fs::remove_dir_all(&folder)?;
    Ok(())
}
