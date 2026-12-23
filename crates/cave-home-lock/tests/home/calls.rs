// SPDX-License-Identifier: Apache-2.0
//! The calls of a bridge when something has changed.

use crate::bridge::{Behind, Bridge, FRONT, front_door, post};
use crate::support::{FRONT_DOOR, Hub, Scratch, TestError, TestResult, pace};
use cave_home_lock::home::{NukiConfig, Pace};
use serde_json::json;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// A bridge that is asked by itself once in an hour, and may call.
pub fn quiet(bridge: &Bridge) -> Result<NukiConfig, TestError> {
    let poll = Duration::from_secs(60 * 60);
    Ok(NukiConfig {
        listen: Some("127.0.0.1:0".parse()?),
        ..bridge.at(Pace { poll, ..pace() })
    })
}

async fn house(bridge: &Bridge, scratch: &Scratch) -> Result<Hub, TestError> {
    let hub = Hub::with(scratch, quiet(bridge)?).await?;
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    bridge
        .until("the bridge calls", |bridge| {
            !bridge.state().calls.is_empty()
        })
        .await?;
    Ok(hub)
}

#[tokio::test]
async fn a_call_shows_a_change_at_once() -> TestResult {
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&[(FRONT, front_door())]).await?;
    let hub = house(&bridge, &scratch).await?;
    bridge.happens(FRONT, "state", 3);
    assert_eq!(
        bridge
            .calls(&json!({ "nukiId": FRONT, "state": 3 }))
            .await?,
        [200]
    );
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    hub.stop().await?;
    assert!(bridge.state().calls.is_empty(), "it has said goodbye");
    Ok(())
}

/// Two calls can arrive in the wrong order, and anybody can call.
#[tokio::test]
async fn what_a_call_says_is_not_believed() -> TestResult {
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&[(FRONT, front_door())]).await?;
    let hub = house(&bridge, &scratch).await?;
    bridge.happens(FRONT, "state", 3);
    for state in [3, 1, 1] {
        bridge
            .calls(&json!({ "nukiId": FRONT, "deviceType": 4, "state": state }))
            .await?;
    }
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    // Each of them is a reason to look, and none is a reason for more.
    assert_eq!(bridge.asked("info").len(), 1);
    bridge.happens(FRONT, "batteryChargeState", 12);
    bridge
        .calls(&json!({ "nukiId": FRONT, "state": 1 }))
        .await?;
    hub.until_it_is("sensor.front_door_battery", "12").await?;
    assert_eq!(hub.state(FRONT_DOOR).as_deref(), Some("unlocked"));
    hub.stop().await
}

#[tokio::test]
async fn only_the_bridge_knows_where_to_call() -> TestResult {
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&[(FRONT, front_door())]).await?;
    let hub = house(&bridge, &scratch).await?;
    let url = bridge.state().calls[0].1.clone();
    let place = url.split("/nuki/").next().ok_or("no address")?.to_owned();
    let looks = bridge.asked("list").len();
    for path in ["/", "/nuki/", "/nuki/00000000000000000000000000000000/x"] {
        assert_eq!(
            post(&format!("{place}{path}"), &json!({})).await?,
            404,
            "{path}"
        );
    }
    // Nobody calls by opening a page.
    let mut stream = TcpStream::connect(place.trim_start_matches("http://")).await?;
    let path = url.split_once("/nuki/").ok_or("no path")?.1;
    let request = format!("GET /nuki/{path} HTTP/1.1\r\nHost: home\r\n\r\n");
    stream.write_all(request.as_bytes()).await?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await?;
    assert!(answer.starts_with("HTTP/1.1 405"), "{answer}");
    assert_eq!(bridge.asked("list").len(), looks);
    hub.stop().await
}

/// The computer had another address, or the hub has ended without a word.
#[tokio::test]
async fn an_old_address_of_this_home_is_replaced() -> TestResult {
    for garbles in [false, true] {
        let scratch = Scratch::new()?;
        let bridge = Bridge::start(&[(FRONT, front_door())]).await?;
        bridge.state().garbles = garbles;
        let other = "http://192.0.2.7:8000/other".to_owned();
        bridge.state().calls.push((7, other.clone()));
        let hub = house(&bridge, &scratch).await?;
        bridge
            .until("a second address", |bridge| bridge.state().calls.len() == 2)
            .await?;
        let ours = bridge.state().calls[1].1.clone();
        // Somebody pulls the plug of the hub: nobody says goodbye.
        let kept = bridge.state().calls.clone();
        hub.stop().await?;
        assert_eq!(bridge.state().calls, [(7, other.clone())]);
        bridge.state().calls = kept;
        // Its port is taken now, by this or by somebody else already, so that the
        // hub gets another one.
        let place = ours.trim_start_matches("http://").split('/').next();
        let _taken = TcpListener::bind(place.ok_or("no address")?).await.ok();

        let again = Scratch::new()?;
        let hub = Hub::with(&again, quiet(&bridge)?).await?;
        bridge
            .until("the new address", |bridge| {
                let calls = bridge.state().calls.clone();
                calls.len() == 2 && calls.iter().all(|(_, url)| *url != ours)
            })
            .await?;
        assert_eq!(
            bridge.state().calls[0].1,
            other,
            "the others are none of its business"
        );
        hub.stop().await?;
    }
    Ok(())
}

#[tokio::test]
async fn whether_the_bridge_calls_is_not_asked_all_the_time() -> TestResult {
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&[(FRONT, front_door())]).await?;
    let config = NukiConfig {
        listen: Some("127.0.0.1:0".parse()?),
        ..bridge.config()
    };
    let hub = Hub::with(&scratch, config).await?;
    bridge.is_asked("list", 5).await?;
    assert_eq!(bridge.asked("callback/list").len(), 1);
    hub.stop().await
}

/// The adapter looks now and then, and does not add what is there.
#[tokio::test]
async fn an_address_that_was_removed_is_added_again() -> TestResult {
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&[(FRONT, front_door())]).await?;
    bridge.state().garbles = true;
    let calls = Duration::from_millis(100);
    let config = NukiConfig {
        listen: Some("127.0.0.1:0".parse()?),
        ..bridge.at(Pace { calls, ..pace() })
    };
    let hub = Hub::with(&scratch, config).await?;
    bridge
        .until("the bridge calls", |bridge| {
            !bridge.state().calls.is_empty()
        })
        .await?;
    bridge.is_asked("callback/list", 3).await?;
    assert_eq!(bridge.asked("callback/add").len(), 1);
    bridge.state().calls.clear();
    bridge
        .until("the bridge calls again", |bridge| {
            !bridge.state().calls.is_empty()
        })
        .await?;
    hub.stop().await
}

/// Somebody has given both bridges the same access code.
#[tokio::test]
async fn a_call_of_one_bridge_is_none_of_another() -> TestResult {
    let scratch = Scratch::new()?;
    let cellar = Behind {
        name: "Cellar",
        ..front_door()
    };
    let front = Bridge::start(&[(FRONT, front_door())]).await?;
    let back = Bridge::start(&[(7, cellar)]).await?;
    let mut config = quiet(&front)?;
    config.bridges.extend(back.config().bridges);
    let hub = Hub::with(&scratch, config).await?;
    for bridge in [&front, &back] {
        bridge
            .until("the bridge calls", |bridge| {
                !bridge.state().calls.is_empty()
            })
            .await?;
    }
    let looks = back.asked("list").len();
    front.happens(FRONT, "state", 3);
    front.calls(&json!({})).await?;
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    assert_eq!(back.asked("list").len(), looks);
    back.happens(7, "state", 3);
    back.calls(&json!({})).await?;
    hub.until_it_is("lock.cellar", "unlocked").await?;
    hub.stop().await
}
