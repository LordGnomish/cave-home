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

pub mod frame;
pub mod tls;
mod v311;
mod ws;

use crate::broker::{Action, Broker};
use crate::v5::codec::decode_v5;
use crate::v5::packet::PacketV5;
use crate::v5::reason::ReasonCode;
use frame::{read_frame, read_packet, write_packet};
use std::collections::HashMap;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, mpsc};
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

/// Shared broker state plus the registry of live connection writers,
/// keyed by client identifier. A monotonic connection id disambiguates
/// session takeover so a superseded connection cannot detach the new one.
struct Hub {
    broker: Mutex<Broker>,
    conns: Mutex<HashMap<String, (u64, mpsc::UnboundedSender<ConnMsg>)>>,
    next_conn: AtomicU64,
}

impl Hub {
    fn new(broker: Broker) -> Arc<Self> {
        Arc::new(Self {
            broker: Mutex::new(broker),
            conns: Mutex::new(HashMap::new()),
            next_conn: AtomicU64::new(1),
        })
    }

    /// Apply Send/Drop actions through the connection registry.
    async fn dispatch(&self, actions: Vec<Action>) {
        if actions.is_empty() {
            return;
        }
        let conns = self.conns.lock().await;
        for action in actions {
            match action {
                Action::Send { client_id, packet } => {
                    if let Some((_, tx)) = conns.get(&client_id) {
                        let _ = tx.send(ConnMsg::Packet(Box::new(packet)));
                    }
                }
                Action::Drop { client_id, .. } => {
                    if let Some((_, tx)) = conns.get(&client_id) {
                        let _ = tx.send(ConnMsg::Close);
                    }
                }
            }
        }
    }

    /// Process a CONNECT. Self-targeted Sends (CONNACK, resumed-queue
    /// deliveries) go straight to this connection's writer; a takeover
    /// Drop is routed through the registry to the *old* connection.
    /// Returns `(client_id, conn_id)` on success, `None` if rejected.
    ///
    /// A CONNECT the broker refuses is answered and closed on the network
    /// connection it arrived on, and nowhere else (5.0 `[MQTT-3.2.2-7]`,
    /// 3.1.1 `[MQTT-3.2.2-5]`). The client identifier it names may belong to
    /// a connected client; that client's connection, session and Will are
    /// not touched, because a session is taken over only by a CONNECT the
    /// broker accepts (5.0 `[MQTT-3.1.4-3]`, 3.1.1 `[MQTT-3.1.4-2]`).
    async fn on_connect(
        &self,
        connect: crate::v5::packet::ConnectV5,
        tx: &mpsc::UnboundedSender<ConnMsg>,
    ) -> Option<(String, u64)> {
        let actions = { self.broker.lock().await.connect(connect) };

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
                    let _ = tx.send(ConnMsg::Packet(Box::new(packet)));
                }
            }
            let _ = tx.send(ConnMsg::Close);
            return None;
        };

        for action in actions {
            match action {
                // Accepted, and the client identifier was connected: the
                // Drop is for the connection registered under it.
                Action::Drop { client_id: old, .. } => {
                    if let Some((_, old_tx)) = self.conns.lock().await.get(&old) {
                        let _ = old_tx.send(ConnMsg::Close);
                    }
                }
                Action::Send { packet, .. } => {
                    let _ = tx.send(ConnMsg::Packet(Box::new(packet)));
                }
            }
        }
        let conn_id = self.next_conn.fetch_add(1, Ordering::Relaxed);
        self.conns
            .lock()
            .await
            .insert(client_id.clone(), (conn_id, tx.clone()));
        Some((client_id, conn_id))
    }

    async fn handle(&self, client_id: &str, packet: PacketV5) {
        let actions = { self.broker.lock().await.handle(client_id, packet) };
        self.dispatch(actions).await;
    }

    /// Tear down a connection. Guarded by `conn_id` so a connection that
    /// was already taken over does nothing (the new one owns the session).
    async fn disconnect(&self, client_id: &str, conn_id: u64) {
        {
            let mut conns = self.conns.lock().await;
            match conns.get(client_id) {
                Some((cid, _)) if *cid == conn_id => {
                    conns.remove(client_id);
                }
                _ => return,
            }
        }
        let actions = { self.broker.lock().await.network_disconnect(client_id) };
        self.dispatch(actions).await;
    }
}

/// Serve one byte-stream connection (TCP or TLS) to completion.
async fn serve_stream<S>(hub: Arc<Hub>, stream: S)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut rd, mut wr) = tokio::io::split(stream);
    let (tx, mut rx) = mpsc::unbounded_channel::<ConnMsg>();

    let writer = tokio::spawn(async move {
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

    // The first frame decides the protocol version. A connection that ends
    // or fails before it is an empty frame here, which neither path serves.
    let first = read_frame(&mut rd).await.ok().flatten().unwrap_or_default();
    if v311::serve_stream(&hub, &first, &mut rd, &tx).await {
        let _ = tx.send(ConnMsg::Close);
        let _ = writer.await;
        return;
    }
    let Ok((PacketV5::Connect(connect), _)) = decode_v5(&first) else {
        let _ = tx.send(ConnMsg::Close);
        let _ = writer.await;
        return;
    };
    let Some((client_id, conn_id)) = hub.on_connect(connect, &tx).await else {
        let _ = writer.await;
        return;
    };

    loop {
        match read_packet(&mut rd).await {
            Ok(Some(PacketV5::Disconnect(d))) => {
                hub.handle(&client_id, PacketV5::Disconnect(d)).await;
                break;
            }
            Ok(Some(packet)) => hub.handle(&client_id, packet).await,
            Ok(None) | Err(_) => break,
        }
    }

    hub.disconnect(&client_id, conn_id).await;
    let _ = tx.send(ConnMsg::Close);
    let _ = writer.await;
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
