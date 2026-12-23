// SPDX-License-Identifier: Apache-2.0
//! A device whose Will nobody could be sent is told so when it connects.
//!
//! 5.0 §3.1.3.3, §4.7.1 `[MQTT-4.7.0-1]`; 3.1.1 §3.1.3.2, `[MQTT-3.1.4-1]`.

use super::{Home, QOS_1, TestError, TestResult, VERSIONS, Version, field, open_broker, packet};
use cave_home_mqtt::broker::auth::{AclAction, Authenticator};
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::Server;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// The CONNECT of "lamp" with the Will "gone" on `topic` at `QoS` 1, which is to
/// be retained: the connect flags 0x04, 0x08 and 0x20, and in 5.0 the empty Will
/// Properties. With `anna` it has the user name "anna" and the password "pw".
fn with_will(version: Version, topic: &str, anna: bool) -> Vec<u8> {
    let connect = version.connect("lamp");
    let mut body = connect[2..].to_vec();
    body[7] |= 0x2c;
    body.extend_from_slice(match version {
        Version::V5 => &[0x00],
        Version::V311 => &[],
    });
    body.extend(field(topic.as_bytes()));
    body.extend(field(b"gone"));
    if anna {
        body[7] |= 0xc0;
        body.extend(field(b"anna"));
        body.extend(field(b"pw"));
    }
    packet(0x10, &body)
}

/// Everything the broker answers to `connect` until it closes the connection.
async fn answer(home: &Home, connect: &[u8]) -> Result<Vec<u8>, TestError> {
    let mut stream = TcpStream::connect(home.address).await?;
    stream.write_all(connect).await?;
    let mut answer = Vec::new();
    super::within("the end of the connection", stream.read_to_end(&mut answer)).await??;
    Ok(answer)
}

#[tokio::test]
async fn a_will_topic_with_a_wildcard_is_refused_and_everybody_else_stays() -> TestResult {
    let home = Home::of(Server::new(open_broker())).await?;
    let mut panels = Vec::new();
    for version in VERSIONS {
        let panel = home
            .device(version, &format!("panel-{version:?}"), "#", 1)
            .await?;
        panels.push((version, panel));
    }
    for topic in ["tele/+/LWT", "#", ""] {
        // CONNACK with Reason Code 0x90 (Topic Name invalid) and no properties;
        // 3.1.1 has no return code for it, and no CONNACK is sent.
        let connect = with_will(Version::V5, topic, false);
        assert_eq!(
            answer(&home, &connect).await?,
            [0x20, 0x03, 0x00, 0x90, 0x00]
        );
        let connect = with_will(Version::V311, topic, false);
        assert_eq!(answer(&home, &connect).await?, []);
    }
    // The panels are sent the next message, and nothing before it.
    home.say("tele/lamp/STATE", "on", QoS::AtLeastOnce).await?;
    for (version, panel) in &mut panels {
        let expected = version.publish(QOS_1, "tele/lamp/STATE", Some(1), b"on");
        panel.expect(&expected).await?;
        panel.expect_nothing().await?;
    }
    Ok(())
}

/// CONNACK with Reason Code 0x87 in 5.0 and return code 0x05 in 3.1.1.
#[tokio::test]
async fn a_will_where_the_device_may_not_publish_is_refused() -> TestResult {
    let mut auth = Authenticator::default();
    auth.add_user("anna", b"pw");
    auth.set_default_allow(false);
    auth.allow("anna", AclAction::Publish, "home/anna/#");
    let broker = Broker::new(BrokerConfig::default(), auth);
    let home = Home::of(Server::new(broker)).await?;
    for (version, refused) in [
        (Version::V5, &[0x20, 0x03, 0x00, 0x87, 0x00][..]),
        (Version::V311, &[0x20, 0x02, 0x00, 0x05][..]),
    ] {
        let connect = with_will(version, "home/door", true);
        assert_eq!(answer(&home, &connect).await?, refused);
        let connect = with_will(version, "home/anna/status", true);
        let (lamp, _) = home.accepted(&connect).await?;
        lamp.lost().await?;
    }
    Ok(())
}
