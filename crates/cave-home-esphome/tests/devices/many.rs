// SPDX-License-Identifier: Apache-2.0
//! A house full of devices.

use crate::node::{Node, Setup};
use crate::support::{Hub, Scratch, TestError, TestResult, with_key};
use cave_home_esphome::messages::*;
use futures::future::try_join_all;
use serde_json::json;

const KEY: [u8; 32] = [9; 32];

fn plug(number: usize) -> Setup {
    Setup::new(
        &format!("plug-{number}"),
        &format!("Plug {number}"),
        &format!("00005E0053{number:02X}"),
    )
    .with_key(KEY)
    .with(&ListEntitiesSwitchResponse {
        key: 1,
        ..Default::default()
    })
    .being(&SwitchStateResponse {
        key: 1,
        state: true,
        device_id: 0,
    })
}

fn all_are(hub: &Hub, state: &str) -> bool {
    (0..40).all(|number| hub.state(&format!("switch.plug_{number}")).as_deref() == Some(state))
}

/// The power was gone in the whole house.
#[tokio::test]
async fn forty_devices_restart_at_once() -> TestResult {
    let scratch = Scratch::new()?;
    let nodes = try_join_all((0..40).map(|number| plug(number).plug_in())).await?;
    let devices = nodes.iter().map(|node| with_key(node, KEY)).collect();
    let hub = Hub::start(&scratch, devices)?;
    hub.until("all are on", |hub| all_are(hub, "on")).await?;
    let ids = hub.ids();
    assert_eq!(ids.len(), 40);

    let off = try_join_all(nodes.into_iter().map(Node::unplug)).await?;
    hub.until("all are gone", |hub| all_are(hub, "unavailable"))
        .await?;
    let back = off
        .into_iter()
        .map(|(setup, address)| setup.plug_in_at(address));
    let mut nodes = try_join_all(back).await?;
    hub.until("all are back", |hub| all_are(hub, "on")).await?;
    assert_eq!(hub.ids(), ids);

    // One word to all of them.
    hub.call("switch.turn_off", "all", json!({})).await?;
    for node in &mut nodes {
        let command = node.is_told::<SwitchCommandRequest>().await?;
        assert!(!command.state);
    }
    hub.until("all are off", |hub| all_are(hub, "off")).await?;
    Ok::<(), TestError>(hub.stop().await?)
}
