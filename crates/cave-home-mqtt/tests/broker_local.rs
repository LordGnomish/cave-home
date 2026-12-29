// SPDX-License-Identifier: Apache-2.0
//! Clients inside the process, as the broker decision core sees them: how
//! they connect without a CONNECT, what they may do, how messages reach
//! them, and that the network cannot have their client identifiers.
//!
//! "5.0" is the OASIS Standard "MQTT Version 5.0" (7 March 2019), "3.1.1"
//! the OASIS Standard "MQTT Version 3.1.1" (29 October 2014). The clients
//! over real sockets are in `runtime_local.rs`.

use bytes::Bytes;
use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::hooks::{BrokerHook, PublishDecision, PublishEvent};
use cave_home_mqtt::broker::{Action, Broker, BrokerConfig, LOCAL_CLIENT_PREFIX};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::v5::packet::{
    ConnAckV5, ConnectV5, PacketV5, PubAckV5, PublishV5, RetainHandling, SubAckV5, SubscribeV5,
    SubscriptionV5,
};
use cave_home_mqtt::v5::property::Property;
use cave_home_mqtt::v5::reason::ReasonCode;
use std::sync::{Arc, Mutex, PoisonError};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The client identifier of the local client called "hub".
const HUB: &str = "$local/hub";

/// A broker that anyone may use.
fn open_broker() -> Broker {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    Broker::new(BrokerConfig::default(), auth)
}

/// A broker that knows the user "anna", refuses everybody else, and whose
/// topic rules allow nobody anything.
fn closed_broker() -> Broker {
    let mut auth = Authenticator::default();
    auth.add_user("anna", b"secret");
    Broker::new(BrokerConfig::default(), auth)
}

/// The CONNECT of a network client without a sign-in.
fn connect(client_id: &str, clean_start: bool) -> ConnectV5 {
    ConnectV5 {
        client_id: client_id.to_owned(),
        clean_start,
        keep_alive_secs: 0,
        properties: vec![],
        will: None,
        username: None,
        password: None,
    }
}

/// The CONNECT of a network client that signs in as "anna".
fn anna(client_id: &str, password: &'static [u8]) -> ConnectV5 {
    ConnectV5 {
        username: Some("anna".to_owned()),
        password: Some(Bytes::from_static(password)),
        ..connect(client_id, true)
    }
}

fn subscribe(filter: &str, qos: QoS) -> PacketV5 {
    PacketV5::Subscribe(SubscribeV5 {
        packet_id: 1,
        properties: vec![],
        subscriptions: vec![SubscriptionV5 {
            topic_filter: filter.to_owned(),
            qos,
            no_local: false,
            retain_as_published: false,
            retain_handling: RetainHandling::SendOnSubscribe,
        }],
    })
}

fn message(topic: &str, qos: QoS, payload: &'static [u8]) -> PublishV5 {
    PublishV5 {
        topic: topic.to_owned(),
        qos,
        retain: false,
        dup: false,
        packet_id: None,
        properties: vec![],
        payload: Bytes::from_static(payload),
    }
}

fn send(client_id: &str, packet: PacketV5) -> Action {
    Action::Send {
        client_id: client_id.to_owned(),
        packet,
    }
}

/// What a refused CONNECT is answered with: the CONNACK, and the end of its
/// connection.
fn refused(client_id: &str, reason_code: ReasonCode) -> [Action; 2] {
    [
        send(
            client_id,
            PacketV5::ConnAck(ConnAckV5 {
                session_present: false,
                reason_code,
                properties: vec![],
            }),
        ),
        Action::Drop {
            client_id: client_id.to_owned(),
            reason: reason_code,
        },
    ]
}

/// Whether the broker accepts `hello`.
fn is_accepted(broker: &mut Broker, hello: ConnectV5) -> bool {
    broker.connect(hello).iter().any(|action| {
        matches!(
            action,
            Action::Send { packet: PacketV5::ConnAck(ack), .. }
                if ack.reason_code == ReasonCode::Success
        )
    })
}

fn suback(client_id: &str, reason_code: ReasonCode) -> Action {
    send(
        client_id,
        PacketV5::SubAck(SubAckV5 {
            packet_id: 1,
            properties: vec![],
            reason_codes: vec![reason_code],
        }),
    )
}

// ---- the connection ---------------------------------------------------------------

#[test]
fn a_local_client_needs_no_sign_in_and_has_its_name_to_itself() {
    let mut broker = closed_broker();
    assert_eq!(broker.connect_local("hub").as_deref(), Some(HUB));
    assert_eq!(broker.session_count(), 1);
    // The name is taken as long as the client is there; another one is not.
    assert_eq!(broker.connect_local("hub"), None);
    assert_eq!(
        broker.connect_local("portal").as_deref(),
        Some("$local/portal")
    );
    assert_eq!(broker.session_count(), 2);
    assert_eq!(broker.metrics().clients_connected, 2);
    // Any text is a name.
    for name in ["", "kitchen/display", "Küche"] {
        assert_eq!(broker.connect_local(name), Some(format!("$local/{name}")));
        assert_eq!(broker.connect_local(name), None);
    }
}

/// 5.0 §3.1.3.1 `[MQTT-3.1.3-8]`: Reason Code 0x85, Client Identifier not
/// valid, "is a valid string but is not allowed by the Server" (§3.2.2.2).
#[test]
fn the_network_cannot_have_the_identifier_of_a_local_client() {
    let mut broker = open_broker();
    // Whether or not there is a local client with this name.
    let not_valid = refused(HUB, ReasonCode::ClientIdentifierNotValid);
    assert_eq!(broker.connect(connect(HUB, true)), not_valid);
    assert_eq!(broker.session_count(), 0);

    assert!(broker.connect_local("hub").is_some());
    broker.handle(HUB, subscribe("tele/#", QoS::AtMostOnce));
    for clean_start in [true, false] {
        assert_eq!(broker.connect(connect(HUB, clean_start)), not_valid);
    }
    // The session of the local client goes on, with its subscription.
    assert!(is_accepted(&mut broker, connect("lamp", true)));
    let online = message("tele/lamp/LWT", QoS::AtMostOnce, b"Online");
    assert_eq!(
        broker.handle("lamp", PacketV5::Publish(online.clone())),
        [send(HUB, PacketV5::Publish(online))]
    );
}

/// 5.0 and 3.1.1 `[MQTT-3.1.3-5]`: a server must allow identifiers of 1 to
/// 23 letters and digits, and "hub" is one.
#[test]
fn a_device_with_the_name_of_a_local_client_is_served_next_to_it() {
    let mut broker = open_broker();
    assert!(broker.connect_local("hub").is_some());
    for client_id in ["hub", "$local", "$locals/hub", "local/hub"] {
        assert!(
            is_accepted(&mut broker, connect(client_id, true)),
            "{client_id}"
        );
    }
    assert_eq!(broker.session_count(), 5);
}

/// Who does not sign in learns nothing about identifiers.
#[test]
fn the_sign_in_is_checked_before_the_identifier() {
    let mut broker = closed_broker();
    let hello = |password| anna(HUB, password);
    assert_eq!(
        broker.connect(hello(b"wrong")),
        refused(HUB, ReasonCode::BadUserNameOrPassword)
    );
    assert_eq!(
        broker.connect(connect(HUB, true)),
        refused(HUB, ReasonCode::BadUserNameOrPassword)
    );
    assert_eq!(
        broker.connect(hello(b"secret")),
        refused(HUB, ReasonCode::ClientIdentifierNotValid)
    );
}

#[test]
fn a_local_client_that_is_gone_leaves_nothing_behind() {
    let mut broker = open_broker();
    assert!(broker.connect_local("hub").is_some());
    broker.handle(HUB, subscribe("#", QoS::AtLeastOnce));
    assert_eq!(broker.network_disconnect(HUB), []);
    assert_eq!(broker.session_count(), 0);
    assert_eq!(broker.metrics().clients_connected, 0);

    // The next one with this name starts without a subscription.
    assert!(broker.connect_local("hub").is_some());
    let routed = broker.publish_local(HUB, &message("t", QoS::AtLeastOnce, b"1"));
    assert_eq!(routed, Ok((0, vec![])));
}

// ---- subscriptions ----------------------------------------------------------------

#[test]
fn a_local_client_may_subscribe_and_publish_where_the_topic_rules_allow_nobody() {
    let mut broker = closed_broker();
    assert!(broker.connect_local("hub").is_some());
    assert_eq!(
        broker.handle(HUB, subscribe("stat/#", QoS::ExactlyOnce)),
        [suback(HUB, ReasonCode::GrantedQoS2)]
    );
    let on = message("stat/lamp/POWER", QoS::ExactlyOnce, b"ON");
    assert_eq!(
        broker.publish_local(HUB, &on),
        Ok((1, vec![send(HUB, PacketV5::Publish(on))]))
    );

    // The rules hold for a network client as before.
    assert!(is_accepted(&mut broker, anna("lamp", b"secret")));
    assert_eq!(
        broker.handle("lamp", subscribe("stat/#", QoS::AtMostOnce)),
        [suback("lamp", ReasonCode::NotAuthorized)]
    );
    let refused = PublishV5 {
        packet_id: Some(7),
        ..message("stat/lamp/POWER", QoS::AtLeastOnce, b"ON")
    };
    let puback = PacketV5::PubAck(PubAckV5 {
        packet_id: 7,
        reason_code: ReasonCode::NotAuthorized,
        properties: vec![],
    });
    assert_eq!(
        broker.handle("lamp", PacketV5::Publish(refused)),
        [send("lamp", puback)]
    );
}

/// A packet identifier is there for the acknowledgement (5.0 §2.2.1). A
/// local client has a message as soon as it is handed over, so there is
/// neither.
#[test]
fn messages_to_a_local_client_have_no_packet_identifier() -> TestResult {
    let mut broker = open_broker();
    assert!(is_accepted(&mut broker, connect("lamp", true)));
    let state = PublishV5 {
        retain: true,
        packet_id: Some(1),
        ..message("stat/lamp/POWER", QoS::AtLeastOnce, b"ON")
    };
    broker.handle("lamp", PacketV5::Publish(state));

    // A retained message, sent because of the subscription.
    let client_id = broker.connect_local("hub").ok_or("the name is taken")?;
    let expected = PublishV5 {
        retain: true,
        ..message("stat/lamp/POWER", QoS::AtLeastOnce, b"ON")
    };
    assert_eq!(
        broker.handle(&client_id, subscribe("stat/#", QoS::ExactlyOnce)),
        [
            suback(HUB, ReasonCode::GrantedQoS2),
            send(HUB, PacketV5::Publish(expected))
        ]
    );
    // A live one at each QoS.
    for qos in [QoS::AtMostOnce, QoS::AtLeastOnce, QoS::ExactlyOnce] {
        let sent = PublishV5 {
            packet_id: (qos != QoS::AtMostOnce).then_some(2),
            ..message("stat/lamp/POWER", qos, b"OFF")
        };
        let received = message("stat/lamp/POWER", qos, b"OFF");
        let actions = broker.handle("lamp", PacketV5::Publish(sent));
        assert_eq!(
            actions.first(),
            Some(&send(HUB, PacketV5::Publish(received))),
            "{qos:?}"
        );
    }
    Ok(())
}

/// Nothing is kept for an acknowledgement that does not come: there are
/// 65 535 packet identifiers, and more messages than that in a day.
#[test]
fn a_local_client_can_be_sent_more_messages_than_there_are_packet_identifiers() {
    let mut broker = open_broker();
    assert!(broker.connect_local("hub").is_some());
    broker.handle(HUB, subscribe("tele/#", QoS::ExactlyOnce));
    let reading = message("tele/meter/SENSOR", QoS::ExactlyOnce, b"1");
    for _ in 0..70_000 {
        let routed = broker.publish_local(HUB, &reading);
        assert!(matches!(routed, Ok((1, _))));
    }
}

// ---- messages from a local client ---------------------------------------------------

#[test]
fn a_local_client_learns_whether_anybody_is_subscribed() {
    let mut broker = open_broker();
    assert!(broker.connect_local("hub").is_some());
    let toggle = message("cmnd/lamp/POWER", QoS::AtLeastOnce, b"TOGGLE");
    // The message is taken; there is nobody to send it to.
    assert_eq!(broker.publish_local(HUB, &toggle), Ok((0, vec![])));

    // One subscriber gets it as from any other client; there is no
    // acknowledgement among the actions.
    assert!(is_accepted(&mut broker, connect("lamp", true)));
    broker.handle("lamp", subscribe("cmnd/lamp/+", QoS::AtLeastOnce));
    let received = PublishV5 {
        packet_id: Some(1),
        ..toggle.clone()
    };
    assert_eq!(
        broker.publish_local(HUB, &toggle),
        Ok((1, vec![send("lamp", PacketV5::Publish(received))]))
    );
    assert_eq!(broker.metrics().messages_received, 2);
    assert_eq!(broker.metrics().messages_sent, 1);
}

/// At `QoS` 0 nothing is kept for a client that is away (§4.1 in both), so an
/// order for it goes to nobody. Whoever has given it has to know that.
#[test]
fn a_local_client_learns_that_the_subscriber_is_away() {
    let mut broker = open_broker();
    assert!(broker.connect_local("hub").is_some());
    for (client_id, qos) in [("lock", QoS::AtLeastOnce), ("lamp", QoS::AtMostOnce)] {
        let stays = ConnectV5 {
            properties: vec![Property::SessionExpiryInterval(3600)],
            ..connect(client_id, true)
        };
        assert!(is_accepted(&mut broker, stays));
        broker.handle(client_id, subscribe(client_id, qos));
        broker.network_disconnect(client_id);
    }
    let served =
        |broker: &mut Broker, topic, qos| broker.publish_local(HUB, &message(topic, qos, b"now"));
    assert_eq!(
        served(&mut broker, "lock", QoS::AtMostOnce),
        Ok((0, vec![]))
    );
    // One at QoS 1 waits, unless the subscription makes QoS 0 of it.
    assert_eq!(
        served(&mut broker, "lock", QoS::AtLeastOnce),
        Ok((1, vec![]))
    );
    assert_eq!(
        served(&mut broker, "lamp", QoS::AtLeastOnce),
        Ok((0, vec![]))
    );

    // A PUBACK says whether there is a subscription (5.0 §3.4.2.1), and there
    // is one.
    assert!(is_accepted(&mut broker, connect("remote", true)));
    let pressed = PublishV5 {
        packet_id: Some(7),
        ..message("lamp", QoS::AtLeastOnce, b"now")
    };
    let answer = PubAckV5 {
        packet_id: 7,
        reason_code: ReasonCode::Success,
        properties: vec![],
    };
    assert_eq!(
        broker.handle("remote", PacketV5::Publish(pressed)),
        [send("remote", PacketV5::PubAck(answer))]
    );
}

#[test]
fn a_retained_message_of_a_local_client_is_stored_and_removed_by_an_empty_one() {
    let mut broker = open_broker();
    assert!(broker.connect_local("hub").is_some());
    let state = PublishV5 {
        retain: true,
        ..message("home/mode", QoS::AtLeastOnce, b"night")
    };
    assert_eq!(broker.publish_local(HUB, &state), Ok((0, vec![])));
    assert_eq!(broker.retained_count(), 1);
    // 5.0 [MQTT-3.3.1-6], 3.1.1 [MQTT-3.3.1-10].
    let nothing = PublishV5 {
        payload: Bytes::new(),
        ..state
    };
    assert_eq!(broker.publish_local(HUB, &nothing), Ok((0, vec![])));
    assert_eq!(broker.retained_count(), 0);
}

#[test]
fn a_local_client_gets_its_own_messages_only_if_it_subscribed_to_them() {
    let mut broker = open_broker();
    assert!(broker.connect_local("hub").is_some());
    broker.handle(HUB, subscribe("stat/#", QoS::AtMostOnce));
    let command = message("cmnd/lamp/POWER", QoS::AtMostOnce, b"ON");
    assert_eq!(broker.publish_local(HUB, &command), Ok((0, vec![])));
    let state = message("stat/lamp/POWER", QoS::AtMostOnce, b"ON");
    assert_eq!(
        broker.publish_local(HUB, &state),
        Ok((1, vec![send(HUB, PacketV5::Publish(state))]))
    );
}

/// The lengths `[MQTT-4.7.3-3]` allows (both standards): 65 535 bytes and
/// not one more. A packet from the network cannot carry a longer one; a
/// string in the process can be any length.
#[test]
fn a_topic_that_no_packet_can_carry_is_refused() {
    let mut broker = open_broker();
    assert!(broker.connect_local("hub").is_some());
    let longest = "t".repeat(65_535);
    let too_long = "t".repeat(65_536);
    assert_eq!(
        broker.handle(HUB, subscribe(&longest, QoS::AtMostOnce)),
        [suback(HUB, ReasonCode::Success)]
    );
    assert_eq!(
        broker.handle(HUB, subscribe(&too_long, QoS::AtMostOnce)),
        [suback(HUB, ReasonCode::TopicFilterInvalid)]
    );
    let routed = broker.publish_local(HUB, &message(&longest, QoS::AtMostOnce, b"1"));
    assert!(matches!(routed, Ok((1, _))));
    for topic in [too_long.as_str(), "", "a/+", "a/#", "a\0b"] {
        assert_eq!(
            broker.publish_local(HUB, &message(topic, QoS::AtMostOnce, b"1")),
            Err(ReasonCode::TopicNameInvalid),
            "{} bytes",
            topic.len()
        );
    }
}

// ---- the hook ---------------------------------------------------------------------

/// Writes down what it is told, and lets no message on "home/secret" pass.
#[derive(Default)]
struct Recorder(Mutex<Vec<String>>);

impl Recorder {
    fn record(&self, event: String) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event);
    }
}

impl BrokerHook for Recorder {
    fn on_connect(&self, client_id: &str) {
        self.record(format!("connect {client_id}"));
    }

    fn on_disconnect(&self, client_id: &str) {
        self.record(format!("disconnect {client_id}"));
    }

    fn on_subscribe(&self, client_id: &str, topic_filter: &str) {
        self.record(format!("subscribe {client_id} {topic_filter}"));
    }

    fn on_publish(&self, event: &PublishEvent<'_>) -> PublishDecision {
        self.record(format!("publish {} {}", event.client_id, event.topic));
        if event.topic == "home/secret" {
            PublishDecision::Reject
        } else {
            PublishDecision::Accept
        }
    }
}

/// The hook is the program's own, not a rule for the network: it sees a
/// local client like every other one, and its decision holds.
#[test]
fn the_hook_sees_a_local_client_and_decides_about_its_messages() {
    let mut auth = Authenticator::default();
    auth.set_default_allow(true);
    let recorder = Arc::new(Recorder::default());
    let mut broker = Broker::new(BrokerConfig::default(), auth).with_hook(recorder.clone());

    assert!(broker.connect_local("hub").is_some());
    broker.handle(HUB, subscribe("home/#", QoS::AtMostOnce));
    let secret = PublishV5 {
        retain: true,
        ..message("home/secret", QoS::AtMostOnce, b"1")
    };
    assert_eq!(
        broker.publish_local(HUB, &secret),
        Err(ReasonCode::NotAuthorized)
    );
    assert_eq!(broker.retained_count(), 0);
    let open = message("home/open", QoS::AtMostOnce, b"1");
    assert!(broker.publish_local(HUB, &open).is_ok());
    broker.network_disconnect(HUB);

    let events = recorder.0.lock().unwrap_or_else(PoisonError::into_inner);
    assert_eq!(
        *events,
        [
            "connect $local/hub",
            "subscribe $local/hub home/#",
            "publish $local/hub home/secret",
            "publish $local/hub home/open",
            "disconnect $local/hub",
        ]
    );
    drop(events);
    assert_eq!(LOCAL_CLIENT_PREFIX, "$local/");
}
