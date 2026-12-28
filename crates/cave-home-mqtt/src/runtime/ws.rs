//! MQTT-over-WebSocket transport (§6). A binary WebSocket message may
//! carry several whole MQTT packets or a partial one, so inbound bytes
//! are buffered and the packets are taken from the buffer one at a time,
//! as from a byte stream: a packet is decoded and brought to the broker
//! before the next one is looked at. A message full of small packets is
//! never decoded as a whole, and the packets in front of one that is not
//! taken have been served.
//!
//! The buffer holds what has been received, never what a header announces:
//! at most the packet that is still incomplete — which is refused as soon as
//! its fixed header announces more than the maximum packet size — and one
//! WebSocket message. The WebSocket library is given the same number as the
//! limit for a frame and for a message, and checks a frame header against it
//! before the payload arrives.

use super::frame::{announces_more_than, starts_with_connect};
use super::outbox::{Outbox, outbox};
use super::{
    ConnMsg, Deadline, Hub, Limits, Registration, before, in_time, packet_too_large,
    quota_exceeded, refuse_quota_exceeded, v311,
};
use crate::v5::codec::{decode_v5_within, encode_v5};
use crate::v5::packet::PacketV5;
use futures_util::{SinkExt, Stream, StreamExt};
use std::sync::Arc;
use tokio::net::TcpStream;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Error, Message};

/// So much is read from a connection at once, and kept for it as long as it lasts.
const READ_AT_ONCE: usize = 4 * 1024;

pub(super) async fn serve_ws(hub: Arc<Hub>, sock: TcpStream, limits: Limits, deadline: Deadline) {
    let config = WebSocketConfig::default()
        .read_buffer_size(READ_AT_ONCE)
        .max_message_size(Some(limits.packet_size()))
        .max_frame_size(Some(limits.packet_size()));
    // The upgrade is part of the wait for CONNECT.
    let upgrade = tokio_tungstenite::accept_async_with_config(sock, Some(config));
    let upgraded = tokio::select! {
        ws = in_time(deadline, upgrade) => ws,
        () = hub.stopping() => None,
    };
    let Some(Ok(ws)) = upgraded else {
        return;
    };
    let (mut sink, mut stream) = ws.split();
    let (tx, mut rx) = outbox(limits.max_queued_bytes);

    let mut writer = tokio::spawn(async move {
        let mut speaks_v311 = false;
        while let Some(msg) = rx.recv().await {
            match msg {
                ConnMsg::V311 => speaks_v311 = true,
                ConnMsg::Packet(p) if speaks_v311 => {
                    if !v311::write_ws(&mut sink, &p).await {
                        break;
                    }
                }
                ConnMsg::Packet(p) => match encode_v5(&p) {
                    Ok(buf) => {
                        if sink.send(Message::Binary(buf.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                },
                ConnMsg::Close => {
                    let _ = sink.send(Message::Close(None)).await;
                    let _ = sink.close().await;
                    break;
                }
            }
        }
    });

    // As on a byte stream: the connection is read until the client ends it,
    // until its writer ends, until it is to be closed or the server stops.
    let mut registration = None;
    let writer_ended = tokio::select! {
        () = read_ws(&hub, &mut stream, &tx, &mut registration, limits, deadline) => false,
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

/// Bring the whole packets at the front of `buf` to the broker and remove
/// them from `buf`; what is left is the beginning of a packet, or nothing.
///
/// The packets are taken one at a time (`[MQTT-6.0.0-2]`: a message holds
/// any number of them): each is decoded and served before the next one is
/// looked at, so what is decoded at any moment is one packet, however many
/// the buffer holds. What has been served is removed from the buffer once,
/// at the end, not packet by packet.
///
/// Returns `false` when the connection ends with one of the packets: a
/// DISCONNECT, a packet the decoder refuses — one above a limit is answered
/// with DISCONNECT 0x97 first, a malformed one with nothing — or any packet
/// once the connection is not the registered one any more. The packets in
/// front of it have been served by then.
///
/// Every packet that has been served moves `due`, the end of the client's
/// Keep Alive period (5.0 `[MQTT-3.1.2-22]`).
async fn serve_packets(
    hub: &Hub,
    registration: &Registration,
    buf: &mut Vec<u8>,
    tx: &Outbox,
    limits: Limits,
    due: &mut Deadline,
) -> bool {
    let mut served = 0;
    loop {
        match decode_v5_within(&buf[served..], limits.decode) {
            Ok((packet, used)) => {
                served += used;
                let last = matches!(packet, PacketV5::Disconnect(_));
                if !hub.handle(registration, packet).await || last {
                    return false;
                }
                *due = registration.keep_alive.after(Instant::now());
            }
            // The rest has to wait for more bytes.
            Err(crate::v5::Error::Underflow { .. }) => break,
            Err(error) => {
                if error.exceeds_a_limit() {
                    quota_exceeded(tx);
                }
                return false;
            }
        }
    }
    buf.drain(..served);
    true
}

/// The reading side of a WebSocket connection: bring the client's packets to
/// the broker until the client ends the connection or the broker does.
/// `registration` is set as soon as the broker has accepted the CONNECT.
///
/// The CONNECT has to be complete by `deadline`; the connection is closed
/// without a packet otherwise. After it the Keep Alive of the CONNECT is
/// kept as on a byte stream (5.0 `[MQTT-3.1.2-22]`): the next control packet
/// has to be complete one and a half times the Keep Alive after the one
/// before it has been brought to the broker. A message that completes no
/// control packet — a part of one, a Ping, a message without content — does
/// not restart that period.
async fn read_ws<S>(
    hub: &Hub,
    stream: &mut S,
    tx: &Outbox,
    registration: &mut Option<Registration>,
    limits: Limits,
    deadline: Deadline,
) where
    S: Stream<Item = Result<Message, Error>> + Unpin,
{
    let mut buf: Vec<u8> = Vec::new();
    let mut text = false;
    // The end of the Keep Alive period: there is one from the moment the
    // CONNECT has been accepted, and every packet that has been served
    // moves it.
    let mut due = Deadline::NEVER;
    loop {
        // Before CONNECT, the first whole frame decides the protocol
        // version: MQTT 3.1.1 has its own path.
        if registration.is_none()
            && v311::serve_ws(hub, &mut buf, stream, tx, text, registration, limits).await
        {
            return;
        }
        if registration.is_none() && !buf.is_empty() {
            // Nothing but a CONNECT is decoded before the broker has
            // accepted one, and what follows it in the buffer waits.
            if !starts_with_connect(&buf) {
                return;
            }
            match decode_v5_within(&buf, limits.decode) {
                Ok((PacketV5::Connect(connect), used)) => {
                    buf.drain(..used);
                    let Some(admitted) = hub.sign_in(connect, tx, limits).await else {
                        return;
                    };
                    due = admitted.keep_alive.after(Instant::now());
                    *registration = Some(admitted);
                }
                Err(crate::v5::Error::Underflow { .. }) => {} // wait for more bytes
                // More properties than the listener takes in one block.
                // The decoder gets to them after protocol name and
                // version: this is a 5.0 CONNECT, refused with CONNACK
                // 0x97.
                Err(error) if error.exceeds_a_limit() => {
                    refuse_quota_exceeded(tx);
                    return;
                }
                Ok(_) | Err(_) => return,
            }
        }
        if let Some(registration) = registration.as_ref() {
            if !serve_packets(hub, registration, &mut buf, tx, limits, &mut due).await {
                return;
            }
        }
        // What is left in the buffer is the beginning of one packet. If its
        // fixed header announces more than the maximum packet size, the
        // rest is not waited for: closed without a reply before CONNECT,
        // after DISCONNECT with Reason Code 0x95 for a client (§3.2.2.3.6).
        if announces_more_than(&buf, limits.packet_size()) {
            if registration.is_some() {
                packet_too_large(tx);
            }
            return;
        }

        // As long as no CONNECT has been read in full, the wait for the
        // next message is part of the wait for CONNECT. After that it is
        // part of the wait for the client's next control packet.
        let message = match registration.as_ref() {
            None => {
                let Some(message) = in_time(deadline, stream.next()).await else {
                    return;
                };
                message
            }
            Some(registration) => {
                let Some(message) = before(due, stream.next()).await else {
                    hub.keep_alive_timeout(registration);
                    return;
                };
                message
            }
        };
        match message {
            Some(Ok(Message::Binary(b))) => buf.extend_from_slice(&b),
            Some(Ok(Message::Text(t))) => {
                text = true;
                buf.extend_from_slice(t.as_bytes());
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
            Some(Ok(Message::Close(_)) | Err(_)) | None => return,
        }
    }
}
