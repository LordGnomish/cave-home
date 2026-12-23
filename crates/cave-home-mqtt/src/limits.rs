//! How much there may be of everything.
//!
//! How much of what repeats the decoders take in one control packet
//! ([`DecodeLimits`]); how much the broker keeps in its sessions
//! ([`SessionLimits`]) and of retained messages ([`RetainedLimits`]); and how many
//! connections the listeners take ([`ConnectionLimits`]).
//!
//! # One control packet
//!
//! Two things can repeat in a control packet as often as its size allows:
//! the properties of a property block that are allowed to repeat (MQTT 5.0
//! §2.2.2: User Property in every block, Subscription Identifier in a
//! PUBLISH), and the topic filters of a SUBSCRIBE or an UNSUBSCRIBE (5.0
//! §3.8.3 and §3.10.3, 3.1.1 §3.8.3 and §3.10.3). Decoding makes a list
//! entry of each, and an entry takes more room than its bytes did in the
//! frame. [`DecodeLimits`] bounds both lists, and the decoders stop at a
//! limit: nothing behind the last entry they take is decoded.
//!
//! The standards have no such limits. A packet above one is not malformed;
//! it exceeds a limit of this implementation, for which 5.0 has the Reason
//! Code 0x97, Quota exceeded: "An implementation or administrative imposed
//! limit has been exceeded" (5.0 §3.2.2.2, §3.14.2.1). 3.1.1 has no code for
//! it; a server closes the connection (3.1.1 §4.8).
//!
//! # The sessions
//!
//! What the broker keeps for a client is its session (5.0 and 3.1.1 §4.1).
//! Most of it is messages at `QoS` 1 and 2 that the client has not
//! acknowledged yet, and how many of them come to be there is up to other
//! clients. How many sessions there are is up to every client that asks for
//! its session to be kept while it is away. Both standards leave the limits to
//! the server: "The storage capabilities of Client and Server implementations
//! will of course have limits in terms of capacity" (5.0 §4.1.1, 3.1.1 §4.1).
//!
//! # The retained messages
//!
//! The last message of a topic, if it was to be retained, belongs to no session
//! (5.0 §4.1, 3.1.1 §3.1.2.4) and does not go with one. It is kept for whoever
//! subscribes to the topic later (5.0 and 3.1.1 §3.3.1.3), and how many topics
//! there are is up to everybody who publishes. The standards set no limit here
//! either. What happens at the limit of this implementation is in
//! [`broker::retain`](crate::broker::retain).
//!
//! # The connections
//!
//! Every network connection takes a file descriptor and two tasks, whether or
//! not anything is said on it. The numbers belong to the listeners; the broker
//! core knows of no connections.

/// The most properties in one property block unless set otherwise: 256.
///
/// The standard defines at most 17 different properties for one block (the
/// CONNACK, 5.0 §3.2.2.3); what goes beyond that are User Properties, and
/// in a PUBLISH one Subscription Identifier for each subscription it
/// matched.
pub const DEFAULT_MAX_PROPERTIES: usize = 256;

/// The most topic filters in one SUBSCRIBE or UNSUBSCRIBE unless set
/// otherwise: 1024.
///
/// Clients that subscribe in bulk send several hundred topic filters in one
/// packet; the limit is well above that.
pub const DEFAULT_MAX_TOPIC_FILTERS: usize = 1024;

/// What the decoders take in one control packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeLimits {
    /// The most properties in one property block. The property block of a
    /// CONNECT and its Will Properties are two blocks.
    pub max_properties: usize,
    /// The most topic filters in one SUBSCRIBE or UNSUBSCRIBE.
    pub max_topic_filters: usize,
}

impl DecodeLimits {
    /// [`DEFAULT_MAX_PROPERTIES`] and [`DEFAULT_MAX_TOPIC_FILTERS`]: the
    /// limits of the decode functions that are not given any.
    pub const DEFAULT: Self = Self {
        max_properties: DEFAULT_MAX_PROPERTIES,
        max_topic_filters: DEFAULT_MAX_TOPIC_FILTERS,
    };
}

impl Default for DecodeLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// How many messages at `QoS` 1 and 2 are under way to a client at a time
/// unless set otherwise: 100.
///
/// A message is under way from its PUBLISH to its last acknowledgement, which
/// takes a round trip on the network at `QoS` 1 and two at `QoS` 2. So a client
/// can be sent this many messages in every round trip: 1000 in a second when a
/// round trip takes a tenth of one, which is a slow connection. Two hundred
/// devices that report once a second are a fifth of that. And when a
/// connection is lost, these messages are what is sent a second time, and no
/// more.
pub const DEFAULT_MAX_IN_FLIGHT: u16 = 100;

/// How much memory the messages that are under way to a client may take unless
/// set otherwise: 8 MiB.
///
/// They come again all at once when the client comes back to its session, and
/// have to fit into the queue of its connection then. This is half of what the
/// listeners queue for one connection by default; the other half is left for
/// everything else the client is sent meanwhile.
pub const DEFAULT_MAX_IN_FLIGHT_BYTES: usize = 8 * 1024 * 1024;

/// How many messages wait for a client unless set otherwise: 10 000.
///
/// At the limit the messages go first that a newer one on the same topic
/// replaces ([`broker::outgoing`](crate::broker::outgoing)). So a client that is
/// subscribed to fewer topics than this gets the last message of every one of
/// them, however long it was away. 10 000 topics are those of two hundred
/// devices with fifty topics each.
pub const DEFAULT_MAX_WAITING_MESSAGES: usize = 10_000;

/// How much memory the messages that wait for a client may take unless set
/// otherwise: 16 MiB.
///
/// It is as much as the listeners queue for one connection by default, so the
/// retained messages a new subscription matches find as much room at `QoS` 1
/// and 2, where they wait here, as at `QoS` 0, where they wait there. 10 000
/// messages have it when they take 1.6 kilobytes each.
pub const DEFAULT_MAX_WAITING_BYTES: usize = 16 * 1024 * 1024;

/// How many sessions are stored for clients that are away unless set otherwise:
/// 1000.
///
/// When the power of a home comes back, or its network, all of its devices
/// have been away, and each is to find its session. 1000 sessions are those of
/// two hundred devices five times over. A device or an app that makes up a new
/// client identifier each time it connects leaves a session behind each time;
/// those are the ones that end when there are more, as nobody comes back to
/// them.
pub const DEFAULT_MAX_STORED_SESSIONS: usize = 1000;

/// How much memory all sessions together may take that are stored for clients
/// that are away, unless set otherwise: 256 MiB.
///
/// Each of them can take 24 MiB, and 1000 are stored, which would be three
/// times the memory of the smallest hub, 8 GB. This is a thirty-second of it.
/// Two hundred devices that are away at the same time have 1.3 MiB each, about
/// 1500 messages.
pub const DEFAULT_MAX_STORED_BYTES: usize = 256 * 1024 * 1024;

/// How many subscriptions a session may have unless set otherwise: 4096.
///
/// A program that shows the whole home and subscribes to every single thing
/// needs ten for each of two hundred devices, 2000. This is twice that. With
/// every message the broker looks at every subscription, so an endless number
/// would be felt by everybody.
pub const DEFAULT_MAX_SUBSCRIPTIONS: usize = 4096;

/// How much memory the subscriptions of a session may take unless set otherwise:
/// 1 MiB.
///
/// A topic filter can have 65 535 bytes, and 4096 of these would be 256 MiB for
/// one client. With 1 MiB they can have 190 bytes each, which is far more than
/// topics have.
pub const DEFAULT_MAX_SUBSCRIPTION_BYTES: usize = 1024 * 1024;

/// How many messages at `QoS` 2 a client may leave unreleased unless set
/// otherwise: 65 535, as many as there are packet identifiers.
///
/// Of each the broker keeps the packet identifier from the PUBLISH to the PUBREL,
/// in memory and on disk. That is two bytes: 128 KiB for a client that leaves all
/// of them, where the messages that wait for one may take 16 MiB. A lower number
/// has to be told to the clients (5.0 §3.2.2.3.3), and those of version 3.1.1
/// cannot be told; some of them send everything they have at once, and would lose
/// their connection for it. A home gains little by that, so this is the number a
/// client may count on when it is told nothing. Whoever wants a lower one leaves
/// enough for a round trip on the network: 1000, for example.
pub const DEFAULT_RECEIVE_MAXIMUM: u16 = u16::MAX;

/// What the broker keeps in its sessions at most.
///
/// It is told with
/// [`Broker::set_session_limits`](crate::broker::Broker::set_session_limits).
/// The limits on what is stored are for all clients together that are away, and
/// the others for each client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionLimits {
    /// The most messages at `QoS` 1 and 2 that are under way to the client at a
    /// time: sent, and not completely acknowledged. A client that takes fewer
    /// says so (Receive Maximum, 5.0 §3.1.2.11.3), and the smaller number
    /// counts. 0 is taken as 1.
    pub max_in_flight: u16,
    /// The most memory these messages take together, in bytes: their topic
    /// names, payloads and properties, and what is needed to keep them. A
    /// single message is under way whatever its size.
    pub max_in_flight_bytes: usize,
    /// The most messages at `QoS` 1 and 2 that wait for the client to be sent,
    /// whether it is connected or not. Which ones are dropped at the limit is
    /// in [`broker::outgoing`](crate::broker::outgoing). The newest one is not,
    /// so 0 is the same as 1.
    pub max_waiting_messages: usize,
    /// The most memory these messages take together, in bytes, counted in the
    /// same way. A single message waits whatever its size.
    pub max_waiting_bytes: usize,
    /// The most sessions that are stored for clients that are away. When there
    /// is one more, the one whose client has been away longest ends (5.0
    /// §4.1.1). 0 is taken as 1.
    pub max_stored_sessions: usize,
    /// The most memory the messages in these sessions take together, in bytes,
    /// those that were under way when the client left among them. Above it the
    /// session ends that takes the most.
    pub max_stored_bytes: usize,
    /// The most subscriptions a session has. One more is refused, with 0x97,
    /// Quota exceeded (5.0 §3.9.3), or 0x80, Failure (3.1.1 §3.9.3).
    pub max_subscriptions: usize,
    /// The most memory these take together, in bytes: 32 for each, its topic
    /// filter, and 32 for the allocation of that.
    pub max_subscription_bytes: usize,
    /// The most messages at `QoS` 2 a client leaves unreleased on one
    /// connection (Receive Maximum, 5.0 §3.2.2.3.3). Its connection ends with one
    /// more, with 0x93, Receive Maximum exceeded (5.0 §3.3.4), or without a
    /// packet (3.1.1 §4.8). 0 is taken as 1.
    ///
    /// Whoever drives the broker core tells the client: the listeners do, with
    /// the CONNACK.
    pub receive_maximum: u16,
}

impl SessionLimits {
    /// The limits of a broker that has not been given others.
    pub const DEFAULT: Self = Self {
        max_in_flight: DEFAULT_MAX_IN_FLIGHT,
        max_in_flight_bytes: DEFAULT_MAX_IN_FLIGHT_BYTES,
        max_waiting_messages: DEFAULT_MAX_WAITING_MESSAGES,
        max_waiting_bytes: DEFAULT_MAX_WAITING_BYTES,
        max_stored_sessions: DEFAULT_MAX_STORED_SESSIONS,
        max_stored_bytes: DEFAULT_MAX_STORED_BYTES,
        max_subscriptions: DEFAULT_MAX_SUBSCRIPTIONS,
        max_subscription_bytes: DEFAULT_MAX_SUBSCRIPTION_BYTES,
        receive_maximum: DEFAULT_RECEIVE_MAXIMUM,
    };
}

impl Default for SessionLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// How many retained messages are kept unless set otherwise: 10 000.
///
/// As many as wait for one client ([`DEFAULT_MAX_WAITING_MESSAGES`]), so that one
/// that subscribes to everything can be sent all of them. They are the last
/// messages of two hundred devices with fifty topics each.
pub const DEFAULT_MAX_RETAINED_MESSAGES: usize = DEFAULT_MAX_WAITING_MESSAGES;

/// How much memory the retained messages may take unless set otherwise: 16 MiB.
///
/// As much as waits for one client ([`DEFAULT_MAX_WAITING_BYTES`]) and as the
/// listeners queue for one connection, for the same reason. Two hundred devices
/// have 80 kilobytes each: the states of all of them take little, and there is
/// room for the last picture of a camera.
pub const DEFAULT_MAX_RETAINED_BYTES: usize = DEFAULT_MAX_WAITING_BYTES;

/// How many retained messages the broker keeps at most.
///
/// It is told with
/// [`Broker::set_retained_limits`](crate::broker::Broker::set_retained_limits).
/// What happens at the limit is in [`broker::retain`](crate::broker::retain).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetainedLimits {
    /// The most messages, and so the most topics that have one. With 0 none is
    /// kept.
    pub max_messages: usize,
    /// The most memory they take together, in bytes: their topic names,
    /// payloads and properties, and what is needed to keep them. A sixteenth of
    /// it is for messages on topics that have one already.
    pub max_bytes: usize,
}

impl RetainedLimits {
    /// The limits of a broker that has not been given others.
    pub const DEFAULT: Self = Self {
        max_messages: DEFAULT_MAX_RETAINED_MESSAGES,
        max_bytes: DEFAULT_MAX_RETAINED_BYTES,
    };
}

impl Default for RetainedLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// How many network connections there are at a time unless set otherwise: 512.
///
/// Two hundred devices have one each, and once more when they have lost it and
/// the server has not noticed; a hundred are left for the apps. Linux gives a
/// program 1024 file descriptors unless it asks for more (`RLIMIT_NOFILE`), and
/// the hub needs some of them for other things.
pub const DEFAULT_MAX_CONNECTIONS: usize = 512;

/// How many of them come from one address unless set otherwise: 256, half of all.
///
/// Whatever one device does, there is room for the others. It is not less because
/// a whole home can have one address: behind a second router, or when the hub runs
/// in a container.
pub const DEFAULT_MAX_CONNECTIONS_PER_ADDRESS: usize = DEFAULT_MAX_CONNECTIONS / 2;

/// How many network connections the listeners of a server have at a time, all of
/// them together. What happens above that is said at
/// `runtime::Server::with_max_connections`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnectionLimits {
    /// The most connections. 0 is taken as 1.
    pub max_connections: usize,
    /// The most connections from one address. 0 is taken as 1.
    pub max_per_address: usize,
}

impl ConnectionLimits {
    /// The limits of a server that has not been given others.
    pub const DEFAULT: Self = Self {
        max_connections: DEFAULT_MAX_CONNECTIONS,
        max_per_address: DEFAULT_MAX_CONNECTIONS_PER_ADDRESS,
    };
}

impl Default for ConnectionLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}
