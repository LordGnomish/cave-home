//! MQTT 3.1.1 connections on the runtime's transports.
//!
//! Like the rest of the runtime this is transport only. [`crate::v311`]
//! checks every frame of a 3.1.1 client and turns it into the MQTT 5.0
//! packet the [`Broker`](crate::broker::Broker) understands; the
//! connection's writer turns the broker's answers back
//! ([`ConnMsg::V311`]). Section numbers refer to the OASIS Standard "MQTT
//! Version 3.1.1".

use super::frame::{Inbound, announces_more_than, read_frame_within};
use super::outbox::Outbox;
use super::{Deadline, Hub, Limits, Registration, before};
use crate::v5::packet::{ConnAckV5, PacketV5};
use crate::v5::reason::ReasonCode;
use crate::v311::{
    Opening, client_packet_within, connect_packet, frame_length, opening, server_frame,
};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::{Error, Message};

/// Serve a byte-stream connection (TCP or TLS) whose first frame is `first`,
/// if that frame opens it for MQTT 3.1.1 or for a protocol level the broker
/// does not have.
///
/// Returns `false`, having done nothing, when the connection is left to the
/// MQTT 5.0 path. After `true` the caller closes the connection; with
/// `registration` set — as soon as the broker has accepted the CONNECT — it
/// also tells the broker, however the connection ended: unless a DISCONNECT
/// discarded the Will, it is published then (§3.1.2.5).
///
/// A client that named a Keep Alive other than 0 has one and a half times
/// that for each control packet after the CONNECT, counted from the moment
/// the one before it has been brought to the broker (§3.1.2.10
/// `[MQTT-3.1.2-24]`). The connection of a client that lets the time pass
/// is closed without a packet — 3.1.1 has none for it — and is lost to the
/// broker ([`Hub::keep_alive_timeout`]).
pub(super) async fn serve_stream<R>(
    hub: &Hub,
    first: &[u8],
    rd: &mut R,
    tx: &Outbox,
    registration: &mut Option<Registration>,
    limits: Limits,
) -> bool
where
    R: AsyncRead + Unpin,
{
    match opening(first) {
        Opening::V311 => {}
        Opening::UnsupportedLevel(_) => {
            refuse_level(tx);
            return true;
        }
        Opening::Other => return false,
    }
    tx.speaks_v311();
    let Some(admitted) = admit(hub, first, tx, limits).await else {
        return true;
    };
    let registration = registration.insert(admitted);
    // [MQTT-3.1.2-24]: the Keep Alive period begins with the CONNECT.
    let mut due = registration.keep_alive.after(Instant::now());
    loop {
        let read = before(due, read_frame_within(rd, limits.packet_size())).await;
        let Some(read) = read else {
            hub.keep_alive_timeout(registration);
            break;
        };
        // [MQTT-4.8.0-1]: a packet above the maximum packet size is not
        // read; the connection is closed.
        let Ok(Inbound::Frame(frame)) = read else {
            break;
        };
        if !forward(hub, registration, &frame, limits).await {
            break;
        }
        due = registration.keep_alive.after(Instant::now());
    }
    true
}

/// Serve a WebSocket connection, if the first whole frame in `buf` opens it
/// for MQTT 3.1.1 or for a protocol level the broker does not have. `text`
/// tells that some of `buf` arrived in a text message.
///
/// Returns `false`, having done nothing, when the connection is left to the
/// MQTT 5.0 path (or its first frame is not complete yet). After `true` the
/// caller closes the connection and, with `registration` set, tells the
/// broker.
///
/// The Keep Alive of the CONNECT is kept as on a byte stream
/// (`[MQTT-3.1.2-24]`). A WebSocket message that completes no control
/// packet — a part of one, a Ping, a message without content — does not
/// restart the period.
pub(super) async fn serve_ws<S>(
    hub: &Hub,
    buf: &mut Vec<u8>,
    stream: &mut S,
    tx: &Outbox,
    text: bool,
    registration: &mut Option<Registration>,
    limits: Limits,
) -> bool
where
    S: Stream<Item = Result<Message, Error>> + Unpin,
{
    let Ok(Some(length)) = frame_length(buf) else {
        return false;
    };
    match opening(&buf[..length]) {
        Opening::V311 => {}
        Opening::UnsupportedLevel(_) => {
            refuse_level(tx);
            return true;
        }
        Opening::Other => return false,
    }
    // [MQTT-6.0.0-1]: control packets travel in binary frames only.
    if text {
        return true;
    }
    tx.speaks_v311();
    // The end of the Keep Alive period: there is one from the moment the
    // CONNECT has been accepted, and every packet that has been served
    // moves it.
    let mut due = Deadline::NEVER;
    'connection: loop {
        // [MQTT-6.0.0-2]: a message holds any number of packets, or parts.
        // They are served one at a time; what has been served is removed
        // from the buffer once for all of them, not packet by packet.
        let mut served = 0;
        loop {
            let rest = &buf[served..];
            // A packet above the maximum packet size is not waited for
            // ([MQTT-4.8.0-1]).
            if announces_more_than(rest, limits.packet_size()) {
                break 'connection;
            }
            let length = match frame_length(rest) {
                Ok(Some(length)) => length,
                Ok(None) => break,
                Err(_) => break 'connection,
            };
            let frame = &rest[..length];
            served += length;
            match registration {
                None => match admit(hub, frame, tx, limits).await {
                    Some(admitted) => *registration = Some(admitted),
                    None => break 'connection,
                },
                Some(registration) => {
                    if !forward(hub, registration, frame, limits).await {
                        break 'connection;
                    }
                }
            }
            if let Some(registration) = registration.as_ref() {
                due = registration.keep_alive.after(Instant::now());
            }
        }
        buf.drain(..served);
        let Some(message) = before(due, stream.next()).await else {
            if let Some(registration) = registration.as_ref() {
                hub.keep_alive_timeout(registration);
            }
            break;
        };
        match message {
            Some(Ok(Message::Binary(bytes))) => buf.extend_from_slice(&bytes),
            Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
            // [MQTT-6.0.0-1] for a text frame.
            Some(Ok(Message::Text(_) | Message::Close(_)) | Err(_)) | None => break,
        }
    }
    true
}

/// Write the 3.1.1 form of a packet from the broker to a byte stream.
///
/// Returns `false` when the writer is done with the connection: the stream
/// failed, or 3.1.1 has no form for the packet — a server-sent DISCONNECT,
/// say — and the write side has been shut down instead.
pub(super) async fn write_stream<W>(wr: &mut W, packet: &PacketV5) -> bool
where
    W: AsyncWrite + Unpin,
{
    let Some(bytes) = server_frame(packet) else {
        let _ = wr.shutdown().await;
        return false;
    };
    wr.write_all(&bytes).await.is_ok() && wr.flush().await.is_ok()
}

/// Write the 3.1.1 form of a packet from the broker as one binary WebSocket
/// message.
///
/// Returns `false` when the writer is done with the connection: the sink
/// failed, or 3.1.1 has no form for the packet and a Close frame has been
/// sent instead.
pub(super) async fn write_ws<K>(sink: &mut K, packet: &PacketV5) -> bool
where
    K: Sink<Message> + Unpin,
{
    let Some(bytes) = server_frame(packet) else {
        let _ = sink.send(Message::Close(None)).await;
        let _ = sink.close().await;
        return false;
    };
    sink.send(Message::Binary(bytes.to_vec())).await.is_ok()
}

/// Answer a CONNECT at a protocol level the broker does not have with
/// CONNACK return code 0x01 in the 3.1.1 layout (`[MQTT-3.1.2-2]`).
fn refuse_level(tx: &Outbox) {
    tx.speaks_v311();
    refuse(tx, ReasonCode::UnsupportedProtocolVersion);
}

/// Queue the CONNACK that refuses a CONNECT; the caller closes the
/// connection (`[MQTT-3.2.2-5]`).
fn refuse(tx: &Outbox, reason_code: ReasonCode) {
    let connack = PacketV5::ConnAck(ConnAckV5 {
        session_present: false,
        reason_code,
        properties: vec![],
    });
    let _ = tx.send(connack);
}

/// Check the CONNECT in `frame` and bring it to the broker.
///
/// Returns the registration of the accepted connection, `None` when the
/// connection is to be closed: the CONNECT breaks §3.1 and gets no CONNACK
/// (`[MQTT-3.1.4-1]`), or it has been refused with one.
async fn admit(hub: &Hub, frame: &[u8], tx: &Outbox, limits: Limits) -> Option<Registration> {
    let limits = Limits {
        // Too many altogether, or from this address: there is one return code
        // for both, 0x03, Server unavailable (§3.2.2.3).
        surplus: limits
            .surplus
            .map(|surplus| surplus.for_reason(ReasonCode::ServerBusy)),
        ..limits
    };
    match connect_packet(frame).ok()?.into_v5() {
        Ok(connect) => hub.sign_in(connect, tx, limits).await,
        Err(reason_code) => {
            refuse(tx, reason_code);
            None
        }
    }
}

/// Bring one frame of a connected client to the broker.
///
/// Returns `false` when the connection ends with this frame: it is a
/// DISCONNECT (§3.14) or a protocol violation (`[MQTT-4.8.0-1]`), it lists
/// more topic filters than the listener takes in one packet (3.1.1 has no
/// packet to say so; §4.8), or the connection is not the client's any more
/// — its session has been taken over (`[MQTT-3.1.4-2]`) — and the frame
/// has not reached the broker.
async fn forward(hub: &Hub, registration: &Registration, frame: &[u8], limits: Limits) -> bool {
    let Ok(packet) = client_packet_within(frame, limits.decode) else {
        return false;
    };
    let last = matches!(packet, PacketV5::Disconnect(_));
    hub.handle(registration, packet).await && !last
}
