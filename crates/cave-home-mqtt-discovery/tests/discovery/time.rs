// SPDX-License-Identifier: Apache-2.0
//! What happens by itself, with a clock that stands still while there is
//! something to do.

use crate::support::{Changes, Hub, Scratch, TestResult};
use serde_json::json;
use std::time::Duration;
use tokio::time::Instant;

#[tokio::test(start_paused = true)]
async fn a_motion_sensor_that_only_says_on_goes_off_by_itself() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let device = hub.device("motion").await?;
    let says = json!({ "state_topic": "motion", "name": "Motion", "off_delay": 30 });
    device
        .say("homeassistant/binary_sensor/motion/config", says)
        .await?;
    hub.until_it_is("binary_sensor.motion", "unknown").await?;
    let start = Instant::now();
    device.say("motion", "ON").await?;
    hub.until_it_is("binary_sensor.motion", "on").await?;
    hub.until_it_is("binary_sensor.motion", "off").await?;
    assert_eq!(start.elapsed().as_secs(), 30);
    hub.stop().await
}

#[tokio::test(start_paused = true)]
async fn a_sensor_that_is_silent_for_too_long_is_not_available() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let device = hub.device("meter").await?;
    let says = json!({ "state_topic": "meter", "name": "Meter", "expire_after": 60 });
    device
        .say("homeassistant/sensor/meter/config", says)
        .await?;
    hub.until_it_is("sensor.meter", "unavailable").await?;
    device.say("meter", "5").await?;
    hub.until_it_is("sensor.meter", "5").await?;
    tokio::time::sleep(Duration::from_secs(50)).await;
    let mut told = Changes::of(&hub.home, "state_changed");
    device.say("meter", "5").await?;
    tokio::time::sleep(Duration::from_secs(50)).await;
    assert_eq!(told.so_far("sensor.meter"), [] as [&str; 0]);
    hub.until_it_is("sensor.meter", "unavailable").await?;
    device.say("meter", "6").await?;
    hub.until_it_is("sensor.meter", "6").await?;
    hub.stop().await
}
