// SPDX-License-Identifier: Apache-2.0
//! Somebody at the broker who speaks MQTT 5.0. Unlike a Tasmota device, which
//! speaks 3.1.1, it is told for how long a message counts (Message Expiry
//! Interval, 5.0 §3.3.2.3.3).

use crate::support::{TestError, within};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::frame::{read_packet, write_packet};
use cave_home_mqtt::v5::packet::{
    ConnectV5, PacketV5, RetainHandling, SubscribeV5, SubscriptionV5,
};
use cave_home_mqtt::v5::property::Property;
use std::net::SocketAddr;
use tokio::net::TcpStream;

pub struct Newer(TcpStream);

impl Newer {
    /// Connect, and listen to `topic`.
    pub async fn at(broker: SocketAddr, topic: &str) -> Result<Self, TestError> {
        let mut newer = Self(TcpStream::connect(broker).await?);
        let connect = PacketV5::Connect(ConnectV5 {
            client_id: "newer".to_owned(),
            clean_start: true,
            keep_alive_secs: 0,
            properties: vec![],
            will: None,
            username: None,
            password: None,
        });
        let subscribe = PacketV5::Subscribe(SubscribeV5 {
            packet_id: 1,
            properties: vec![],
            subscriptions: vec![SubscriptionV5 {
                topic_filter: topic.to_owned(),
                qos: QoS::ExactlyOnce,
                no_local: false,
                retain_as_published: false,
                retain_handling: RetainHandling::SendOnSubscribe,
            }],
        });
        for packet in [connect, subscribe] {
            write_packet(&mut newer.0, &packet).await?;
            // CONNACK, SUBACK. One that refuses leaves it without messages.
            newer.next().await?;
        }
        Ok(newer)
    }

    async fn next(&mut self) -> Result<PacketV5, TestError> {
        let packet = within("a packet from the broker", read_packet(&mut self.0));
        Ok(packet
            .await??
            .ok_or("the broker has closed the connection")?)
    }

    /// The payload of the next message, and for how many seconds it counts.
    pub async fn hears(&mut self) -> Result<(String, Option<u32>), TestError> {
        let PacketV5::Publish(message) = self.next().await? else {
            return Err("this is no message".into());
        };
        let left = message.properties.iter().find_map(|property| {
            let Property::MessageExpiryInterval(seconds) = property else {
                return None;
            };
            Some(*seconds)
        });
        Ok((String::from_utf8(message.payload.to_vec())?, left))
    }
}
