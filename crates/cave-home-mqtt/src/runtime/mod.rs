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

pub mod frame;
pub mod tls;
mod v311;
mod ws;

use crate::broker::{Action, Broker};
use crate::v5::codec::decode_v5;
use crate::v5::packet::{ConnectV5, DisconnectV5, PacketV5};
use crate::v5::reason::ReasonCode;
use frame::{read_frame, read_packet, write_packet};
use std::collections::{HashMap, VecDeque};
use std::io;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;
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

/// The sending end of the queue to one connection's writer task.
type Outbox = mpsc::UnboundedSender<ConnMsg>;

/// What a network connection holds once the broker has accepted its CONNECT:
/// the client identifier it speaks for, and the number that tells it from
/// every other connection that has been, or will be, registered under that
/// identifier.
struct Registration {
    client_id: String,
    conn_id: u64,
}

/// The network connection registered under a client identifier.
struct Registered {
    conn_id: u64,
    outbox: Outbox,
}

impl Registered {
    /// Have the broker's side of the connection closed by its writer, after
    /// everything that is already queued for it. A 5.0 client is first sent
    /// DISCONNECT with `reason` (5.0 §3.14, `[MQTT-4.13.2-1]`); 3.1.1 has no
    /// server-sent DISCONNECT, so a 3.1.1 client's connection is closed
    /// without a packet. The connection's reader stops when its writer has.
    fn close(&self, reason: ReasonCode) {
        let disconnect = PacketV5::Disconnect(DisconnectV5 {
            reason_code: reason,
            properties: vec![],
        });
        let _ = self.outbox.send(ConnMsg::Packet(Box::new(disconnect)));
        let _ = self.outbox.send(ConnMsg::Close);
    }
}

/// The broker and the registry of the network connections its clients are
/// connected on, keyed by client identifier. Both change together, under
/// one lock: the broker's answer to a packet is queued to the connections
/// that are registered at that moment.
struct State {
    broker: Broker,
    conns: HashMap<String, Registered>,
    last_conn: u64,
}

impl State {
    /// Whether `registration` is still the connection its client identifier
    /// is registered under. It no longer is once the session has been taken
    /// over or the broker has had the connection closed.
    fn is_current(&self, registration: &Registration) -> bool {
        self.conns
            .get(&registration.client_id)
            .is_some_and(|registered| registered.conn_id == registration.conn_id)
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
    fn connect(&mut self, connect: ConnectV5, outbox: &Outbox) -> Option<Registration> {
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
                    let _ = outbox.send(ConnMsg::Packet(Box::new(packet)));
                }
            }
            let _ = outbox.send(ConnMsg::Close);
            return None;
        };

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
                // The CONNACK and the messages a resumed session had
                // waiting, all for the connection that sent the CONNECT.
                Action::Send { packet, .. } => {
                    let _ = outbox.send(ConnMsg::Packet(Box::new(packet)));
                }
            }
        }
        self.last_conn += 1;
        let conn_id = self.last_conn;
        self.conns.insert(
            client_id.clone(),
            Registered {
                conn_id,
                outbox: outbox.clone(),
            },
        );
        Some(Registration { client_id, conn_id })
    }

    /// Bring a packet from a connection to the broker. Returns `false`,
    /// without the broker having seen the packet, when the connection is no
    /// longer the registered one; it is to be closed then.
    fn handle(&mut self, registration: &Registration, packet: PacketV5) -> bool {
        if !self.is_current(registration) {
            return false;
        }
        let actions = self.broker.handle(&registration.client_id, packet);
        self.apply(actions);
        true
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
        self.conns.remove(&registration.client_id);
        let actions = self.broker.network_disconnect(&registration.client_id);
        self.apply(actions);
    }

    /// Carry out what the broker returned for a packet or a lost connection.
    fn apply(&mut self, actions: Vec<Action>) {
        let mut pending = VecDeque::from(actions);
        while let Some(action) = pending.pop_front() {
            match action {
                Action::Send { client_id, packet } => {
                    if let Some(registered) = self.conns.get(&client_id) {
                        let _ = registered.outbox.send(ConnMsg::Packet(Box::new(packet)));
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

/// The [`State`] shared by every connection of a [`Server`].
struct Hub {
    state: Mutex<State>,
}

impl Hub {
    fn new(broker: Broker) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                broker,
                conns: HashMap::new(),
                last_conn: 0,
            }),
        })
    }

    /// [`State::connect`].
    async fn connect(&self, connect: ConnectV5, outbox: &Outbox) -> Option<Registration> {
        self.state.lock().await.connect(connect, outbox)
    }

    /// [`State::handle`].
    async fn handle(&self, registration: &Registration, packet: PacketV5) -> bool {
        self.state.lock().await.handle(registration, packet)
    }

    /// The end of a network connection, whichever side ended it: the broker
    /// hears of it ([`State::disconnect`]), and the writer — unless it has
    /// ended already — closes the connection after what is still queued.
    async fn finish(
        &self,
        registration: Option<Registration>,
        outbox: &Outbox,
        writer: JoinHandle<()>,
        writer_ended: bool,
    ) {
        if let Some(registration) = registration {
            self.state.lock().await.disconnect(&registration);
        }
        if !writer_ended {
            let _ = outbox.send(ConnMsg::Close);
            let _ = writer.await;
        }
    }
}

/// Serve one byte-stream connection (TCP or TLS) to completion.
async fn serve_stream<S>(hub: Arc<Hub>, stream: S)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut rd, mut wr) = tokio::io::split(stream);
    let (tx, mut rx) = mpsc::unbounded_channel::<ConnMsg>();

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

    // The connection is read until the client ends it or its writer ends:
    // the writer ends when the broker has the connection closed (session
    // takeover) or when nothing can be written to the client any more. In
    // both cases there is nobody left to read for.
    let mut registration = None;
    let writer_ended = tokio::select! {
        () = read_stream(&hub, &mut rd, &tx, &mut registration) => false,
        _ = &mut writer => true,
    };
    hub.finish(registration, &tx, writer, writer_ended).await;
}

/// The reading side of a byte-stream connection: bring the client's packets
/// to the broker until the client ends the connection or the broker does.
/// `registration` is set as soon as the broker has accepted the CONNECT.
async fn read_stream<R>(hub: &Hub, rd: &mut R, tx: &Outbox, registration: &mut Option<Registration>)
where
    R: AsyncRead + Unpin,
{
    // The first frame decides the protocol version. A connection that ends
    // or fails before it is an empty frame here, which neither path serves.
    let first = read_frame(rd).await.ok().flatten().unwrap_or_default();
    if v311::serve_stream(hub, &first, rd, tx, registration).await {
        return;
    }
    let Ok((PacketV5::Connect(connect), _)) = decode_v5(&first) else {
        return;
    };
    let Some(admitted) = hub.connect(connect, tx).await else {
        return;
    };
    let registration = registration.insert(admitted);

    while let Ok(Some(packet)) = read_packet(rd).await {
        let last = matches!(packet, PacketV5::Disconnect(_));
        if !hub.handle(registration, packet).await || last {
            break;
        }
    }
}

/// The broker server. Owns shared state; each `serve_*` accept loop runs
/// until its listener errors, spawning a task per connection.
pub struct Server {
    hub: Arc<Hub>,
}

impl Server {
    #[must_use]
    pub fn new(broker: Broker) -> Self {
        Self {
            hub: Hub::new(broker),
        }
    }

    /// Accept plain MQTT-over-TCP connections (default port 1883).
    ///
    /// # Errors
    /// Returns the first fatal `accept` error from the listener.
    pub async fn serve_tcp(&self, listener: TcpListener) -> io::Result<()> {
        loop {
            let (sock, _peer) = listener.accept().await?;
            let _ = sock.set_nodelay(true);
            let hub = self.hub.clone();
            tokio::spawn(serve_stream(hub, sock));
        }
    }

    /// Accept MQTT-over-TLS connections (default port 8883).
    ///
    /// # Errors
    /// Returns the first fatal `accept` error from the listener.
    pub async fn serve_tls(&self, listener: TcpListener, acceptor: TlsAcceptor) -> io::Result<()> {
        loop {
            let (sock, _peer) = listener.accept().await?;
            let hub = self.hub.clone();
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                if let Ok(tls) = acceptor.accept(sock).await {
                    serve_stream(hub, tls).await;
                }
            });
        }
    }

    /// Accept MQTT-over-WebSocket connections (default port 8083).
    ///
    /// # Errors
    /// Returns the first fatal `accept` error from the listener.
    pub async fn serve_ws(&self, listener: TcpListener) -> io::Result<()> {
        loop {
            let (sock, _peer) = listener.accept().await?;
            let hub = self.hub.clone();
            tokio::spawn(ws::serve_ws(hub, sock));
        }
    }
}

#[cfg(test)]
mod tests {
    //! The registry without sockets: what each connection's writer is
    //! handed, and which connection the broker listens to.

    use super::{ConnMsg, Outbox, Registration, State};
    use crate::broker::auth::Authenticator;
    use crate::broker::{Broker, BrokerConfig};
    use crate::packet::QoS;
    use crate::v5::packet::{
        ConnAckV5, ConnectV5, DisconnectV5, PacketV5, PublishV5, RetainHandling, SubAckV5,
        SubscribeV5, SubscriptionV5, Will,
    };
    use crate::v5::reason::ReasonCode;
    use bytes::Bytes;
    use std::collections::HashMap;
    use tokio::sync::mpsc::{self, UnboundedReceiver};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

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
        queue: UnboundedReceiver<ConnMsg>,
    }

    impl Connection {
        fn new() -> Self {
            let (outbox, queue) = mpsc::unbounded_channel();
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

    fn connack(reason_code: ReasonCode) -> Handed {
        Handed::Packet(PacketV5::ConnAck(ConnAckV5 {
            session_present: false,
            reason_code,
            properties: vec![],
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
            .connect(connect("watcher", None, None), &watcher.outbox)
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
            )
            .ok_or("the first CONNECT was refused")?;
        assert_eq!(lamp.handed(), [connack(ReasonCode::Success)]);

        // The same client identifier, a password the broker refuses.
        let mut second = Connection::new();
        let refused = state.connect(connect("lamp", None, Some(b"wrong")), &second.outbox);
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
            .connect(connect("lamp", Some(b"first"), None), &old.outbox)
            .ok_or("the first CONNECT was refused")?;
        let mut new = Connection::new();
        let new_registration = state
            .connect(connect("lamp", Some(b"second"), None), &new.outbox)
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
}
