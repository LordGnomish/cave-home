// SPDX-License-Identifier: Apache-2.0
//! A message at `QoS` 2 that the client sends again before it has released it.
//!
//! 5.0 §4.3.3 `[MQTT-4.3.3-10]`: "Until it has received the corresponding
//! PUBREL packet, the receiver MUST acknowledge any subsequent PUBLISH packet
//! with the same Packet Identifier by sending a PUBREC. It MUST NOT cause
//! duplicate messages to be delivered to any onward recipients in this case."
//! 3.1.1 §4.3.3 says the same. To everybody but the client it is not there:
//! the hook has seen the message, and the metrics have counted it.

use super::{connack, hello, message, open_auth, send, subscribe};
use cave_home_mqtt::broker::hooks::{BrokerHook, PublishDecision, PublishEvent};
use cave_home_mqtt::broker::{Action, Broker, BrokerConfig};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::v5::packet::{PacketV5, PubCompV5, PubRecV5, PubRelV5, PublishV5};
use cave_home_mqtt::v5::reason::ReasonCode;
use std::sync::{Arc, Mutex, PoisonError};

/// Writes down the messages it is shown. It refuses those that say "no".
#[derive(Default)]
struct Witness(Mutex<Vec<String>>);

impl Witness {
    /// What it has seen since this was asked last.
    fn seen(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl BrokerHook for Witness {
    fn on_publish(&self, event: &PublishEvent<'_>) -> PublishDecision {
        let payload = String::from_utf8_lossy(event.payload);
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(format!("{}: {payload}", event.client_id));
        if payload == "no" {
            PublishDecision::Reject
        } else {
            PublishDecision::Accept
        }
    }
}

fn watched_broker() -> (Broker, Arc<Witness>) {
    let witness = Arc::new(Witness::default());
    let broker = Broker::new(BrokerConfig::default(), open_auth()).with_hook(witness.clone());
    (broker, witness)
}

/// The PUBLISH of "switch" under packet identifier 7, to be retained.
fn from_the_switch(payload: &str, dup: bool) -> PacketV5 {
    PacketV5::Publish(PublishV5 {
        retain: true,
        dup,
        ..message("light", QoS::ExactlyOnce, Some(7), payload)
    })
}

fn pubrec(reason_code: ReasonCode) -> Action {
    send(
        "switch",
        PacketV5::PubRec(PubRecV5 {
            packet_id: 7,
            reason_code,
            properties: vec![],
        }),
    )
}

const RELEASE: PacketV5 = PacketV5::PubRel(PubRelV5 {
    packet_id: 7,
    reason_code: ReasonCode::Success,
    properties: vec![],
});

fn pubcomp() -> Action {
    send(
        "switch",
        PacketV5::PubComp(PubCompV5 {
            packet_id: 7,
            reason_code: ReasonCode::Success,
            properties: vec![],
        }),
    )
}

#[test]
fn a_message_that_is_sent_again_is_acknowledged_again_and_nothing_else_happens() {
    let (mut broker, witness) = watched_broker();
    broker.connect(hello("switch", 0));
    broker.connect(hello("lamp", 0));
    broker.handle("lamp", subscribe("light", QoS::AtMostOnce));
    assert_eq!(
        broker.handle("switch", from_the_switch("on", false)),
        [
            send(
                "lamp",
                PacketV5::Publish(message("light", QoS::AtMostOnce, None, "on"))
            ),
            pubrec(ReasonCode::Success)
        ]
    );
    // Somebody else has the last word on the topic.
    let off = PublishV5 {
        retain: true,
        ..message("light", QoS::AtMostOnce, None, "off")
    };
    broker.handle("lamp", PacketV5::Publish(off.clone()));
    assert_eq!(witness.seen(), ["switch: on", "lamp: off"]);
    let counted = broker.metrics().clone();

    for dup in [true, true, false] {
        assert_eq!(
            broker.handle("switch", from_the_switch("on", dup)),
            [pubrec(ReasonCode::Success)]
        );
    }
    assert_eq!(witness.seen(), [""; 0]);
    assert_eq!(broker.metrics(), &counted);
    // Nor has it become the retained message of the topic again.
    let subscribed = broker.handle("switch", subscribe("light", QoS::AtMostOnce));
    assert_eq!(
        subscribed.last(),
        Some(&send("switch", PacketV5::Publish(off)))
    );
}

#[test]
fn it_is_known_on_the_next_connection_of_the_session_and_until_it_is_released() {
    let (mut broker, witness) = watched_broker();
    broker.connect(hello("switch", 3600));
    broker.handle("switch", from_the_switch("on", false));
    broker.network_disconnect("switch");
    assert_eq!(witness.seen(), ["switch: on"]);

    // 5.0 §4.4 [MQTT-4.4.0-1]: the client sends what has not been
    // acknowledged again. The broker had received it.
    assert_eq!(
        broker.connect(hello("switch", 3600)),
        [connack("switch", true, vec![])]
    );
    assert_eq!(
        broker.handle("switch", from_the_switch("on", true)),
        [pubrec(ReasonCode::Success)]
    );
    assert_eq!(broker.handle("switch", RELEASE), [pubcomp()]);
    assert_eq!(witness.seen(), [""; 0]);
    assert_eq!(broker.metrics().messages_received, 1);

    // [MQTT-4.3.3-12]: after the PUBCOMP the identifier stands for a new
    // message, whatever its DUP flag says.
    broker.handle("switch", from_the_switch("off", true));
    assert_eq!(witness.seen(), ["switch: off"]);
    assert_eq!(broker.metrics().messages_received, 2);
}

/// `[MQTT-4.3.3-9]`: "If it has sent a PUBREC with a Reason Code of 0x80 or
/// greater, the receiver MUST treat any subsequent PUBLISH packet that
/// contains that Packet Identifier as being a new Application Message".
#[test]
fn a_message_that_was_refused_is_a_new_one_when_it_is_sent_again() {
    let (mut broker, witness) = watched_broker();
    broker.connect(hello("switch", 0));
    for _ in 0..2 {
        assert_eq!(
            broker.handle("switch", from_the_switch("no", false)),
            [pubrec(ReasonCode::NotAuthorized)]
        );
        assert_eq!(witness.seen(), ["switch: no"]);
    }
    broker.handle("switch", from_the_switch("yes", false));
    assert_eq!(witness.seen(), ["switch: yes"]);
    assert_eq!(broker.metrics().messages_received, 3);
}
