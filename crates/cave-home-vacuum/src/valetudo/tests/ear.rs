// SPDX-License-Identifier: Apache-2.0
//! The ears of a robot at the broker. It speaks MQTT 5.0 over the network, so that it
//! is told for how long a message counts (Message Expiry Interval, 5.0
//! §3.3.2.3.3), and comes back to its session.

use super::support::{TestError, TestResult, within};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::Server;
use cave_home_mqtt::runtime::frame::{read_packet, write_packet};
use cave_home_mqtt::v5::packet::{
    ConnectV5, PacketV5, RetainHandling, SubscribeV5, SubscriptionV5,
};
use cave_home_mqtt::v5::property::Property;
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};

pub struct Ear(TcpStream);

/// A message as it arrives: its payload, its `QoS`, and for how many seconds it
/// counts.
pub type Heard = (String, QoS, Option<u32>);

impl Ear {
    /// Connect for the first time, and listen to `topic` at `QoS` 1. The broker
    /// keeps the session.
    pub async fn at(server: &Arc<Server>, topic: &str) -> Result<Self, TestError> {
        let mut ear = Self::is_back(server).await?;
        let subscribe = PacketV5::Subscribe(SubscribeV5 {
            packet_id: 1,
            properties: vec![],
            subscriptions: vec![SubscriptionV5 {
                topic_filter: topic.to_owned(),
                qos: QoS::AtLeastOnce,
                no_local: false,
                retain_as_published: false,
                retain_handling: RetainHandling::DoNotSend,
            }],
        });
        write_packet(&mut ear.0, &subscribe).await?;
        match ear.next().await? {
            Some(PacketV5::SubAck(_)) => Ok(ear),
            other => Err(format!("this is no SUBACK: {other:?}").into()),
        }
    }

    /// Connect again. What the broker has kept for it comes first.
    pub async fn is_back(server: &Arc<Server>) -> Result<Self, TestError> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let accepting = server.clone();
        tokio::spawn(async move { accepting.serve_tcp(listener).await });
        let mut ear = Self(TcpStream::connect(address).await?);
        let connect = PacketV5::Connect(ConnectV5 {
            client_id: "ear".to_owned(),
            clean_start: false,
            keep_alive_secs: 0,
            properties: vec![Property::SessionExpiryInterval(3600)],
            will: None,
            username: None,
            password: None,
        });
        write_packet(&mut ear.0, &connect).await?;
        match ear.next().await? {
            Some(PacketV5::ConnAck(_)) => Ok(ear),
            other => Err(format!("this is no CONNACK: {other:?}").into()),
        }
    }

    async fn next(&mut self) -> Result<Option<PacketV5>, TestError> {
        let packet = read_packet(&mut self.0);
        Ok(within("a packet from the broker", packet).await??)
    }

    pub async fn hears(&mut self) -> Result<Heard, TestError> {
        let Some(PacketV5::Publish(message)) = self.next().await? else {
            return Err("this is no message".into());
        };
        let left = message.properties.iter().find_map(|property| {
            let Property::MessageExpiryInterval(seconds) = property else {
                return None;
            };
            Some(*seconds)
        });
        let payload = String::from_utf8(message.payload.to_vec())?;
        Ok((payload, message.qos, left))
    }

    /// Lose the connection. The broker has noticed when this returns.
    pub async fn loses_connection(mut self) -> TestResult {
        self.0.shutdown().await?;
        while self.next().await?.is_some() {}
        Ok(())
    }
}
