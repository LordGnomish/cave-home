//! Async broker runtime (behind the `runtime` feature).
//!
//! The runtime is pure transport: it accepts TCP, TLS and WebSocket
//! connections, frames MQTT packets off the wire, and feeds them to the
//! I/O-free [`Broker`](crate::broker::Broker) decision core, applying the
//! [`Action`](crate::broker::Action)s the core returns. All protocol
//! logic lives in the core; nothing here interprets MQTT semantics.
//!
//! Every listener serves MQTT 5.0 and MQTT 3.1.1 clients side by side. The
//! first frame of a connection, its CONNECT, names the protocol level:
//! level 5 is read and written with the [`v5`](crate::v5) codec, level 4
//! goes through [`crate::v311`], which translates between 3.1.1 packets and
//! the 5.0 packets the core works with.
//!
//! A network connection has two tasks: a reader, which brings the client's
//! packets to the broker, and a writer, which sends what the broker
//! addresses to the client. The broker knows clients by client identifier;
//! the [`Hub`] knows which network connection is the one registered under
//! an identifier right now, and only that connection speaks for the client.
//!
//! What the broker sends to a client waits for the connection's writer in a
//! queue with a limit ([`outbox`]); the hub never waits for a connection. The
//! lock of the broker is held for one piece of work at a time and never while
//! something is awaited, so nobody waits for a task that does not get its turn.
//! A connection that is to be closed is given up after a limited time,
//! whatever its writer is doing ([`Server::with_close_timeout`]).
//!
//! The reader of a connection also keeps the Keep Alive of its CONNECT
//! ([`KeepAlive`]; 5.0 §3.1.2.10, 3.1.1 §3.1.2.10): a client that lets one
//! and a half times its Keep Alive pass without a control packet is closed
//! as a client whose connection is lost.
//!
//! The broker core has no clock. It is told the time with everything that is
//! done with it, and one timer waits for the moment at which something is due
//! although nothing is done: the session of a client ends that has not come
//! back, its Will is published, or a retained message expires.
//!
//! A listener goes on after an error of `accept` that passes, and ends when
//! its listening socket cannot be used ([`accept`]).
//!
//! What is to be there after a restart is written to disk by a thread of its
//! own, now and then, if there is a place for it ([`saving`]).
//!
//! The program the server runs in has clients of its own ([`LocalClient`]).
//! In the registry such a client stands where a connection would, with a
//! mailbox ([`mailbox`]) in the place of a writer. It has neither a
//! connection nor a task.
//!
//! [`Server::stop`] ends all of it: the listeners, the connections and
//! their tasks, and the clients inside the process.

mod accept;
pub mod frame;
mod line;
mod local;
mod log;
mod mailbox;
mod outbox;
mod saving;
mod seats;
mod sign_in;
mod timer;
pub mod tls;
mod v311;
mod ws;

use crate::broker::{Action, Broker};
use crate::limits::{ConnectionLimits, DecodeLimits, RetainedLimits, SessionLimits};
pub use crate::limits::{
    DEFAULT_MAX_CONNECTIONS, DEFAULT_MAX_CONNECTIONS_PER_ADDRESS, DEFAULT_MAX_IN_FLIGHT,
    DEFAULT_MAX_PROPERTIES, DEFAULT_MAX_RETAINED_BYTES, DEFAULT_MAX_RETAINED_MESSAGES,
    DEFAULT_MAX_STORED_BYTES, DEFAULT_MAX_STORED_SESSIONS, DEFAULT_MAX_SUBSCRIPTIONS,
    DEFAULT_MAX_TOPIC_FILTERS, DEFAULT_MAX_WAITING_BYTES, DEFAULT_MAX_WAITING_MESSAGES,
    DEFAULT_RECEIVE_MAXIMUM,
};
use crate::packet::QoS;
use crate::storage::{SaveTimes, Schedule};
use crate::v5::codec::decode_v5_within;
use crate::v5::packet::{ConnAckV5, ConnectV5, DisconnectV5, PacketV5, PublishV5};
use crate::v5::property::Property;
use crate::v5::reason::ReasonCode;
use accept::next_connection;
use frame::{Inbound, read_frame_within, starts_with_connect, write_packet};
use local::Departed;
pub use local::{Accepted, LocalClient, LocalClientError, ORDER_LIFETIME, Publisher};
pub use mailbox::Message;
use mailbox::Slot;
use outbox::{Full, Outbox, outbox};
use saving::Saving;
use seats::{Seats, Surplus};
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::io;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::task::coop::consume_budget;
use tokio::time::{Instant, timeout, timeout_at};
use tokio_rustls::TlsAcceptor;

/// A message bound for one connection's writer task.
enum ConnMsg {
    Packet(Box<PacketV5>),
    /// The connection speaks MQTT 3.1.1: from here on its writer sends every
    /// packet in its 3.1.1 form. Sent by the connection's own reader, ahead
    /// of anything the broker addresses to it.
    V311,
    Close,
}

/// What a network connection holds once the broker has accepted its CONNECT:
/// the client identifier it speaks for, the number that tells it from every
/// other connection that has been, or will be, registered under that
/// identifier, and the Keep Alive of the CONNECT. A client inside the
/// process holds one as well, without a Keep Alive.
struct Registration {
    client_id: String,
    conn_id: u64,
    keep_alive: KeepAlive,
}

/// How long the client of a network connection may let pass without a
/// control packet: one and a half times the Keep Alive of its CONNECT (5.0
/// §3.1.2.10 `[MQTT-3.1.2-22]`, 3.1.1 §3.1.2.10 `[MQTT-3.1.2-24]`), or no
/// limit for a Keep Alive of 0, which turns the mechanism off.
///
/// The Keep Alive is the one the client sent. The listeners do not assign
/// another one (the CONNACK property Server Keep Alive, 5.0 §3.2.2.3.14),
/// so the client's own value is the one to use (5.0 `[MQTT-3.2.2-22]`).
///
/// It belongs to the network connection, not to the session: a connection
/// that takes a session over is held to the Keep Alive of its own CONNECT.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct KeepAlive(Option<Duration>);

impl KeepAlive {
    /// The limit for a Keep Alive of `keep_alive_secs` seconds, the largest
    /// of which, 65 535, gives 27 hours, 18 minutes and 22.5 seconds.
    fn of(keep_alive_secs: u16) -> Self {
        if keep_alive_secs == 0 {
            return Self(None);
        }
        Self(Some(Duration::from_millis(
            u64::from(keep_alive_secs) * 1500,
        )))
    }

    /// The moment by which the next control packet of the client has to be
    /// complete, when the listener has taken in the last one at `last`.
    fn after(self, last: Instant) -> Deadline {
        Deadline(self.0.and_then(|limit| last.checked_add(limit)))
    }
}

/// Where the packets go that the broker addresses to a client.
enum Destination {
    /// To the writer of its network connection.
    Connection(Outbox),
    /// Into the mailbox of a client inside the process ([`local`]).
    Mailbox(Slot),
}

/// The network connection registered under a client identifier, or the
/// client inside the process that has it.
struct Registered {
    conn_id: u64,
    destination: Destination,
}

impl Registered {
    /// Hand over a packet the broker addresses to the client.
    ///
    /// A mailbox takes messages, and every one of them. The other packets
    /// for a client inside the process are the answers to its requests; it
    /// has them already ([`State::request`]).
    ///
    /// # Errors
    /// [`Full`] when the packet does not fit into the queue of the
    /// connection ([`Outbox::send`]).
    fn send(&self, packet: PacketV5) -> Result<(), Full> {
        match (&self.destination, packet) {
            (Destination::Connection(outbox), packet) => outbox.send(packet),
            (Destination::Mailbox(slot), PacketV5::Publish(message)) => {
                slot.post(message);
                Ok(())
            }
            (Destination::Mailbox(_), _) => Ok(()),
        }
    }

    /// Hand over a message that can be left out if it does not fit into the queue
    /// of the connection. Returns whether it has been handed over.
    fn offer(&self, message: PublishV5) -> bool {
        match &self.destination {
            Destination::Connection(outbox) => outbox.offer(message),
            Destination::Mailbox(slot) => {
                slot.post(message);
                true
            }
        }
    }

    /// Have the broker's side of the connection closed by its writer, after
    /// everything that is already queued for it. A 5.0 client is first sent
    /// DISCONNECT with `reason` (5.0 §3.14, `[MQTT-4.13.2-1]`); 3.1.1 has no
    /// server-sent DISCONNECT, so a 3.1.1 client's connection is closed
    /// without a packet. The connection's task is told at once: it stops
    /// reading and gives the writer a limited time
    /// ([`Server::with_close_timeout`]). A DISCONNECT that does not fit
    /// into the queue is left out.
    ///
    /// For a client inside the process there is nothing to do: its mailbox
    /// hands out what is in it and then ends, as soon as the slot is gone,
    /// which goes together with the entry in the registry.
    fn close(&self, reason: ReasonCode) {
        let Destination::Connection(outbox) = &self.destination else {
            return;
        };
        let disconnect = PacketV5::Disconnect(DisconnectV5 {
            reason_code: reason,
            properties: vec![],
        });
        let _ = outbox.send(disconnect);
        outbox.close();
    }
}

/// The broker and the registry of the network connections its clients are
/// connected on, keyed by client identifier; the clients inside the process
/// are in it too. Both change together, under one lock: the broker's answer
/// to a packet is queued to the connections that are registered at that
/// moment.
struct State {
    broker: Broker,
    conns: HashMap<String, Registered>,
    last_conn: u64,
    /// When to save what has changed, `None` when nobody keeps it.
    schedule: Option<Schedule>,
    /// Whether a CONNECT was refused because of its user name or its password.
    has_not_let_in: bool,
}

impl State {
    /// When there is something to be saved, as of `now`.
    fn save_due(&mut self, now: Instant) -> Option<Instant> {
        let schedule = self.schedule.as_mut()?;
        if let Some(pressing) = self.broker.take_pressing() {
            schedule.changed(pressing, now.into_std());
        }
        schedule.due().map(Instant::from_std)
    }

    /// Tell the broker the time, and send what that makes it send: the Wills
    /// that have been held back until now ([`Broker::advance`]).
    fn advance(&mut self, now: Instant) {
        let actions = self.broker.advance(now.into_std());
        self.apply(actions);
    }

    /// Whether `registration` is still the connection its client identifier
    /// is registered under. It no longer is once the session has been taken
    /// over or the broker has had the connection closed.
    fn is_current(&self, registration: &Registration) -> bool {
        self.conns
            .get(&registration.client_id)
            .is_some_and(|registered| registered.conn_id == registration.conn_id)
    }

    /// Register a client the broker has accepted, under a number that no
    /// other registration has or will have.
    fn register(
        &mut self,
        client_id: String,
        destination: Destination,
        keep_alive: KeepAlive,
    ) -> Registration {
        self.last_conn += 1;
        let conn_id = self.last_conn;
        let registered = Registered {
            conn_id,
            destination,
        };
        self.conns.insert(client_id.clone(), registered);
        Registration {
            client_id,
            conn_id,
            keep_alive,
        }
    }

    /// Process the CONNECT of the network connection behind `outbox`.
    /// Returns its registration, or `None` when the CONNECT was refused and
    /// the connection is to be closed.
    ///
    /// A CONNECT the broker refuses is answered and closed on the network
    /// connection it arrived on, and nowhere else (5.0 `[MQTT-3.2.2-7]`,
    /// 3.1.1 `[MQTT-3.2.2-5]`). The client identifier it names may belong to
    /// a connected client; that client's connection, session and Will are
    /// not touched, because a session is taken over only by a CONNECT the
    /// broker accepts.
    ///
    /// An accepted CONNECT for the client identifier of a connected client
    /// takes the session over (5.0 `[MQTT-3.1.4-3]`, 3.1.1
    /// `[MQTT-3.1.4-2]`): the existing connection is closed — a 5.0 client
    /// is sent DISCONNECT with Reason Code 0x8E first — and leaves the
    /// registry at once, so nothing it still sends reaches the broker and
    /// its end is not taken for the end of the client.
    ///
    /// The CONNACK that accepts a connection announces the listener's
    /// maximum packet size in the property Maximum Packet Size (5.0
    /// §3.2.2.3.6), and how many messages at `QoS` 2 the client may leave
    /// unreleased in Receive Maximum (§3.2.2.3.3) if that is less than it would
    /// take for granted; a 3.1.1 CONNACK has no properties, and the connection's
    /// writer leaves it out.
    ///
    /// The Will of the connection that is taken over is published as the
    /// broker decides (5.0 `[MQTT-3.1.4-3]`, `[MQTT-3.1.3-9]`, 3.1.1
    /// `[MQTT-3.1.2-8]`): it is queued to the connections of the clients
    /// subscribed to it, and to the new connection, after its CONNACK, when
    /// the session continues and is itself subscribed to it. The end of the
    /// old connection publishes nothing more ([`Self::disconnect`]).
    ///
    /// With the CONNACK the connection is sent what a session that continues
    /// has not had acknowledged, whatever the size of that
    /// ([`Outbox::send_again`]), and as much of what has waited in it as may be
    /// under way. If something does not fit into its queue, the connection is
    /// closed like any other for which a packet does not fit
    /// ([`Self::lost`]), and `None` is returned.
    ///
    /// Where there are too many connections already, the broker does not hear of
    /// the CONNECT ([`seats`]), unless it is for the client identifier of a
    /// connected client.
    fn connect(
        &mut self,
        connect: ConnectV5,
        outbox: &Outbox,
        limits: Limits,
    ) -> Option<Registration> {
        if let Some(surplus) = limits.surplus.filter(|_| self.is_one_more(&connect)) {
            let _ = outbox.send(PacketV5::ConnAck(ConnAckV5 {
                session_present: false,
                reason_code: surplus.reason,
                properties: vec![],
            }));
            outbox.close();
            return None;
        }
        let keep_alive = KeepAlive::of(connect.keep_alive_secs);
        self.broker.set_session_limits(limits.of_sessions());
        self.broker.set_retained_limits(limits.retained);
        let actions = self.broker.connect(connect);

        // The CONNACK tells whether the broker accepted the CONNECT, and
        // under which client identifier.
        let accepted = actions.iter().find_map(|action| match action {
            Action::Send {
                client_id,
                packet: PacketV5::ConnAck(ack),
            } if ack.reason_code == ReasonCode::Success => Some(client_id.clone()),
            _ => None,
        });
        let Some(client_id) = accepted else {
            // Refused: whatever the broker returned is for this network
            // connection — the CONNACK with the refusal, and the Drop that
            // closes it.
            for action in actions {
                if let Action::Send { packet, .. } = action {
                    self.has_not_let_in |= matches!(
                        &packet,
                        PacketV5::ConnAck(ack) if ack.reason_code == ReasonCode::BadUserNameOrPassword
                    );
                    let _ = outbox.send(packet);
                }
            }
            outbox.close();
            return None;
        };

        let mut fits = true;
        let mut for_others = Vec::new();
        for action in actions {
            match action {
                // Accepted, and the client identifier was connected: the
                // Drop is for the connection registered under it.
                Action::Drop {
                    client_id: taken_over,
                    reason,
                } => {
                    if let Some(existing) = self.conns.remove(&taken_over) {
                        existing.close(reason);
                    }
                }
                // The CONNACK, then the Will of a connection that was taken
                // over if the session subscribed to it, and the messages a
                // resumed session had waiting: what the broker addresses to
                // the client is for the connection that sent the CONNECT.
                Action::Send {
                    client_id: receiver,
                    mut packet,
                } if receiver == client_id => {
                    if let PacketV5::ConnAck(ack) = &mut packet {
                        ack.properties
                            .push(Property::MaximumPacketSize(limits.max_packet_size));
                        // §3.2.2.3.3: 65 535 when it is absent.
                        let receive_maximum = limits.sessions.receive_maximum.max(1);
                        if receive_maximum < u16::MAX {
                            ack.properties
                                .push(Property::ReceiveMaximum(receive_maximum));
                        }
                    }
                    let queued = if comes_again(&packet) {
                        outbox.send_again(packet)
                    } else {
                        outbox.send(packet)
                    };
                    fits &= queued.is_ok();
                }
                // The Will of a connection that was taken over, for the
                // other clients subscribed to it.
                for_other @ Action::Send { .. } => for_others.push(for_other),
            }
        }
        if !fits {
            // The broker has accepted the CONNECT and takes the client for
            // connected; the connection is not registered.
            for_others.extend(self.lost(&client_id));
            self.apply(for_others);
            return None;
        }
        let destination = Destination::Connection(outbox.clone());
        let registration = self.register(client_id, destination, keep_alive);
        self.apply(for_others);
        Some(registration)
    }

    /// Whether `connect` would make one more connection, and not take the place
    /// of one there is. Whoever the broker does not know is not told: it refuses
    /// that one itself.
    fn is_one_more(&self, connect: &ConnectV5) -> bool {
        let client_id = self.broker.identifier(connect);
        self.broker.signs_in(connect) && !self.conns.contains_key(&client_id)
    }

    /// Bring a packet from a connection to the broker. Returns `false`,
    /// without the broker having seen the packet, when the connection is no
    /// longer the registered one; it is to be closed then.
    fn handle(&mut self, registration: &Registration, packet: PacketV5) -> bool {
        if !self.is_current(registration) {
            return false;
        }
        let subscribes = matches!(packet, PacketV5::Subscribe(_));
        let actions = self.broker.handle(&registration.client_id, packet);
        if subscribes {
            self.apply_offers(actions);
        } else {
            self.apply(actions);
        }
        true
    }

    /// Carry out the answer to a SUBSCRIBE: the SUBACK and what else has to
    /// arrive ([`Self::apply`]), and then what can be left out if it does not fit,
    /// the retained messages at `QoS` 0.
    ///
    /// Filters that overlap bring a message once each (5.0 §3.8.4), and that can
    /// be any number of times what is kept. So each message is offered once, and
    /// the copies after that. What does not fit is left out
    /// ([`Outbox::offer`]): at `QoS` 0 a client cannot count on a message (§4.3.1),
    /// and it can on its connection.
    fn apply_offers(&mut self, actions: Vec<Action>) {
        let mut rest = Vec::new();
        let mut offers = Vec::new();
        let mut copies = Vec::new();
        let mut topics = HashSet::new();
        for action in actions {
            match action {
                Action::Send {
                    client_id,
                    packet: PacketV5::Publish(message),
                } if message.qos == QoS::AtMostOnce => {
                    let is_first = topics.insert(message.topic.clone());
                    let list = if is_first { &mut offers } else { &mut copies };
                    list.push((client_id, message));
                }
                other => rest.push(other),
            }
        }
        self.apply(rest);
        let mut left_out = 0;
        for (client_id, message) in offers.into_iter().chain(copies) {
            let registered = self.conns.get(&client_id);
            let fits = registered.is_none_or(|registered| registered.offer(message));
            left_out += u64::from(!fits);
        }
        self.broker.have_been_left_out(left_out);
    }

    /// The network connection of `registration` has ended. If it is still
    /// the registered one, the client is gone: the broker hears of it and
    /// publishes the Will unless a DISCONNECT discarded it (5.0 §3.1.2.5).
    /// A connection that has been taken over ends without consequences for
    /// the one that replaced it.
    fn disconnect(&mut self, registration: &Registration) {
        if !self.is_current(registration) {
            return;
        }
        let actions = self.lost(&registration.client_id);
        self.apply(actions);
    }

    /// The client of `registration` has let one and a half times its Keep
    /// Alive pass without a control packet: its network connection is
    /// closed "as if the network had failed" (5.0 `[MQTT-3.1.2-22]`, 3.1.1
    /// `[MQTT-3.1.2-24]`).
    ///
    /// The connection is closed as the broker has a connection closed
    /// ([`Registered::close`]): a 5.0 client is first sent DISCONNECT with
    /// Reason Code 0x8D, Keep Alive timeout (5.0 §3.14.2.1), behind what is
    /// already queued for it and only if that fits into the queue; a 3.1.1
    /// client is sent nothing. Then the connection is lost to the broker
    /// like every connection that ends without a DISCONNECT from its client
    /// ([`Self::lost`]): it leaves the registry, the Will is published (5.0
    /// §3.1.2.5, 3.1.1 §3.1.2.5: "The Client fails to communicate within
    /// the Keep Alive time"), and the session is kept or discarded as
    /// usual.
    ///
    /// Nothing happens when the connection is not the registered one any
    /// more. Its session has been taken over, or it is being closed for
    /// another reason, and that has been seen to: the client is not sent a
    /// second DISCONNECT, and no Will is published a second time.
    fn keep_alive_timeout(&mut self, registration: &Registration) {
        if !self.is_current(registration) {
            return;
        }
        if let Some(registered) = self.conns.get(&registration.client_id) {
            registered.close(ReasonCode::KeepAliveTimeout);
        }
        let actions = self.lost(&registration.client_id);
        self.apply(actions);
    }

    /// The network connection of the client `client_id` is lost to the
    /// broker: it has ended, or it is being closed because a packet did not
    /// fit into its queue. It leaves the registry, and the broker hears of
    /// it as of every connection that ends without a DISCONNECT from the
    /// client: the Will is published (5.0 §3.1.2.5, 3.1.1
    /// `[MQTT-3.1.2-8]`), and the session is kept or discarded as for any
    /// other lost connection. Returns what the broker wants done.
    fn lost(&mut self, client_id: &str) -> Vec<Action> {
        self.conns.remove(client_id);
        self.broker.network_disconnect(client_id)
    }

    /// Close the connections of `username`, and let the broker know as for a
    /// connection that is lost.
    fn send_away(&mut self, username: &str) {
        let theirs = self
            .broker
            .connected()
            .filter(|(_, name)| *name == Some(username));
        let theirs: Vec<String> = theirs.map(|(client_id, _)| client_id.to_owned()).collect();
        for client_id in theirs {
            if let Some(registered) = self.conns.get(&client_id) {
                registered.close(ReasonCode::NotAuthorized);
            }
            let actions = self.lost(&client_id);
            self.apply(actions);
        }
    }

    /// The server stops: every registered connection is closed as the
    /// broker has a connection closed ([`Registered::close`]), a 5.0 client
    /// with DISCONNECT and Reason Code 0x8B, Server shutting down (5.0
    /// §3.14.2.1), and the broker hears of each of them as of a connection
    /// that ends without a DISCONNECT from its client.
    ///
    /// So every Will is published: "The Server closes the Network
    /// Connection without first receiving a DISCONNECT packet with a Reason
    /// Code 0x00" (5.0 §3.1.2.5), after the connection has been closed
    /// (`[MQTT-3.1.2-8]` in both versions). The server MAY put that off to
    /// its next start (§3.1.2.5 in both versions); it does not, because it
    /// need not have a place to keep them. Only a Will that has to wait for its
    /// Will Delay Interval is not published: its session goes on, on disk, or
    /// goes together with the server. All connections are closed before
    /// the first Will is published, so a Will reaches the retained messages
    /// and the stored sessions, and no client: one that has been sent
    /// DISCONNECT must not be sent anything after it (5.0
    /// `[MQTT-3.14.4-1]`). It reaches no client inside the process either:
    /// that would take every device for broken at the moment the home itself
    /// goes.
    fn stop(&mut self) {
        let closed = std::mem::take(&mut self.conns);
        for registered in closed.values() {
            registered.close(ReasonCode::ServerShuttingDown);
        }
        for client_id in closed.keys() {
            let actions = self.lost(client_id);
            self.apply(actions);
        }
    }

    /// Carry out what the broker returned for a packet or a lost connection.
    ///
    /// Packets are handed to the queues of their connections in the order
    /// the broker returned them, and nothing here waits: a packet that does
    /// not fit into the queue of its connection is not queued, and that
    /// connection is closed without a DISCONNECT (5.0 `[MQTT-4.13.2-1]`
    /// leaves the packet optional; the client is not reading) and is lost
    /// to the broker ([`Self::lost`]). What follows from that, the Will,
    /// comes after everything that is already pending for the other
    /// connections.
    fn apply(&mut self, actions: Vec<Action>) {
        let mut pending = VecDeque::from(actions);
        while let Some(action) = pending.pop_front() {
            match action {
                Action::Send { client_id, packet } => {
                    let fits = self
                        .conns
                        .get(&client_id)
                        .is_none_or(|registered| registered.send(packet).is_ok());
                    if !fits {
                        pending.extend(self.lost(&client_id));
                    }
                }
                // The broker has a connected client closed: its connection
                // leaves the registry, so nothing it still sends reaches the
                // broker, and the broker is told at once that the client is
                // gone instead of when the client lets go of its socket.
                Action::Drop { client_id, reason } => {
                    if let Some(registered) = self.conns.remove(&client_id) {
                        registered.close(reason);
                        pending.extend(self.broker.network_disconnect(&client_id));
                    }
                }
            }
        }
    }
}

/// Whether `packet`, behind a CONNACK, is one the client was sent on an earlier
/// connection of its session (5.0 §4.4 `[MQTT-4.4.0-1]`).
const fn comes_again(packet: &PacketV5) -> bool {
    match packet {
        PacketV5::Publish(message) => message.dup,
        PacketV5::PubRel(_) => true,
        _ => false,
    }
}

/// The [`State`] shared by every connection of a [`Server`], and what the
/// server needs to stop.
struct Hub {
    /// To be used with [`Self::enter`].
    ///
    /// The lock is one that is not awaited. A lock that is belongs to whoever
    /// has waited for it longest, also when that is a future nobody polls any
    /// more: a program that has begun a `publish` and turned to something else
    /// would hold up every device.
    state: Mutex<State>,
    /// The clients inside the process that have been dropped and could not
    /// be taken out of `state` at that moment ([`Self::leave`]).
    departed: Departed,
    /// Whether the server has been told to stop. Set under the lock of
    /// `state`, so that no CONNECT is accepted once the connections have
    /// been closed.
    stopping: watch::Sender<bool>,
    /// How many `serve_*` calls and tasks of connections there are
    /// ([`Running`]).
    running: watch::Sender<usize>,
    /// When the broker is to be told the time at the latest, `None` when there
    /// is no need to. Set under the lock of `state`, after everything that is
    /// done with it.
    due: watch::Sender<Option<Instant>>,
    /// Locked by the one that waits for that moment ([`Self::keep_time`]).
    timekeeper: tokio::sync::Mutex<()>,
    /// The place on disk, if there is one.
    saving: OnceLock<Saving>,
    /// When to save next, in the same way.
    save_due: watch::Sender<Option<Instant>>,
    /// Locked by the one that waits for that moment ([`Self::keep_saving`]).
    saver: tokio::sync::Mutex<()>,
    /// How many network connections there are.
    seats: Seats,
    /// The passwords that are tried.
    door: sign_in::Door,
}

/// One `serve_*` call of a [`Server`], or the task of one connection, for
/// as long as it runs. It is let go of last, after the listener or the
/// connection.
struct Running(Arc<Hub>);

impl Running {
    fn new(hub: &Arc<Hub>) -> Self {
        hub.running.send_modify(|running| *running += 1);
        Self(hub.clone())
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.running.send_modify(|running| *running -= 1);
    }
}

impl Hub {
    fn new(broker: Broker) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                broker,
                conns: HashMap::new(),
                last_conn: 0,
                schedule: None,
                has_not_let_in: false,
            }),
            departed: Departed::default(),
            stopping: watch::Sender::new(false),
            running: watch::Sender::new(0),
            due: watch::Sender::new(None),
            timekeeper: tokio::sync::Mutex::new(()),
            saving: OnceLock::new(),
            save_due: watch::Sender::new(None),
            saver: tokio::sync::Mutex::new(()),
            seats: Seats::default(),
            door: sign_in::Door::default(),
        })
    }

    /// The state, once nobody else has it. A hook of the broker that panics
    /// leaves the lock poisoned; what it was asked about is not done then, and
    /// the home goes on.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Do `work` under the lock of the state. Everything that is done with the
    /// broker and the registry is done here, at once and without waiting for
    /// anything in between.
    ///
    /// Whoever can be here again and again, a connection or a program that
    /// publishes, first lets other tasks have their turn (`consume_budget`),
    /// the writers of the connections above all.
    ///
    /// The broker is told the time first ([`State::advance`]): a session whose
    /// end has come is not there any more, although the [`timer`] may not have
    /// had its turn yet.
    ///
    /// A client inside the process that was dropped while somebody else had
    /// the lock has left word of it ([`Self::leave`]), and its session is
    /// ended before anything else happens. So nothing that begins after a
    /// client has been dropped finds it.
    ///
    /// What there is for the log is written once the lock is open again: a log
    /// can take its time.
    fn enter<R>(&self, work: impl FnOnce(&mut State) -> R) -> R {
        let mut state = self.state();
        state.advance(Instant::now());
        for registration in self.departed.take() {
            state.disconnect(&registration);
        }
        let result = work(&mut state);
        let due = state.broker.next_due().map(Instant::from_std);
        self.due
            .send_if_modified(|before| std::mem::replace(before, due) != due);
        let save_due = state.save_due(Instant::now());
        self.save_due
            .send_if_modified(|before| std::mem::replace(before, save_due) != save_due);
        let full_sessions = state.broker.take_full_sessions();
        let full_retained = state.broker.take_full_retained();
        let has_not_let_in = std::mem::take(&mut state.has_not_let_in);
        drop(state);
        for client_id in full_sessions {
            log::session_is_full(&client_id);
        }
        if let Some(client_id) = full_retained {
            log::no_room_for_retained(&client_id);
        }
        if has_not_let_in {
            log::not_let_in();
        }
        result
    }

    /// Tell the listeners and the connections to end: the registered
    /// connections first ([`State::stop`]), then everything else, which
    /// waits for [`Self::stopping`].
    fn stop(&self) {
        self.enter(|state| {
            state.stop();
            self.stopping.send_replace(true);
        });
    }

    /// Wait until the server has been told to stop.
    async fn stopping(&self) {
        // An error would mean that the sender is gone, and it is in `self`.
        let _ = self.stopping.subscribe().wait_for(|stop| *stop).await;
    }

    /// Wait until no `serve_*` call and no task of a connection is left.
    async fn ended(&self) {
        let _ = self
            .running
            .subscribe()
            .wait_for(|running| *running == 0)
            .await;
    }

    /// [`State::connect`]. A CONNECT that arrives once the server has been
    /// told to stop does not reach the broker and is not answered; `None`
    /// has the connection closed.
    fn connect(&self, connect: ConnectV5, outbox: &Outbox, limits: Limits) -> Option<Registration> {
        self.enter(|state| {
            if *self.stopping.borrow() {
                return None;
            }
            let registration = state.connect(connect, outbox, limits)?;
            if let Some(surplus) = limits.surplus {
                self.seats.has_its_place(surplus);
            }
            Some(registration)
        })
    }

    /// [`State::handle`]. A WebSocket message can hold a great many packets, and
    /// the answers to them are written in between.
    async fn handle(&self, registration: &Registration, packet: PacketV5) -> bool {
        consume_budget().await;
        self.enter(|state| state.handle(registration, packet))
    }

    /// [`State::keep_alive_timeout`].
    fn keep_alive_timeout(&self, registration: &Registration) {
        self.enter(|state| state.keep_alive_timeout(registration));
    }

    /// The end of a network connection, whichever side ended it: the broker
    /// hears of it ([`State::disconnect`]), and the writer — unless it has
    /// ended already — closes the connection after what is still queued.
    ///
    /// The writer has `close_timeout` for that
    /// ([`Server::with_close_timeout`]). A writer that is not done by then
    /// — its client does not read — is stopped where it is. Either way the
    /// writer has let go of the connection when this returns, and the
    /// caller drops the rest of it.
    async fn finish(
        &self,
        registration: Option<Registration>,
        outbox: &Outbox,
        mut writer: JoinHandle<()>,
        writer_ended: bool,
        close_timeout: Duration,
    ) {
        if let Some(registration) = registration {
            self.enter(|state| state.disconnect(&registration));
        }
        if !writer_ended {
            outbox.close();
            if timeout(close_timeout, &mut writer).await.is_err() {
                writer.abort();
                let _ = writer.await;
            }
        }
    }
}

/// Tell a 5.0 client that it announced a packet above the maximum packet
/// size: DISCONNECT with Reason Code 0x95 (5.0 §3.2.2.3.6). The caller
/// closes the connection (`[MQTT-4.13.1-1]`).
fn packet_too_large(tx: &Outbox) {
    disconnect(tx, ReasonCode::PacketTooLarge);
}

/// Tell a 5.0 client that its packet holds more properties or topic filters
/// than the listener takes in one packet: DISCONNECT with Reason Code 0x97,
/// Quota exceeded (5.0 §3.14.2.1). The caller closes the connection
/// (`[MQTT-4.13.2-1]`).
fn quota_exceeded(tx: &Outbox) {
    disconnect(tx, ReasonCode::QuotaExceeded);
}

/// Queue a DISCONNECT with `reason_code` for a 5.0 client.
fn disconnect(tx: &Outbox, reason_code: ReasonCode) {
    let disconnect = PacketV5::Disconnect(DisconnectV5 {
        reason_code,
        properties: vec![],
    });
    let _ = tx.send(disconnect);
}

/// Refuse a 5.0 CONNECT that holds more properties than the listener takes
/// in one property block: CONNACK with Reason Code 0x97, Quota exceeded,
/// and no properties (5.0 §3.2.2.2). The caller closes the connection
/// (`[MQTT-3.2.2-7]`). The broker has not seen the CONNECT.
fn refuse_quota_exceeded(tx: &Outbox) {
    let connack = PacketV5::ConnAck(ConnAckV5 {
        session_present: false,
        reason_code: ReasonCode::QuotaExceeded,
        properties: vec![],
    });
    let _ = tx.send(connack);
}

/// A moment by which something has to have arrived on a network
/// connection: its CONNECT ([`Server::with_connect_timeout`]), or the next
/// control packet of a connected client ([`KeepAlive`]). `None` when the
/// wait is so long that it has no end, or has none at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Deadline(Option<Instant>);

impl Deadline {
    /// No moment at all: what is waited for may take any time.
    const NEVER: Self = Self(None);

    /// Whether the moment has come at `now`. A wait without an end is never
    /// over.
    fn has_passed(self, now: Instant) -> bool {
        self.0.is_some_and(|deadline| deadline <= now)
    }
}

/// Take one step that has until `deadline`. Returns `None` when that passes
/// before the step is done.
///
/// For a connection that has not delivered its CONNECT yet the steps are the
/// TLS handshake, the WebSocket upgrade, reading the first frame or the next
/// WebSocket message; the caller closes it when `None` is returned, without a
/// packet (5.0 §3.1.4, 3.1.1 §3.1.4).
async fn in_time<F: Future>(deadline: Deadline, step: F) -> Option<F::Output> {
    match deadline.0 {
        Some(deadline) => timeout_at(deadline, step).await.ok(),
        None => Some(step.await),
    }
}

/// Take one step of the wait for the next control packet of a connected
/// client: reading its next frame, or its next WebSocket message. Returns
/// `None` when `due`, the end of its Keep Alive period ([`KeepAlive`]),
/// comes before the step is done; the caller ends the connection then
/// ([`Hub::keep_alive_timeout`]).
///
/// `None` also when `due` has come already. On a WebSocket more arrives
/// than control packets: the beginning of one, a Ping, a message without
/// content. None of that moves `due`, and none of it is waited for beyond
/// `due`, however closely one follows the other.
async fn before<F: Future>(due: Deadline, step: F) -> Option<F::Output> {
    if due.has_passed(Instant::now()) {
        return None;
    }
    in_time(due, step).await
}

/// Serve one byte-stream connection (TCP or TLS) to completion.
async fn serve_stream<S>(hub: Arc<Hub>, stream: S, limits: Limits, deadline: Deadline)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut rd, mut wr) = tokio::io::split(stream);
    let (tx, mut rx) = outbox(limits.max_queued_bytes);

    let mut writer = tokio::spawn(async move {
        let mut speaks_v311 = false;
        while let Some(msg) = rx.recv().await {
            match msg {
                ConnMsg::V311 => speaks_v311 = true,
                ConnMsg::Packet(p) if speaks_v311 => {
                    if !v311::write_stream(&mut wr, &p).await {
                        break;
                    }
                }
                ConnMsg::Packet(p) => {
                    if write_packet(&mut wr, &p).await.is_err() {
                        break;
                    }
                }
                ConnMsg::Close => {
                    use tokio::io::AsyncWriteExt;
                    let _ = wr.shutdown().await;
                    break;
                }
            }
        }
    });

    // The connection is read until the client ends it, until its writer
    // ends because nothing can be written to the client any more, or until
    // it is to be closed: the broker has it closed (session takeover), a
    // packet did not fit into its queue, or the server stops. In each case
    // there is nobody left to read for. A stop closes the queues of the
    // registered connections; `stopping` is for one that has not sent its
    // CONNECT yet.
    let mut registration = None;
    let writer_ended = tokio::select! {
        () = read_stream(&hub, &mut rd, &tx, &mut registration, limits, deadline) => false,
        _ = &mut writer => true,
        () = tx.closing() => false,
        () = hub.stopping() => false,
    };
    hub.finish(
        registration,
        &tx,
        writer,
        writer_ended,
        limits.close_timeout,
    )
    .await;
}

/// The reading side of a byte-stream connection: bring the client's packets
/// to the broker until the client ends the connection or the broker does.
/// `registration` is set as soon as the broker has accepted the CONNECT.
///
/// No packet above the maximum packet size is read. Before CONNECT the
/// connection that announces one is closed without a reply; a 5.0 client is
/// sent DISCONNECT with Reason Code 0x95 first (5.0 §3.2.2.3.6).
///
/// A packet that holds more properties or topic filters than the listener
/// takes in one packet is decoded up to the limit and not served: a 5.0
/// CONNECT is refused with CONNACK 0x97, a later 5.0 packet ends the
/// connection with DISCONNECT 0x97 (Quota exceeded).
///
/// The first frame, the CONNECT, has to be complete by `deadline`; the
/// connection is closed without a packet otherwise. Every later frame has
/// to be complete one and a half times the Keep Alive of the CONNECT after
/// the frame before it has been brought to the broker, unless the Keep
/// Alive is 0 (5.0 `[MQTT-3.1.2-22]`); [`Hub::keep_alive_timeout`] ends the
/// connection otherwise. The bytes of a frame that is not complete do not
/// count: the rule is about control packets.
async fn read_stream<R>(
    hub: &Hub,
    rd: &mut R,
    tx: &Outbox,
    registration: &mut Option<Registration>,
    limits: Limits,
    deadline: Deadline,
) where
    R: AsyncRead + Unpin,
{
    let max = limits.packet_size();
    // The first frame decides the protocol version. A connection that ends
    // or fails before it is complete, or has not delivered it in time, is
    // not served.
    let first = in_time(deadline, read_frame_within(rd, max)).await;
    let Some(Ok(Inbound::Frame(first))) = first else {
        return;
    };
    if v311::serve_stream(hub, &first, rd, tx, registration, limits).await {
        return;
    }
    // Nothing but a CONNECT is decoded before the broker has accepted one.
    if !starts_with_connect(&first) {
        return;
    }
    let connect = match decode_v5_within(&first, limits.decode) {
        Ok((PacketV5::Connect(connect), _)) => connect,
        // The decoder gets to the properties after protocol name and
        // version: this is a 5.0 CONNECT.
        Err(error) if error.exceeds_a_limit() => {
            refuse_quota_exceeded(tx);
            return;
        }
        Ok(_) | Err(_) => return,
    };
    let Some(admitted) = hub.sign_in(connect, tx, limits).await else {
        return;
    };
    let registration = registration.insert(admitted);
    // The CONNECT is a control packet from the client like those that
    // follow: the Keep Alive period begins here.
    let mut due = registration.keep_alive.after(Instant::now());

    loop {
        let Some(read) = before(due, read_frame_within(rd, max)).await else {
            hub.keep_alive_timeout(registration);
            return;
        };
        let frame = match read {
            Ok(Inbound::Frame(frame)) => frame,
            Ok(Inbound::TooLarge) => {
                packet_too_large(tx);
                return;
            }
            Ok(Inbound::End) | Err(_) => return,
        };
        let packet = match decode_v5_within(&frame, limits.decode) {
            Ok((packet, _)) => packet,
            Err(error) => {
                if error.exceeds_a_limit() {
                    quota_exceeded(tx);
                }
                return;
            }
        };
        let last = matches!(packet, PacketV5::Disconnect(_));
        if !hub.handle(registration, packet).await || last {
            return;
        }
        due = registration.keep_alive.after(Instant::now());
    }
}

/// The maximum packet size of a [`Server`] that has not been given another
/// one: 8 MiB.
///
/// The protocol itself allows packets of up to 268 435 460 bytes (§2.1.4).
/// 8 MiB is a thirty-second of that and still leaves room for everything a
/// home publishes: sensor readings and commands are a few hundred bytes,
/// discovery and state documents a few kilobytes, firmware images are sent
/// in chunks, and a camera snapshot is a JPEG in the low megabytes.
pub const DEFAULT_MAX_PACKET_SIZE: u32 = 8 * 1024 * 1024;

/// How long a [`Server`] that has not been told otherwise waits for the
/// CONNECT of a network connection: 10 seconds.
///
/// Both standards leave the time open: "If the Server does not receive a
/// CONNECT packet within a reasonable amount of time after the Network
/// Connection is established, the Server SHOULD close the Network
/// Connection" (5.0 §3.1.4, 3.1.1 §3.1.4). A client sends its CONNECT as
/// soon as the connection stands; 10 seconds leave room for a TLS
/// handshake over a slow link.
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// How much memory may wait for one connection of a [`Server`] that has
/// not been given another limit: 16 MiB, twice the
/// [`DEFAULT_MAX_PACKET_SIZE`].
///
/// What waits are the packets the broker has addressed to the client and
/// the connection's writer has not written yet, counted as the memory they
/// take ([`Server::with_max_queued_bytes`]). A client that reads is far
/// from the limit: a few thousand retained messages of a kilobyte each,
/// sent at once to a new subscriber, come to less than half of it. Twice
/// the largest packet leaves room for a second packet of that size while
/// the first one is being written.
pub const DEFAULT_MAX_QUEUED_BYTES: usize = 16 * 1024 * 1024;

/// How long the writer of a connection that is to be closed has to write
/// what is queued for it, at a [`Server`] that has not been told otherwise:
/// 5 seconds.
///
/// A client that reads has the last packets in a fraction of that, the
/// DISCONNECT that tells it why the connection is closed among them (5.0
/// §3.14). For a client that does not read the time makes no difference,
/// and it is how long its socket is still held.
pub const DEFAULT_CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

/// How long the system tries to get to a client what a [`Server`] that has not
/// been told otherwise has written for it: 20 seconds.
///
/// A device in a Wi-Fi is out of reach now and then, while it changes to another
/// access point for example. The system tries again after a fifth of a second or
/// more, and each pause is twice as long as the one before, so it has tried up to
/// six times by then. Much longer would be too late for whatever opens a door:
/// the home gives a lock half a minute to say what it has done. The Keep Alive is
/// no help there. With one of 300 seconds, as there are locks that name it, a
/// connection can stall for 450.
pub const DEFAULT_DELIVERY_TIMEOUT: Duration = Duration::from_secs(20);

/// What a listener holds each of its connections to.
#[derive(Clone, Copy)]
struct Limits {
    /// [`Server::with_max_packet_size`].
    max_packet_size: u32,
    /// [`Server::with_max_properties`] and
    /// [`Server::with_max_topic_filters`].
    decode: DecodeLimits,
    /// [`Server::with_connect_timeout`].
    connect_timeout: Duration,
    /// [`Server::with_max_queued_bytes`].
    max_queued_bytes: usize,
    /// [`Server::with_close_timeout`].
    close_timeout: Duration,
    /// [`Server::with_delivery_timeout`].
    delivery_timeout: Duration,
    /// [`Server::with_max_in_flight`], [`Server::with_max_waiting_messages`],
    /// [`Server::with_max_waiting_bytes`],
    /// [`Server::with_max_stored_sessions`] and
    /// [`Server::with_max_stored_bytes`].
    sessions: SessionLimits,
    /// [`Server::with_max_retained_messages`] and
    /// [`Server::with_max_retained_bytes`].
    retained: RetainedLimits,
    /// [`Server::with_save_times`].
    save_times: SaveTimes,
    /// [`Server::with_max_connections`] and
    /// [`Server::with_max_connections_per_address`].
    connections: ConnectionLimits,
    /// Why the client of this connection is to be turned away, if there are too
    /// many ([`seats`]).
    surplus: Option<Surplus>,
}

impl Limits {
    /// The limits of a [`Server`] that has not been given others.
    const DEFAULT: Self = Self {
        max_packet_size: DEFAULT_MAX_PACKET_SIZE,
        decode: DecodeLimits::DEFAULT,
        connect_timeout: DEFAULT_CONNECT_TIMEOUT,
        max_queued_bytes: DEFAULT_MAX_QUEUED_BYTES,
        close_timeout: DEFAULT_CLOSE_TIMEOUT,
        delivery_timeout: DEFAULT_DELIVERY_TIMEOUT,
        sessions: SessionLimits::DEFAULT,
        retained: RetainedLimits::DEFAULT,
        save_times: SaveTimes::DEFAULT,
        connections: ConnectionLimits::DEFAULT,
        surplus: None,
    };

    /// What the broker is to keep in its sessions. What is under way to a
    /// client may take half of the queue of its connection: it comes again all
    /// at once on the next one, and there has to be room for something next to
    /// it.
    fn of_sessions(self) -> SessionLimits {
        let half = self.max_queued_bytes / 2;
        SessionLimits {
            max_in_flight_bytes: self.sessions.max_in_flight_bytes.min(half),
            ..self.sessions
        }
    }

    /// The deadline for the CONNECT of a network connection that has just
    /// been accepted.
    fn connect_deadline(self) -> Deadline {
        Deadline(Instant::now().checked_add(self.connect_timeout))
    }

    /// The maximum packet size as a buffer length.
    fn packet_size(self) -> usize {
        usize::try_from(self.max_packet_size).unwrap_or(usize::MAX)
    }
}

/// The broker server. Owns shared state; each `serve_*` accept loop runs
/// until the server is [stopped](Self::stop) or its listening socket cannot
/// be used, spawning a task per connection.
///
/// # What ends a listener
///
/// Two things end a `serve_*` call: the server is [stopped](Self::stop), or
/// `accept` returns an error that says that the listening socket itself
/// cannot be used. Of the errors accept(2) lists these are EBADF, EFAULT,
/// EINVAL, ENOTSOCK and EOPNOTSUPP; an error that does not come from the
/// system, because the runtime the listener belongs to is gone, is another
/// one.
///
/// No other error of `accept` ends it. After one that belongs to a single
/// connection, one that was aborted before it was accepted for example, the
/// next connection is accepted at once. When there is no file descriptor, no
/// buffer or no memory for a connection at the moment (EMFILE, ENFILE,
/// ENOBUFS, ENOMEM), and after an error that is not known, the listener waits
/// before it tries again: 10 milliseconds at first, twice as long each time
/// up to a second, and 10 milliseconds again once a connection has been
/// accepted. The connections that are open are served in the meantime, new
/// ones wait at the system, and a stop is not held up. What a connection
/// does once it has been accepted, a TLS handshake that fails among it, ends
/// that connection only.
///
/// The server does not report that a listener waits.
///
/// # Keep Alive
///
/// Every listener holds a connected client to the Keep Alive of its CONNECT
/// (5.0 §3.1.2.10, 3.1.1 §3.1.2.10); there is nothing to set. A client
/// that named a Keep Alive other than 0 and lets one and a half times that
/// pass without a control packet is closed "as if the network had failed"
/// (5.0 `[MQTT-3.1.2-22]`, 3.1.1 `[MQTT-3.1.2-24]`): its Will is published
/// (5.0 §3.1.2.5, 3.1.1 §3.1.2.5), its session is kept or discarded as for
/// every connection that is lost, and its client identifier can connect
/// again. A 5.0 client is first sent DISCONNECT with Reason Code 0x8D,
/// Keep Alive timeout (5.0 §3.14.2.1): after what is already queued for
/// it, only if it fits into the queue
/// ([`with_max_queued_bytes`](Self::with_max_queued_bytes)), and within
/// the [close timeout](Self::with_close_timeout) like everything a
/// connection that is to be closed is still sent. In 3.1.1 a server has no
/// DISCONNECT to send, and a 3.1.1 client is sent nothing.
///
/// The time is counted from the moment a listener has brought a control
/// packet of the client to the broker — the CONNECT is the first — until
/// the next one is complete. Every control packet counts, whatever its
/// type. What is no whole control packet does not: the bytes of a packet
/// that is not complete yet, and on a WebSocket a Ping or a message without
/// content. A packet therefore has to arrive in full within one and a half
/// times the Keep Alive; a client that sends large packets over a slow link
/// names a Keep Alive to match. A Keep Alive of 0 turns the mechanism off.
/// The Keep Alive is that of the network connection: a connection that
/// takes a session over is held to its own, and a connection that is being
/// taken over or closed is not held to any. The listeners do not assign a
/// Keep Alive of their own (Server Keep Alive, 5.0 §3.2.2.3.14).
///
/// # A connection that stalls
///
/// A connection that has something for its client and does not get it there ends
/// after about 20 seconds, whatever the Keep Alive
/// ([`with_delivery_timeout`](Self::with_delivery_timeout)). So a device that is
/// out of reach for some minutes does not hear afterwards what it was told
/// before.
///
/// The system takes no more than 16 KiB that it has not sent yet. Everything else
/// waits in the queue of the connection, where a message can still be left out.
///
/// # When a session ends
///
/// The session of a client, with its subscriptions and the messages at `QoS`
/// 1 and 2 it has not acknowledged, lasts as long as its connection and then as
/// long as the client has asked for:
///
/// * a 5.0 client in its CONNECT, and once more in its DISCONNECT if it wants
///   to change that (Session Expiry Interval, 5.0 §3.1.2.11.2, §3.14.2.2.2).
///   Without one, and with 0, the session ends together with the connection;
///   with 0xFFFFFFFF it has no end;
/// * a 3.1.1 client with Clean Session 0, without an end (3.1.1 §3.1.2.4).
///
/// It ends earlier when the client begins a new one with Clean Start 1 or Clean
/// Session 1, and when too much is stored for clients that are away: too many
/// sessions ([`with_max_stored_sessions`](Self::with_max_stored_sessions)) or
/// too many messages in them
/// ([`with_max_stored_bytes`](Self::with_max_stored_bytes)). A
/// [stop](Self::stop) ends all of them, unless they have a place on disk
/// ([`with_storage`](Self::with_storage)).
///
/// The Will of a 5.0 client that names a Will Delay Interval is published when
/// that has passed since the connection was lost, or when the session ends, and
/// not at all if the client is back before (5.0 §3.1.3.2.2). So a device that
/// loses its connection for a moment is not reported as gone.
///
/// The `serve_*` calls see to it that both happen on time also when nothing
/// else does, with one timer between them.
///
/// # Messages that expire
///
/// A 5.0 client can say for how many seconds its message is worth something
/// (Message Expiry Interval, 5.0 §3.3.2.3.3). When they have passed, the
/// message is not sent any more to a client that was away or slow, and it is
/// not stored any more as the retained message of its topic. Every message
/// with an interval says how much of it is left. One that has been sent
/// already comes again however old it is (`[MQTT-4.3.3-7]`), and one at `QoS` 1 or
/// 2 has been sent as soon as it is in the queue of the connection. Messages of
/// 3.1.1 clients do not expire, and to them the interval is not sent.
///
/// # Wrong passwords
///
/// After five wrong ones from one address the next password from there is looked
/// at after a second, and each further one after twice as long, up to ten. A right
/// one is the end of it, and so is a quarter of an hour without a wrong one. Sixteen
/// clients of an address can wait like that, each once; one more is told at once that
/// the server is busy. Clients at other addresses, and those that are connected, do
/// not notice it, and a client that was right from that address does not wait there the
/// next time.
///
/// # The log
///
/// The server writes a few things to the log, as warnings and with [`tracing`]:
///
/// * that more messages wait for a client than its session keeps
///   ([`with_max_waiting_messages`](Self::with_max_waiting_messages)), once each
///   time a session gets there;
/// * that there is no room for another retained message
///   ([`with_max_retained_messages`](Self::with_max_retained_messages)), once,
///   and again when half of the room has been free in between;
/// * that as many clients are connected as it takes, altogether
///   ([`with_max_connections`](Self::with_max_connections)) or from one address,
///   once, and again when half of these connections were free in between;
/// * that a client was not let in, because its user name or its password is
///   wrong, with the address it comes from, each time: a device tries again and
///   again, and whoever keeps the log says how often that is worth a line;
/// * with a [place on disk](Self::with_storage): that what was saved is damaged
///   or cannot be read, that nothing can be saved at the moment, once, and that
///   it can again (as information), and that a stop has not waited any longer.
///   These lines name the file.
///
/// None of these comes with every message. The first two name the client
/// identifier, escaped and cut off after 64 characters. No line has a topic, a
/// payload, a user name or a password.
///
/// # The program's own clients
///
/// The program the server runs in does not connect to its own port to hear
/// what devices publish and to send them messages. [`Self::local_client`]
/// gives it a client inside the process.
pub struct Server {
    hub: Arc<Hub>,
    limits: Limits,
}

impl Server {
    /// A server with the [`DEFAULT_MAX_PACKET_SIZE`], the
    /// [`DEFAULT_MAX_PROPERTIES`], the [`DEFAULT_MAX_TOPIC_FILTERS`], the
    /// [`DEFAULT_CONNECT_TIMEOUT`], the [`DEFAULT_MAX_QUEUED_BYTES`], the
    /// [`DEFAULT_CLOSE_TIMEOUT`], the [`DEFAULT_DELIVERY_TIMEOUT`], and the limits
    /// on sessions and on retained messages of `broker` ([`Broker::set_session_limits`],
    /// [`Broker::set_retained_limits`]). Unless it has been given others these
    /// are [`DEFAULT_MAX_IN_FLIGHT`], [`DEFAULT_MAX_WAITING_MESSAGES`],
    /// [`DEFAULT_MAX_WAITING_BYTES`], [`DEFAULT_MAX_STORED_SESSIONS`],
    /// [`DEFAULT_MAX_STORED_BYTES`], [`DEFAULT_MAX_RETAINED_MESSAGES`] and
    /// [`DEFAULT_MAX_RETAINED_BYTES`].
    #[must_use]
    pub fn new(broker: Broker) -> Self {
        let limits = Limits {
            sessions: broker.session_limits(),
            retained: broker.retained_limits(),
            ..Limits::DEFAULT
        };
        Self {
            hub: Hub::new(broker),
            limits,
        }
    }

    /// Set the maximum packet size: the largest control packet, in bytes
    /// from its first header byte to the last byte of its body (§2.1.4),
    /// that the listeners of this server read. Call it before the listeners
    /// are started; it applies to the connections accepted afterwards.
    ///
    /// The size of a packet is known from its fixed header. When a
    /// connection announces a larger one, the body is neither waited for
    /// nor allocated: before CONNECT the connection is closed without a
    /// reply; a 5.0 client is sent DISCONNECT with Reason Code 0x95 (Packet
    /// too large) and closed (§3.2.2.3.6, `[MQTT-4.13.1-1]`); a 3.1.1
    /// client is closed (3.1.1 `[MQTT-4.8.0-1]`). The Will of a connected
    /// client is published then, as for every connection that ends without
    /// a DISCONNECT from the client. On the WebSocket listener the same
    /// number limits a WebSocket frame and a WebSocket message.
    ///
    /// 5.0 clients are told the limit in the CONNACK property Maximum
    /// Packet Size (§3.2.2.3.6) and must not send larger packets
    /// (`[MQTT-3.2.2-15]`); 3.1.1 has no way to announce it. The limit is
    /// for packets the server receives. What it sends is not limited by it.
    ///
    /// A [`LocalClient`] is held to the same limit: it cannot publish a
    /// message that a client on the network could not have sent.
    ///
    /// `bytes` is taken as 1 when it is 0, a value the property cannot
    /// carry: with a limit of 1 no packet is read at all. A value above
    /// 268 435 460 leaves the protocol's own limit in force.
    #[must_use]
    pub const fn with_max_packet_size(mut self, bytes: u32) -> Self {
        self.limits.max_packet_size = if bytes == 0 { 1 } else { bytes };
        self
    }

    /// The maximum packet size in force ([`Self::with_max_packet_size`]).
    #[must_use]
    pub const fn max_packet_size(&self) -> u32 {
        self.limits.max_packet_size
    }

    /// Set the largest number of properties the listeners of this server
    /// take in one property block (5.0 §2.2.2); the default is
    /// [`DEFAULT_MAX_PROPERTIES`]. The property block of a CONNECT and its
    /// Will Properties are two blocks. Call it before the listeners are
    /// started; it applies to the connections accepted afterwards.
    ///
    /// Properties are counted as they are decoded, and nothing behind the
    /// last one within the limit is decoded. The standard sets no such
    /// limit, so a packet above it is not malformed: it exceeds a limit of
    /// this server, Reason Code 0x97 (Quota exceeded). A CONNECT is
    /// answered with CONNACK 0x97 without having reached the broker; for
    /// any later packet the client is sent DISCONNECT 0x97. Either way the
    /// connection is closed (`[MQTT-4.13.2-1]`), and the Will of a
    /// connected client is published. 3.1.1 has no properties.
    ///
    /// `count` is taken as 1 when it is 0.
    #[must_use]
    pub const fn with_max_properties(mut self, count: usize) -> Self {
        self.limits.decode.max_properties = if count == 0 { 1 } else { count };
        self
    }

    /// The largest number of properties in one property block in force
    /// ([`Self::with_max_properties`]).
    #[must_use]
    pub const fn max_properties(&self) -> usize {
        self.limits.decode.max_properties
    }

    /// Set the largest number of topic filters the listeners of this
    /// server take in one SUBSCRIBE or UNSUBSCRIBE (5.0 §3.8.3, §3.10.3;
    /// 3.1.1 §3.8.3, §3.10.3); the default is
    /// [`DEFAULT_MAX_TOPIC_FILTERS`]. Call it before the listeners are
    /// started; it applies to the connections accepted afterwards.
    ///
    /// Topic filters are counted as they are decoded, and nothing behind
    /// the last one within the limit is decoded. Neither standard sets
    /// such a limit. A 5.0 client that sends a packet above it is sent
    /// DISCONNECT with Reason Code 0x97 (Quota exceeded) and closed
    /// (`[MQTT-4.13.2-1]`); 3.1.1 has no packet for it, and a 3.1.1 client
    /// is closed (3.1.1 §4.8). The Will is published in both cases. A
    /// client with more topic filters than the limit sends them in
    /// several packets.
    ///
    /// `count` is taken as 1 when it is 0: a SUBSCRIBE has at least one
    /// topic filter.
    #[must_use]
    pub const fn with_max_topic_filters(mut self, count: usize) -> Self {
        self.limits.decode.max_topic_filters = if count == 0 { 1 } else { count };
        self
    }

    /// The largest number of topic filters in one SUBSCRIBE or UNSUBSCRIBE
    /// in force ([`Self::with_max_topic_filters`]).
    #[must_use]
    pub const fn max_topic_filters(&self) -> usize {
        self.limits.decode.max_topic_filters
    }

    /// Set how long the listeners of this server wait for the CONNECT of a
    /// network connection; the default is [`DEFAULT_CONNECT_TIMEOUT`].
    /// Call it before the listeners are started; it applies to the
    /// connections accepted afterwards.
    ///
    /// The time is counted from the moment a listener accepts the network
    /// connection until a whole CONNECT packet has been read. On the TLS
    /// listener the handshake is part of it, on the WebSocket listener
    /// the upgrade, and bytes that arrive do not extend it. A connection
    /// that has not delivered its CONNECT by then is closed without a
    /// packet (5.0 §3.1.4, 3.1.1 §3.1.4). Once the CONNECT has been read
    /// this limit no longer applies. How long a connected client may stay
    /// silent is a matter of the Keep Alive of its CONNECT: one and a half
    /// times that, and without a limit for a Keep Alive of 0 (5.0
    /// §3.1.2.10, 3.1.1 §3.1.2.10; see [`Server`]).
    ///
    /// With a duration of zero a connection is served only if its CONNECT
    /// is there the moment the listener first looks for it.
    #[must_use]
    pub const fn with_connect_timeout(mut self, timeout: Duration) -> Self {
        self.limits.connect_timeout = timeout;
        self
    }

    /// The wait for CONNECT in force ([`Self::with_connect_timeout`]).
    #[must_use]
    pub const fn connect_timeout(&self) -> Duration {
        self.limits.connect_timeout
    }

    /// Set how much memory may wait for one connection, in bytes; the
    /// default is [`DEFAULT_MAX_QUEUED_BYTES`]. Call it before the
    /// listeners are started; it applies to the connections accepted
    /// afterwards.
    ///
    /// Every packet the broker addresses to a client waits in a queue until
    /// the connection's writer has written it: the messages of its
    /// subscriptions and the answers to its own packets. A client that
    /// reads keeps the queue short. For a client that does not read, or
    /// reads more slowly than packets arrive for it, the queue grows up to
    /// this limit.
    ///
    /// A packet is counted as the memory it takes while it waits, not as
    /// its length on the wire: its place in the queue, the packet, and the
    /// buffers of its topic name, payload and properties, each allocation
    /// with 32 bytes on top. A packet without such buffers, a PINGRESP for
    /// one, counts as 272 bytes on a 64-bit target; a payload sent to
    /// several subscribers is counted in full for each. The packet the
    /// writer is writing stays counted until it is written. Its encoded
    /// form, which exists for that time, is not counted.
    ///
    /// A packet that does not fit is not queued, and neither is anything
    /// after it: the connection is closed. No DISCONNECT is sent, the
    /// client is not reading (5.0 `[MQTT-4.13.2-1]` leaves the packet
    /// optional; 3.1.1 has none). The broker hears of it as of every
    /// connection that ends without a DISCONNECT from the client, so the
    /// Will is published (5.0 §3.1.2.5, 3.1.1 `[MQTT-3.1.2-8]`). Messages
    /// for other clients are delivered as before, in their order; nothing
    /// waits for the connection that is closed. What was queued for it is
    /// still written if the client reads it within the
    /// [close timeout](Self::with_close_timeout).
    ///
    /// A packet for which nothing has to wait is taken whatever its size,
    /// so a packet of the maximum packet size is delivered under any
    /// limit.
    ///
    /// The retained messages at `QoS` 0 that a subscription matches come all at
    /// once. They are counted by themselves, up to the same limit, and what does
    /// not fit of them is left out: the connection stays, and nothing else has
    /// less room. As many as are retained by default fit once. With filters that
    /// overlap a message comes once for each (5.0 §3.8.4), and the second copies
    /// are the ones to be left out.
    ///
    /// Messages at `QoS` 1 and 2 come as the client acknowledges them
    /// ([`Self::with_max_in_flight`]), and those that are under way take no
    /// more than half of this memory. So a session can have kept more for its
    /// client than fits here. What it sends again when the client comes back is
    /// queued in any case: a device whose connection is closed for it could not
    /// connect any more.
    ///
    /// As much may wait for a [`LocalClient`]. It is not closed when that is
    /// not enough: messages are dropped, and it is told how many.
    ///
    /// `bytes` is taken as 1 when it is 0. With so small a limit one packet
    /// waits or is being written at a time, and a second one for the same
    /// client meanwhile closes the connection.
    #[must_use]
    pub const fn with_max_queued_bytes(mut self, bytes: usize) -> Self {
        self.limits.max_queued_bytes = if bytes == 0 { 1 } else { bytes };
        self
    }

    /// How much memory may wait for one connection
    /// ([`Self::with_max_queued_bytes`]).
    #[must_use]
    pub const fn max_queued_bytes(&self) -> usize {
        self.limits.max_queued_bytes
    }

    /// Set how long the writer of a connection that is to be closed has to
    /// write what is queued for it; the default is
    /// [`DEFAULT_CLOSE_TIMEOUT`]. Call it before the listeners are started;
    /// it applies to the connections accepted afterwards.
    ///
    /// A connection is closed when its client ends it or sends something
    /// the listeners do not take, when its session is taken over, when the
    /// broker has it closed, and when a packet does not fit into its queue
    /// ([`Self::with_max_queued_bytes`]). In each case the broker hears of
    /// it at once and the connection is not read any more. Its writer still
    /// writes what is queued, the CONNACK that refuses a CONNECT or the
    /// DISCONNECT that gives the reason at the end (5.0 §3.2, §3.14), and
    /// closes the connection. The time is counted from the moment the
    /// connection is to be closed. A writer that is not done when it has
    /// passed is stopped where it is: its client does not read. The socket
    /// is closed then in any case, and what was still queued is dropped.
    ///
    /// With a duration of zero a connection that is to be closed is dropped
    /// with whatever its writer has not written by then, a CONNACK or a
    /// DISCONNECT included.
    #[must_use]
    pub const fn with_close_timeout(mut self, timeout: Duration) -> Self {
        self.limits.close_timeout = timeout;
        self
    }

    /// The time a connection that is to be closed is given
    /// ([`Self::with_close_timeout`]).
    #[must_use]
    pub const fn close_timeout(&self) -> Duration {
        self.limits.close_timeout
    }

    /// Set how long the system tries to get to a client what has been written for
    /// it; the default is [`DEFAULT_DELIVERY_TIMEOUT`], which gives the reason for
    /// the number. Call it before the listeners are started; it applies to the
    /// connections accepted afterwards.
    ///
    /// The time passes while a client does not acknowledge what was sent to it,
    /// because it is out of reach, or has no room for it, because it does not read
    /// (tcp(7), `TCP_USER_TIMEOUT`). Then the connection has ended, and what was on
    /// its way in it is gone. The broker hears of it as of every connection that
    /// is lost: the Will is published, and the session is kept or discarded as
    /// usual. A server may do that whatever the Keep Alive (3.1.1 §3.1.2.10, 5.0
    /// §3.1.2.10). A connection over which there is nothing to say can be silent
    /// for as long as its Keep Alive allows.
    ///
    /// A message at `QoS` 1 or 2 that has not been acknowledged comes again on the
    /// next connection of its session, however late that is (5.0 and 3.1.1 §4.4
    /// `[MQTT-4.4.0-1]`). One at `QoS` 0 arrives once or not at all (§4.3.1).
    ///
    /// The system keeps the time, and can take a second more to notice. Where it is
    /// not Linux, it has a time of its own. `timeout` is taken as a millisecond
    /// when it is shorter.
    #[must_use]
    pub const fn with_delivery_timeout(mut self, timeout: Duration) -> Self {
        self.limits.delivery_timeout = timeout;
        self
    }

    /// How long the system tries to get something to a client
    /// ([`Self::with_delivery_timeout`]).
    #[must_use]
    pub const fn delivery_timeout(&self) -> Duration {
        self.limits.delivery_timeout
    }

    /// Set how many messages at `QoS` 1 and 2 are under way to a client at a
    /// time; the default is [`DEFAULT_MAX_IN_FLIGHT`], which gives the reason
    /// for the number. Call it before the listeners are started; it applies to
    /// the connections accepted afterwards.
    ///
    /// A message is under way from its PUBLISH until the client has
    /// acknowledged it completely: PUBACK at `QoS` 1, PUBCOMP at `QoS` 2, or a
    /// PUBREC that refuses it (5.0 §4.9). The next ones wait in the session of
    /// the client, in order, and each acknowledgement lets one of them go.
    /// Messages at `QoS` 0 and all other packets are not held back.
    ///
    /// A 5.0 client can ask for fewer in its CONNECT (Receive Maximum,
    /// §3.1.2.11.3), and the smaller number counts. 3.1.1 has no such
    /// property. When a client comes back to its session, what was under way is
    /// sent again (5.0 §4.4 `[MQTT-4.4.0-1]`, 3.1.1 §4.4), so this is also how
    /// many messages come twice after a connection was lost.
    ///
    /// `count` is taken as 1 when it is 0: one message follows the other.
    #[must_use]
    pub const fn with_max_in_flight(mut self, count: u16) -> Self {
        self.limits.sessions.max_in_flight = if count == 0 { 1 } else { count };
        self
    }

    /// How many messages are under way to a client at a time
    /// ([`Self::with_max_in_flight`]).
    #[must_use]
    pub const fn max_in_flight(&self) -> u16 {
        self.limits.sessions.max_in_flight
    }

    /// Set how many messages at `QoS` 1 and 2 wait for a client at most; the
    /// default is [`DEFAULT_MAX_WAITING_MESSAGES`]. Call it before the
    /// listeners are started.
    ///
    /// Messages wait while a client is away and its session is kept, and while
    /// it is connected and as many are under way to it as may be
    /// ([`Self::with_max_in_flight`]). There is a second limit, on the memory
    /// they take ([`Self::with_max_waiting_bytes`]). A message whose Message
    /// Expiry Interval has passed (5.0 §3.3.2.3.3) does not count. When either
    /// limit is reached, messages are dropped:
    ///
    /// 1. first those for which a newer one on the same topic waits, the oldest
    ///    of them first;
    /// 2. when none of these is left, the oldest of all.
    ///
    /// So a lamp that comes back after an hour is told its last brightness, and
    /// also the scene that was set just once, however often the brightness has
    /// changed since. As long as a client is subscribed to no more topics than
    /// this number, the last message of every one of them is there. What
    /// arrives, arrives in order.
    ///
    /// The metrics count the messages that are dropped
    /// ([`BrokerMetrics::deliveries_dropped`](crate::metrics::BrokerMetrics::deliveries_dropped)),
    /// and the log has a line each time a session reaches a limit
    /// ([`Server`](Self#the-log)). The client is not told: the protocol has
    /// nothing to tell it with.
    ///
    /// The newest message always waits, so `count` is taken as 1 when it is 0.
    /// A [`LocalClient`] acknowledges nothing, and its mailbox has a limit of
    /// its own ([`Self::with_max_queued_bytes`]).
    #[must_use]
    pub const fn with_max_waiting_messages(mut self, count: usize) -> Self {
        self.limits.sessions.max_waiting_messages = if count == 0 { 1 } else { count };
        self
    }

    /// How many messages wait for a client at most
    /// ([`Self::with_max_waiting_messages`]).
    #[must_use]
    pub const fn max_waiting_messages(&self) -> usize {
        self.limits.sessions.max_waiting_messages
    }

    /// Set how much memory the messages at `QoS` 1 and 2 that wait for a client
    /// take at most, in bytes; the default is [`DEFAULT_MAX_WAITING_BYTES`].
    /// Call it before the listeners are started. What happens at the limit is
    /// said at [`Self::with_max_waiting_messages`].
    ///
    /// A message is counted as the memory it takes while it waits: 552 bytes
    /// for its place on a 64-bit target, its topic name twice, its payload and
    /// its properties, each allocation with 32 bytes on top. A payload that
    /// waits for several clients is counted in full for each.
    ///
    /// The messages that are under way are not among those that wait. They take
    /// no more than 8 MiB
    /// ([`DEFAULT_MAX_IN_FLIGHT_BYTES`](crate::limits::DEFAULT_MAX_IN_FLIGHT_BYTES)),
    /// and no more than half of the
    /// [queue of a connection](Self::with_max_queued_bytes). A single message
    /// waits, and is under way, whatever its size.
    ///
    /// `bytes` is taken as 1 when it is 0: only the newest message waits.
    #[must_use]
    pub const fn with_max_waiting_bytes(mut self, bytes: usize) -> Self {
        self.limits.sessions.max_waiting_bytes = if bytes == 0 { 1 } else { bytes };
        self
    }

    /// How much memory the messages that wait for a client take at most
    /// ([`Self::with_max_waiting_bytes`]).
    #[must_use]
    pub const fn max_waiting_bytes(&self) -> usize {
        self.limits.sessions.max_waiting_bytes
    }

    /// Set how many sessions are stored for clients that are away; the default
    /// is [`DEFAULT_MAX_STORED_SESSIONS`], which gives the reason for the
    /// number. Call it before the listeners are started.
    ///
    /// A session is stored for as long as its client has asked for ([when a
    /// session ends](Self#when-a-session-ends)), but no more than this number
    /// at the same time. When one more client leaves, the session of the one
    /// that has been away longest ends, with its subscriptions and messages
    /// (5.0 §4.1.1, 3.1.1 §4.1). When that client connects again, its CONNACK
    /// says that there is no session (Session Present 0), and it subscribes
    /// anew. The clients that are connected are not counted.
    ///
    /// There is a second limit, on the memory these sessions take together
    /// ([`Self::with_max_stored_bytes`]).
    ///
    /// `count` is taken as 1 when it is 0.
    #[must_use]
    pub const fn with_max_stored_sessions(mut self, count: usize) -> Self {
        self.limits.sessions.max_stored_sessions = if count == 0 { 1 } else { count };
        self
    }

    /// How many sessions are stored for clients that are away
    /// ([`Self::with_max_stored_sessions`]).
    #[must_use]
    pub const fn max_stored_sessions(&self) -> usize {
        self.limits.sessions.max_stored_sessions
    }

    /// Set how much memory the messages in all sessions together take that are
    /// stored for clients that are away, in bytes; the default is
    /// [`DEFAULT_MAX_STORED_BYTES`], which gives the reason for the number. Call
    /// it before the listeners are started.
    ///
    /// Each session has a limit of its own ([`Self::with_max_waiting_bytes`]),
    /// and messages are counted in the same way. When all of them take more
    /// than this, the session ends that takes the most, and of two that take
    /// the same the one whose client has been away longer. So a client that is
    /// subscribed to everything and does not come back costs the lamps of a
    /// home nothing. A session without messages does not take any of it. The
    /// clients that are connected are not counted.
    ///
    /// `bytes` is no smaller than what one session is to keep for its client.
    /// It is taken as 1 when it is 0: no messages are stored.
    #[must_use]
    pub const fn with_max_stored_bytes(mut self, bytes: usize) -> Self {
        self.limits.sessions.max_stored_bytes = if bytes == 0 { 1 } else { bytes };
        self
    }

    /// How much memory the messages take that are stored for clients that are
    /// away ([`Self::with_max_stored_bytes`]).
    #[must_use]
    pub const fn max_stored_bytes(&self) -> usize {
        self.limits.sessions.max_stored_bytes
    }

    /// Set how many network connections the listeners of this server have at a
    /// time, all of them together; the default is [`DEFAULT_MAX_CONNECTIONS`],
    /// which gives the reason for the number. Call it before the listeners are
    /// started.
    ///
    /// A connection counts from the moment it is accepted, also when it has not
    /// said anything yet. A client that would be one more is answered and closed:
    /// with CONNACK and Reason Code 0x89, Server busy (5.0 §3.2.2.2), or return
    /// code 0x03, Server unavailable (3.1.1 §3.2.2.3). One that connects a second
    /// time takes the place of its first connection as always, so a device that
    /// has lost its connection finds its place before the server has noticed. Up
    /// to 32 connections above the limit are heard out like that at a time, and
    /// one that has found its place is not among them any more; any others are
    /// closed at once, without a packet. With those that are being closed there
    /// are never more than twice as many as the limit, and these 32.
    ///
    /// The log has a line when the limit is reached, and not again until half of
    /// the connections were free. A [`LocalClient`] is no connection.
    ///
    /// `count` is taken as 1 when it is 0. Where it is raised, the program needs
    /// more file descriptors.
    #[must_use]
    pub const fn with_max_connections(mut self, count: usize) -> Self {
        self.limits.connections.max_connections = if count == 0 { 1 } else { count };
        self
    }

    /// How many network connections there are at a time
    /// ([`Self::with_max_connections`]).
    #[must_use]
    pub const fn max_connections(&self) -> usize {
        self.limits.connections.max_connections
    }

    /// Set how many network connections the listeners of this server have from one
    /// IP address at a time; the default is
    /// [`DEFAULT_MAX_CONNECTIONS_PER_ADDRESS`], which gives the reason for the
    /// number. Call it before the listeners are started.
    ///
    /// What happens above it is said at [`Self::with_max_connections`]. The
    /// Reason Code is 0x97, Quota exceeded (5.0 §3.2.2.2), because it is no use to
    /// this client that others leave; 3.1.1 has no other return code for it.
    ///
    /// `count` is taken as 1 when it is 0.
    #[must_use]
    pub const fn with_max_connections_per_address(mut self, count: usize) -> Self {
        self.limits.connections.max_per_address = if count == 0 { 1 } else { count };
        self
    }

    /// How many network connections there are from one address at a time
    /// ([`Self::with_max_connections_per_address`]).
    #[must_use]
    pub const fn max_connections_per_address(&self) -> usize {
        self.limits.connections.max_per_address
    }

    /// Set how many subscriptions a session has at most; the default is
    /// [`DEFAULT_MAX_SUBSCRIPTIONS`], which gives the reason for the number. Call
    /// it before the listeners are started.
    ///
    /// One more is refused, and the others stay: the SUBACK has Reason Code 0x97
    /// for it, Quota exceeded (5.0 §3.9.3), or return code 0x80, Failure (3.1.1
    /// §3.9.3). A filter the client is subscribed to already is not one more.
    /// There is a second limit, on the memory of all of them
    /// ([`DEFAULT_MAX_SUBSCRIPTION_BYTES`](crate::limits::DEFAULT_MAX_SUBSCRIPTION_BYTES)),
    /// with the same answer. A [`LocalClient`] has neither.
    ///
    /// `count` is taken as 1 when it is 0.
    #[must_use]
    pub const fn with_max_subscriptions(mut self, count: usize) -> Self {
        self.limits.sessions.max_subscriptions = if count == 0 { 1 } else { count };
        self
    }

    /// How many subscriptions a session has at most
    /// ([`Self::with_max_subscriptions`]).
    #[must_use]
    pub const fn max_subscriptions(&self) -> usize {
        self.limits.sessions.max_subscriptions
    }

    /// Set how many messages at `QoS` 2 a client may leave unreleased; the default
    /// is [`DEFAULT_RECEIVE_MAXIMUM`], which gives the reason for the number. Call
    /// it before the listeners are started; it applies to the connections accepted
    /// afterwards.
    ///
    /// A message at `QoS` 2 is unreleased from its PUBLISH to its PUBREL (5.0 and
    /// 3.1.1 §4.3.3). 5.0 clients are told the number in the CONNACK (Receive
    /// Maximum, 5.0 §3.2.2.3.3), unless it is 65 535, and keep to it. The
    /// connection of a client that sends one more is closed: with DISCONNECT and
    /// Reason Code 0x93, Receive Maximum exceeded (5.0 §3.3.4), or without a packet
    /// (3.1.1 §4.8). The message has reached nobody. When the client comes back to
    /// its session it releases what it had left and goes on. Messages at `QoS` 0
    /// and 1 are done with at once and never too many.
    ///
    /// `count` is taken as 1 when it is 0.
    #[must_use]
    pub const fn with_receive_maximum(mut self, count: u16) -> Self {
        self.limits.sessions.receive_maximum = if count == 0 { 1 } else { count };
        self
    }

    /// How many messages at `QoS` 2 a client may leave unreleased
    /// ([`Self::with_receive_maximum`]).
    #[must_use]
    pub const fn receive_maximum(&self) -> u16 {
        self.limits.sessions.receive_maximum
    }

    /// Set how many retained messages are kept at most, and so how many topics
    /// have one; the default is [`DEFAULT_MAX_RETAINED_MESSAGES`], which gives
    /// the reason for the number. Call it before the listeners are started and
    /// before the first [`local_client`](Self::local_client) is made.
    ///
    /// A retained message is kept for whoever subscribes to its topic later (5.0
    /// and 3.1.1 §3.3.1.3), until there is another one on that topic. There is a
    /// second limit, on the memory of all of them
    /// ([`Self::with_max_retained_bytes`]). When either is reached,
    ///
    /// * a message on a topic that has none goes to those who are subscribed,
    ///   and is not kept;
    /// * the topics that have one go on as before, and a message without a
    ///   payload removes one and makes room.
    ///
    /// So a device that thinks up new topics without end does not cost the others
    /// their last word. The publisher is answered as for any other message. The
    /// metrics count the messages that are not kept
    /// ([`BrokerMetrics::retained_dropped`](crate::metrics::BrokerMetrics::retained_dropped)),
    /// and the log has a line ([`Server`](Self#the-log)).
    ///
    /// Whoever subscribes to everything is sent every message that is kept.
    /// Where more is kept than by default, more has to be able to wait for a
    /// client, too ([`Self::with_max_waiting_messages`],
    /// [`Self::with_max_waiting_bytes`], [`Self::with_max_queued_bytes`]).
    ///
    /// With 0 nothing is kept.
    #[must_use]
    pub const fn with_max_retained_messages(mut self, count: usize) -> Self {
        self.limits.retained.max_messages = count;
        self
    }

    /// How many retained messages are kept at most
    /// ([`Self::with_max_retained_messages`]).
    #[must_use]
    pub const fn max_retained_messages(&self) -> usize {
        self.limits.retained.max_messages
    }

    /// Set how much memory the retained messages take at most, in bytes; the
    /// default is [`DEFAULT_MAX_RETAINED_BYTES`], which gives the reason for the
    /// number. Call it before the listeners are started and before the first
    /// [`local_client`](Self::local_client) is made. What happens at the limit
    /// is said at [`Self::with_max_retained_messages`].
    ///
    /// Messages are counted as they are while they wait for a client
    /// ([`Self::with_max_waiting_bytes`]). A sixteenth of the memory is for
    /// messages on topics that have one already, which change their length. One
    /// that is so much longer than the last that it does not fit is not kept;
    /// then there is none for its topic, because the one before it is not the
    /// last one any more.
    ///
    /// With 0 nothing is kept.
    #[must_use]
    pub const fn with_max_retained_bytes(mut self, bytes: usize) -> Self {
        self.limits.retained.max_bytes = bytes;
        self
    }

    /// How much memory the retained messages take at most
    /// ([`Self::with_max_retained_bytes`]).
    #[must_use]
    pub const fn max_retained_bytes(&self) -> usize {
        self.limits.retained.max_bytes
    }

    /// Set how long changes are collected before they are written to disk; the
    /// default is [`SaveTimes::DEFAULT`], which gives the reasons for the
    /// numbers. Call it before [`with_storage`](Self::with_storage).
    ///
    /// Shorter times mean that less is lost when the power fails, and that a
    /// memory card wears out sooner.
    #[must_use]
    pub const fn with_save_times(mut self, times: SaveTimes) -> Self {
        self.limits.save_times = times;
        self
    }

    /// How long changes are collected before they are written to disk
    /// ([`Self::with_save_times`]).
    #[must_use]
    pub const fn save_times(&self) -> SaveTimes {
        self.limits.save_times
    }

    /// Make a client of the broker inside this process, under the name
    /// `name`. It needs no listener, no network connection and no sign-in,
    /// and may subscribe and publish everywhere; see [`LocalClient`].
    ///
    /// It can be made at any time. Made before the listeners are started, it
    /// misses nothing that devices publish.
    ///
    /// The name can be any text. The broker knows the client as
    /// `$local/<name>`, and no client on the network can have an identifier
    /// that begins like this
    /// ([`LOCAL_CLIENT_PREFIX`](crate::broker::LOCAL_CLIENT_PREFIX)).
    ///
    /// # Errors
    /// [`LocalClientError::NameInUse`] while there is another one with this
    /// name; [`LocalClientError::Closed`] when the server has been
    /// [stopped](Self::stop).
    pub async fn local_client(&self, name: &str) -> Result<LocalClient, LocalClientError> {
        consume_budget().await;
        self.hub.connect_local(name, self.limits)
    }

    /// The clients on the network that are connected: each client identifier, with
    /// the user name it has signed in with, in the order of the identifiers.
    #[must_use]
    pub fn connected(&self) -> Vec<(String, Option<String>)> {
        let mut connected: Vec<_> = self.hub.enter(|state| {
            let connected = state.broker.connected();
            let owned = connected.map(|(id, name)| (id.to_owned(), name.map(str::to_owned)));
            owned.collect()
        });
        connected.sort_unstable();
        connected
    }

    /// Close every connection of `username`, whose sign-in is good for nothing any
    /// more. A 5.0 client is sent DISCONNECT with Reason Code 0x87, Not authorized.
    pub fn send_away(&self, username: &str) {
        self.hub.enter(|state| state.send_away(username));
    }

    /// Accept plain MQTT-over-TCP connections (default port 1883) until the
    /// server is [stopped](Self::stop) or the listening socket cannot be used.
    ///
    /// Errors of `accept` that pass do not end the call: those of a single
    /// connection, and those that say that there is no room for another
    /// connection at the moment, which are waited out ([what ends a
    /// listener](Self#what-ends-a-listener)).
    ///
    /// # Errors
    /// The error of `accept` that says that the listening socket cannot be
    /// used. The connections that are open then stay open.
    pub async fn serve_tcp(&self, listener: TcpListener) -> io::Result<()> {
        self.accept_each(listener, serve_stream).await
    }

    /// [`serve_tcp`](Self::serve_tcp) for a household whose devices have to come
    /// encrypted, but for some: only those stay connected whose address `may_come`.
    /// Any other connection is closed before anything is read from it, and the log
    /// says so once for each address.
    ///
    /// # Errors
    /// As [`serve_tcp`](Self::serve_tcp).
    pub async fn serve_tcp_for(
        &self,
        listener: TcpListener,
        may_come: impl Fn(IpAddr) -> bool + Send + Sync,
    ) -> io::Result<()> {
        self.accept_each(listener, |hub, sock, limits, deadline| {
            let address = sock.peer_addr().map(|peer| peer.ip().to_canonical());
            let may_come = address.as_ref().is_ok_and(|address| may_come(*address));
            async move {
                if may_come {
                    serve_stream(hub, sock, limits, deadline).await;
                } else if let Ok(address) = address {
                    drop(sock);
                    if hub.is_first_time_unencrypted(address) {
                        log::has_to_be_encrypted(address);
                    }
                }
            }
        })
        .await
    }

    /// Accept MQTT-over-TLS connections (default port 8883) until the server
    /// is [stopped](Self::stop) or the listening socket cannot be used.
    ///
    /// Errors of `accept` that pass do not end the call: those of a single
    /// connection, and those that say that there is no room for another
    /// connection at the moment, which are waited out ([what ends a
    /// listener](Self#what-ends-a-listener)). Neither does a TLS handshake
    /// that fails; it ends its own connection.
    ///
    /// # Errors
    /// The error of `accept` that says that the listening socket cannot be
    /// used. The connections that are open then stay open.
    pub async fn serve_tls(&self, listener: TcpListener, acceptor: TlsAcceptor) -> io::Result<()> {
        self.accept_each(listener, |hub, sock, limits, deadline| {
            let acceptor = acceptor.clone();
            let address = sock.peer_addr().map(|peer| peer.ip().to_canonical());
            async move {
                // The handshake is part of the wait for CONNECT.
                let handshake = tokio::select! {
                    tls = in_time(deadline, acceptor.accept(sock)) => tls,
                    () = hub.stopping() => None,
                };
                match (handshake, address) {
                    (Some(Ok(tls)), address) => {
                        if let Ok(address) = address {
                            hub.has_agreed(address);
                        }
                        serve_stream(hub, tls, limits, deadline).await;
                    }
                    // Somebody who says nothing at all is no device that wants to come.
                    (Some(Err(error)), Ok(address))
                        if error.kind() == io::ErrorKind::InvalidData
                            && hub.is_first_time_disagreed(address) =>
                    {
                        log::no_encryption_agreed_on(address, &error);
                    }
                    _ => {}
                }
            }
        })
        .await
    }

    /// Accept MQTT-over-WebSocket connections (default port 8083) until the
    /// server is [stopped](Self::stop) or the listening socket cannot be used.
    ///
    /// Errors of `accept` that pass do not end the call: those of a single
    /// connection, and those that say that there is no room for another
    /// connection at the moment, which are waited out ([what ends a
    /// listener](Self#what-ends-a-listener)). Neither does a WebSocket
    /// upgrade that fails; it ends its own connection.
    ///
    /// # Errors
    /// The error of `accept` that says that the listening socket cannot be
    /// used. The connections that are open then stay open.
    pub async fn serve_ws(&self, listener: TcpListener) -> io::Result<()> {
        self.accept_each(listener, ws::serve_ws).await
    }

    /// The accept loop of every listener: `serve` each connection in a task
    /// of its own, until the server is told to stop or the listening socket
    /// cannot be used. The system is told first how it is to treat the connection
    /// ([`line`]). Next to that it keeps the [`timer`] and sees to it that what has
    /// changed is [saved](saving).
    async fn accept_each<S, F>(&self, listener: TcpListener, serve: S) -> io::Result<()>
    where
        S: Fn(Arc<Hub>, TcpStream, Limits, Deadline) -> F + Sync,
        F: Future<Output = ()> + Send + 'static,
    {
        let running = Running::new(&self.hub);
        // Dropped before `running`, so that the port is free once nothing
        // runs any more.
        let listener = listener;
        let accept = async {
            while let Some((sock, peer)) =
                next_connection(|| listener.accept(), running.0.stopping()).await?
            {
                let Some(seat) = self.hub.seat(peer.ip(), self.limits.connections) else {
                    continue;
                };
                line::set_up(&sock, self.limits.delivery_timeout);
                let limits = Limits {
                    surplus: seat.surplus,
                    ..self.limits
                };
                let deadline = limits.connect_deadline();
                let connection = serve(self.hub.clone(), sock, limits, deadline);
                let running = Running::new(&self.hub);
                tokio::spawn(log::FROM.scope(peer.ip(), async move {
                    connection.await;
                    drop(seat);
                    drop(running);
                }));
            }
            Ok(())
        };
        tokio::select! {
            ended = accept => ended,
            never = self.hub.keep_time() => match never {},
            never = self.hub.keep_saving() => match never {},
        }
    }

    /// Stop the server: close its listeners and all of its connections, and
    /// wait until that is done. A stopped server stays stopped; a `serve_*`
    /// call that is made afterwards returns at once.
    ///
    /// When this returns, every `serve_*` call that was running has closed
    /// its listener, so the ports are free, and no task of the server is
    /// left. Each `serve_*` call returns `Ok(())`. A call whose future has
    /// not been polled yet when the server is stopped closes its listener
    /// when it is; whoever starts one in a task and may stop it right away
    /// waits for the end of that task as well.
    ///
    /// Every connected client is disconnected:
    ///
    /// | the connection | what is sent |
    /// |---|---|
    /// | of a 5.0 client | what is queued for it, then DISCONNECT with Reason Code 0x8B, Server shutting down (5.0 §3.14.2.1) |
    /// | of a 3.1.1 client | what is queued for it; in 3.1.1 only a client sends DISCONNECT (3.1.1 §3.14) |
    /// | that has not sent its CONNECT yet, or not all of it | nothing (5.0 `[MQTT-3.14.0-1]`) |
    ///
    /// Then the connection is closed. The [close
    /// timeout](Self::with_close_timeout) applies as for every connection
    /// that is to be closed, to all of them at the same time: a client that
    /// does not read holds the stop up for that long and no longer. As
    /// everywhere, a DISCONNECT that does not fit into the queue of its
    /// connection is left out.
    ///
    /// The Will of a client that is disconnected is published (5.0
    /// §3.1.2.5: "The Server closes the Network Connection without first
    /// receiving a DISCONNECT packet with a Reason Code 0x00"; 3.1.1
    /// `[MQTT-3.1.2-8]`), after all connections have been closed. No client
    /// is therefore sent the Will of another one. Both standards allow a
    /// server that shuts down to publish the Wills after its next start
    /// (§3.1.2.5); this one does not. The Wills that wait for their Will Delay
    /// Interval (5.0 §3.1.3.2.2) go with it.
    ///
    /// With a [place on disk](Self::with_storage) everything that is kept is
    /// there when this returns, those Wills among it. The disk is given 20
    /// seconds; when that is not enough, the log says so.
    ///
    /// A [`LocalClient`] is ended as well: it can still take the messages
    /// that wait for it, and is not sent the Wills either. The stop does not
    /// wait for it.
    ///
    /// The `serve_*` calls have to be able to finish: this waits for each
    /// of them that has not been dropped. Run them in tasks of their own,
    /// or poll them together with the stop. The stop can be called more
    /// than once, also at the same time.
    ///
    /// The server is stopped when the future is polled for the first time.
    /// From then on it only waits until everything has ended. If it is dropped
    /// meanwhile, the server is stopped all the same, without anyone waiting for
    /// it.
    pub async fn stop(&self) {
        self.hub.stop();
        let saved = self.hub.save_last();
        self.hub.ended().await;
        saved.await;
    }
}

#[cfg(test)]
mod tests {
    //! The registry without sockets: what each connection's writer is
    //! handed, and which connection the broker listens to.

    use super::frame::{read_packet, write_packet};
    use super::outbox::{Inbox, memory_of, outbox};
    use super::{
        ConnMsg, Deadline, Hub, KeepAlive, Limits, Outbox, Registration, State, before,
        serve_stream,
    };
    use crate::broker::auth::{Authenticator, Rights};
    use crate::broker::{Broker, BrokerConfig};
    use crate::packet::QoS;
    use crate::v5::packet::{
        ConnAckV5, ConnectV5, DisconnectV5, PacketV5, PublishV5, RetainHandling, SubAckV5,
        SubscribeV5, SubscriptionV5, Will,
    };
    use crate::v5::property::Property;
    use crate::v5::reason::ReasonCode;
    use bytes::Bytes;
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
    use tokio::time::{Instant, timeout};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The limits of the listener the connections of these tests arrive on.
    const LIMITS: Limits = Limits {
        max_packet_size: 4096,
        ..Limits::DEFAULT
    };

    /// What a connection's writer has been handed.
    #[derive(Debug, PartialEq, Eq)]
    enum Handed {
        Packet(PacketV5),
        Close,
    }

    /// One network connection as the registry sees it: the queue to its
    /// writer.
    struct Connection {
        outbox: Outbox,
        queue: Inbox,
    }

    impl Connection {
        fn new() -> Self {
            let (outbox, queue) = outbox(LIMITS.max_queued_bytes);
            Self { outbox, queue }
        }

        /// A connection whose queue takes packets up to `bytes` of memory.
        fn with_room_for(bytes: usize) -> Self {
            let (outbox, queue) = outbox(bytes);
            Self { outbox, queue }
        }

        /// Everything handed to the writer since the last call, in order.
        fn handed(&mut self) -> Vec<Handed> {
            let mut handed = Vec::new();
            while let Ok(message) = self.queue.try_recv() {
                match message {
                    ConnMsg::Packet(packet) => handed.push(Handed::Packet(*packet)),
                    ConnMsg::Close => handed.push(Handed::Close),
                    ConnMsg::V311 => {}
                }
            }
            handed
        }
    }

    fn state(auth: Authenticator) -> State {
        State {
            broker: Broker::new(BrokerConfig::default(), auth),
            conns: HashMap::new(),
            last_conn: 0,
            schedule: None,
            has_not_let_in: false,
        }
    }

    fn connect(
        client_id: &str,
        will: Option<&'static [u8]>,
        password: Option<&'static [u8]>,
    ) -> ConnectV5 {
        ConnectV5 {
            client_id: client_id.to_owned(),
            clean_start: true,
            keep_alive_secs: 0,
            properties: vec![],
            will: will.map(|message| Will {
                topic: format!("gone/{client_id}"),
                payload: Bytes::from_static(message),
                qos: QoS::AtMostOnce,
                retain: false,
                properties: vec![],
            }),
            username: password.map(|_| "anna".to_owned()),
            password: password.map(Bytes::from_static),
        }
    }

    /// The CONNACK a writer is handed: an accepted connection is told the
    /// maximum packet size, a refused one nothing.
    fn connack(reason_code: ReasonCode) -> Handed {
        let properties = if reason_code == ReasonCode::Success {
            vec![Property::MaximumPacketSize(LIMITS.max_packet_size)]
        } else {
            vec![]
        };
        Handed::Packet(PacketV5::ConnAck(ConnAckV5 {
            session_present: false,
            reason_code,
            properties,
        }))
    }

    fn publish(topic: &str, payload: &'static [u8], qos: QoS, packet_id: Option<u16>) -> PacketV5 {
        PacketV5::Publish(PublishV5 {
            topic: topic.to_owned(),
            qos,
            retain: false,
            dup: false,
            packet_id,
            properties: vec![],
            payload: Bytes::from_static(payload),
        })
    }

    /// Connect a client that sees every message.
    fn watcher(state: &mut State) -> Result<(Connection, Registration), &'static str> {
        let mut watcher = Connection::new();
        let registration = state
            .connect(connect("watcher", None, None), &watcher.outbox, LIMITS)
            .ok_or("the watcher was refused")?;
        let everything = PacketV5::Subscribe(SubscribeV5 {
            packet_id: 1,
            properties: vec![],
            subscriptions: vec![SubscriptionV5 {
                topic_filter: "#".to_owned(),
                qos: QoS::AtMostOnce,
                no_local: false,
                retain_as_published: false,
                retain_handling: RetainHandling::SendOnSubscribe,
            }],
        });
        assert!(state.handle(&registration, everything));
        let granted = Handed::Packet(PacketV5::SubAck(SubAckV5 {
            packet_id: 1,
            properties: vec![],
            reason_codes: vec![ReasonCode::Success],
        }));
        assert_eq!(watcher.handed(), [connack(ReasonCode::Success), granted]);
        Ok((watcher, registration))
    }

    /// Whoever signs in shares its password with nobody.
    struct Alone;

    impl Rights for Alone {
        fn signs_in(&self, _: &str, _: &[u8]) -> Option<bool> {
            Some(true)
        }

        fn may_say(&self, _: Option<&str>, _: &str, _: &[u8]) -> Option<bool> {
            None
        }

        fn may_hear(&self, _: Option<&str>, _: &str) -> Option<bool> {
            None
        }

        fn is_alone(&self, _: &str) -> bool {
            true
        }
    }

    /// Where there is no room for one more, it takes the place of its old connection.
    #[test]
    fn a_client_of_somebody_who_is_alone_is_not_one_more() -> TestResult {
        let mut auth = open();
        auth.ask(Arc::new(Alone));
        let mut state = state(auth);
        let hello = || connect("lamp", None, Some(b"secret"));
        assert!(state.is_one_more(&hello()));
        let lamp = Connection::new();
        let registration = state.connect(hello(), &lamp.outbox, LIMITS);
        registration.ok_or("the lamp was refused")?;
        assert!(!state.is_one_more(&hello()));
        Ok(())
    }

    #[test]
    fn a_refused_connect_is_answered_on_its_own_connection_and_reaches_no_other() -> TestResult {
        let mut auth = Authenticator::default();
        auth.set_default_allow(true);
        auth.add_user("anna", b"secret");
        let mut state = state(auth);
        let mut lamp = Connection::new();
        let registration = state
            .connect(
                connect("lamp", Some(b"lost"), Some(b"secret")),
                &lamp.outbox,
                LIMITS,
            )
            .ok_or("the first CONNECT was refused")?;
        assert_eq!(lamp.handed(), [connack(ReasonCode::Success)]);

        // The same client identifier, a password the broker refuses.
        let mut second = Connection::new();
        let refused = state.connect(
            connect("lamp", None, Some(b"wrong")),
            &second.outbox,
            LIMITS,
        );
        assert!(refused.is_none());
        assert_eq!(
            second.handed(),
            [connack(ReasonCode::BadUserNameOrPassword), Handed::Close]
        );

        // Nothing was handed to the connected client's writer, and its
        // connection is still the one the broker listens to.
        assert_eq!(lamp.handed(), []);
        assert!(state.handle(&registration, PacketV5::PingReq));
        assert_eq!(lamp.handed(), [Handed::Packet(PacketV5::PingResp)]);
        Ok(())
    }

    #[test]
    fn a_takeover_closes_the_old_connection_and_takes_it_out_of_the_registry() -> TestResult {
        let mut auth = Authenticator::default();
        auth.set_anonymous(true);
        auth.set_default_allow(true);
        let mut state = state(auth);
        let (mut watcher, _watching) = watcher(&mut state)?;
        let mut old = Connection::new();
        let old_registration = state
            .connect(connect("lamp", Some(b"first"), None), &old.outbox, LIMITS)
            .ok_or("the first CONNECT was refused")?;
        let mut new = Connection::new();
        let new_registration = state
            .connect(connect("lamp", Some(b"second"), None), &new.outbox, LIMITS)
            .ok_or("the second CONNECT was refused")?;

        // 5.0 [MQTT-3.1.4-3]: DISCONNECT with Reason Code 0x8E for the
        // existing connection, then it is closed. (Its writer leaves the
        // DISCONNECT out for a 3.1.1 client.)
        let taken_over = PacketV5::Disconnect(DisconnectV5 {
            reason_code: ReasonCode::SessionTakenOver,
            properties: vec![],
        });
        assert_eq!(
            old.handed(),
            [
                connack(ReasonCode::Success),
                Handed::Packet(taken_over),
                Handed::Close
            ]
        );
        assert_eq!(new.handed(), [connack(ReasonCode::Success)]);

        // 5.0 [MQTT-3.1.4-3]: "If the existing Client has a Will Message,
        // that Will Message is published". It is handed to the connection
        // of its subscriber; the new connection was handed its CONNACK and
        // nothing else.
        let first = publish("gone/lamp", b"first", QoS::AtMostOnce, None);
        assert_eq!(watcher.handed(), [Handed::Packet(first)]);

        // A packet that arrives on the old connection now does not reach the
        // broker: it is neither routed nor acknowledged to anybody.
        let late = publish("from/old", b"late", QoS::AtLeastOnce, Some(7));
        assert!(!state.handle(&old_registration, late));
        assert_eq!(watcher.handed(), []);
        assert_eq!(new.handed(), []);

        // The end of the old connection is not the end of the client: no
        // Will, and the new connection stays the registered one.
        state.disconnect(&old_registration);
        assert_eq!(watcher.handed(), []);
        assert!(state.handle(&new_registration, PacketV5::PingReq));
        assert_eq!(new.handed(), [Handed::Packet(PacketV5::PingResp)]);

        // The end of the new connection is: its Will is published, once.
        state.disconnect(&new_registration);
        let will = publish("gone/lamp", b"second", QoS::AtMostOnce, None);
        assert_eq!(watcher.handed(), [Handed::Packet(will)]);
        state.disconnect(&new_registration);
        state.disconnect(&old_registration);
        assert_eq!(watcher.handed(), []);
        Ok(())
    }

    /// CONNECT of the lamp for a session that outlives its connection (5.0
    /// §3.1.2.11.2) and is not started afresh.
    fn lamp_with_a_session(will: &'static [u8]) -> ConnectV5 {
        ConnectV5 {
            clean_start: false,
            properties: vec![Property::SessionExpiryInterval(3600)],
            ..connect("lamp", Some(will), None)
        }
    }

    /// The CONNACK a writer is handed when the connection continues a
    /// session.
    fn connack_session_present() -> Handed {
        Handed::Packet(PacketV5::ConnAck(ConnAckV5 {
            session_present: true,
            reason_code: ReasonCode::Success,
            properties: vec![Property::MaximumPacketSize(LIMITS.max_packet_size)],
        }))
    }

    #[test]
    fn a_session_subscribed_to_the_will_of_its_old_connection_gets_it_after_the_connack()
    -> TestResult {
        let mut state = state(open());
        let (mut watcher, _watching) = watcher(&mut state)?;
        let old = Connection::new();
        let old_registration = state
            .connect(lamp_with_a_session(b"first"), &old.outbox, LIMITS)
            .ok_or("the first CONNECT was refused")?;
        assert!(state.handle(&old_registration, subscribe("gone/#", QoS::AtMostOnce)));
        let mut new = Connection::new();
        let new_registration = state
            .connect(lamp_with_a_session(b"second"), &new.outbox, LIMITS)
            .ok_or("the second CONNECT was refused")?;

        // The session goes on, with its subscription, on the new connection.
        // 5.0 [MQTT-3.2.0-1]: the CONNACK comes before any other packet; the
        // Will of the old connection follows it. The watcher gets it once.
        let first = publish("gone/lamp", b"first", QoS::AtMostOnce, None);
        assert_eq!(
            new.handed(),
            [connack_session_present(), Handed::Packet(first.clone())]
        );
        assert_eq!(watcher.handed(), [Handed::Packet(first)]);

        // The end of the old connection publishes neither that Will again
        // nor the Will of the new connection.
        state.disconnect(&old_registration);
        assert_eq!(watcher.handed(), []);
        assert_eq!(new.handed(), []);
        assert!(state.handle(&new_registration, PacketV5::PingReq));
        assert_eq!(new.handed(), [Handed::Packet(PacketV5::PingResp)]);
        Ok(())
    }

    #[test]
    fn a_will_that_does_not_fit_after_the_connack_closes_the_connection_that_took_over()
    -> TestResult {
        let mut state = state(open());
        let (mut watcher, _watching) = watcher(&mut state)?;
        let old = Connection::new();
        let old_registration = state
            .connect(lamp_with_a_session(b"first"), &old.outbox, LIMITS)
            .ok_or("the first CONNECT was refused")?;
        assert!(state.handle(&old_registration, subscribe("gone/#", QoS::AtMostOnce)));

        // The queue of the new connection takes the CONNACK, as an empty
        // queue takes any one packet, and has no room for the Will of the
        // old connection, which the session subscribed to.
        let mut new = Connection::with_room_for(1);
        assert!(
            state
                .connect(lamp_with_a_session(b"second"), &new.outbox, LIMITS)
                .is_none()
        );
        assert_eq!(new.handed(), [connack_session_present(), Handed::Close]);

        // The watcher is handed the Will of the old connection all the
        // same, and then the Will of the new one: the broker had accepted
        // its CONNECT and hears that the connection is lost.
        let first = publish("gone/lamp", b"first", QoS::AtMostOnce, None);
        let second = publish("gone/lamp", b"second", QoS::AtMostOnce, None);
        assert_eq!(
            watcher.handed(),
            [Handed::Packet(first), Handed::Packet(second)]
        );
        Ok(())
    }

    // ---- a packet that does not fit into the queue of its connection ----

    /// A broker that anyone may use.
    fn open() -> Authenticator {
        let mut auth = Authenticator::default();
        auth.set_anonymous(true);
        auth.set_default_allow(true);
        auth
    }

    /// SUBSCRIBE to `filter` with packet identifier 1.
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

    #[test]
    fn a_packet_that_does_not_fit_closes_its_connection_and_the_will_is_published() -> TestResult {
        let mut state = state(open());
        let (mut watcher, _watching) = watcher(&mut state)?;
        let mut switch = Connection::new();
        let switching = state
            .connect(connect("switch", None, None), &switch.outbox, LIMITS)
            .ok_or("the switch was refused")?;
        let message = publish("data", b"on", QoS::AtMostOnce, None);
        let delivered = || Handed::Packet(message.clone());

        // What one such message counts as in the queue of a subscriber.
        assert!(state.handle(&switching, message.clone()));
        let handed = watcher.handed();
        let [Handed::Packet(routed)] = handed.as_slice() else {
            return Err("the watcher was not handed the message".into());
        };
        assert_eq!(routed, &message);
        let one = memory_of(routed);

        // The lamp subscribes on a connection whose queue has room for
        // three of them. Its CONNACK and SUBACK are written.
        let mut lamp = Connection::with_room_for(3 * one);
        let registration = state
            .connect(connect("lamp", Some(b"lost"), None), &lamp.outbox, LIMITS)
            .ok_or("the lamp was refused")?;
        assert!(state.handle(&registration, subscribe("data", QoS::AtMostOnce)));
        assert_eq!(lamp.handed().len(), 2);

        // Five messages, and the writer of the lamp writes none of them.
        for _ in 0..5 {
            assert!(state.handle(&switching, message.clone()));
        }
        // The lamp's writer is handed the three that fit and then the end:
        // no DISCONNECT, and neither the fourth message nor the fifth.
        assert_eq!(
            lamp.handed(),
            [delivered(), delivered(), delivered(), Handed::Close]
        );
        // The watcher is handed every message in order, and the Will of the
        // lamp after the message that did not fit.
        let will = publish("gone/lamp", b"lost", QoS::AtMostOnce, None);
        assert_eq!(
            watcher.handed(),
            [
                delivered(),
                delivered(),
                delivered(),
                delivered(),
                Handed::Packet(will),
                delivered()
            ]
        );
        assert_eq!(switch.handed(), [connack(ReasonCode::Success)]);

        // The connection is not the lamp's any more: nothing from it
        // reaches the broker, and its end has no consequences.
        assert!(!state.handle(&registration, PacketV5::PingReq));
        state.disconnect(&registration);
        assert_eq!(watcher.handed(), []);
        assert_eq!(lamp.handed(), []);
        // The client identifier connects again.
        let mut again = Connection::new();
        let accepted = state.connect(connect("lamp", None, None), &again.outbox, LIMITS);
        assert!(accepted.is_some());
        assert_eq!(again.handed(), [connack(ReasonCode::Success)]);
        Ok(())
    }

    #[test]
    fn answers_that_do_not_fit_close_the_connection_they_are_for() -> TestResult {
        let mut state = state(open());
        let (mut watcher, _watching) = watcher(&mut state)?;
        // Room for two PINGRESP.
        let mut lamp = Connection::with_room_for(2 * memory_of(&PacketV5::PingResp));
        let registration = state
            .connect(connect("lamp", Some(b"lost"), None), &lamp.outbox, LIMITS)
            .ok_or("the lamp was refused")?;
        assert_eq!(lamp.handed(), [connack(ReasonCode::Success)]);

        // Two PINGREQ whose answers are not written, and a third one: it
        // is brought to the broker like the others, and its answer does not
        // fit.
        assert!(state.handle(&registration, PacketV5::PingReq));
        assert!(state.handle(&registration, PacketV5::PingReq));
        assert_eq!(watcher.handed(), []);
        assert!(state.handle(&registration, PacketV5::PingReq));
        let will = publish("gone/lamp", b"lost", QoS::AtMostOnce, None);
        assert_eq!(watcher.handed(), [Handed::Packet(will)]);

        // A fourth does not reach the broker.
        assert!(!state.handle(&registration, PacketV5::PingReq));
        let pingresp = || Handed::Packet(PacketV5::PingResp);
        assert_eq!(lamp.handed(), [pingresp(), pingresp(), Handed::Close]);
        assert_eq!(watcher.handed(), []);
        Ok(())
    }

    #[test]
    fn a_session_with_more_waiting_than_fits_closes_the_connection_that_resumes_it() -> TestResult {
        let mut state = state(open());
        let (mut watcher, _watching) = watcher(&mut state)?;
        // The lamp keeps its session while it is away (Session Expiry
        // Interval, 5.0 §3.1.2.11.2) and subscribes at QoS 1, so that
        // messages wait for it.
        let hello = ConnectV5 {
            clean_start: false,
            properties: vec![Property::SessionExpiryInterval(3600)],
            ..connect("lamp", Some(b"lost"), None)
        };
        let first = Connection::new();
        let registration = state
            .connect(hello.clone(), &first.outbox, LIMITS)
            .ok_or("the lamp was refused")?;
        assert!(state.handle(&registration, subscribe("data", QoS::AtLeastOnce)));
        state.disconnect(&registration);

        // Fifty messages while it is away.
        let switch = Connection::new();
        let switching = state
            .connect(connect("switch", None, None), &switch.outbox, LIMITS)
            .ok_or("the switch was refused")?;
        for packet_id in 1..=50 {
            let message = publish("data", b"on", QoS::AtLeastOnce, Some(packet_id));
            assert!(state.handle(&switching, message));
        }
        // The first Will of the lamp and the fifty messages.
        assert_eq!(watcher.handed().len(), 51);

        // It comes back on a connection whose queue has room for the
        // CONNACK and some of the messages, not for all of them.
        let mut second = Connection::with_room_for(4096);
        assert!(
            state
                .connect(hello.clone(), &second.outbox, LIMITS)
                .is_none()
        );
        let handed = second.handed();
        assert!(matches!(
            handed.first(),
            Some(Handed::Packet(PacketV5::ConnAck(ack)))
                if ack.session_present && ack.reason_code == ReasonCode::Success
        ));
        assert_eq!(handed.last(), Some(&Handed::Close));
        let messages = handed
            .iter()
            .filter(|handed| matches!(handed, Handed::Packet(PacketV5::Publish(_))))
            .count();
        assert!((1..50).contains(&messages), "{messages} of 50 messages");
        assert_eq!(handed.len(), messages + 2);

        // The broker had accepted the CONNECT, so it hears that the
        // connection is lost: the Will, again.
        let will = publish("gone/lamp", b"lost", QoS::AtMostOnce, None);
        assert_eq!(watcher.handed(), [Handed::Packet(will)]);
        // The client identifier is not registered, and connects again.
        let third = Connection::new();
        assert!(state.connect(hello, &third.outbox, LIMITS).is_some());
        Ok(())
    }

    // ---- Keep Alive -------------------------------------------------------
    //
    // 5.0 §3.1.2.10 [MQTT-3.1.2-22], 3.1.1 §3.1.2.10 [MQTT-3.1.2-24]: no
    // control packet from the client within one and a half times the Keep
    // Alive of its CONNECT, and the server closes the network connection
    // "as if the network had failed".

    /// The moment `millis` milliseconds after `start`.
    fn later(start: Instant, millis: u64) -> Result<Instant, &'static str> {
        start
            .checked_add(Duration::from_millis(millis))
            .ok_or("the clock does not reach that far")
    }

    #[test]
    fn the_keep_alive_period_is_one_and_a_half_times_the_keep_alive() -> TestResult {
        let start = Instant::now();
        // A Keep Alive in seconds and its period in milliseconds; the last
        // is the largest Keep Alive there is.
        let periods = [
            (1, 1500),
            (2, 3000),
            (3, 4500),
            (60, 90_000),
            (u16::MAX, 98_302_500),
        ];
        for (keep_alive, millis) in periods {
            let end = later(start, millis)?;
            let due = KeepAlive::of(keep_alive).after(start);
            assert_eq!(due, Deadline(Some(end)), "Keep Alive {keep_alive}");
            // Not a millisecond less.
            assert!(!due.has_passed(later(start, millis - 1)?));
            assert!(due.has_passed(end));
        }
        Ok(())
    }

    #[test]
    fn a_keep_alive_of_0_sets_no_end() -> TestResult {
        let start = Instant::now();
        let due = KeepAlive::of(0).after(start);
        assert_eq!(due, Deadline::NEVER);
        // Not after the period of the largest Keep Alive, not after a year.
        for millis in [0, 98_302_500, 365 * 24 * 3_600_000] {
            assert!(!due.has_passed(later(start, millis)?), "{millis} ms");
        }
        Ok(())
    }

    #[test]
    fn every_control_packet_starts_the_period_again() -> TestResult {
        let start = Instant::now();
        let keep_alive = KeepAlive::of(1);
        let due = keep_alive.after(start);
        assert!(!due.has_passed(start));
        assert!(!due.has_passed(later(start, 1499)?));
        assert!(due.has_passed(later(start, 1500)?));
        assert!(due.has_passed(later(start, 60_000)?));
        // A control packet 1.4 seconds after the first: the period is
        // counted from that one.
        let due = keep_alive.after(later(start, 1400)?);
        assert!(!due.has_passed(later(start, 1500)?));
        assert!(!due.has_passed(later(start, 2899)?));
        assert!(due.has_passed(later(start, 2900)?));
        Ok(())
    }

    /// On a WebSocket there may be a message whenever the listener looks
    /// for one, a Ping right behind another, say, and none of them is a
    /// control packet. A wait that begins when the period has ended takes
    /// nothing, also not what is there already.
    #[tokio::test]
    async fn a_wait_that_begins_after_the_end_of_the_period_takes_nothing() -> TestResult {
        let start = Instant::now();
        let message = || std::future::ready("a message");
        // A period that ended the moment it began: its end has come.
        assert_eq!(before(Deadline(Some(start)), message()).await, None);
        // Before the end, and without one, what is there is taken.
        let due = KeepAlive::of(1).after(Instant::now());
        assert_eq!(before(due, message()).await, Some("a message"));
        assert_eq!(before(Deadline::NEVER, message()).await, Some("a message"));
        Ok(())
    }

    /// The DISCONNECT a writer is handed for a connection whose Keep Alive
    /// has run out: Reason Code 0x8D (5.0 §3.14.2.1).
    fn keep_alive_timeout() -> Handed {
        Handed::Packet(PacketV5::Disconnect(DisconnectV5 {
            reason_code: ReasonCode::KeepAliveTimeout,
            properties: vec![],
        }))
    }

    #[test]
    fn a_connection_is_registered_with_the_keep_alive_of_its_connect() -> TestResult {
        let mut state = state(open());
        let lamp = Connection::new();
        let hello = ConnectV5 {
            keep_alive_secs: 60,
            ..connect("lamp", None, None)
        };
        let registration = state
            .connect(hello, &lamp.outbox, LIMITS)
            .ok_or("the lamp was refused")?;
        let ninety_seconds = KeepAlive(Some(Duration::from_secs(90)));
        assert_eq!(registration.keep_alive, ninety_seconds);
        // Keep Alive 0: no limit.
        let switch = Connection::new();
        let registration = state
            .connect(connect("switch", None, None), &switch.outbox, LIMITS)
            .ok_or("the switch was refused")?;
        assert_eq!(registration.keep_alive, KeepAlive(None));
        Ok(())
    }

    #[test]
    fn a_keep_alive_timeout_closes_the_connection_as_a_lost_one() -> TestResult {
        let mut state = state(open());
        let (mut watcher, _watching) = watcher(&mut state)?;
        let mut lamp = Connection::new();
        let registration = state
            .connect(connect("lamp", Some(b"lost"), None), &lamp.outbox, LIMITS)
            .ok_or("the lamp was refused")?;
        assert_eq!(lamp.handed(), [connack(ReasonCode::Success)]);

        state.keep_alive_timeout(&registration);
        // DISCONNECT with Reason Code 0x8D, then the end. (The writer of a
        // 3.1.1 connection leaves the DISCONNECT out.)
        assert_eq!(lamp.handed(), [keep_alive_timeout(), Handed::Close]);
        // 5.0 §3.1.2.5, 3.1.1 §3.1.2.5: "The Client fails to communicate
        // within the Keep Alive time" - the Will is published.
        let will = publish("gone/lamp", b"lost", QoS::AtMostOnce, None);
        assert_eq!(watcher.handed(), [Handed::Packet(will)]);

        // The registry holds the connection no more: nothing from it
        // reaches the broker, and neither its end nor a second timeout has
        // consequences.
        assert!(!state.conns.contains_key("lamp"));
        assert!(!state.handle(&registration, PacketV5::PingReq));
        state.disconnect(&registration);
        state.keep_alive_timeout(&registration);
        assert_eq!(watcher.handed(), []);
        assert_eq!(lamp.handed(), []);
        // The session had no Session Expiry Interval and ended with the
        // connection: the one that is left is the watcher's.
        assert_eq!(state.broker.session_count(), 1);
        // The client identifier connects again.
        let mut again = Connection::new();
        let accepted = state.connect(connect("lamp", None, None), &again.outbox, LIMITS);
        assert!(accepted.is_some());
        assert_eq!(again.handed(), [connack(ReasonCode::Success)]);
        Ok(())
    }

    #[test]
    fn a_keep_alive_timeout_keeps_a_session_that_outlives_its_connection() -> TestResult {
        let mut state = state(open());
        let (mut watcher, _watching) = watcher(&mut state)?;
        let lamp = Connection::new();
        let registration = state
            .connect(lamp_with_a_session(b"lost"), &lamp.outbox, LIMITS)
            .ok_or("the lamp was refused")?;
        assert!(state.handle(&registration, subscribe("data", QoS::AtLeastOnce)));

        state.keep_alive_timeout(&registration);
        let will = publish("gone/lamp", b"lost", QoS::AtMostOnce, None);
        assert_eq!(watcher.handed(), [Handed::Packet(will)]);

        // A message at QoS 1 while the client is away waits in its session
        // (5.0 §3.1.2.11.2: Session Expiry Interval above 0).
        let switch = Connection::new();
        let switching = state
            .connect(connect("switch", None, None), &switch.outbox, LIMITS)
            .ok_or("the switch was refused")?;
        let message = publish("data", b"on", QoS::AtLeastOnce, Some(1));
        assert!(state.handle(&switching, message));

        // The client comes back: Session Present 1, and the message.
        let mut again = Connection::new();
        let resumed = state.connect(lamp_with_a_session(b"lost"), &again.outbox, LIMITS);
        assert!(resumed.is_some());
        let handed = again.handed();
        assert_eq!(handed.first(), Some(&connack_session_present()));
        assert!(matches!(
            handed.get(1),
            Some(Handed::Packet(PacketV5::Publish(message)))
                if message.topic == "data" && message.qos == QoS::AtLeastOnce
        ));
        assert_eq!(handed.len(), 2);
        Ok(())
    }

    #[test]
    fn a_keep_alive_timeout_of_a_connection_that_was_taken_over_does_nothing() -> TestResult {
        let mut state = state(open());
        let (mut watcher, _watching) = watcher(&mut state)?;
        let mut old = Connection::new();
        let old_registration = state
            .connect(connect("lamp", Some(b"first"), None), &old.outbox, LIMITS)
            .ok_or("the first CONNECT was refused")?;
        let mut new = Connection::new();
        let new_registration = state
            .connect(connect("lamp", Some(b"second"), None), &new.outbox, LIMITS)
            .ok_or("the second CONNECT was refused")?;
        // The takeover: DISCONNECT with Reason Code 0x8E for the old
        // connection, and its Will for the watcher.
        let taken_over = PacketV5::Disconnect(DisconnectV5 {
            reason_code: ReasonCode::SessionTakenOver,
            properties: vec![],
        });
        assert_eq!(
            old.handed(),
            [
                connack(ReasonCode::Success),
                Handed::Packet(taken_over),
                Handed::Close
            ]
        );
        assert_eq!(new.handed(), [connack(ReasonCode::Success)]);
        let first = publish("gone/lamp", b"first", QoS::AtMostOnce, None);
        assert_eq!(watcher.handed(), [Handed::Packet(first)]);

        // The Keep Alive of the old connection runs out while it is being
        // closed. No second DISCONNECT (5.0 [MQTT-3.14.4-1]), no Will -
        // neither that of the old connection again nor that of the new one
        // - and the new connection stays the registered one.
        state.keep_alive_timeout(&old_registration);
        assert_eq!(old.handed(), []);
        assert_eq!(new.handed(), []);
        assert_eq!(watcher.handed(), []);
        assert!(state.handle(&new_registration, PacketV5::PingReq));
        assert_eq!(new.handed(), [Handed::Packet(PacketV5::PingResp)]);
        Ok(())
    }

    #[test]
    fn the_disconnect_of_a_keep_alive_timeout_waits_in_the_queue_or_is_left_out() -> TestResult {
        let mut state = state(open());
        let (mut watcher, _watching) = watcher(&mut state)?;
        let pingresp = || Handed::Packet(PacketV5::PingResp);
        let will = publish("gone/lamp", b"lost", QoS::AtMostOnce, None);
        // A queue with room for three packets without buffers, and one
        // with room for two. A DISCONNECT without properties is such a
        // packet, like a PINGRESP.
        for (room, told) in [(3, true), (2, false)] {
            let mut lamp = Connection::with_room_for(room * memory_of(&PacketV5::PingResp));
            let registration = state
                .connect(connect("lamp", Some(b"lost"), None), &lamp.outbox, LIMITS)
                .ok_or("the lamp was refused")?;
            assert_eq!(lamp.handed(), [connack(ReasonCode::Success)]);
            // Two answers that the writer has not written.
            assert!(state.handle(&registration, PacketV5::PingReq));
            assert!(state.handle(&registration, PacketV5::PingReq));

            state.keep_alive_timeout(&registration);
            // The DISCONNECT comes after what was queued, if it fits. If
            // it does not, the connection is closed without it (5.0
            // [MQTT-4.13.2-1]: "whether or not the CONNACK or DISCONNECT
            // is sent").
            let mut expected = vec![pingresp(), pingresp()];
            if told {
                expected.push(keep_alive_timeout());
            }
            expected.push(Handed::Close);
            assert_eq!(lamp.handed(), expected, "room for {room}");
            // Either way the connection is lost to the broker.
            assert_eq!(watcher.handed(), [Handed::Packet(will.clone())]);
            assert!(!state.conns.contains_key("lamp"));
        }
        Ok(())
    }

    // ---- the stop of the server ---------------------------------------------
    //
    // 5.0 §3.1.2.5: the Will is published when "The Server closes the Network
    // Connection without first receiving a DISCONNECT packet with a Reason
    // Code 0x00", "after the Network Connection is subsequently closed"
    // [MQTT-3.1.2-8]; 3.1.1 [MQTT-3.1.2-8] says the same of every connection
    // that ends without a DISCONNECT.

    /// The DISCONNECT a writer is handed when the server stops: Reason Code
    /// 0x8B (5.0 §3.14.2.1).
    fn server_shutting_down() -> Handed {
        Handed::Packet(PacketV5::Disconnect(DisconnectV5 {
            reason_code: ReasonCode::ServerShuttingDown,
            properties: vec![],
        }))
    }

    #[tokio::test]
    async fn a_stop_closes_every_connection_and_publishes_the_wills_after_that() -> TestResult {
        let hub = Hub::new(Broker::new(BrokerConfig::default(), open()));
        let (mut watcher, watching) = watcher(&mut hub.state())?;
        // Two lamps with a Will that is to be retained.
        let mut lamps = Vec::new();
        for client_id in ["lamp-1", "lamp-2"] {
            let lamp = Connection::new();
            let mut hello = connect(client_id, Some(b"lost"), None);
            hello.will = hello.will.map(|will| Will {
                retain: true,
                ..will
            });
            let registration = hub
                .connect(hello, &lamp.outbox, LIMITS)
                .ok_or("a lamp was refused")?;
            lamps.push((lamp, registration));
        }

        hub.stop();

        // Every connection is handed the DISCONNECT and the end. The
        // watcher, which is subscribed to everything, is not handed a Will:
        // its own connection was closed by then.
        assert_eq!(watcher.handed(), [server_shutting_down(), Handed::Close]);
        for (lamp, _) in &mut lamps {
            assert_eq!(
                lamp.handed(),
                [
                    connack(ReasonCode::Success),
                    server_shutting_down(),
                    Handed::Close
                ]
            );
        }
        // The Wills have been published: the broker has stored both.
        assert_eq!(hub.state().broker.retained_count(), 2);
        assert!(hub.state().conns.is_empty());

        // Nothing the connections still send reaches the broker, and their
        // end has no consequences.
        assert!(!hub.handle(&watching, PacketV5::PingReq).await);
        for (lamp, registration) in &mut lamps {
            hub.state().disconnect(registration);
            assert_eq!(lamp.handed(), []);
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_will_that_a_disconnect_discarded_is_not_published_by_a_stop() -> TestResult {
        let hub = Hub::new(Broker::new(BrokerConfig::default(), open()));
        let lamp = Connection::new();
        let mut hello = connect("lamp", Some(b"lost"), None);
        hello.will = hello.will.map(|will| Will {
            retain: true,
            ..will
        });
        let registration = hub
            .connect(hello, &lamp.outbox, LIMITS)
            .ok_or("the lamp was refused")?;
        // 5.0 [MQTT-3.14.4-3]: Reason Code 0x00 discards the Will.
        let goodbye = PacketV5::Disconnect(DisconnectV5 {
            reason_code: ReasonCode::Success,
            properties: vec![],
        });
        assert!(hub.handle(&registration, goodbye).await);

        hub.stop();
        assert_eq!(hub.state().broker.retained_count(), 0);
        Ok(())
    }

    #[tokio::test]
    async fn a_connect_that_arrives_after_the_stop_is_not_answered() -> TestResult {
        let hub = Hub::new(Broker::new(BrokerConfig::default(), open()));
        hub.stop();
        // 5.0 [MQTT-3.14.0-1]: no DISCONNECT before a CONNACK that accepts.
        let mut lamp = Connection::new();
        let refused = hub.connect(connect("lamp", None, None), &lamp.outbox, LIMITS);
        assert!(refused.is_none());
        assert_eq!(lamp.handed(), []);
        // The broker has not seen it.
        assert_eq!(hub.state().broker.session_count(), 0);
        Ok(())
    }

    /// Upper bound for a step of a test that waits for a listener to act.
    const WAIT: Duration = Duration::from_secs(30);

    /// One and a half times a Keep Alive of one second.
    const PERIOD: Duration = Duration::from_millis(1500);

    /// The client's end of a network connection that lives in memory. Its
    /// other end is served as a listener serves a TCP connection.
    fn served(hub: &Arc<Hub>) -> DuplexStream {
        let (client, listener) = tokio::io::duplex(4096);
        let deadline = LIMITS.connect_deadline();
        tokio::spawn(serve_stream(hub.clone(), listener, LIMITS, deadline));
        client
    }

    /// The client identifiers the registry holds a connection for, sorted.
    fn registered(hub: &Hub) -> Vec<String> {
        let mut client_ids: Vec<String> = hub.state().conns.keys().cloned().collect();
        client_ids.sort();
        client_ids
    }

    #[tokio::test]
    async fn a_v5_connection_whose_keep_alive_runs_out_leaves_the_registry() -> TestResult {
        let hub = Hub::new(Broker::new(BrokerConfig::default(), open()));
        let (mut watcher, _watching) = watcher(&mut hub.state())?;
        let mut client = served(&hub);
        let hello = ConnectV5 {
            keep_alive_secs: 1,
            ..connect("lamp", Some(b"lost"), None)
        };
        let sent = Instant::now();
        write_packet(&mut client, &PacketV5::Connect(hello)).await?;
        let connack = timeout(WAIT, read_packet(&mut client)).await??;
        assert!(matches!(
            connack,
            Some(PacketV5::ConnAck(ack)) if ack.reason_code == ReasonCode::Success
        ));
        assert_eq!(registered(&hub), ["lamp", "watcher"]);

        // The client sends nothing more. One and a half seconds after its
        // CONNECT, not earlier, it is sent DISCONNECT with Reason Code 0x8D
        // (5.0 §3.14.2.1), and then the connection ends.
        let disconnect = timeout(WAIT, read_packet(&mut client)).await??;
        let silent = sent.elapsed();
        let keep_alive_timeout = PacketV5::Disconnect(DisconnectV5 {
            reason_code: ReasonCode::KeepAliveTimeout,
            properties: vec![],
        });
        assert_eq!(disconnect, Some(keep_alive_timeout));
        assert!(silent >= PERIOD, "closed after {silent:?}");
        assert_eq!(timeout(WAIT, read_packet(&mut client)).await??, None);

        // The registry holds the connection no more, and the broker has
        // heard of a connection that is lost: the Will, once (5.0 §3.1.2.5).
        assert_eq!(registered(&hub), ["watcher"]);
        let will = publish("gone/lamp", b"lost", QoS::AtMostOnce, None);
        assert_eq!(watcher.handed(), [Handed::Packet(will)]);
        Ok(())
    }

    #[tokio::test]
    async fn a_v311_connection_whose_keep_alive_runs_out_leaves_the_registry() -> TestResult {
        let hub = Hub::new(Broker::new(BrokerConfig::default(), open()));
        let (mut watcher, _watching) = watcher(&mut hub.state())?;
        let mut client = served(&hub);
        // 3.1.1 §3.1, byte by byte.
        let hello = [
            0x10, 0x21, // CONNECT, Remaining Length 33
            0x00, 0x04, b'M', b'Q', b'T', b'T', // §3.1.2.1 protocol name
            0x04, // §3.1.2.2 protocol level 4
            0x06, // §3.1.2.3 connect flags: Clean Session, Will Flag
            0x00, 0x01, // §3.1.2.10 keep alive 1 s
            0x00, 0x04, b'l', b'a', b'm', b'p', // §3.1.3.1 client identifier
            0x00, 0x09, b'g', b'o', b'n', b'e', b'/', b'l', b'a', b'm', b'p', // Will Topic
            0x00, 0x04, b'l', b'o', b's', b't', // §3.1.3.3 Will Message
        ];
        let sent = Instant::now();
        client.write_all(&hello).await?;
        // §3.2: Session Present 0, return code 0.
        let mut connack = [0_u8; 4];
        timeout(WAIT, client.read_exact(&mut connack)).await??;
        assert_eq!(connack, [0x20, 0x02, 0x00, 0x00]);
        assert_eq!(registered(&hub), ["lamp", "watcher"]);

        // The client sends nothing more. One and a half seconds after its
        // CONNECT, not earlier, the connection ends, and not a byte comes
        // before the end: 3.1.1 has no DISCONNECT from the server (§3.14).
        let mut rest = Vec::new();
        timeout(WAIT, client.read_to_end(&mut rest)).await??;
        let silent = sent.elapsed();
        assert_eq!(rest, [0_u8; 0]);
        assert!(silent >= PERIOD, "closed after {silent:?}");

        // 3.1.1 §3.1.2.5: the Will, once, and the registry holds the
        // connection no more.
        assert_eq!(registered(&hub), ["watcher"]);
        let will = publish("gone/lamp", b"lost", QoS::AtMostOnce, None);
        assert_eq!(watcher.handed(), [Handed::Packet(will)]);
        Ok(())
    }
}
