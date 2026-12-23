// SPDX-License-Identifier: Apache-2.0
//! How many retained messages the broker keeps, without sockets.
//!
//! The retained message of a topic is the last one that was published on it
//! with RETAIN 1 (5.0 and 3.1.1 §3.3.1.3). It is there for whoever subscribes
//! later, and stays when its publisher is gone for good: only a message on the
//! same topic takes its place. How many topics there are is up to everybody who
//! publishes, so there is a limit on their number and on their memory.
//!
//! At the limit a message on a new topic goes to those who are subscribed, and is
//! not kept. The topics that are there already go on as before. With the
//! default limits a client that subscribes to everything can be sent all of it.

use bytes::Bytes;
use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Action, Broker, BrokerConfig};
use cave_home_mqtt::limits::{
    DEFAULT_MAX_RETAINED_BYTES, DEFAULT_MAX_RETAINED_MESSAGES, RetainedLimits, SessionLimits,
};
use cave_home_mqtt::packet::QoS::{self, AtLeastOnce, AtMostOnce, ExactlyOnce};
use cave_home_mqtt::v5::packet::{
    ConnectV5, PacketV5, PubAckV5, PubCompV5, PubRecV5, PublishV5, RetainHandling, SubscribeV5,
    SubscriptionV5, Will,
};
use cave_home_mqtt::v5::property::Property;
use cave_home_mqtt::v5::reason::ReasonCode;
use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;
use std::time::{Duration, Instant};

type TestResult = Result<(), ReasonCode>;

/// So many messages are kept by default.
const MESSAGES: usize = 10_000;

const MIB: usize = 1024 * 1024;

/// The client inside the process that publishes.
const HUB: &str = "$local/hub";

struct Home {
    broker: Broker,
}

fn message(topic: &str, qos: QoS, payload: impl Into<Bytes>) -> PublishV5 {
    PublishV5 {
        topic: topic.to_owned(),
        qos,
        retain: true,
        dup: false,
        packet_id: None,
        properties: vec![],
        payload: payload.into(),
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

fn connect(client_id: &str) -> ConnectV5 {
    ConnectV5 {
        client_id: client_id.to_owned(),
        clean_start: true,
        keep_alive_secs: 0,
        properties: vec![],
        will: None,
        username: None,
        password: None,
    }
}

impl Home {
    /// A broker that anyone may use.
    fn new() -> Self {
        let mut auth = Authenticator::default();
        auth.set_anonymous(true);
        auth.set_default_allow(true);
        let mut broker = Broker::new(BrokerConfig::default(), auth);
        broker.connect_local("hub");
        Self { broker }
    }

    /// Publish `message`. Returns how many clients it is for.
    fn publish(&mut self, message: &PublishV5) -> Result<usize, ReasonCode> {
        let (clients, _) = self.broker.publish_local(HUB, message)?;
        Ok(clients)
    }

    /// Publish `payload` on `topic`, to be retained.
    fn say(&mut self, topic: &str, payload: impl Into<Bytes>) -> TestResult {
        self.publish(&message(topic, AtLeastOnce, payload))?;
        Ok(())
    }

    /// Publish on so many topics that no message on a new one is kept any more.
    fn fill(&mut self) -> TestResult {
        for number in 0..MESSAGES {
            self.say(&format!("state/{number}"), "on")?;
        }
        Ok(())
    }

    /// What somebody is sent who subscribes to `filter` now.
    fn kept(&mut self, filter: &str) -> BTreeMap<String, Bytes> {
        const READER: &str = "$local/reader";
        self.broker.connect_local("reader");
        let actions = self.broker.handle(READER, subscribe(filter, AtMostOnce));
        self.broker.network_disconnect(READER);
        let messages = actions.into_iter().filter_map(|action| match action {
            Action::Send {
                packet: PacketV5::Publish(message),
                ..
            } => Some((message.topic, message.payload)),
            _ => None,
        });
        messages.collect()
    }

    /// The payload that is kept for `topic`.
    fn kept_on(&mut self, topic: &str) -> Option<Bytes> {
        self.kept(topic).remove(topic)
    }

    /// The client `client_id` is sent `actions`, acknowledges everything, and is
    /// sent more, until nothing comes any more. How many messages that were.
    fn read(&mut self, client_id: &str, actions: Vec<Action>) -> usize {
        let mut coming = VecDeque::from(actions);
        let mut read = 0;
        while let Some(action) = coming.pop_front() {
            let Action::Send { packet, .. } = action else {
                continue;
            };
            let reason_code = ReasonCode::Success;
            let properties = vec![];
            let answer = match packet {
                PacketV5::Publish(message) => {
                    read += 1;
                    match (message.qos, message.packet_id) {
                        (AtLeastOnce, Some(packet_id)) => PacketV5::PubAck(PubAckV5 {
                            packet_id,
                            reason_code,
                            properties,
                        }),
                        (ExactlyOnce, Some(packet_id)) => PacketV5::PubRec(PubRecV5 {
                            packet_id,
                            reason_code,
                            properties,
                        }),
                        _ => continue,
                    }
                }
                PacketV5::PubRel(release) => PacketV5::PubComp(PubCompV5 {
                    packet_id: release.packet_id,
                    reason_code,
                    properties,
                }),
                _ => continue,
            };
            coming.extend(self.broker.handle(client_id, answer));
        }
        read
    }
}

#[test]
fn ten_thousand_topics_have_a_retained_message_and_no_more() -> TestResult {
    let mut home = Home::new();
    home.fill()?;
    assert_eq!(home.broker.retained_count(), MESSAGES);
    home.say("new", "on")?;
    assert_eq!(home.broker.retained_count(), MESSAGES);
    assert_eq!(home.kept_on("new"), None);

    // What is there goes on.
    for topic in ["state/0", "state/9999"] {
        assert_eq!(home.kept_on(topic), Some(Bytes::from_static(b"on")));
        home.say(topic, "off")?;
        assert_eq!(home.kept_on(topic), Some(Bytes::from_static(b"off")));
    }
    assert_eq!(home.broker.retained_count(), MESSAGES);

    // An empty message removes one, and there is room for another one.
    home.say("state/5", "")?;
    assert_eq!(home.broker.retained_count(), MESSAGES - 1);
    for (topic, kept) in [("new", true), ("newer", false), ("state/5", false)] {
        home.say(topic, "on")?;
        assert_eq!(home.kept_on(topic).is_some(), kept, "{topic}");
    }
    Ok(())
}

#[test]
fn how_many_are_kept_can_be_set() -> TestResult {
    assert_eq!(DEFAULT_MAX_RETAINED_MESSAGES, MESSAGES);
    assert_eq!(DEFAULT_MAX_RETAINED_BYTES, 16 * MIB);
    // As many as wait for one client, which is therefore sent all of them.
    let of_a_client = SessionLimits::DEFAULT;
    assert_eq!(of_a_client.max_waiting_messages, MESSAGES);
    assert_eq!(of_a_client.max_waiting_bytes, 16 * MIB);

    let default = RetainedLimits::DEFAULT;
    assert_eq!(Home::new().broker.retained_limits(), default);
    // Each of these messages counts as 552 bytes, twice 33 for the topic name
    // and 65 for the payload.
    let one = 552 + 2 * 33 + 65;
    let messages = |max_messages| RetainedLimits {
        max_messages,
        ..default
    };
    // One of sixteen parts is not for messages on new topics.
    let bytes = |max_bytes| RetainedLimits {
        max_bytes,
        ..default
    };
    for (limits, kept) in [
        (messages(3), 3),
        (messages(1), 1),
        (messages(0), 0),
        (bytes(16 * one), 15),
        // The sixteenth part is rounded down.
        (bytes(16 * one - 1), 15),
        (bytes(16 * one - 2), 14),
        (bytes(1), 0),
        (bytes(0), 0),
    ] {
        let mut home = Home::new();
        home.broker.set_retained_limits(limits);
        assert_eq!(home.broker.retained_limits(), limits);
        for topic in 'a'..='z' {
            home.say(&topic.to_string(), "1")?;
        }
        let topics: String = home.kept("#").into_keys().collect();
        assert_eq!(topics, "abcdefghijklmnopqrstuvwxyz"[..kept], "{limits:?}");
        let dropped = home.broker.metrics().retained_dropped;
        assert_eq!(dropped, 26 - kept as u64, "{limits:?}");
    }
    Ok(())
}

/// Until there is another message on its topic, which has to fit.
#[test]
fn what_is_kept_already_stays_when_less_is_to_be_kept() -> TestResult {
    let mut home = Home::new();
    for topic in ["a", "b", "c"] {
        home.say(topic, "1")?;
    }
    home.broker.set_retained_limits(RetainedLimits {
        max_messages: 2,
        ..RetainedLimits::DEFAULT
    });
    home.say("a", "2")?;
    home.say("d", "2")?;
    let kept: Vec<_> = home.kept("#").into_iter().collect();
    let kept: Vec<_> = kept
        .iter()
        .map(|(topic, last)| (&**topic, &**last))
        .collect();
    assert_eq!(kept, [("a", &b"2"[..]), ("b", b"1"), ("c", b"1")]);
    home.broker.set_retained_limits(RetainedLimits {
        max_bytes: 0,
        ..RetainedLimits::DEFAULT
    });
    home.say("a", "3")?;
    assert!(home.kept("#").into_keys().eq(["b", "c"]));
    Ok(())
}

/// The publisher is not told: it would take its message for one that went to
/// nobody. The Reason Codes are those of any other message (5.0 §3.4.2.1).
#[test]
fn a_message_that_is_not_kept_goes_to_the_subscribers_all_the_same() -> TestResult {
    let mut home = Home::new();
    home.fill()?;
    home.broker.connect(connect("panel"));
    home.broker.handle("panel", subscribe("new/+", AtMostOnce));
    home.broker.connect(connect("sensor"));
    for (topic, clients, reason_code) in [
        ("new/1", 1, ReasonCode::Success),
        ("other/1", 0, ReasonCode::NoMatchingSubscribers),
    ] {
        let publish = PublishV5 {
            packet_id: Some(7),
            ..message(topic, AtLeastOnce, "on")
        };
        let mut actions = home.broker.handle("sensor", PacketV5::Publish(publish));
        let puback = PacketV5::PubAck(PubAckV5 {
            packet_id: 7,
            reason_code,
            properties: vec![],
        });
        let client_id = "sensor".to_owned();
        let packet = puback;
        assert_eq!(actions.pop(), Some(Action::Send { client_id, packet }));
        assert_eq!(home.read("panel", actions), clients, "{topic}");
        assert_eq!(home.kept_on(topic), None);
    }
    Ok(())
}

/// A Will is a message like any other here, too.
#[test]
fn a_will_is_kept_only_where_there_is_room() -> TestResult {
    let mut home = Home::new();
    home.fill()?;
    home.broker.connect(connect("panel"));
    home.broker.handle("panel", subscribe("gone/+", AtMostOnce));
    for (topic, kept) in [("gone/lamp", false), ("state/7", true)] {
        home.broker.connect(ConnectV5 {
            will: Some(Will {
                topic: topic.to_owned(),
                payload: Bytes::from_static(b"gone"),
                qos: AtLeastOnce,
                retain: true,
                properties: vec![],
            }),
            ..connect("lamp")
        });
        let actions = home.broker.network_disconnect("lamp");
        assert_eq!(home.read("panel", actions), usize::from(!kept), "{topic}");
        let said = home.kept_on(topic);
        assert_eq!(said.is_some_and(|said| said == "gone"), kept, "{topic}");
    }
    Ok(())
}

/// Whoever keeps a log is told once, and not for every message.
#[test]
fn the_first_client_that_finds_no_room_is_named() -> TestResult {
    const HALF: usize = 5;
    let mut home = Home::new();
    home.broker.set_retained_limits(RetainedLimits {
        max_messages: 2 * HALF,
        ..RetainedLimits::DEFAULT
    });
    let hub = Some(HUB.to_owned());
    for round in 1..=2 {
        for number in 0..2 * HALF {
            home.say(&format!("state/{number}"), "on")?;
        }
        assert_eq!(home.broker.take_full_retained(), None);
        // The sensor finds no room, and then the hub.
        home.broker.connect(connect("sensor"));
        let publish = PacketV5::Publish(message("new/0", AtMostOnce, "on"));
        home.broker.handle("sensor", publish);
        home.say("new/1", "on")?;
        let first = home.broker.take_full_retained();
        assert_eq!(first.as_deref(), Some("sensor"), "round {round}");
        // From then on nobody, although there is a place now and then.
        for number in 0..2 * HALF {
            home.say("state/0", "")?;
            home.say(&format!("new/{number}"), "on")?;
            home.say(&format!("newer/{number}"), "on")?;
            home.say(&format!("new/{number}"), "")?;
            home.say("state/0", "on")?;
        }
        assert_eq!(home.broker.take_full_retained(), None, "round {round}");
        // Until half of the room has been free.
        for number in 0..HALF {
            home.say(&format!("state/{number}"), "")?;
        }
    }
    home.fill()?;
    assert_eq!(home.broker.take_full_retained(), hub);
    Ok(())
}

/// 16 MiB are kept. A sixteenth of that is not for messages on new topics, but
/// for those that are there and get longer.
#[test]
fn large_messages_are_kept_as_far_as_the_memory_goes() -> TestResult {
    let mut home = Home::new();
    let picture = |size: usize| vec![0x5a; size];
    for camera in 0..64 {
        home.say(&format!("camera/{camera}"), picture(MIB))?;
    }
    assert_eq!(home.broker.retained_count(), 14);
    // Something smaller still has room.
    home.say("lamp", "on")?;
    assert_eq!(home.broker.retained_count(), 15);

    // Another picture of this camera takes the place of the last one, and with
    // a longer one more than fifteen sixteenths are taken.
    home.say("camera/3", picture(2 * MIB))?;
    assert_eq!(
        home.kept_on("camera/3").map(|last| last.len()),
        Some(2 * MIB)
    );
    home.say("door", "open")?;
    assert_eq!(home.kept_on("door"), None);
    home.say("lamp", "is on")?;
    assert_eq!(home.kept_on("lamp"), Some(Bytes::from_static(b"is on")));

    // This one does not fit. The one before it is not the last one any more,
    // so nothing is kept for the topic.
    home.say("camera/3", picture(4 * MIB))?;
    assert_eq!(home.kept_on("camera/3"), None);
    assert_eq!(home.broker.retained_count(), 14);
    home.say("door", "open")?;
    assert_eq!(home.kept_on("door"), Some(Bytes::from_static(b"open")));
    Ok(())
}

/// A sensor that reports 9.9 and then 10.0 does not lose its place to a device
/// that thinks up new topics all the time.
#[test]
fn a_topic_that_is_there_keeps_its_place_while_messages_change_their_length() -> TestResult {
    let mut home = Home::new();
    let config = |extra: usize| vec![0x5a; 8000 + extra];
    let mut sensors = 0;
    loop {
        home.say(&format!("sensor/{sensors}"), config(0))?;
        if home.broker.retained_count() == sensors {
            break;
        }
        sensors += 1;
        assert!(sensors < MESSAGES, "there is a limit on the memory");
    }
    for round in [100, 300, 0, 200] {
        for sensor in 0..sensors {
            let extra = (round + sensor) % 400;
            home.say(&format!("sensor/{sensor}"), config(extra))?;
            home.say(&format!("new/{round}/{sensor}"), "on")?;
        }
        let kept = home.kept("sensor/+");
        assert_eq!(kept.len(), sensors, "round {round}");
    }
    Ok(())
}

/// Nothing is dropped on the way, and no more than the listeners queue for one
/// connection is sent at once.
#[test]
fn whoever_subscribes_to_everything_is_sent_all_of_it() -> TestResult {
    for (topics, size) in [(4 * MESSAGES, 10), (4 * MESSAGES, 1500), (100, MIB)] {
        for qos in [AtMostOnce, AtLeastOnce, ExactlyOnce] {
            let mut home = Home::new();
            for number in 0..topics {
                let topic = format!("sensor/{number}/temperature");
                home.publish(&message(&topic, qos, vec![0x5a; size]))?;
            }
            let kept = home.broker.retained_count();
            assert_eq!(home.kept("#").len(), kept);
            home.broker.connect(connect("panel"));
            let actions = home.broker.handle("panel", subscribe("#", qos));
            let read = home.read("panel", actions);
            assert_eq!(read, kept, "{topics} of {size} bytes at {qos:?}");
        }
    }
    Ok(())
}

/// Message Expiry Interval, 5.0 §3.3.2.3.3.
#[test]
fn a_message_that_expires_makes_room() -> TestResult {
    let mut home = Home::new();
    let start = Instant::now();
    home.broker.advance(start);
    for number in 0..MESSAGES {
        let mut state = message(&format!("state/{number}"), AtLeastOnce, "on");
        if number < 10 {
            state.properties.push(Property::MessageExpiryInterval(60));
        }
        home.publish(&state)?;
    }
    home.say("new", "on")?;
    assert_eq!(home.kept_on("new"), None);
    home.broker.advance(start + Duration::from_secs(60));
    for number in 0..11 {
        let topic = format!("new/{number}");
        home.say(&topic, "on")?;
        assert_eq!(home.kept_on(&topic).is_some(), number < 10, "{topic}");
    }
    Ok(())
}

/// Filters that overlap bring a message once each (§3.8.4). There are as many
/// second copies as have room, and what is left out is counted. At `QoS` 0 every
/// message is there once.
#[test]
fn second_copies_are_made_only_as_far_as_there_is_room_for_them() {
    // 16 MiB is room for some 1500 of these messages.
    second_copies(DEFAULT_MAX_RETAINED_MESSAGES, 1000..1700);
    second_copies(100, 100..101);
}

fn second_copies(max_waiting_messages: usize, expected: Range<usize>) {
    const TOPICS: usize = 1000;
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    let mut broker = Broker::new(BrokerConfig::default(), auth);
    broker.set_session_limits(SessionLimits {
        max_waiting_messages,
        ..SessionLimits::DEFAULT
    });
    broker.connect_local("hub");
    let picture = Bytes::from(vec![0x5a; 10_000]);
    for number in 0..TOPICS {
        let topic = format!("a/a/a/a/a/a/{number}");
        broker.handle(
            HUB,
            PacketV5::Publish(message(&topic, AtMostOnce, picture.clone())),
        );
    }
    broker.connect(connect("panel"));
    // Each of the six levels as it is, or as whatever it is.
    let filters = (0..64_u32).map(|number| {
        let levels = (0..6).map(|level| if number >> level & 1 == 1 { "a" } else { "+" });
        levels.chain(["+"]).collect::<Vec<_>>().join("/")
    });
    let subscriptions = filters.map(|topic_filter| SubscriptionV5 {
        topic_filter,
        qos: AtLeastOnce,
        no_local: false,
        retain_as_published: false,
        retain_handling: RetainHandling::SendOnSubscribe,
    });
    let before = broker.metrics().deliveries_dropped;
    let actions = broker.handle(
        "panel",
        PacketV5::Subscribe(SubscribeV5 {
            packet_id: 1,
            properties: vec![],
            subscriptions: subscriptions.collect(),
        }),
    );
    let mut topics = BTreeMap::new();
    for action in &actions {
        if let Action::Send {
            packet: PacketV5::Publish(message),
            ..
        } = action
        {
            *topics.entry(&message.topic).or_insert(0_usize) += 1;
        }
    }
    assert_eq!(topics.len(), TOPICS);
    let copies = topics.values().sum::<usize>() - TOPICS;
    assert!(expected.contains(&copies), "{copies}");
    let left_out = broker.metrics().deliveries_dropped - before;
    assert_eq!(left_out, (63 * TOPICS - copies) as u64);
}
