// SPDX-License-Identifier: Apache-2.0
//! What this crate and the libraries it uses write into the log.

use crate::devices::awning;
use crate::opengarage::{KEY, OpenGarage};
use crate::support::{House, TestResult, refused, state, until, within};
use crate::tahoma::{Obeys, TOKEN};
use cave_home_cover::garage::{Garage, GarageConfig, Key};
use parking_lot::Mutex;
use serde_json::Value;
use std::sync::atomic::{AtomicUsize, Ordering};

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
