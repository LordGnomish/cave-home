//! The cave-home MQTT broker decision core — I/O-free.
//!
//! Everything here is pure: packets in, [`Action`]s out. The async TCP /
//! WebSocket / TLS listeners (behind the `runtime` feature) drive this
//! core but contain no protocol logic, which keeps the broker fully
//! unit-testable without sockets.
//!
//! It has no clock either. Whoever drives it tells it the time
//! ([`Broker::advance`]), and it says when it wants to be told again
//! ([`Broker::next_due`]).
//!
//! Nor does it have files. When somebody keeps what it knows, for after a power
//! cut or an update, it says what has changed ([`kept`]).

pub mod auth;
mod away;
pub(crate) mod expiry;
pub mod hooks;
pub mod kept;
pub mod outgoing;
pub mod retain;
pub mod session;
pub mod topic;

use crate::broker::auth::{AclAction, Authenticator};
use crate::broker::away::Away;
use crate::broker::expiry::set_time_left;
use crate::broker::hooks::{BrokerHook, PublishDecision, PublishEvent};
use crate::broker::kept::{
    Change, Changes, Clock, Kept, KeptClient, KeptLeave, KeptMessage, KeptProgress, KeptSession,
    KeptWill, Pressing,
};
use crate::broker::outgoing::{Intake, Outgoing};
use crate::broker::retain::{RetainedMessage, RetainedStore, memory_of};
use crate::broker::session::{Noted, Session};
use crate::broker::topic::{topic_matches, valid_topic_filter, valid_topic_name};
use crate::limits::{RetainedLimits, SessionLimits};
use crate::metrics::BrokerMetrics;
use crate::packet::QoS;
use crate::v5::packet::{
    ConnAckV5, ConnectV5, DisconnectV5, PacketV5, PubAckV5, PubCompV5, PubRecV5, PubRelV5,
    PublishV5, RetainHandling, SubAckV5, SubscribeV5, SubscriptionV5, UnsubAckV5, UnsubscribeV5,
    Will,
};
use crate::v5::property::Property;
use crate::v5::reason::ReasonCode;
use bytes::Bytes;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::num::{NonZeroU16, NonZeroU32};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Broker-wide capabilities advertised in CONNACK and applied to `QoS` /
/// retain handling.
#[derive(Clone, Debug)]
pub struct BrokerConfig {
    /// §3.2.2.3.4 — the maximum `QoS` the server accepts/grants.
    pub max_qos: QoS,
    /// §3.2.2.3.5 — whether RETAIN is supported.
    pub retain_available: bool,
}

impl Default for BrokerConfig {
    fn default() -> Self {
        Self {
            max_qos: QoS::ExactlyOnce,
            retain_available: true,
        }
    }
}

/// A side effect the runtime must perform. The decision core never does
/// I/O itself; it returns these for the transport layer to apply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Write `packet` to the connection bound to `client_id`.
    Send { client_id: String, packet: PacketV5 },
    /// Close the connection bound to `client_id` (e.g. session takeover).
    Drop {
        client_id: String,
        reason: ReasonCode,
    },
}

/// How the client identifier of every client inside the process begins
/// ([`Broker::connect_local`]): the one called `hub` is `$local/hub`.
///
/// Those of a user who shares its sign-in with nobody begin with it as well here
/// ([`auth::Rights::is_alone`]).
///
/// These identifiers are not for the network. A CONNECT that names one is
/// refused with Reason Code 0x85, Client Identifier not valid (5.0 §3.1.3.1
/// `[MQTT-3.1.3-8]`; return code 0x02 in 3.1.1, `[MQTT-3.1.3-9]`), whether
/// or not there is such a client. A server has to take every identifier of
/// 1 to 23 letters and digits (`[MQTT-3.1.3-5]` in both versions); none of
/// these is one, so no device loses an identifier it is entitled to.
pub const LOCAL_CLIENT_PREFIX: &str = "$local/";

/// What has changed since it was last handed out ([`Broker::take_changes`]).
/// What the sessions and the retained messages know themselves is there.
#[derive(Default)]
struct News {
    /// The clients whose session has changed.
    sessions: BTreeSet<String>,
    /// The clients whose session was handed out and has ended.
    ended: BTreeSet<String>,
    /// The clients whose Will has changed.
    wills: BTreeSet<String>,
    /// The clients that had a Will when it was last handed out.
    noted_wills: HashSet<String>,
    /// How soon it has to be on disk, once somebody has not asked yet.
    pressing: Option<Pressing>,
    /// How many portions have been handed out since the last one that was
    /// complete.
    portions: u32,
}

/// Whom a message is for.
struct Reach {
    /// How many sessions have a matching subscription and a client that may hear
    /// it. With none a PUBACK says No matching subscribers (§3.4.2.1).
    subscribed: usize,
    /// To how many of these clients it is on its way, or for how many it waits. One
    /// that is away gets nothing at `QoS` 0 ([`Broker::deliver`]).
    served: usize,
}

/// The clean-room MQTT broker decision core.
pub struct Broker {
    config: BrokerConfig,
    limits: SessionLimits,
    auth: Authenticator,
    retained: RetainedStore,
    sessions: HashMap<String, Session>,
    /// Those of them whose clients are not connected.
    away: Away,
    /// The time, once the broker has been told ([`Self::advance`]).
    now: Option<Instant>,
    /// [`Self::take_full_sessions`].
    full: BTreeSet<String>,
    /// [`Self::take_full_retained`].
    full_retained: Option<String>,
    wills: HashMap<String, Will>,
    next_auto: u64,
    metrics: BrokerMetrics,
    hook: Option<Arc<dyn BrokerHook>>,
    /// `None` when nobody keeps what the broker knows.
    news: Option<News>,
}

impl Broker {
    #[must_use]
    pub fn new(config: BrokerConfig, auth: Authenticator) -> Self {
        Self {
            config,
            limits: SessionLimits::DEFAULT,
            auth,
            retained: RetainedStore::default(),
            sessions: HashMap::new(),
            away: Away::default(),
            now: None,
            full: BTreeSet::new(),
            full_retained: None,
            wills: HashMap::new(),
            next_auto: 0,
            metrics: BrokerMetrics::default(),
            hook: None,
            news: None,
        }
    }

    /// Install the cave-home automation hook (observer / publish veto).
    #[must_use]
    pub fn with_hook(mut self, hook: Arc<dyn BrokerHook>) -> Self {
        self.hook = Some(hook);
        self
    }

    /// Set what is kept in the sessions at most; without this call it is
    /// [`SessionLimits::DEFAULT`]. How many messages may be under way to a
    /// client, and how much memory they may take, is decided when it connects:
    /// these two apply to the connections accepted afterwards.
    pub const fn set_session_limits(&mut self, limits: SessionLimits) {
        self.limits = limits;
    }

    /// What is kept in the sessions at most ([`Self::set_session_limits`]).
    #[must_use]
    pub const fn session_limits(&self) -> SessionLimits {
        self.limits
    }

    /// The client identifiers of the sessions that have reached a limit on what
    /// waits in them since this was last called, for whoever keeps a log. Each
    /// is named once when the first message is dropped, and not again until
    /// everything that waited has been sent and the limit is reached anew.
    /// The dropped messages themselves are counted in the
    /// [metrics](BrokerMetrics::deliveries_dropped).
    pub fn take_full_sessions(&mut self) -> BTreeSet<String> {
        std::mem::take(&mut self.full)
    }

    /// Set how many retained messages are kept at most, and how much memory of
    /// them; without this call it is [`RetainedLimits::DEFAULT`]. What happens
    /// at the limit is in [`retain`].
    pub const fn set_retained_limits(&mut self, limits: RetainedLimits) {
        self.retained.set_limits(limits);
    }

    /// How many retained messages are kept at most
    /// ([`Self::set_retained_limits`]).
    #[must_use]
    pub const fn retained_limits(&self) -> RetainedLimits {
        self.retained.limits()
    }

    /// Whether `connect` comes from somebody the broker knows. Nothing happens
    /// by this, and [`Self::connect`] asks again.
    #[must_use]
    pub fn signs_in(&self, connect: &ConnectV5) -> bool {
        let password = connect.password.as_deref();
        self.auth
            .authenticate(connect.username.as_deref(), password)
    }

    /// `count` messages for a client have been left out on their way to it, for
    /// the [metrics](BrokerMetrics::deliveries_dropped).
    pub const fn have_been_left_out(&mut self, count: u64) {
        self.metrics.on_deliveries_dropped(count);
    }

    /// The client identifier of the client whose message was the first one not
    /// to be retained because there was no room, for whoever keeps a log. It is
    /// named once, and not again until half of the room has been free and a
    /// message finds none anew. Every such message is counted in the
    /// [metrics](BrokerMetrics::retained_dropped).
    pub const fn take_full_retained(&mut self) -> Option<String> {
        self.full_retained.take()
    }

    #[must_use]
    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }

    #[must_use]
    pub fn retained_count(&self) -> usize {
        self.retained.len()
    }

    /// A live snapshot of the broker's counters.
    #[must_use]
    pub const fn metrics(&self) -> &BrokerMetrics {
        &self.metrics
    }

    /// Render Prometheus exposition, refreshing the retained-message and
    /// subscription gauges from current state.
    #[must_use]
    pub fn prometheus(&self) -> String {
        let mut m = self.metrics.clone();
        m.set_retained(self.retained.len() as u64);
        m.set_subscriptions(
            self.sessions
                .values()
                .map(|s| s.subscriptions.len() as u64)
                .sum(),
        );
        m.render_prometheus()
    }

    // ---- The time --------------------------------------------------------

    /// Tell the broker what time it is. When it has come,
    ///
    /// * the sessions end whose client has been away for longer than their
    ///   Session Expiry Interval, with their subscriptions and messages (§4.1.1
    ///   `[MQTT-4.1.0-2]`);
    /// * the Wills are published whose Will Delay Interval has passed, or whose
    ///   session ends before that (§3.1.3.2.2);
    /// * the messages are not sent any more whose Message Expiry Interval has
    ///   passed (§3.3.2.3.3 `[MQTT-3.3.2-5]`), and a retained one is discarded
    ///   (§3.3.1.3).
    ///
    /// Call it before every packet and every end of a connection that is
    /// brought to the broker, and at [`Self::next_due`]. What happens in
    /// between happens at the time that was told last. Time does not go back:
    /// an earlier `now` than the last one changes nothing.
    ///
    /// A broker that is never told the time keeps every session until there
    /// are too many, publishes every Will without a delay, and sends every
    /// message with the interval it was published with. When it is told for
    /// the first time, the clients that are away count as having left at that
    /// moment; messages that were published before do not expire.
    pub fn advance(&mut self, now: Instant) -> Vec<Action> {
        let now = self.now.map_or(now, |before| before.max(now));
        if self.now.replace(now).is_none() {
            let left: Vec<String> = self.away.clients().map(str::to_owned).collect();
            for client_id in left {
                let end = self.end_of(&client_id);
                self.away.set_end(&client_id, end);
            }
        }
        let mut actions = Vec::new();
        while let Some(client_id) = self.due(now) {
            if self.away.has_ended(&client_id, now) {
                self.end_session(&client_id);
            } else {
                self.away.release_will(&client_id);
            }
            self.publish_will_of(&client_id, &mut actions);
        }
        self.retained.drop_expired(now);
        self.end_surplus_sessions(&mut actions);
        actions
    }

    /// When the next session ends or the next Will is published unless the
    /// client comes back, or the next retained message expires: the moment at
    /// which [`Self::advance`] is to be called at the latest. `None` when
    /// nothing is going to happen by itself.
    ///
    /// A message that waits for a client is not among them. When its time is
    /// over that shows at the moment at which it would be sent.
    #[must_use]
    pub fn next_due(&self) -> Option<Instant> {
        let away = self.away.next_due().map(|(due, _)| due);
        away.into_iter().chain(self.retained.next_expiry()).min()
    }

    /// A client for which there is something to be done at `now`.
    fn due(&self, now: Instant) -> Option<String> {
        let (due, client_id) = self.away.next_due()?;
        (due <= now).then(|| client_id.to_owned())
    }

    /// So many seconds from now. `None` when the broker does not know the time.
    fn after(&self, seconds: u32) -> Option<Instant> {
        let wait = Duration::from_secs(u64::from(seconds));
        self.now.and_then(|now| now.checked_add(wait))
    }

    /// When a message with these `properties` expires if it has come now
    /// (§3.3.2.3.3).
    fn expiry_of(&self, properties: &[Property]) -> Option<Instant> {
        expiry::interval(properties).and_then(|seconds| self.after(seconds))
    }

    /// When the session of `client_id` ends if its client has left now: when
    /// the Session Expiry Interval has passed, and never with 0xFFFFFFFF
    /// (§3.1.2.11.2).
    fn end_of(&self, client_id: &str) -> Option<Instant> {
        match self.sessions.get(client_id)?.session_expiry_secs {
            u32::MAX => None,
            seconds => self.after(seconds),
        }
    }

    // ---- CONNECT ---------------------------------------------------------

    /// §3.1 — process a CONNECT, returning any takeover drop, the CONNACK,
    /// what a session that continues has not had acknowledged and what has
    /// waited in it, and the Will of the connection that was taken over.
    pub fn connect(&mut self, mut c: ConnectV5) -> Vec<Action> {
        let mut actions = Vec::new();
        let username = c.username.clone();
        let password = c.password.clone();
        if !self
            .auth
            .authenticate(username.as_deref(), password.as_deref())
        {
            let cid = if c.client_id.is_empty() {
                "<unauthenticated>".to_owned()
            } else {
                c.client_id
            };
            return refuse_connect(cid, ReasonCode::BadUserNameOrPassword);
        }

        // §3.1.3.1 [MQTT-3.1.3-8] — the identifiers of the clients inside
        // the process are not for the network. After the sign-in: who does
        // not have one learns nothing about identifiers.
        if c.client_id.starts_with(LOCAL_CLIENT_PREFIX) {
            return refuse_connect(c.client_id, ReasonCode::ClientIdentifierNotValid);
        }

        // §3.1.2.11.3, §3.1.2.11.4 — a Protocol Error, which a CONNACK may
        // report before the connection is closed (§4.13.1 [MQTT-4.13.1-1]).
        let Some(intake) = intake_from(&c.properties, &self.limits) else {
            return refuse_connect(c.client_id, ReasonCode::ProtocolError);
        };

        // §3.1.3.3 — the Will is a message the client gives to the broker now.
        // When it is published nobody is there who could be told.
        if let Some(will) = &c.will {
            if let Err(reason_code) = self.admit_will(username.as_deref(), will) {
                return refuse_connect(c.client_id, reason_code);
            }
        }

        let mut will_from_before = None;
        if self.auth.begins(username.as_deref()) {
            self.forget_what_was_left(username.as_deref());
            // It may have been here with a sign-in that it shared: that session ends, as
            // for whoever comes again. What waits in it would wait for ever, and count as
            // delivered. Its Will is still to be heard: it says that whoever the client was
            // called before is gone.
            let will = self.take_over(&c.client_id, true, &mut actions);
            will_from_before = will.map(|will| (c.client_id.clone(), will));
        }

        // §3.1.3.1 — assign a client id when the payload one is empty.
        let assigned = c.client_id.is_empty().then(|| self.assign_client_id());
        if let Some(assigned) = &assigned {
            c.client_id.clone_from(assigned);
        }
        let client_id = self.identifier(&c);

        // §3.1.4 — a second connection with the same id takes over.
        let old_will = self.take_over(&client_id, c.clean_start, &mut actions);

        let session_present = self.sessions.contains_key(&client_id);
        // §3.1.2.11.2 — "If the Session Expiry Interval is absent the value 0
        // is used."
        let session_expiry = session_expiry_property(&c.properties).unwrap_or(0);

        let will = c.will.take();
        {
            let sess = self
                .sessions
                .entry(client_id.clone())
                .or_insert_with(|| Session::new(client_id.clone(), session_expiry));
            sess.connected = true;
            sess.noted.session &=
                sess.session_expiry_secs == session_expiry && sess.username == username;
            sess.session_expiry_secs = session_expiry;
            // What is kept in the session was for the user who had it before.
            if sess.username != username {
                sess.outgoing.keep_for(|topic| {
                    let auth = &self.auth;
                    auth.authorize(username.as_deref(), AclAction::Subscribe, topic)
                });
                sess.username = username;
            }
            sess.outgoing.connect(intake);
            sess.earlier.clone_from(&sess.incoming_qos2);
        }
        self.away.remove(&client_id);
        if let Some(w) = will {
            self.wills.insert(client_id.clone(), w);
            self.note_will(&client_id);
        }
        if let Some(sess) = self.sessions.get_mut(&client_id) {
            sess.noted.progress = false;
        }
        self.note_session(&client_id);

        self.metrics.on_client_connected();
        self.tell(|hook| hook.on_connect(&client_id));

        let mut props = Vec::new();
        props.extend(assigned.map(Property::AssignedClientIdentifier));
        actions.push(Action::Send {
            client_id: client_id.clone(),
            packet: PacketV5::ConnAck(ConnAckV5 {
                session_present,
                reason_code: ReasonCode::Success,
                properties: props,
            }),
        });

        // §4.4 [MQTT-4.4.0-1] — a session that continues: what the client has
        // not acknowledged, and then what has waited for it. The CONNACK is
        // the first packet for the new connection ([MQTT-3.2.0-1]).
        if let Some(sess) = self.sessions.get(&client_id) {
            actions.extend(sess.outgoing.released().map(|id| pubrel(&client_id, id)));
        }
        self.send_next(&client_id, &mut actions);

        // The Will of a connection that was taken over is newer than all of
        // that, and the session may itself be subscribed to its topic. A
        // session that ended has no subscriptions left.
        if let Some(w) = old_will {
            self.publish_will(&client_id, w, &mut actions);
        }
        if let Some((before, will)) = will_from_before {
            self.publish_will(&before, will, &mut actions);
        }
        self.end_surplus_sessions(&mut actions);
        actions
    }

    /// Whether the broker takes `will` from a client that has signed in as
    /// `username`: its topic is a Topic Name, and the topic rules let the client
    /// publish there. The Reason Codes are those a PUBLISH is answered with
    /// ([`Self::admit_publish`]); a CONNACK has them as well (§3.2.2.2).
    ///
    /// # Errors
    /// The Reason Code of a Will that is not taken.
    fn admit_will(&self, username: Option<&str>, will: &Will) -> Result<(), ReasonCode> {
        if !valid_topic_name(&will.topic) {
            return Err(ReasonCode::TopicNameInvalid);
        }
        if !self.auth.may_say(username, &will.topic, &will.payload) {
            return Err(ReasonCode::NotAuthorized);
        }
        Ok(())
    }

    /// What the client of `connect` is called here. A client identifier is no secret,
    /// and gives a session to whoever names it (§3.1.4 `[MQTT-3.1.4-3]`). So those of a
    /// user who shares its sign-in with nobody ([`auth::Rights::is_alone`]) are other ones
    /// than those of everybody else.
    pub(crate) fn identifier(&self, connect: &ConnectV5) -> String {
        let client_id = &connect.client_id;
        match &connect.username {
            Some(name) if self.auth.is_alone(name) => {
                format!("{LOCAL_CLIENT_PREFIX}{name:?}/{client_id}")
            }
            _ => client_id.clone(),
        }
    }

    /// Forget what others have left where they may not say anything any more
    /// ([`auth::Rights::begins`]): their Wills, and the retained messages on the topics
    /// of `username`.
    fn forget_what_was_left(&mut self, username: Option<&str>) {
        let auth = &self.auth;
        let is_refused = |(client_id, will): (&String, &Will)| {
            let session = self.sessions.get(client_id)?;
            let admitted = self.admit_will(session.username.as_deref(), will);
            admitted.is_err().then(|| client_id.clone())
        };
        let wills: Vec<String> = self.wills.iter().filter_map(is_refused).collect();
        let is_refused = |(topic, message): &(&str, &RetainedMessage)| {
            auth.authorize(username, AclAction::Subscribe, topic)
                && !auth.may_say(None, topic, &message.payload)
        };
        let retained = self.retained.matching("#").into_iter().filter(is_refused);
        let retained: Vec<String> = retained.map(|(topic, _)| topic.to_owned()).collect();
        for client_id in wills {
            self.remove_will(&client_id);
        }
        for topic in retained {
            self.retained.clear(&topic);
        }
    }

    /// A client identifier for a client that has none (§3.1.3.1
    /// `[MQTT-3.1.3-6]`): a number the broker has not given out yet, and "not
    /// used by any other Session currently in the Server" (§3.2.2.3.7
    /// `[MQTT-3.2.2-16]`). A client may have chosen such an identifier
    /// itself, whether it is connected or its session is stored.
    fn assign_client_id(&mut self) -> String {
        loop {
            self.next_auto += 1;
            let client_id = format!("auto-{}", self.next_auto);
            if !self.sessions.contains_key(&client_id) {
                return client_id;
            }
        }
    }

    /// §3.1.4 `[MQTT-3.1.4-3]` — a CONNECT for the client identifier of a
    /// connected client takes the session over: the existing connection is
    /// to be closed (`Drop`), and its Will is published as §3.1.2.5
    /// describes.
    ///
    /// The session of the client ends when the new CONNECT has Clean Start 1,
    /// whether or not the client is connected (§3.1.2.4 `[MQTT-3.1.2-4]`), or
    /// when the existing connection has a Session Expiry Interval of 0 or none:
    /// such a session "ends when the Network Connection is closed"
    /// (§3.1.2.11.2), and a 3.1.1 session started with `CleanSession` 1 is one
    /// (3.1.1 `[MQTT-3.1.2-6]`). Its state is discarded here: the
    /// subscriptions, the messages that are not completely acknowledged, and
    /// whatever else the session holds (§4.1). The CONNECT then starts a new
    /// session, and its CONNACK has Session Present 0 (`[MQTT-3.2.2-3]`).
    /// Any other session continues on the new connection.
    ///
    /// Returns the Will if it is to be published. That is the Will of the
    /// existing connection, or one that is still held back, or that of a
    /// connection whose client has sent DISCONNECT and whose end the broker has
    /// not heard of yet. It is not published, and is discarded, when the
    /// session continues and the Will has a Will Delay Interval other than 0,
    /// which a new connection to the session cancels (§3.1.3.2.2
    /// `[MQTT-3.1.3-9]`). A 3.1.1 Will has no delay and is always published
    /// (3.1.1 `[MQTT-3.1.2-8]`). So the Will stored under the client identifier
    /// does not outlive the CONNECT.
    fn take_over(
        &mut self,
        client_id: &str,
        clean_start: bool,
        actions: &mut Vec<Action>,
    ) -> Option<Will> {
        let will = self.remove_will(client_id);
        let session = self.sessions.get(client_id);
        if session.is_some_and(|s| s.connected) {
            actions.push(Action::Drop {
                client_id: client_id.to_owned(),
                reason: ReasonCode::SessionTakenOver,
            });
        }
        // One that is not there has ended with the DISCONNECT.
        let session_ends = clean_start || session.is_none_or(|s| s.session_expiry_secs == 0);
        if session_ends {
            self.end_session(client_id);
        }
        will.filter(|w| session_ends || will_delay_from(&w.properties) == 0)
    }

    /// Tell the hook what is happening. That goes on whatever the hook does with
    /// it, a panic included.
    fn tell(&self, news: impl FnOnce(&dyn BrokerHook)) {
        if let Some(hook) = self.hook.as_deref() {
            let _ = catch_unwind(AssertUnwindSafe(|| news(hook)));
        }
    }

    // ---- Clients inside the process --------------------------------------

    /// Connect a client that lives in this process, under `name`, and return
    /// its client identifier: the name behind [`LOCAL_CLIENT_PREFIX`].
    /// `None` when there is a client with this name already.
    ///
    /// It is a client like every other one: it has a session, the hook sees
    /// it, and it counts in the metrics. It subscribes and unsubscribes with
    /// [`Self::handle`], and its connection ends with
    /// [`Self::network_disconnect`]. These things are different:
    ///
    /// * It needs no sign-in, and the topic rules do not apply to it: they
    ///   are for what comes from the network.
    /// * It has no Will, and its session ends together with its connection.
    /// * Messages to it have no packet identifier at any `QoS`, and it
    ///   acknowledges none. The identifier is there for the acknowledgement,
    ///   and such a client has a message as soon as it is handed over.
    /// * It publishes with [`Self::publish_local`].
    pub fn connect_local(&mut self, name: &str) -> Option<String> {
        let client_id = format!("{LOCAL_CLIENT_PREFIX}{name}");
        if self.sessions.contains_key(&client_id) {
            return None;
        }
        let mut session = Session::new(client_id.clone(), 0);
        session.connected = true;
        session.local = true;
        self.sessions.insert(client_id.clone(), session);
        self.metrics.on_client_connected();
        self.tell(|hook| hook.on_connect(&client_id));
        Some(client_id)
    }

    /// A message from the client `client_id` inside the process
    /// ([`Self::connect_local`]). It is stored and routed like the PUBLISH of
    /// any other client. What a PUBACK would tell is returned instead, at
    /// every `QoS`: `message` needs no packet identifier, and there is no
    /// acknowledgement among the actions.
    ///
    /// Returns how many clients it is on its way to or waits for, and what is to
    /// be done. A client that is away does not count when nothing is kept for it,
    /// at `QoS` 0. With none the message has been taken all the same.
    ///
    /// # Errors
    /// The Reason Code of a message that is not taken: Topic Name invalid,
    /// or Not authorized when the hook rejects it.
    pub fn publish_local(
        &mut self,
        client_id: &str,
        message: &PublishV5,
    ) -> Result<(usize, Vec<Action>), ReasonCode> {
        self.admit_publish(client_id, message)?;
        let (reach, mut actions) = self.take_publish(client_id, message);
        self.end_surplus_sessions(&mut actions);
        Ok((reach.served, actions))
    }

    /// Keep nothing on `topic` any more. Unlike with an empty retained message
    /// (§3.3.1.3) nobody hears of it.
    pub fn forget_retained(&mut self, topic: &str) {
        self.retained.clear(topic);
    }

    /// Whether the topic rules let the client `client_id` do `action` on
    /// `topic`. They are asked with the user name of its connection, and not
    /// at all for a client inside the process.
    fn may(&self, client_id: &str, action: AclAction, topic: &str) -> bool {
        let session = self.sessions.get(client_id);
        let user_name = session.and_then(|s| s.username.as_deref());
        session.is_some_and(|s| s.local) || self.auth.authorize(user_name, action, topic)
    }

    /// The same for the message `p`.
    fn may_say(&self, client_id: &str, p: &PublishV5) -> bool {
        let session = self.sessions.get(client_id);
        let user_name = session.and_then(|s| s.username.as_deref());
        session.is_some_and(|s| s.local) || self.auth.may_say(user_name, &p.topic, &p.payload)
    }

    /// The clients on the network that are connected: each client identifier, with
    /// the user name of its connection.
    pub fn connected(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        let connected = self
            .sessions
            .iter()
            .filter(|(_, s)| s.connected && !s.local);
        connected.map(|(client_id, s)| (&**client_id, s.username.as_deref()))
    }

    // ---- Post-CONNECT packet dispatch ------------------------------------

    /// Dispatch a packet from an already-connected `client_id` (§3.x).
    pub fn handle(&mut self, client_id: &str, packet: PacketV5) -> Vec<Action> {
        let mut actions = self.dispatch(client_id, packet);
        self.end_surplus_sessions(&mut actions);
        actions
    }

    fn dispatch(&mut self, client_id: &str, packet: PacketV5) -> Vec<Action> {
        match packet {
            PacketV5::Subscribe(s) => self.on_subscribe(client_id, &s),
            PacketV5::Unsubscribe(u) => self.on_unsubscribe(client_id, &u),
            PacketV5::Publish(p) => self.on_publish(client_id, &p),
            PacketV5::PubAck(a) => {
                self.after_ack(client_id, |outgoing| outgoing.acknowledged(a.packet_id))
            }
            PacketV5::PubRec(r) => self.on_pubrec(client_id, &r),
            PacketV5::PubRel(r) => {
                // Publisher released a QoS 2 message: complete the handshake.
                if let Some(s) = self.sessions.get_mut(client_id) {
                    s.recalled.remove(&r.packet_id);
                    s.earlier.remove(&r.packet_id);
                    s.noted.progress &= !s.incoming_qos2.remove(&r.packet_id);
                }
                self.note_session(client_id);
                vec![Action::Send {
                    client_id: client_id.to_owned(),
                    packet: PacketV5::PubComp(PubCompV5 {
                        packet_id: r.packet_id,
                        reason_code: ReasonCode::Success,
                        properties: vec![],
                    }),
                }]
            }
            PacketV5::PubComp(c) => {
                self.after_ack(client_id, |outgoing| outgoing.completed(c.packet_id))
            }
            PacketV5::PingReq => vec![Action::Send {
                client_id: client_id.to_owned(),
                packet: PacketV5::PingResp,
            }],
            PacketV5::Disconnect(d) => self.on_disconnect(client_id, &d),
            // The server is not expected to receive these; ignore safely.
            PacketV5::Connect(_)
            | PacketV5::ConnAck(_)
            | PacketV5::SubAck(_)
            | PacketV5::UnsubAck(_)
            | PacketV5::PingResp
            | PacketV5::Auth(_) => vec![],
        }
    }

    // ---- Messages on their way to a client -------------------------------

    /// Address `message`, whose time is over at `expires`, to `client_id`,
    /// whose subscription it matches.
    ///
    /// At `QoS` 1 and 2 it takes its place behind the messages that wait for
    /// the client, and what may be sent now is sent ([`Outgoing`]). What is not
    /// acknowledged is not kept: a message at `QoS` 0 is sent at once or, for
    /// a client that is not connected, not at all (§4.1), and so is every
    /// message to a client inside the process ([`Self::connect_local`]).
    ///
    /// Returns whether it is on its way or waits. One that is too large for the
    /// client counts as sent (§3.1.2.11.4 `[MQTT-3.1.2-25]`).
    fn deliver(
        &mut self,
        client_id: &str,
        message: PublishV5,
        expires: Option<Instant>,
        actions: &mut Vec<Action>,
    ) -> bool {
        let Some(sess) = self.sessions.get_mut(client_id) else {
            return false;
        };
        if message.qos == QoS::AtMostOnce || sess.local {
            if !sess.connected {
                return false;
            }
            if sess.outgoing.takes(&message) {
                actions.push(publish_to(client_id, message));
            } else {
                self.metrics.on_deliveries_dropped(1);
            }
            return true;
        }
        // What has waited too long is not in its way. The message itself has
        // not waited: with an interval of 0 it is sent now or not at all.
        sess.outgoing.drop_expired(self.now);
        sess.outgoing.push(message, expires);
        self.fill_places(client_id, actions);
        true
    }

    /// Send `client_id` what may be sent now of the messages that wait for it.
    fn send_next(&mut self, client_id: &str, actions: &mut Vec<Action>) {
        if let Some(sess) = self.sessions.get_mut(client_id) {
            sess.outgoing.drop_expired(self.now);
            self.fill_places(client_id, actions);
        }
    }

    /// Send `client_id` as many of the messages that wait for it as there are
    /// places for (§4.9), and keep of the others what the limits allow.
    fn fill_places(&mut self, client_id: &str, actions: &mut Vec<Action>) {
        let Some(sess) = self.sessions.get_mut(client_id) else {
            return;
        };
        while let Some(message) = sess.outgoing.next_message(self.now) {
            actions.push(publish_to(client_id, message));
        }
        if sess.outgoing.make_room(&self.limits, self.now) {
            self.full.insert(client_id.to_owned());
        }
        let dropped = sess.outgoing.take_dropped();
        self.metrics.on_deliveries_dropped(dropped);
        self.away.set_bytes(client_id, sess.outgoing.bytes());
        self.note_session(client_id);
    }

    /// `client_id` has acknowledged a message, which `ack` takes note of. The
    /// next one may have a place now.
    fn after_ack(&mut self, client_id: &str, ack: impl FnOnce(&mut Outgoing)) -> Vec<Action> {
        let mut actions = Vec::new();
        if let Some(sess) = self.sessions.get_mut(client_id) {
            ack(&mut sess.outgoing);
            self.send_next(client_id, &mut actions);
        }
        actions
    }

    /// §4.3.3 `[MQTT-4.3.3-4]` — a PUBREC with a Reason Code below 0x80 is
    /// answered with PUBREL, whether or not its identifier is known. With any
    /// other one the client has refused the message, and that is the end of it
    /// (§4.4 `[MQTT-4.4.0-2]`).
    fn on_pubrec(&mut self, client_id: &str, r: &PubRecV5) -> Vec<Action> {
        let accepted = !r.reason_code.is_error();
        let next = self.after_ack(client_id, |outgoing| {
            outgoing.received(r.packet_id, accepted);
        });
        let mut actions = Vec::with_capacity(1 + next.len());
        if accepted {
            actions.push(pubrel(client_id, r.packet_id));
        }
        actions.extend(next);
        actions
    }

    // ---- SUBSCRIBE / UNSUBSCRIBE -----------------------------------------

    fn on_subscribe(&mut self, client_id: &str, s: &SubscribeV5) -> Vec<Action> {
        let mut reason_codes = Vec::with_capacity(s.subscriptions.len());
        // (filter, granted-qos) pairs whose retained messages to deliver.
        let mut deliver_retained: Vec<(String, QoS)> = Vec::new();

        for sub in &s.subscriptions {
            if !valid_topic_filter(&sub.topic_filter) {
                reason_codes.push(ReasonCode::TopicFilterInvalid);
                continue;
            }
            if !self.may(client_id, AclAction::Subscribe, &sub.topic_filter) {
                reason_codes.push(ReasonCode::NotAuthorized);
                continue;
            }
            let session = self.sessions.get(client_id);
            if !session.is_none_or(|sess| sess.has_room_for(&sub.topic_filter, &self.limits)) {
                reason_codes.push(ReasonCode::QuotaExceeded);
                continue;
            }
            let granted = qos_min(sub.qos, self.config.max_qos);
            let stored = SubscriptionV5 {
                qos: granted,
                ..sub.clone()
            };
            let existed = self
                .sessions
                .get_mut(client_id)
                .is_some_and(|sess| sess.add_subscription(stored));
            reason_codes.push(granted_code(granted));
            self.tell(|hook| hook.on_subscribe(client_id, &sub.topic_filter));

            let send_retained = match sub.retain_handling {
                RetainHandling::SendOnSubscribe => true,
                RetainHandling::SendIfNew => !existed,
                RetainHandling::DoNotSend => false,
            };
            if send_retained {
                deliver_retained.push((sub.topic_filter.clone(), granted));
            }
        }

        self.note_session(client_id);

        let mut actions = vec![Action::Send {
            client_id: client_id.to_owned(),
            packet: PacketV5::SubAck(SubAckV5 {
                packet_id: s.packet_id,
                properties: vec![],
                reason_codes,
            }),
        }];

        // Filters that overlap bring a message once each (§3.8.4), and that can be
        // any number of times what is kept. The second copies are what is dropped
        // where there are too many, so they are not made in the first place: only
        // as many as a session has room for, which is what the listeners have for
        // those at `QoS` 0 as well.
        let mut there: HashSet<String> = HashSet::new();
        let mut room = self.limits.max_waiting_bytes;
        let mut places = self.limits.max_waiting_messages;
        let mut left_out = 0;
        for (filter, granted) in deliver_retained {
            let mut hits: Vec<(String, RetainedMessage)> = Vec::new();
            for (topic, message) in self.retained.matching(&filter) {
                if there.contains(topic) {
                    let bytes = memory_of(topic, message);
                    if places == 0 || bytes > room {
                        left_out += 1;
                        continue;
                    }
                    places -= 1;
                    room -= bytes;
                } else if self.may(client_id, AclAction::Subscribe, topic) {
                    there.insert(topic.to_owned());
                } else {
                    continue;
                }
                hits.push((topic.to_owned(), message.clone()));
            }
            for (topic, mut msg) in hits {
                let expires = self.retained.expiry(&topic);
                set_time_left(&mut msg.properties, expires, self.now);
                let p = PublishV5 {
                    topic,
                    qos: qos_min(msg.qos, granted),
                    retain: true, // §3.3.1.3 retained delivery has RETAIN=1
                    dup: false,
                    packet_id: None,
                    properties: msg.properties,
                    payload: msg.payload,
                };
                self.deliver(client_id, p, expires, &mut actions);
            }
        }
        self.metrics.on_deliveries_dropped(left_out);
        actions
    }

    fn on_unsubscribe(&mut self, client_id: &str, u: &UnsubscribeV5) -> Vec<Action> {
        let mut reason_codes = Vec::with_capacity(u.topic_filters.len());
        for f in &u.topic_filters {
            let removed = self
                .sessions
                .get_mut(client_id)
                .is_some_and(|s| s.remove_subscription(f));
            reason_codes.push(if removed {
                ReasonCode::Success
            } else {
                ReasonCode::NoSubscriptionExisted
            });
        }
        self.note_session(client_id);
        vec![Action::Send {
            client_id: client_id.to_owned(),
            packet: PacketV5::UnsubAck(UnsubAckV5 {
                packet_id: u.packet_id,
                properties: vec![],
                reason_codes,
            }),
        }]
    }

    // ---- PUBLISH ---------------------------------------------------------

    /// Whether `p` is a message at `QoS` 2 the broker has received already and
    /// the client has not released yet (§4.3.3 `[MQTT-4.3.3-10]`): the client
    /// sends it again when it has not seen the PUBREC, on a new connection
    /// above all (§4.4). The PUBREC is all it is to have. The message has
    /// been to the hook and in the metrics, and is with its subscribers.
    ///
    /// After a restart the identifiers the broker knows can be those of a while
    /// before. A message without DUP under one of them is a new one: the
    /// client sends nothing a second time without it (§3.3.1.1
    /// `[MQTT-3.3.1-1]`).
    fn has_received(&self, client_id: &str, p: &PublishV5) -> bool {
        let session = self.sessions.get(client_id);
        p.qos == QoS::ExactlyOnce
            && p.packet_id.is_some_and(|id| {
                session.is_some_and(|s| {
                    s.incoming_qos2.contains(&id) && (p.dup || !s.recalled.contains(&id))
                })
            })
    }

    /// Whether `client_id` has as many messages at `QoS` 2 unreleased as it may
    /// have: the Receive Maximum of the broker on one connection (§4.9), and
    /// twice that with those that are left from earlier ones. A client that
    /// comes back releases these before it sends anything new (§4.6).
    fn leaves_too_many(&self, client_id: &str) -> bool {
        let max = usize::from(self.limits.receive_maximum.max(1));
        self.sessions.get(client_id).is_some_and(|sess| {
            let all = sess.incoming_qos2.len();
            all - sess.earlier.len() >= max || all >= 2 * max
        })
    }

    /// Whether the broker takes the message `p` of the client `client_id`:
    /// its topic name is valid, the hook lets it pass, and the topic rules
    /// allow it. Nothing has been stored or routed yet.
    ///
    /// When the hook panics it has not let the message pass. A device is told so
    /// with 0x83, Implementation specific error (§3.4.2.1), and is served as
    /// before.
    ///
    /// # Errors
    /// The Reason Code of a message that is not taken.
    fn admit_publish(&mut self, client_id: &str, p: &PublishV5) -> Result<(), ReasonCode> {
        if !valid_topic_name(&p.topic) {
            return Err(ReasonCode::TopicNameInvalid);
        }
        self.metrics.on_message_received(p.payload.len());

        // Automation hook may veto the message (§ cave-home integration).
        if let Some(hook) = &self.hook {
            let event = PublishEvent {
                client_id,
                topic: &p.topic,
                qos: p.qos,
                retain: p.retain,
                payload: &p.payload,
            };
            match catch_unwind(AssertUnwindSafe(|| hook.on_publish(&event))) {
                Ok(PublishDecision::Accept) => {}
                Ok(PublishDecision::Reject) => {
                    self.metrics.on_message_dropped();
                    return Err(ReasonCode::NotAuthorized);
                }
                Err(panic) => {
                    self.metrics.on_message_dropped();
                    let session = self.sessions.get(client_id);
                    // The part of the program that has published it is told in
                    // the way programs are.
                    if session.is_some_and(|sess| sess.local) {
                        resume_unwind(panic);
                    }
                    return Err(ReasonCode::ImplementationSpecificError);
                }
            }
        }

        if !self.may_say(client_id, p) {
            self.metrics.on_message_dropped();
            return Err(ReasonCode::NotAuthorized);
        }
        Ok(())
    }

    /// Store the message `p` of the client `client_id` if it is to be
    /// retained, and route it. Returns whom it is for, and the Send actions.
    fn take_publish(&mut self, client_id: &str, p: &PublishV5) -> (Reach, Vec<Action>) {
        if p.retain && self.config.retain_available {
            self.retain(client_id, p);
        }
        self.route_publish(
            Some(client_id),
            &p.topic,
            p.qos,
            &p.payload,
            &p.properties,
            p.retain,
        )
    }

    /// Make the message `p` of the client `client_id` the retained one of its
    /// topic (§3.3.1.3). If there is no room for it, it is published all the
    /// same, and answered like any other. A PUBACK can say 0x97, Quota exceeded
    /// (§3.4.2.1), but that is a refusal, and the publisher would take its
    /// message for one that has reached nobody.
    fn retain(&mut self, client_id: &str, p: &PublishV5) {
        let message = RetainedMessage {
            payload: p.payload.clone(),
            qos: p.qos,
            properties: p.properties.clone(),
        };
        let expires = self.expiry_of(&p.properties);
        let was_full = self.retained.is_full();
        if !self.retained.apply_until(&p.topic, message, expires) {
            self.metrics.on_retained_dropped();
            if !was_full {
                self.full_retained = Some(client_id.to_owned());
            }
        }
    }

    fn on_publish(&mut self, client_id: &str, p: &PublishV5) -> Vec<Action> {
        if let Some(pid) = p.packet_id.filter(|_| self.has_received(client_id, p)) {
            return vec![pubrec(client_id, pid, ReasonCode::Success)];
        }
        // §3.3.4: it was told how many it may leave unreleased.
        if p.qos == QoS::ExactlyOnce && self.leaves_too_many(client_id) {
            return vec![Action::Drop {
                client_id: client_id.to_owned(),
                reason: ReasonCode::ReceiveMaximumExceeded,
            }];
        }
        if let Err(reason) = self.admit_publish(client_id, p) {
            return ack_publish_error(client_id, p, reason);
        }

        let (reach, mut actions) = self.take_publish(client_id, p);
        let reason = if reach.subscribed > 0 {
            ReasonCode::Success
        } else {
            ReasonCode::NoMatchingSubscribers
        };
        match p.qos {
            QoS::AtMostOnce => {}
            QoS::AtLeastOnce => {
                if let Some(pid) = p.packet_id {
                    actions.push(Action::Send {
                        client_id: client_id.to_owned(),
                        packet: PacketV5::PubAck(PubAckV5 {
                            packet_id: pid,
                            reason_code: reason,
                            properties: vec![],
                        }),
                    });
                }
            }
            QoS::ExactlyOnce => {
                if let Some(pid) = p.packet_id {
                    if let Some(s) = self.sessions.get_mut(client_id) {
                        s.recalled.remove(&pid);
                        s.noted.progress &= !s.incoming_qos2.insert(pid);
                    }
                    self.note_session(client_id);
                    actions.push(pubrec(client_id, pid, reason));
                }
            }
        }
        actions
    }

    /// Fan a message out to every session with a matching subscription whose
    /// client may hear it. Returns whom it is for, and the Send actions.
    fn route_publish(
        &mut self,
        publisher: Option<&str>,
        topic: &str,
        src_qos: QoS,
        payload: &Bytes,
        properties: &[Property],
        retain_src: bool,
    ) -> (Reach, Vec<Action>) {
        // Resolve targets first to avoid aliasing the session map.
        let targets: Vec<(String, QoS, bool)> = self
            .sessions
            .iter()
            .filter_map(|(id, sess)| {
                let mut best: Option<QoS> = None;
                let mut rap = false;
                for sub in &sess.subscriptions {
                    if !topic_matches(&sub.topic_filter, topic) {
                        continue;
                    }
                    if sub.no_local && publisher == Some(id.as_str()) {
                        continue; // §3.8.3.1 No Local
                    }
                    best = Some(best.map_or(sub.qos, |q| qos_max(q, sub.qos)));
                    rap |= sub.retain_as_published;
                }
                let qos = qos_min(src_qos, best?);
                let may_hear = self.may(id, AclAction::Subscribe, topic);
                may_hear.then(|| (id.clone(), qos, rap))
            })
            .collect();

        let expires = self.expiry_of(properties);
        let mut actions = Vec::new();
        let mut reach = Reach {
            subscribed: targets.len(),
            served: 0,
        };
        for (id, qos, rap) in targets {
            let pkt = PublishV5 {
                topic: topic.to_owned(),
                qos,
                retain: retain_src && rap,
                dup: false,
                packet_id: None,
                properties: properties.to_vec(),
                payload: payload.clone(),
            };
            reach.served += usize::from(self.deliver(&id, pkt, expires, &mut actions));
        }
        for _ in 0..reach.subscribed {
            self.metrics.on_message_sent(payload.len());
        }
        (reach, actions)
    }

    // ---- DISCONNECT / network teardown -----------------------------------

    fn on_disconnect(&mut self, client_id: &str, d: &DisconnectV5) -> Vec<Action> {
        // §3.14.2.2.2 — the client can say anew how long its session is to be
        // kept. It cannot have one kept that was to end with the connection:
        // that is a Protocol Error and no valid DISCONNECT, so the Will stays,
        // and the connection is closed as after any other one (§4.13.1).
        let named = session_expiry_property(&d.properties);
        if let (Some(seconds), Some(sess)) = (named, self.sessions.get_mut(client_id)) {
            if sess.session_expiry_secs == 0 && seconds != 0 {
                return vec![Action::Drop {
                    client_id: client_id.to_owned(),
                    reason: ReasonCode::ProtocolError,
                }];
            }
            sess.noted.session &= sess.session_expiry_secs == seconds;
            sess.session_expiry_secs = seconds;
            self.note_session(client_id);
        }
        // MQTT 5.0 §3.14.4 [MQTT-3.14.4-3]: only reason code 0x00 (Normal
        // disconnection) discards the Will without publishing it. After any
        // other reason code (0x04 Disconnect with Will Message, or an error
        // code such as 0x80) the Will stays stored and is published when the
        // network connection closes (§3.1.2.5 [MQTT-3.1.2-8], [MQTT-3.1.2-10]).
        // An MQTT 3.1.1 DISCONNECT has no reason code and always discards the
        // Will (3.1.1 §3.14.4 [MQTT-3.14.4-3]); its empty body decodes as
        // 0x00 (5.0 §3.14.2.1).
        if d.reason_code == ReasonCode::Success {
            self.remove_will(client_id);
        }
        self.detach(client_id);
        vec![]
    }

    /// The network connection of `client_id` has ended: its session is stored
    /// or ends with it, and then the Will is published, unless a DISCONNECT has
    /// discarded it (§3.1.2.5 `[MQTT-3.1.2-8]`: "after the Network Connection is
    /// subsequently closed"). If the stored session is subscribed to the Will,
    /// it waits there like any other message.
    ///
    /// A Will with a Will Delay Interval is held back as long as the session is
    /// stored, and [`Self::advance`] publishes it when the interval has passed
    /// or the session ends (§3.1.3.2.2). A client that is back before that was
    /// never gone.
    pub fn network_disconnect(&mut self, client_id: &str) -> Vec<Action> {
        let mut actions = Vec::new();
        self.detach(client_id);
        if !self.holds_back_the_will(client_id) {
            self.publish_will_of(client_id, &mut actions);
        }
        self.end_surplus_sessions(&mut actions);
        actions
    }

    /// Hold the Will of `client_id` back if it has a delay and the session is
    /// stored. Returns whether that is so.
    fn holds_back_the_will(&mut self, client_id: &str) -> bool {
        let will = self.wills.get(client_id);
        let delay = will.map_or(0, |will| will_delay_from(&will.properties));
        let is_held = self
            .after(delay)
            .is_some_and(|moment| delay != 0 && self.away.hold_will(client_id, moment));
        if is_held {
            self.note_will(client_id);
        }
        is_held
    }

    /// Publish the Will of `client_id` if there is one.
    fn publish_will_of(&mut self, client_id: &str, actions: &mut Vec<Action>) {
        if let Some(will) = self.remove_will(client_id) {
            self.publish_will(client_id, will, actions);
        }
    }

    /// §3.1.2.5 — publish `will`, the Will Message of `client_id`, like a
    /// message the client has sent now. It has the Will Properties but for the
    /// Will Delay Interval, which is about when to publish it and no property
    /// of a message (§3.1.3.2, Table 2-4).
    fn publish_will(&mut self, client_id: &str, will: Will, actions: &mut Vec<Action>) {
        let mut properties = will.properties;
        properties.retain(|p| !matches!(p, Property::WillDelayInterval(_)));
        let message = PublishV5 {
            topic: will.topic,
            qos: will.qos,
            retain: will.retain,
            dup: false,
            packet_id: None,
            properties,
            payload: will.payload,
        };
        let (_, routed) = self.take_publish(client_id, &message);
        actions.extend(routed);
    }

    /// The client `client_id` is not connected any more. Its session is stored,
    /// or ends with the connection if its Session Expiry Interval is 0
    /// (§3.1.2.11.2).
    fn detach(&mut self, client_id: &str) {
        let Some(sess) = self.sessions.get_mut(client_id) else {
            return;
        };
        // After a DISCONNECT the end of the connection is no news.
        if !std::mem::replace(&mut sess.connected, false) {
            return;
        }
        sess.outgoing.disconnect();
        let is_stored = sess.session_expiry_secs != 0;
        let bytes = sess.outgoing.bytes();
        self.metrics.on_client_disconnected();
        self.tell(|hook| hook.on_disconnect(client_id));
        if is_stored {
            let end = self.end_of(client_id);
            self.away.insert(client_id, end, bytes);
            if let Some(sess) = self.sessions.get_mut(client_id) {
                sess.noted.progress = false;
            }
            self.note_session(client_id);
        } else {
            self.end_session(client_id);
        }
    }

    /// End sessions as long as more is stored for the clients that are away
    /// than the limits allow (§4.1.1, non-normative: "Stored Session State can
    /// be discarded as a result of an administrator action, including an
    /// automated response to defined conditions"). The messages that waited in
    /// them are dropped, and a Will that was held back is published. That can be
    /// a message for the sessions that are left, so this comes at the end of
    /// everything that is done.
    fn end_surplus_sessions(&mut self, actions: &mut Vec<Action>) {
        while let Some(client_id) = self.away.surplus(&self.limits).map(str::to_owned) {
            let session = self.sessions.get(&client_id);
            let dropped = session.map_or(0, |sess| sess.outgoing.waiting());
            self.metrics.on_deliveries_dropped(dropped as u64);
            self.end_session(&client_id);
            self.publish_will_of(&client_id, actions);
        }
    }

    /// The session of `client_id` ends: everything that is kept for it goes,
    /// but for its Will, which is still to be published.
    fn end_session(&mut self, client_id: &str) {
        let session = self.sessions.remove(client_id);
        self.away.remove(client_id);
        self.full.remove(client_id);
        if let (Some(session), Some(news)) = (session, &mut self.news) {
            news.sessions.remove(client_id);
            if session.noted.any {
                news.ended.insert(client_id.to_owned());
                news.pressing = Some(Pressing::Soon);
            }
        }
    }

    // ---- The place on disk -----------------------------------------------

    /// Go on where another broker has ended, of which `kept` is left, at
    /// `clock`. Call it before anything else is done with the broker, and after
    /// its limits have been set. From here on the broker remembers what changes
    /// ([`Self::take_changes`]); with an empty `kept` it does only that.
    ///
    /// * Nobody is connected. A client that was when the power failed has left
    ///   now, so its session lasts for its whole Session Expiry Interval from
    ///   here, and its Will is published as if the connection had been lost now
    ///   (5.0 and 3.1.1 §3.1.2.5: a server may do that "until a subsequent
    ///   restart").
    /// * What has come to its end by the calendar in the meantime has done so
    ///   now. A calendar that has been set back takes no time off anything and
    ///   adds none.
    /// * The other broker, or one after it that could not write anything, may have
    ///   gone on for a while after what is known here, whether or not it says
    ///   that it was stopped ([`Kept::stopped`]). The packet identifiers for each
    ///   client begin further on, so that none is used that the client may still
    ///   have from then; and a message at `QoS` 2 is taken for one that has come
    ///   already only if it has DUP 1.
    ///
    /// Returns what is to be done, as [`Self::advance`] does.
    pub fn restore(&mut self, kept: Kept, clock: &Clock) -> Vec<Action> {
        let mut actions = self.advance(clock.now);
        self.begin_news();
        let clock = clock.not_before(kept.written);
        for (topic, message) in kept.retained {
            self.retained.restore(&topic, message, &clock);
        }
        let mut clients: Vec<(String, KeptClient)> = kept.clients.into_iter().collect();
        clients.sort_by_key(|(_, client)| client.progress.leave.map_or(u64::MAX, |l| l.number));
        for (client_id, client) in clients {
            self.restore_session(&client_id, client, &clock);
        }
        for (client_id, kept) in kept.wills {
            if self.wills.contains_key(&client_id) {
                continue;
            }
            self.wills.insert(client_id.clone(), kept.will);
            if let Some(news) = &mut self.news {
                news.noted_wills.insert(client_id.clone());
            }
            let held = kept.until.map(|date| clock.moment(date));
            let is_held = match held {
                Some(moment) => self.away.hold_will(&client_id, moment),
                None => self.holds_back_the_will(&client_id),
            };
            if !is_held {
                self.publish_will_of(&client_id, &mut actions);
            }
        }
        actions.extend(self.advance(clock.now));
        actions
    }

    fn restore_session(&mut self, client_id: &str, client: KeptClient, clock: &Clock) {
        let KeptClient {
            session,
            progress,
            messages,
        } = client;
        let is_new = !self.sessions.contains_key(client_id);
        let Some(session) = session.filter(|_| is_new) else {
            return;
        };
        let mut restored = Session::new(client_id.to_owned(), session.expiry_secs);
        restored.username = session.username;
        restored.subscriptions = session.subscriptions;
        restored.outgoing = Outgoing::restored(&progress, messages, clock);
        restored.incoming_qos2 = progress.received.into_iter().collect();
        restored.recalled.clone_from(&restored.incoming_qos2);
        restored.noted = Noted {
            any: true,
            session: true,
            // The packet identifiers are others.
            progress: false,
        };
        let bytes = restored.outgoing.bytes();
        self.sessions.insert(client_id.to_owned(), restored);
        // Those who were connected come last, and have left just now.
        if let Some(leave) = progress.leave {
            let end = leave.end.map(|date| clock.moment(date));
            self.away.insert_as(leave.number, client_id, end, bytes);
        } else {
            let end = self.end_of(client_id);
            self.away.insert(client_id, end, bytes);
        }
        self.note_session(client_id);
    }

    /// Remember from now on what changes. Nothing has been handed out yet.
    fn begin_news(&mut self) {
        self.retained.all_is_new();
        let mut news = News {
            wills: self.wills.keys().cloned().collect(),
            ..News::default()
        };
        for (client_id, sess) in self.sessions.iter_mut().filter(|(_, sess)| sess.is_kept()) {
            sess.noted = Noted::default();
            sess.outgoing.all_is_new();
            news.sessions.insert(client_id.clone());
        }
        self.news = Some(news);
    }

    /// How soon that has to be on disk which has changed since this was last
    /// asked; `None` when nothing has, or when nobody keeps it.
    pub fn take_pressing(&mut self) -> Option<Pressing> {
        let news = self.news.as_mut()?;
        news.pressing.take().max(self.retained.take_pressing())
    }

    /// Take what has changed since the last time, as it is at `clock`. These are
    /// a thousand changes or a megabyte at most, so that nobody waits long for
    /// it; when there are more, [`Changes::complete`] is `false`, and the next
    /// call returns more of them. Changes can come faster than they are taken. So
    /// that there is an end to it, after sixteen of these calls in a row each
    /// next one returns up to twice as much as the one before.
    ///
    /// With `anew` the changes that follow, up to the last, are everything there
    /// is: for a place that is empty, or that nobody trusts any more.
    ///
    /// There are none before [`Self::restore`].
    pub fn take_changes(&mut self, clock: &Clock, anew: bool) -> Changes {
        if self.news.is_none() {
            return Changes {
                complete: true,
                ..Changes::default()
            };
        }
        if anew {
            self.begin_news();
        }
        let mut portion = Portion::default();
        let list = &mut portion.changes.list;
        if let Some(news) = &mut self.news {
            portion.times = 1 << news.portions.saturating_sub(Portion::ALIKE).min(30);
            news.portions = news.portions.saturating_add(1);
            let ended = std::mem::take(&mut news.ended).into_iter();
            list.extend(ended.map(|client_id| Change::Ended { client_id }));
        }
        while !portion.is_full() {
            if !self.take_retained(clock, &mut portion)
                && !self.take_will(clock, &mut portion)
                && !self.take_session(clock, &mut portion)
            {
                portion.changes.complete = true;
                break;
            }
        }
        if let Some(news) = self.news.as_mut().filter(|_| portion.changes.complete) {
            news.portions = 0;
        }
        portion.changes
    }

    /// Take the change of one retained message. Returns `false` when there is
    /// none.
    fn take_retained(&mut self, clock: &Clock, portion: &mut Portion) -> bool {
        let Some((topic, message)) = self.retained.take_message(clock) else {
            return false;
        };
        let bytes = message.as_ref().map_or(0, bytes_of);
        portion.add(Change::Retained { topic, message }, bytes);
        true
    }

    /// Take the change of one Will.
    fn take_will(&mut self, clock: &Clock, portion: &mut Portion) -> bool {
        let Some(news) = &mut self.news else {
            return false;
        };
        let Some(client_id) = news.wills.pop_first() else {
            return false;
        };
        let will = self.wills.get(&client_id).map(|will| KeptWill {
            will: will.clone(),
            until: self
                .away
                .will_moment(&client_id)
                .map(|moment| clock.date(moment)),
        });
        if will.is_some() {
            news.noted_wills.insert(client_id.clone());
        } else {
            news.noted_wills.remove(&client_id);
        }
        let bytes = will.as_ref().map_or(0, |kept| kept.will.payload.len());
        portion.add(Change::Will { client_id, will }, bytes);
        true
    }

    /// Take the changes of one session, or as many as there is room for.
    fn take_session(&mut self, clock: &Clock, portion: &mut Portion) -> bool {
        let Some(news) = &mut self.news else {
            return false;
        };
        let Some(client_id) = news.sessions.pop_first() else {
            return false;
        };
        let Some(sess) = self.sessions.get_mut(&client_id) else {
            return true;
        };
        let moved = sess.outgoing.take_moved();
        let noted = std::mem::replace(
            &mut sess.noted,
            Noted {
                any: true,
                session: true,
                progress: true,
            },
        );
        if !noted.session {
            let session = KeptSession {
                username: sess.username.clone(),
                expiry_secs: sess.session_expiry_secs,
                subscriptions: sess.subscriptions.clone(),
            };
            let filters = session.subscriptions.iter();
            let bytes = filters.map(|sub| sub.topic_filter.len()).sum();
            let client_id = client_id.clone();
            portion.add(Change::Session { client_id, session }, bytes);
        }
        if moved || !noted.progress {
            let mut received: Vec<u16> = sess.incoming_qos2.iter().copied().collect();
            received.sort_unstable();
            let leave = self.away.leave(&client_id);
            let progress = KeptProgress {
                leave: leave.map(|(number, end)| KeptLeave {
                    number,
                    end: end.map(|end| clock.date(end)),
                }),
                received,
                ..sess.outgoing.progress()
            };
            let client_id = client_id.clone();
            let change = Change::Progress {
                client_id,
                progress,
            };
            portion.add(change, 0);
        }
        while let Some((number, message)) = sess.outgoing.take_message(clock) {
            let bytes = message.as_ref().map_or(0, bytes_of);
            let change = Change::Message {
                client_id: client_id.clone(),
                number,
                message,
            };
            portion.add(change, bytes);
            if portion.is_full() {
                // There may be more of it.
                news.sessions.insert(client_id);
                break;
            }
        }
        true
    }

    /// The session of `client_id` may have changed.
    fn note_session(&mut self, client_id: &str) {
        let (Some(news), Some(sess)) = (&mut self.news, self.sessions.get_mut(client_id)) else {
            return;
        };
        sess.outgoing.keep(sess.is_kept());
        if !sess.is_kept() {
            // It is not to outlast its connection any more.
            news.sessions.remove(client_id);
            if std::mem::take(&mut sess.noted).any {
                news.ended.insert(client_id.to_owned());
                news.pressing = Some(Pressing::Soon);
            }
            return;
        }
        let own = match sess.noted {
            Noted { session: false, .. } => Some(Pressing::Soon),
            Noted {
                progress: false, ..
            } => Some(Pressing::Later),
            _ => None,
        };
        let pressing = own.max(sess.outgoing.take_pressing());
        if pressing.is_some() {
            news.pressing = news.pressing.max(pressing);
            if !news.sessions.contains(client_id) {
                news.sessions.insert(client_id.to_owned());
            }
        }
    }

    /// The Will of `client_id` has changed.
    fn note_will(&mut self, client_id: &str) {
        let Some(news) = &mut self.news else {
            return;
        };
        if self.wills.contains_key(client_id) || news.noted_wills.contains(client_id) {
            news.wills.insert(client_id.to_owned());
            news.pressing = news.pressing.max(Some(Pressing::Later));
        } else {
            news.wills.remove(client_id);
        }
    }

    /// Take out the Will of `client_id`.
    fn remove_will(&mut self, client_id: &str) -> Option<Will> {
        let will = self.wills.remove(client_id)?;
        self.note_will(client_id);
        Some(will)
    }
}

/// As many changes as are taken at once.
#[derive(Default)]
struct Portion {
    changes: Changes,
    bytes: usize,
    /// How many times as many as usual.
    times: usize,
}

impl Portion {
    const MAX_CHANGES: usize = 1000;
    const MAX_BYTES: usize = 1 << 20;
    /// So many in a row have the usual size.
    const ALIKE: u32 = 16;

    fn add(&mut self, change: Change, bytes: usize) {
        self.changes.list.push(change);
        self.bytes = self.bytes.saturating_add(bytes);
    }

    fn is_full(&self) -> bool {
        self.changes.list.len() >= self.times.saturating_mul(Self::MAX_CHANGES)
            || self.bytes >= self.times.saturating_mul(Self::MAX_BYTES)
    }
}

/// About how long `kept` is on disk.
fn bytes_of(kept: &KeptMessage) -> usize {
    kept.message.topic.len() + kept.message.payload.len()
}

/// The Session Expiry Interval of a CONNECT (§3.1.2.11.2) or a DISCONNECT
/// (§3.14.2.2.2), in seconds, if there is one.
fn session_expiry_property(props: &[Property]) -> Option<u32> {
    props.iter().find_map(|p| match p {
        Property::SessionExpiryInterval(v) => Some(*v),
        _ => None,
    })
}

/// What the client takes on this connection: the Receive Maximum of its
/// CONNECT (§3.1.2.11.3, 65 535 when it is absent) as far as `limits` allow, and
/// its Maximum Packet Size (§3.1.2.11.4). `None` when one of the two is 0, which
/// is a Protocol Error.
fn intake_from(props: &[Property], limits: &SessionLimits) -> Option<Intake> {
    let mut receive_maximum = NonZeroU16::MAX;
    let mut max_packet_size = None;
    for property in props {
        match property {
            Property::ReceiveMaximum(v) => receive_maximum = NonZeroU16::new(*v)?,
            Property::MaximumPacketSize(v) => max_packet_size = Some(NonZeroU32::new(*v)?),
            _ => {}
        }
    }
    let own_limit = NonZeroU16::new(limits.max_in_flight).unwrap_or(NonZeroU16::MIN);
    Some(Intake {
        places: receive_maximum.min(own_limit),
        bytes: limits.max_in_flight_bytes,
        max_packet_size,
    })
}

/// §3.1.3.2.2 — read the Will Delay Interval of the Will Properties
/// (default 0).
fn will_delay_from(props: &[Property]) -> u32 {
    props
        .iter()
        .find_map(|p| match p {
            Property::WillDelayInterval(v) => Some(*v),
            _ => None,
        })
        .unwrap_or(0)
}

const fn qos_min(a: QoS, b: QoS) -> QoS {
    if (a as u8) <= (b as u8) { a } else { b }
}

const fn qos_max(a: QoS, b: QoS) -> QoS {
    if (a as u8) >= (b as u8) { a } else { b }
}

/// §3.9.3 — map a granted `QoS` to its SUBACK reason code.
const fn granted_code(qos: QoS) -> ReasonCode {
    match qos {
        QoS::AtMostOnce => ReasonCode::Success, // 0x00 == Granted QoS 0
        QoS::AtLeastOnce => ReasonCode::GrantedQoS1,
        QoS::ExactlyOnce => ReasonCode::GrantedQoS2,
    }
}

/// The answer to a CONNECT that is refused: the CONNACK with `reason_code`
/// and the end of its connection (§3.2.2.2 `[MQTT-3.2.2-7]`).
fn refuse_connect(client_id: String, reason_code: ReasonCode) -> Vec<Action> {
    let connack = Action::Send {
        client_id: client_id.clone(),
        packet: PacketV5::ConnAck(ConnAckV5 {
            session_present: false,
            reason_code,
            properties: vec![],
        }),
    };
    let end = Action::Drop {
        client_id,
        reason: reason_code,
    };
    vec![connack, end]
}

fn publish_to(client_id: &str, message: PublishV5) -> Action {
    Action::Send {
        client_id: client_id.to_owned(),
        packet: PacketV5::Publish(message),
    }
}

fn pubrel(client_id: &str, packet_id: u16) -> Action {
    Action::Send {
        client_id: client_id.to_owned(),
        packet: PacketV5::PubRel(PubRelV5 {
            packet_id,
            reason_code: ReasonCode::Success,
            properties: vec![],
        }),
    }
}

fn pubrec(client_id: &str, packet_id: u16, reason: ReasonCode) -> Action {
    Action::Send {
        client_id: client_id.to_owned(),
        packet: PacketV5::PubRec(PubRecV5 {
            packet_id,
            reason_code: reason,
            properties: vec![],
        }),
    }
}

/// `QoS`-appropriate negative acknowledgement for a rejected PUBLISH.
fn ack_publish_error(client_id: &str, p: &PublishV5, reason: ReasonCode) -> Vec<Action> {
    match (p.qos, p.packet_id) {
        (QoS::AtLeastOnce, Some(pid)) => vec![Action::Send {
            client_id: client_id.to_owned(),
            packet: PacketV5::PubAck(PubAckV5 {
                packet_id: pid,
                reason_code: reason,
                properties: vec![],
            }),
        }],
        (QoS::ExactlyOnce, Some(pid)) => vec![pubrec(client_id, pid, reason)],
        _ => vec![],
    }
}

#[cfg(test)]
mod router_tests {
    use super::*;
    use crate::broker::auth::{AclAction, Authenticator};
    use crate::packet::QoS;
    use crate::v5::packet::*;
    use crate::v5::property::Property;
    use crate::v5::reason::ReasonCode;
    use bytes::Bytes;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn allow_all() -> Broker {
        let mut auth = Authenticator::default();
        auth.set_anonymous(true);
        auth.set_default_allow(true);
        Broker::new(BrokerConfig::default(), auth)
    }

    fn connect(id: &str, clean_start: bool) -> ConnectV5 {
        ConnectV5 {
            client_id: id.into(),
            clean_start,
            keep_alive_secs: 0,
            properties: vec![],
            will: None,
            username: None,
            password: None,
        }
    }

    fn subscribe(filter: &str, qos: QoS, packet_id: u16) -> PacketV5 {
        PacketV5::Subscribe(SubscribeV5 {
            packet_id,
            properties: vec![],
            subscriptions: vec![SubscriptionV5 {
                topic_filter: filter.into(),
                qos,
                no_local: false,
                retain_as_published: false,
                retain_handling: RetainHandling::SendOnSubscribe,
            }],
        })
    }

    fn publish(
        topic: &str,
        qos: QoS,
        packet_id: Option<u16>,
        retain: bool,
        body: &'static [u8],
    ) -> PacketV5 {
        PacketV5::Publish(PublishV5 {
            topic: topic.into(),
            qos,
            retain,
            dup: false,
            packet_id,
            properties: vec![],
            payload: Bytes::from_static(body),
        })
    }

    /// Collect `(client_id, packet)` for every Send action.
    fn sends(actions: &[Action]) -> Vec<(String, PacketV5)> {
        actions
            .iter()
            .filter_map(|a| match a {
                Action::Send { client_id, packet } => Some((client_id.clone(), packet.clone())),
                Action::Drop { .. } => None,
            })
            .collect()
    }

    fn find_publish_to<'a>(actions: &'a [Action], who: &str) -> Option<&'a PublishV5> {
        actions.iter().find_map(|a| match a {
            Action::Send {
                client_id,
                packet: PacketV5::Publish(p),
            } if client_id == who => Some(p),
            _ => None,
        })
    }

    /// The packet of the first Send action.
    fn first_sent(actions: &[Action]) -> Result<PacketV5, &'static str> {
        sends(actions)
            .into_iter()
            .next()
            .map(|(_, packet)| packet)
            .ok_or("no packet was sent")
    }

    #[test]
    fn connect_yields_connack_success() -> TestResult {
        let mut b = allow_all();
        let acts = b.connect(connect("c1", true));
        let s = sends(&acts);
        assert_eq!(s.len(), 1);
        let PacketV5::ConnAck(ack) = first_sent(&acts)? else {
            return Err(format!("expected CONNACK, got {s:?}").into());
        };
        assert_eq!(ack.reason_code, ReasonCode::Success);
        assert!(!ack.session_present);
        assert_eq!(b.session_count(), 1);
        Ok(())
    }

    #[test]
    fn bad_credentials_are_refused() -> TestResult {
        let mut auth = Authenticator::default();
        auth.set_anonymous(false);
        auth.add_user("admin", b"pw");
        let mut b = Broker::new(BrokerConfig::default(), auth);
        let mut c = connect("c1", true);
        c.username = Some("admin".into());
        c.password = Some(Bytes::from_static(b"wrong"));
        let acts = b.connect(c);
        let PacketV5::ConnAck(ack) = first_sent(&acts)? else {
            return Err(format!("expected CONNACK, got {acts:?}").into());
        };
        assert_eq!(ack.reason_code, ReasonCode::BadUserNameOrPassword);
        assert!(acts.iter().any(|a| matches!(a, Action::Drop { .. })));
        assert_eq!(b.session_count(), 0);
        Ok(())
    }

    #[test]
    fn subscribe_grants_qos_and_qos0_publish_is_routed() -> TestResult {
        let mut b = allow_all();
        b.connect(connect("sub", true));
        let suback = b.handle("sub", subscribe("home/+/temp", QoS::ExactlyOnce, 1));
        let PacketV5::SubAck(s) = first_sent(&suback)? else {
            return Err(format!("expected SUBACK, got {suback:?}").into());
        };
        assert_eq!(s.reason_codes, vec![ReasonCode::GrantedQoS2]);
        b.connect(connect("pub", true));
        let acts = b.handle(
            "pub",
            publish("home/loft/temp", QoS::AtMostOnce, None, false, b"21"),
        );
        let p = find_publish_to(&acts, "sub").ok_or("the publish was not routed to sub")?;
        assert_eq!(p.topic, "home/loft/temp");
        assert_eq!(p.qos, QoS::AtMostOnce);
        assert_eq!(&p.payload[..], b"21");
        Ok(())
    }

    #[test]
    fn qos1_publish_acks_publisher_and_delivers_then_clears_on_puback() -> TestResult {
        let mut b = allow_all();
        b.connect(connect("sub", true));
        b.handle("sub", subscribe("home/#", QoS::AtLeastOnce, 1));
        b.connect(connect("pub", true));
        let acts = b.handle(
            "pub",
            publish("home/x", QoS::AtLeastOnce, Some(5), false, b"v"),
        );
        // Publisher gets a PUBACK(5) Success.
        assert!(
            acts.iter().any(|a| matches!(a,
            Action::Send { client_id, packet: PacketV5::PubAck(ack) }
            if client_id == "pub" && ack.packet_id == 5 && ack.reason_code == ReasonCode::Success))
        );
        // Subscriber gets a PUBLISH with a server-assigned packet id.
        let p = find_publish_to(&acts, "sub").ok_or("the publish was not delivered to sub")?;
        let pid = p.packet_id.ok_or("a qos1 delivery needs a packet id")?;
        assert_eq!(p.qos, QoS::AtLeastOnce);
        // Subscriber acks; inflight is cleared (no resend on takeover later).
        let after = b.handle(
            "sub",
            PacketV5::PubAck(PubAckV5 {
                packet_id: pid,
                reason_code: ReasonCode::Success,
                properties: vec![],
            }),
        );
        assert_eq!(sends(&after), []);
        Ok(())
    }

    #[test]
    fn qos1_publish_with_no_subscribers_reports_no_matching() {
        let mut b = allow_all();
        b.connect(connect("pub", true));
        let acts = b.handle(
            "pub",
            publish("nobody/here", QoS::AtLeastOnce, Some(9), false, b"v"),
        );
        assert!(acts.iter().any(|a| matches!(a,
            Action::Send { packet: PacketV5::PubAck(ack), .. }
            if ack.packet_id == 9 && ack.reason_code == ReasonCode::NoMatchingSubscribers)));
    }

    #[test]
    fn qos2_full_handshake_both_directions() -> TestResult {
        let mut b = allow_all();
        b.connect(connect("sub", true));
        b.handle("sub", subscribe("home/#", QoS::ExactlyOnce, 1));
        b.connect(connect("pub", true));

        // Publisher → broker: PUBLISH qos2 ⇒ PUBREC to publisher + PUBLISH to sub.
        let acts = b.handle(
            "pub",
            publish("home/x", QoS::ExactlyOnce, Some(7), false, b"v"),
        );
        assert!(acts.iter().any(|a| matches!(a,
            Action::Send { client_id, packet: PacketV5::PubRec(r) }
            if client_id == "pub" && r.packet_id == 7)));
        let pid = find_publish_to(&acts, "sub")
            .ok_or("the publish was not delivered to sub")?
            .packet_id
            .ok_or("a qos2 delivery needs a packet id")?;

        // Publisher → broker: PUBREL(7) ⇒ PUBCOMP(7) to publisher.
        let comp = b.handle(
            "pub",
            PacketV5::PubRel(PubRelV5 {
                packet_id: 7,
                reason_code: ReasonCode::Success,
                properties: vec![],
            }),
        );
        assert!(comp.iter().any(|a| matches!(a,
            Action::Send { client_id, packet: PacketV5::PubComp(c) }
            if client_id == "pub" && c.packet_id == 7)));

        // Subscriber → broker: PUBREC(pid) ⇒ PUBREL(pid) to subscriber.
        let rel = b.handle(
            "sub",
            PacketV5::PubRec(PubRecV5 {
                packet_id: pid,
                reason_code: ReasonCode::Success,
                properties: vec![],
            }),
        );
        assert!(rel.iter().any(|a| matches!(a,
            Action::Send { client_id, packet: PacketV5::PubRel(r) }
            if client_id == "sub" && r.packet_id == pid)));

        // Subscriber → broker: PUBCOMP(pid) completes; nothing further.
        let done = b.handle(
            "sub",
            PacketV5::PubComp(PubCompV5 {
                packet_id: pid,
                reason_code: ReasonCode::Success,
                properties: vec![],
            }),
        );
        assert_eq!(sends(&done), []);
        Ok(())
    }

    #[test]
    fn retained_message_delivered_on_new_subscription() -> TestResult {
        let mut b = allow_all();
        b.connect(connect("pub", true));
        b.handle(
            "pub",
            publish("home/loft/temp", QoS::AtLeastOnce, Some(1), true, b"21.0"),
        );
        assert_eq!(b.retained_count(), 1);

        b.connect(connect("sub", true));
        let acts = b.handle("sub", subscribe("home/#", QoS::AtLeastOnce, 2));
        let p = find_publish_to(&acts, "sub").ok_or("the retained message was not delivered")?;
        assert_eq!(p.topic, "home/loft/temp");
        assert!(p.retain, "retained delivery sets RETAIN=1");
        assert_eq!(&p.payload[..], b"21.0");
        Ok(())
    }

    #[test]
    fn empty_retained_publish_clears_the_topic() {
        let mut b = allow_all();
        b.connect(connect("pub", true));
        b.handle(
            "pub",
            publish("home/loft/temp", QoS::AtLeastOnce, Some(1), true, b"21.0"),
        );
        b.handle(
            "pub",
            publish("home/loft/temp", QoS::AtLeastOnce, Some(2), true, b""),
        );
        assert_eq!(b.retained_count(), 0);
    }

    #[test]
    fn persistent_session_queues_offline_and_delivers_on_resume() -> TestResult {
        let mut b = allow_all();
        // Subscriber with a non-zero session expiry, clean_start = false.
        let mut sub_connect = connect("sub", false);
        sub_connect.properties = vec![Property::SessionExpiryInterval(3600)];
        b.connect(sub_connect.clone());
        b.handle("sub", subscribe("home/#", QoS::AtLeastOnce, 1));
        // Subscriber drops off the network (ungraceful) — session persists.
        b.network_disconnect("sub");

        b.connect(connect("pub", true));
        let while_offline = b.handle(
            "pub",
            publish("home/x", QoS::AtLeastOnce, Some(5), false, b"v"),
        );
        assert!(
            find_publish_to(&while_offline, "sub").is_none(),
            "offline: nothing sent"
        );

        // Resume: CONNACK session_present=true, queued PUBLISH delivered.
        let resume = b.connect(sub_connect);
        assert!(resume.iter().any(|a| matches!(a,
            Action::Send { packet: PacketV5::ConnAck(ack), .. } if ack.session_present)));
        let p = find_publish_to(&resume, "sub")
            .ok_or("the queued message was not delivered on resume")?;
        assert_eq!(p.topic, "home/x");
        Ok(())
    }

    #[test]
    fn clean_start_discards_prior_session() {
        let mut b = allow_all();
        let mut c = connect("sub", false);
        c.properties = vec![Property::SessionExpiryInterval(3600)];
        b.connect(c);
        b.handle("sub", subscribe("home/#", QoS::AtLeastOnce, 1));
        b.network_disconnect("sub");
        // Reconnect clean: session_present must be false, subscription gone.
        let acts = b.connect(connect("sub", true));
        assert!(acts.iter().any(|a| matches!(a,
            Action::Send { packet: PacketV5::ConnAck(ack), .. } if !ack.session_present)));
    }

    #[test]
    fn last_will_is_published_on_ungraceful_disconnect() -> TestResult {
        let mut b = allow_all();
        b.connect(connect("watcher", true));
        b.handle("watcher", subscribe("home/+/status", QoS::AtMostOnce, 1));

        let mut dier = connect("dier", true);
        dier.will = Some(Will {
            topic: "home/dier/status".into(),
            payload: Bytes::from_static(b"offline"),
            qos: QoS::AtMostOnce,
            retain: false,
            properties: vec![],
        });
        b.connect(dier);

        let acts = b.network_disconnect("dier");
        let p = find_publish_to(&acts, "watcher").ok_or("the will was not routed")?;
        assert_eq!(p.topic, "home/dier/status");
        assert_eq!(&p.payload[..], b"offline");
        Ok(())
    }

    #[test]
    fn graceful_disconnect_suppresses_the_will() {
        let mut b = allow_all();
        b.connect(connect("watcher", true));
        b.handle("watcher", subscribe("home/+/status", QoS::AtMostOnce, 1));
        let mut dier = connect("dier", true);
        dier.will = Some(Will {
            topic: "home/dier/status".into(),
            payload: Bytes::from_static(b"offline"),
            qos: QoS::AtMostOnce,
            retain: false,
            properties: vec![],
        });
        b.connect(dier);
        // Normal DISCONNECT then network teardown: no will.
        b.handle(
            "dier",
            PacketV5::Disconnect(DisconnectV5 {
                reason_code: ReasonCode::Success,
                properties: vec![],
            }),
        );
        let acts = b.network_disconnect("dier");
        assert!(find_publish_to(&acts, "watcher").is_none());
    }

    #[test]
    fn acl_denied_publish_is_not_routed() {
        let mut auth = Authenticator::default();
        auth.set_anonymous(true);
        auth.set_default_allow(false);
        auth.allow_any(AclAction::Subscribe, "#");
        auth.allow_any(AclAction::Publish, "home/#");
        let mut b = Broker::new(BrokerConfig::default(), auth);
        b.connect(connect("sub", true));
        b.handle("sub", subscribe("#", QoS::AtLeastOnce, 1));
        b.connect(connect("pub", true));
        let acts = b.handle(
            "pub",
            publish("factory/secret", QoS::AtLeastOnce, Some(3), false, b"x"),
        );
        assert!(
            find_publish_to(&acts, "sub").is_none(),
            "denied publish not routed"
        );
        assert!(acts.iter().any(|a| matches!(a,
            Action::Send { packet: PacketV5::PubAck(ack), .. }
            if ack.packet_id == 3 && ack.reason_code == ReasonCode::NotAuthorized)));
    }

    #[test]
    fn no_local_subscription_does_not_echo_to_publisher() {
        let mut b = allow_all();
        b.connect(connect("c", true));
        b.handle(
            "c",
            PacketV5::Subscribe(SubscribeV5 {
                packet_id: 1,
                properties: vec![],
                subscriptions: vec![SubscriptionV5 {
                    topic_filter: "home/#".into(),
                    qos: QoS::AtMostOnce,
                    no_local: true,
                    retain_as_published: false,
                    retain_handling: RetainHandling::SendOnSubscribe,
                }],
            }),
        );
        let acts = b.handle("c", publish("home/x", QoS::AtMostOnce, None, false, b"v"));
        assert!(
            find_publish_to(&acts, "c").is_none(),
            "no-local must not echo"
        );
    }

    #[test]
    fn second_connection_with_same_id_takes_over() {
        let mut b = allow_all();
        b.connect(connect("dup", true));
        let acts = b.connect(connect("dup", true));
        assert!(acts.iter().any(|a| matches!(a,
            Action::Drop { client_id, reason } if client_id == "dup" && *reason == ReasonCode::SessionTakenOver)));
        assert_eq!(b.session_count(), 1);
    }

    #[test]
    fn ping_is_answered() {
        let mut b = allow_all();
        b.connect(connect("c", true));
        let acts = b.handle("c", PacketV5::PingReq);
        assert!(matches!(sends(&acts)[0].1, PacketV5::PingResp));
    }
}
