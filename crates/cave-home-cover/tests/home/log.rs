// SPDX-License-Identifier: Apache-2.0
//! What this crate and the libraries it uses write into the log.

use crate::devices::{as_awning, awning, motor, shutter};
use crate::opengarage::{KEY, OpenGarage};
use crate::support::{House, TestResult, refused, state, until, within};
use crate::tahoma::{Obeys, TOKEN};
use cave_home_cover::garage::{Garage, GarageConfig, Key};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tracing::field::{Field, Visit};
use tracing::{Event, Metadata, Subscriber, span};

/// Reads along with everything.
struct Reader {
    lines: AtomicUsize,
    found: Mutex<Vec<String>>,
}

static READER: Reader = Reader {
    lines: AtomicUsize::new(0),
    found: Mutex::new(Vec::new()),
};

impl log::Log for Reader {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        self.lines.fetch_add(1, Ordering::Relaxed);
        let text = format!("{} {}", record.args(), record.target());
        if [TOKEN, KEY, "example%26key"]
            .iter()
            .any(|one| text.contains(one))
        {
            self.found.lock().push(text);
        }
    }

    fn flush(&self) {}
}

#[tokio::test]
async fn nobody_reads_the_token_or_the_key_in_the_log() -> TestResult {
    log::set_logger(&READER)?;
    log::set_max_level(log::LevelFilter::Trace);
    let mut house = House::with(vec![awning()]).await?;
    let id = "cover.terrace_awning";
    house.call("cover.close_cover", id, Value::Null).await?;
    house
        .tahoma
        .behave(|manners| manners.obeys = Obeys::Refuses("X"));
    house.refused("cover.open_cover", id).await?;

    let mut device = OpenGarage::start().await?;
    let key = Key::new(KEY).ok_or("no key")?;
    let config = GarageConfig {
        port: device.address.port(),
        ..GarageConfig::new("127.0.0.1", key)
    };
    let garage = Garage::start(&config, &house.home)?;
    let door = "cover.my_opengarage";
    until(&house.home, "the door is there", || {
        state(&house.home, door) == "closed"
    })
    .await?;
    device.answers(2);
    refused(&house.home, "cover.open_cover", door).await?;
    device.goes_away().await;
    refused(&house.home, "cover.open_cover", door).await?;
    within(garage.stop()).await?;

    house.tahoma.behave(|manners| manners.forgets_token = true);
    let status = cave_home_cover::somfy::SomfyStatus::NotSignedIn;
    house.until_it_is(status).await?;
    house.tahoma.goes_away().await;
    house.stop().await?;
    log::set_max_level(log::LevelFilter::Off);
    assert!(READER.lines.load(Ordering::Relaxed) > 0);
    let found = READER.found.lock().clone();
    assert_eq!(found, [""; 0]);
    Ok(())
}

/// Keeps the warnings of this crate, for one test on its own thread.
#[derive(Clone, Default)]
struct Warnings(Arc<Mutex<Vec<String>>>);

struct Text<'a>(&'a mut String);

impl Visit for Text<'_> {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.0, "{value:?}");
        }
    }
}

impl Subscriber for Warnings {
    fn enabled(&self, about: &Metadata<'_>) -> bool {
        about.target() == "cave_home_cover" && *about.level() == tracing::Level::WARN
    }

    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(1)
    }

    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}

    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut text = String::new();
        event.record(&mut Text(&mut text));
        self.0.lock().push(text);
    }

    fn enter(&self, _: &span::Id) {}

    fn exit(&self, _: &span::Id) {}
}

/// A box that has just started has not found everything yet, so nobody says at
/// once that a name is wrong.
#[tokio::test]
async fn a_name_that_nothing_has_is_said_when_the_box_has_settled() -> TestResult {
    let warnings = Warnings::default();
    let _reading = tracing::subscriber::set_default(warnings.clone());
    let about = |name: &str| {
        let mut said = warnings.0.lock().clone();
        said.retain(|text| text.contains(name));
        said
    };
    let url = "rts://1234-1234-1234/1";
    let event = json!({ "name": "DeviceUpdatedEvent" });
    // Something happens meanwhile, and everything is looked at.
    let house = House::set_up(vec![], |config| as_awning(config, "Early")).await?;
    let looks = house.tahoma.asked("setup");
    house.tahoma.happens(&event);
    house
        .until("it was looked at", || house.tahoma.asked("setup") > looks)
        .await?;
    house.until_heard().await?;
    assert_eq!(about("`"), [""; 0]);
    house.stop().await?;

    let house = House::set_up(vec![], |config| {
        config.pace.settle = Duration::from_millis(500);
        as_awning(config, "Late");
        as_awning(config, "Wrong");
    })
    .await?;
    house.tahoma.has(vec![motor(url, "Late")]);
    house
        .until("somebody says so", || !about("Wrong").is_empty())
        .await?;
    let expected = "your settings say something about `Wrong`, and your Somfy box has nothing with \
                    this name";
    assert_eq!(about("`"), [expected]);
    // Somebody gives it another name in the app, while the home runs.
    house.tahoma.has(vec![motor(url, "Balcony")]);
    house.tahoma.happens(&event);
    house
        .until("somebody says so", || !about("Late").is_empty())
        .await?;
    let expected = "your Somfy box calls `Late` now `Balcony` — what your settings say of it still \
                    counts, and you can write the new name into them";
    assert_eq!(about("Late"), [expected]);
    // Once is enough.
    let looks = house.tahoma.asked("setup");
    house.tahoma.happens(&event);
    house
        .until("it was looked at", || house.tahoma.asked("setup") > looks)
        .await?;
    house.until_heard().await?;
    assert_eq!(about("`").len(), 2);
    house.stop().await
}

/// Somebody gives a shutter the name of the awning, and puts that right. The
/// shutter is not an awning for ever.
#[tokio::test]
async fn a_name_that_was_given_by_mistake_is_let_go() -> TestResult {
    let warnings = Warnings::default();
    let _reading = tracing::subscriber::set_default(warnings.clone());
    let kitchen = |label: &str| shutter("io://1234-1234-1234/5", label);
    let old = || motor("rts://1234-1234-1234/1", "Balcony");
    let house = House::set_up(vec![old(), kitchen("Kitchen")], |config| {
        config.pace.settle = Duration::from_millis(50);
        as_awning(config, "Balcony");
    })
    .await?;
    let id = "cover.kitchen";
    house.until_state(id, "closed").await?;
    let event = json!({ "name": "DeviceUpdatedEvent" });
    house.tahoma.has(vec![old(), kitchen("Balcony")]);
    house.tahoma.happens(&event);
    let is = |class: &str| house.attribute(id, "device_class") == json!(class);
    house.until("it is an awning", || is("awning")).await?;
    // A box that has just started can have other names, so this takes a while.
    tokio::time::sleep(Duration::from_millis(150)).await;
    house.tahoma.has(vec![old(), kitchen("Kitchen")]);
    house.tahoma.happens(&event);
    house.until("it is a shutter", || is("shutter")).await?;
    assert_eq!(
        house.attribute("cover.balcony", "device_class"),
        json!("awning")
    );
    let expected = "what your settings say of `Balcony` no longer counts for `Kitchen` — another \
                    device of your Somfy box has this name now";
    assert_eq!(*warnings.0.lock(), [expected]);
    house.stop().await
}
