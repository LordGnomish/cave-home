// SPDX-License-Identifier: Apache-2.0
//! What is in the log about where the home is and who is there, in a process
//! of its own: whoever listens there hears every home of the process.

use cave_home_automation::place::Place;
use cave_home_hub::{Home, HomeConfig};
use cave_home_presence::{Person, Phone, Presence, PresenceConfig, Seen, Zone};
use std::fmt::{self, Write as _};
use std::sync::{Arc, Mutex, PoisonError};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

/// Everything that is logged at any level, with every field.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<String>>);

impl Log {
    fn text(&self) -> String {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

struct Fields<'a>(&'a mut String);

impl Visit for Fields<'_> {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let _ = write!(self.0, "{field}={value:?} ");
    }
}

impl Subscriber for Log {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }
    fn event(&self, event: &Event<'_>) {
        // The runtime and others have their own lines.
        if event.metadata().target().starts_with("cave_home") {
            let mut log = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            event.record(&mut Fields(&mut log));
            log.push('\n');
        }
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

/// A home without a place says once that it has none, and no line and no
/// `{:?}` ever says where the home or somebody is.
#[tokio::test]
async fn no_line_says_where_somebody_is() -> TestResult {
    let log = Log::default();
    tracing::subscriber::set_global_default(log.clone())?;
    let name = format!("cave-home-presence-log-{}", std::process::id());
    let data_dir = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&data_dir);
    let home = Home::start(HomeConfig {
        data_dir: data_dir.clone(),
    })?;
    let mut config = PresenceConfig {
        zones: vec![Zone::new("Tower", 41.0256, 28.9741, 150.0)?],
        phones: vec![Phone::new("phone", "Phone")],
        people: vec![Person {
            id: "ayse".to_owned(),
            name: "Ayşe".to_owned(),
            devices: vec!["device_tracker.phone".to_owned()],
            is_followed: true,
        }],
        ..PresenceConfig::default()
    };
    let presence = Presence::start(config.clone(), home.clone())?;
    presence.stop().await;
    let said = log.text();
    assert!(
        said.contains("your home does not know where it is"),
        "{said}"
    );
    config.place = Some(Place::new(41.01, 28.98, 40.0)?);
    let presence = Presence::start(config.clone(), home.clone())?;
    assert_eq!(log.text(), said, "a home with a place says nothing");
    let tower = Seen::At {
        latitude: 41.0256,
        longitude: 28.9741,
        accuracy: 7.5,
    };
    presence.report("device_tracker.phone", tower)?;
    let _ = presence.report("person.nobody", tower);
    let nowhere = Seen::At {
        latitude: 41.0256,
        longitude: 1028.9741,
        accuracy: 7.5,
    };
    let refused = presence.report("person.ayse", nowhere);
    let shown = format!("{config:?} {presence:?} {tower:?} {refused:?} {home:?}");
    presence.stop().await;
    home.stop().await?;
    let _ = std::fs::remove_dir_all(&data_dir);
    for number in ["41.01", "28.98", "41.02", "28.97", "7.5"] {
        assert!(!shown.contains(number), "{number} in {shown}");
        assert!(!log.text().contains(number), "{number} in {}", log.text());
    }
    Ok(())
}
