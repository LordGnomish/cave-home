// SPDX-License-Identifier: Apache-2.0
//! The client without a home: each request, and what comes back.

use crate::house::serial;
use crate::point::{AccessPoint, Obeys, PASSWORD, USER};
use crate::support::{TestError, TestResult, within};
use cave_home_free_home::{ChannelId, DatapointId, DeviceKind, DeviceSerial, Direction, Pairing};
use cave_home_freeathome::{
    AccessPointCertificate, ClientConfig, Credentials, FreeAtHomeClient, FreeAtHomeError,
    FreeAtHomeEvent,
};
use std::time::Duration;

fn client_for(point: &AccessPoint, password: &str) -> Result<FreeAtHomeClient, TestError> {
    let credentials = Credentials::new(USER, password);
    let config = ClientConfig::new(point.address.to_string(), credentials);
    let certificate = AccessPointCertificate::new(None);
    Ok(FreeAtHomeClient::new(config, &certificate)?)
}

#[tokio::test]
async fn rest_device_list_and_discovery_e2e() -> TestResult {
    let point = AccessPoint::start().await?;
    let client = client_for(&point, PASSWORD)?;
    let list = client.device_list().await?;
    assert_eq!(list.serials().len(), 30);
    assert_eq!(list.serials().first(), Some(&&*serial(1)));

    let house = client.configuration().await?;
    assert_eq!(house.devices.len(), 30);
    let light = &house.devices[0];
    assert_eq!(light.display_name.as_deref(), Some("Kitchen ceiling"));
    let light = light.channels.first().ok_or("no channel")?;
    assert_eq!(light.function().device_kind(), DeviceKind::Light);
    let room = house.place(light.floor(), light.room()).room;
    assert_eq!(room, Some("Kitchen"));
    let value = light.output(Pairing::InfoOnOff);
    assert_eq!(value.and_then(|point| point.value.as_deref()), Some("1"));
    let cover = house.devices[3].channels.first().ok_or("no channel")?;
    assert_eq!(cover.function().device_kind(), DeviceKind::Cover);
    let value = cover.output(Pairing::InfoBlindPosition);
    assert_eq!(value.and_then(|point| point.value.as_deref()), Some("30"));

    // Two successful REST round-trips were observed, each of them signed.
    assert_eq!(client.metrics().latency_count(), 2);
    assert_eq!(point.signed(), vec![client.authorization_header(); 2]);
    Ok(())
}

#[tokio::test]
async fn rest_read_and_write_datapoint_e2e() -> TestResult {
    let point = AccessPoint::start().await?;
    let client = client_for(&point, PASSWORD)?;
    let lamp = DeviceSerial::parse(&serial(1))?;
    let channel = ChannelId::new(0);
    let output = DatapointId::new(Direction::Output, 0);
    let value = client.get_datapoint(lamp.clone(), channel, output).await?;
    assert_eq!(value, "1");
    let input = DatapointId::new(Direction::Input, 0);
    client
        .set_datapoint(lamp.clone(), channel, input, "0")
        .await?;
    assert_eq!(point.commands("Kitchen ceiling"), [(1, "0".to_owned())]);
    let value = client.get_datapoint(lamp.clone(), channel, output).await?;
    assert_eq!(value, "0");

    // It has not done it, and there is no such datapoint.
    point.behave(|manners| manners.obeys = Obeys::Not);
    let refused = client
        .set_datapoint(lamp.clone(), channel, input, "1")
        .await;
    assert!(
        matches!(refused, Err(FreeAtHomeError::Refused(_))),
        "{refused:?}"
    );
    let input = DatapointId::new(Direction::Input, 9);
    let refused = client
        .set_datapoint(lamp.clone(), channel, input, "1")
        .await;
    assert!(
        matches!(refused, Err(FreeAtHomeError::Refused(_))),
        "{refused:?}"
    );
    let none = client.get_datapoint(lamp, channel, input).await;
    assert!(matches!(none, Err(FreeAtHomeError::Decode(_))), "{none:?}");
    Ok(())
}

#[tokio::test]
async fn rest_unauthorized_is_auth_error_and_counted() -> TestResult {
    let point = AccessPoint::start().await?;
    let client = client_for(&point, "another-word")?;
    let error = client.device_list().await.err();
    assert!(matches!(error, Some(FreeAtHomeError::Auth(_))), "{error:?}");
    let error = client.events(Duration::from_secs(20)).await.err();
    assert!(matches!(error, Some(FreeAtHomeError::Auth(_))), "{error:?}");
    let metrics = client.metrics().render();
    assert!(
        metrics.contains("freeathome_auth_failures_total 2"),
        "{metrics}"
    );
    Ok(())
}

#[tokio::test]
async fn websocket_live_event_e2e() -> TestResult {
    let point = AccessPoint::start().await?;
    let client = client_for(&point, PASSWORD)?;
    let mut events = client.events(Duration::from_secs(20)).await?;
    let waiting = async {
        while point.listeners() == 0 {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    within(waiting).await?;
    point.says("Kitchen ceiling", 256, "0")?;
    let said = within(events.next()).await??.ok_or("it has ended")?;
    let [FreeAtHomeEvent::DatapointUpdate(update)] = &said[..] else {
        return Err(format!("{said:?}").into());
    };
    assert_eq!(update.serial().as_str(), serial(1));
    assert_eq!(update.value(), "0");
    Ok(())
}
