// SPDX-License-Identifier: Apache-2.0
//! What a client may hear.
//!
//! A topic rule about subscribing is about the messages, not about how a client
//! asks for them. A subscription to "home/#" is granted to somebody who may not
//! hear what is below "home/safe": it brings everything but that. So the rules are
//! asked twice, for the filter of a SUBSCRIBE and for the topic of every message.
//! The standard leaves to the server who may do what (5.0 §5.4.2).

use super::{HUB, connack, hello, message, open_auth, pubrec, send, sent, signed_in, subscribe};
use bytes::Bytes;
use cave_home_mqtt::broker::auth::{AclAction, Authenticator};
use cave_home_mqtt::broker::{Action, Broker, BrokerConfig};
use cave_home_mqtt::packet::QoS::{self, AtLeastOnce, AtMostOnce, ExactlyOnce};
use cave_home_mqtt::v5::packet::{
    ConnectV5, PacketV5, PubAckV5, PubRecV5, PublishV5, SubAckV5, Will,
};
use cave_home_mqtt::v5::reason::ReasonCode;

const NOTHING: [&str; 0] = [];

/// "anna" may hear everything, "guest" everything but what is below "home/safe".
fn house_rules() -> Authenticator {
    let mut auth = open_auth();
    auth.add_user("anna", b"pw");
    auth.add_user("guest", b"pw");
    auth.deny("guest", AclAction::Subscribe, "home/safe/#");
    auth
}

/// A broker with these rules, the client [`HUB`] inside the process, and
/// the client "panel" of the user "guest".
fn with_guest(auth: Authenticator) -> Broker {
    let mut broker = Broker::new(BrokerConfig::default(), auth);
    broker.connect_local("hub");
    broker.connect(signed_in("guest", hello("panel", 3600)));
    broker
}

/// Whether `broker` grants "panel" the subscription to `filter`, at `QoS` 2.
fn grants(broker: &mut Broker, filter: &str) -> bool {
    let suback = PacketV5::SubAck(SubAckV5 {
        packet_id: 1,
        properties: vec![],
        reason_codes: vec![ReasonCode::GrantedQoS2],
    });
    let answer = broker.handle("panel", subscribe(filter, ExactlyOnce));
    answer.first() == Some(&send("panel", suback))
}

/// The hub publishes `payload` on `topic`. How many clients it is for, and what
/// "panel" is sent.
fn say(broker: &mut Broker, topic: &str, qos: QoS, payload: &str) -> (usize, Vec<String>) {
    let message = message(topic, qos, None, payload);
    broker.publish_local(HUB, &message).map_or_else(
        |_| (0, vec![]),
        |(count, actions)| (count, sent(&actions, "panel")),
    )
}

fn retained(topic: &str, payload: &str) -> PublishV5 {
    PublishV5 {
        retain: true,
        ..message(topic, AtLeastOnce, None, payload)
    }
}

#[test]
fn a_message_is_for_nobody_who_may_not_hear_it() {
    for filter in ["home/#", "#", "home/+/code", "+/+/+", "+/safe/#"] {
        for qos in [AtMostOnce, AtLeastOnce, ExactlyOnce] {
            let mut broker = with_guest(house_rules());
            assert!(grants(&mut broker, filter), "{filter}");
            let secret = say(&mut broker, "home/safe/code", qos, "1234");
            assert_eq!(secret, (0, vec![]), "{filter} {qos:?}");
        }
    }
    // Everything else comes, and to somebody else this does as well.
    let mut broker = with_guest(house_rules());
    assert!(grants(&mut broker, "home/#"));
    broker.connect(signed_in("anna", hello("phone", 0)));
    broker.handle("phone", subscribe("home/#", AtMostOnce));
    for (topic, clients, heard) in [
        ("home/safe/code", 1, vec![]),
        ("home/safe", 1, vec![]),
        ("home/door/code", 2, vec!["x"]),
        ("home/safety", 2, vec!["x"]),
    ] {
        let (count, panel) = say(&mut broker, topic, AtMostOnce, "x");
        assert_eq!(count, clients, "{topic}");
        assert_eq!(panel, heard, "{topic}");
    }
}

/// The filter of a rule can itself be the filter of a subscription, or lie
/// above it. Such a subscription would bring nothing at all, and its SUBACK says
/// so.
#[test]
fn a_subscription_that_the_rules_refuse_as_a_whole_is_refused() {
    let mut broker = with_guest(house_rules());
    for filter in ["home/safe/#", "home/safe/code", "home/safe/+", "home/safe"] {
        assert!(!grants(&mut broker, filter), "{filter}");
        let (count, _) = say(&mut broker, "home/safe/code", AtLeastOnce, "1234");
        assert_eq!(count, 0, "{filter}");
    }
}

#[test]
fn a_retained_message_comes_only_to_those_who_may_hear_it() -> Result<(), ReasonCode> {
    let mut broker = with_guest(house_rules());
    broker.publish_local(HUB, &retained("home/door", "open"))?;
    broker.publish_local(HUB, &retained("home/safe/code", "1234"))?;
    let answer = broker.handle("panel", subscribe("home/#", AtMostOnce));
    assert_eq!(sent(&answer[1..], "panel"), ["open"]);

    broker.connect(signed_in("anna", hello("phone", 0)));
    let answer = broker.handle("phone", subscribe("home/#", AtMostOnce));
    let mut heard = sent(&answer[1..], "phone");
    heard.sort();
    assert_eq!(heard, ["1234", "open"]);
    Ok(())
}

#[test]
fn a_will_reaches_only_those_who_may_hear_it() {
    let mut broker = with_guest(house_rules());
    assert!(grants(&mut broker, "#"));
    broker.connect(signed_in("anna", hello("phone", 0)));
    broker.handle("phone", subscribe("#", AtMostOnce));
    broker.connect(ConnectV5 {
        will: Some(Will {
            topic: "home/safe/lock".to_owned(),
            payload: Bytes::from_static(b"gone"),
            qos: AtLeastOnce,
            retain: false,
            properties: vec![],
        }),
        ..hello("lock", 0)
    });
    let lost = broker.network_disconnect("lock");
    assert_eq!(sent(&lost, "panel"), NOTHING);
    assert_eq!(sent(&lost, "phone"), ["gone"]);
}

/// In a rule, too, "+" is one level and no more.
#[test]
fn a_rule_that_allows_one_level_does_not_allow_what_is_below_it() -> Result<(), ReasonCode> {
    let mut auth = Authenticator::default();
    auth.add_user("guest", b"pw");
    auth.allow("guest", AclAction::Subscribe, "home/+");
    let mut broker = with_guest(auth);
    broker.publish_local(HUB, &retained("home/door/battery", "low"))?;
    assert!(grants(&mut broker, "home/#"));
    let lines = ["home/door", "home/door/battery", "home"];
    let heard = lines.map(|topic| say(&mut broker, topic, AtMostOnce, topic).1);
    assert_eq!(heard, [vec!["home/door"], vec![], vec![]]);
    Ok(())
}

/// 5.0 §3.4.2.1, §3.5.2.1: 0x10, No matching subscribers. Who may not hear a
/// message is none, and nothing has been sent.
#[test]
fn the_publisher_learns_that_nobody_was_there_to_hear_it() {
    let mut broker = with_guest(house_rules());
    assert!(grants(&mut broker, "#"));
    broker.connect(signed_in("anna", hello("lock", 0)));
    let reason_code = ReasonCode::NoMatchingSubscribers;
    let properties = vec![];
    let publish = |qos, id| PacketV5::Publish(message("home/safe/lock", qos, Some(id), "open"));
    assert_eq!(
        broker.handle("lock", publish(AtLeastOnce, 7)),
        [send(
            "lock",
            PacketV5::PubAck(PubAckV5 {
                packet_id: 7,
                reason_code,
                properties: properties.clone(),
            })
        )]
    );
    assert_eq!(
        broker.handle("lock", publish(ExactlyOnce, 8)),
        [send(
            "lock",
            PacketV5::PubRec(PubRecV5 {
                packet_id: 8,
                reason_code,
                properties,
            })
        )]
    );
    assert_eq!(broker.metrics().messages_sent, 0);
    assert_eq!(broker.metrics().bytes_sent, 0);
}

/// A session belongs to a client identifier. Whoever connects with it has the
/// subscriptions, and is asked about with the user name of the connection that is
/// there now.
#[test]
fn whoever_continues_a_session_hears_what_that_user_may_hear() {
    for connection_is_lost in [true, false] {
        let mut broker = broker_with_a_session_of_anna();
        if connection_is_lost {
            broker.network_disconnect("panel");
        }
        for topic in ["home/safe/e", "home/door/f"] {
            say(&mut broker, topic, AtLeastOnce, topic);
        }
        let mut actions = broker.connect(signed_in("guest", hello("panel", 3600)));
        actions.retain(|action| !matches!(action, Action::Drop { .. }));
        assert_eq!(actions.first(), Some(&connack("panel", true, vec![])));
        // Of what had been sent, "c" has been received. There is nothing left of
        // it but the packet identifier.
        let f = if connection_is_lost {
            "#5 home/door/f"
        } else {
            "#6 home/door/f again"
        };
        assert_eq!(
            sent(&actions[1..], "panel"),
            ["release #3", "#2 home/door/b again", f]
        );
        let (count, heard) = say(&mut broker, "home/safe/g", AtLeastOnce, "g");
        assert_eq!((count, heard), (0, vec![]));
        let (count, heard) = say(&mut broker, "home/door/h", AtMostOnce, "h");
        assert_eq!((count, heard), (1, vec!["h".to_owned()]));
    }
}

/// "anna" is subscribed to "home/#" as "panel" for an hour, and has been sent
/// four messages, of which she has received the third.
fn broker_with_a_session_of_anna() -> Broker {
    let mut broker = Broker::new(BrokerConfig::default(), house_rules());
    broker.connect_local("hub");
    broker.connect(signed_in("anna", hello("panel", 3600)));
    broker.handle("panel", subscribe("home/#", ExactlyOnce));
    for (topic, qos) in [
        ("home/safe/a", AtLeastOnce),
        ("home/door/b", AtLeastOnce),
        ("home/safe/c", ExactlyOnce),
        ("home/safe/d", ExactlyOnce),
    ] {
        say(&mut broker, topic, qos, topic);
    }
    broker.handle("panel", pubrec(3, ReasonCode::Success));
    broker
}

/// They are for what comes from the network.
#[test]
fn the_rules_are_not_for_a_client_inside_the_process() -> Result<(), ReasonCode> {
    let mut broker = Broker::new(BrokerConfig::default(), Authenticator::default());
    broker.connect_local("hub");
    broker.publish_local(HUB, &retained("home/safe/code", "1234"))?;
    let answer = broker.handle(HUB, subscribe("#", AtLeastOnce));
    assert_eq!(sent(&answer[1..], HUB), ["1234"]);
    let (count, actions) =
        broker.publish_local(HUB, &message("home/safe/code", AtLeastOnce, None, "5678"))?;
    assert_eq!((count, sent(&actions, HUB)), (1, vec!["5678".to_owned()]));
    Ok(())
}
