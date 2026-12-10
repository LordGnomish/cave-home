//! MQTT-over-WebSocket transport (§6). A binary WebSocket message may
//! carry several whole MQTT packets or a partial one, so inbound bytes
//! are buffered and drained packet-by-packet.

use super::{ConnMsg, Hub, Registration, v311};
use crate::runtime::frame::drain_packets;
use crate::v5::codec::encode_v5;
use crate::v5::packet::PacketV5;
use futures_util::{SinkExt, Stream, StreamExt};
use std::sync::Arc;
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{Error, Message};

pub(super) async fn serve_ws(hub: Arc<Hub>, sock: TcpStream) {
    let Ok(ws) = tokio_tungstenite::accept_async(sock).await else {
        return;
    };
    let (mut sink, mut stream) = ws.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<ConnMsg>();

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
                        if sink.send(Message::Binary(buf.to_vec())).await.is_err() {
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

    // As on a byte stream: the connection is read until the client ends it
    // or its writer ends.
    let mut registration = None;
    let writer_ended = tokio::select! {
        () = read_ws(&hub, &mut stream, &tx, &mut registration) => false,
        _ = &mut writer => true,
    };
    hub.finish(registration, &tx, writer, writer_ended).await;
}

/// The reading side of a WebSocket connection: bring the client's packets to
/// the broker until the client ends the connection or the broker does.
/// `registration` is set as soon as the broker has accepted the CONNECT.
async fn read_ws<S>(
    hub: &Hub,
    stream: &mut S,
    tx: &mpsc::UnboundedSender<ConnMsg>,
    registration: &mut Option<Registration>,
) where
    S: Stream<Item = Result<Message, Error>> + Unpin,
{
    let mut buf: Vec<u8> = Vec::new();
    let mut text = false;
    loop {
        // Before CONNECT, the first whole frame decides the protocol
        // version: MQTT 3.1.1 has its own path.
        if registration.is_none()
            && v311::serve_ws(hub, &mut buf, stream, tx, text, registration).await
        {
            return;
        }
        let Ok(packets) = drain_packets(&mut buf) else {
            return;
        };
        for pkt in packets {
            match registration {
                None => {
                    let PacketV5::Connect(connect) = pkt else {
                        return;
                    };
                    let Some(admitted) = hub.connect(connect, tx).await else {
                        return;
                    };
                    *registration = Some(admitted);
                }
                Some(registration) => {
                    let last = matches!(pkt, PacketV5::Disconnect(_));
                    if !hub.handle(registration, pkt).await || last {
                        return;
                    }
                }
            }
        }

        match stream.next().await {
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
