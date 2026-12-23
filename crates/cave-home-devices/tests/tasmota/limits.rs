// SPDX-License-Identifier: Apache-2.0
//! How many devices there can be.

use crate::device::lamp;
use crate::log::Log;
use crate::support::{Hub, Scratch, TestResult};
use cave_home_devices::tasmota::MAX_DEVICES;
use cave_home_hub::{DeviceInfo, NewEntity, State};
use serde_json::json;
use std::collections::BTreeSet;

#[tokio::test]
async fn beyond_the_limit_no_device_is_taken_in_until_there_is_a_place() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut ear = hub.listener("cmnd/#").await?;
    for number in 1..=MAX_DEVICES {
        hub.says(&format!("tele/plug{number}/LWT"), "Online")
            .await?;
    }
    let mut asked = BTreeSet::new();
    while asked.len() < MAX_DEVICES {
        asked.insert(ear.next().await?.0);
    }
    // Nobody wants a place for a device that is not there.
    hub.says("tele/away/LWT", "Offline").await?;
    for number in 1..=3 {
        hub.says(&format!("tele/more{number}/LWT"), "Online")
            .await?;
    }
    let lamp = lamp().plug_in(&hub).await?;
    lamp.reports()?;
    // The lamp has announced itself and said how it is by now, and was not
    // asked. A device that has gone for good leaves its place to the next one,
    // also one the home could know.
    let network = json!({ "StatusNET": { "Mac": address(1) } });
    lamp.says("stat/plug1/STATUS5", &network.to_string())?;
    lamp.says("tele/plug1/LWT", "")?;
    lamp.says("tele/last/LWT", "Online")?;
    while !asked.contains("cmnd/last/Status") {
        let (topic, _) = ear.next().await?;
        // The one that has said who it is, is asked for its name next.
        if topic.ends_with("/Status") {
            asked.insert(topic);
        }
    }
    assert_eq!(asked.len(), MAX_DEVICES + 1);
    assert!(!asked.iter().any(|topic| topic.contains("more")));
    assert!(!asked.iter().any(|topic| topic.contains("lamp")));
    assert_eq!(hub.ids(), [""; 0]);

    // It gets one with its next report.
    lamp.says("tele/plug2/LWT", "")?;
    lamp.reports()?;
    hub.until_it_is("switch.reading_lamp", "off").await?;

    let lines = log.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("more1"), "{lines:?}");
    hub.stop().await
}

/// A device that has never said who it is and is gone again takes no place.
#[tokio::test]
async fn a_device_that_nobody_knows_and_that_is_gone_takes_no_place() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    for number in 1..=MAX_DEVICES {
        let topic = format!("tele/plug{number}/LWT");
        hub.says(&topic, "Online").await?;
        hub.says(&topic, "Offline").await?;
    }
    let _lamp = lamp().plug_in(&hub).await?;
    hub.until_it_is("switch.reading_lamp", "off").await?;
    hub.stop().await
}

/// The home remembers every device it has had, also when another one is at its
/// topic now. So they count, until somebody removes them.
#[tokio::test]
async fn the_home_remembers_no_more_devices_than_that() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    // Devices of other families do not count.
    let other = NewEntity {
        platform: "other".to_owned(),
        unique_id: "1".to_owned(),
        domain: "sensor".to_owned(),
        name: "Other".to_owned(),
        device: Some(DeviceInfo {
            identifiers: vec![("other".to_owned(), "1".to_owned())],
            ..DeviceInfo::default()
        }),
    };
    hub.home.add_entity(other, None)?;
    let known = MAX_DEVICES + 1;
    // One device after the other at the same topic, each with everything it
    // would be asked for.
    let introduce = async |number: usize| {
        let network = json!({ "StatusNET": { "Mac": address(number) } });
        let name = json!({ "DeviceName": format!("Plug {number}") });
        hub.says("tele/plug/LWT", "Online").await?;
        hub.says("stat/plug/STATUS5", &network.to_string()).await?;
        hub.says("stat/plug/RESULT", &name.to_string()).await?;
        hub.says("stat/plug/STATUS", r#"{"Status":{"Module":1}}"#)
            .await?;
        hub.says("tele/plug/STATE", r#"{"Uptime":"0T00:00:09","POWER":"ON"}"#)
            .await
    };
    for number in 1..=MAX_DEVICES {
        introduce(number).await?;
    }
    hub.until_it_is(&format!("switch.plug_{MAX_DEVICES}"), "on")
        .await?;
    assert_eq!(hub.home.devices().list().len(), known);
    assert_eq!(log.lines(), [""; 0]);
    // Nobody has said that the others are gone. But another one is there now.
    let is_there = |state: &State| state.domain == "switch" && state.state != "unavailable";
    let states = hub.home.states().all(None);
    assert_eq!(states.into_iter().filter(is_there).count(), 1);

    // One more, twice, and one that is known.
    let more = MAX_DEVICES + 1;
    introduce(more).await?;
    introduce(more).await?;
    introduce(1).await?;
    hub.until_it_is("switch.plug_1", "on").await?;
    assert_eq!(hub.home.devices().list().len(), known);
    assert_eq!(hub.state(&format!("switch.plug_{more}")), None);
    let lines = log.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("`plug`"), "{lines:?}");

    // Somebody removes one that is long gone.
    hub.home.remove_entity("switch.plug_2")?;
    introduce(more).await?;
    hub.until_it_is(&format!("switch.plug_{more}"), "on")
        .await?;
    assert_eq!(hub.home.devices().list().len(), known);
    hub.stop().await
}

/// One of the 256 addresses for documentation (RFC 9542 §2.1.4).
fn address(number: usize) -> String {
    format!("00:00:5E:00:53:{number:02X}")
}
