// SPDX-License-Identifier: Apache-2.0
//! The way the app on Android listens.

use crate::support::{HOUSEHOLD, Hub, TestError, TestResult, refused, wide, within};
use cave_home_notify::Limits;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error, Message};
use tokio_tungstenite::{WebSocketStream, client_async};

async fn open(hub: &Hub, name: &str, path: &str) -> Result<WebSocketStream<TcpStream>, TestError> {
    let mut request = format!("ws://{}{path}", hub.address).into_client_request()?;
    let token = format!("Bearer {}", hub.token(name)?);
    request
        .headers_mut()
        .insert("Authorization", token.parse()?);
    let stream = TcpStream::connect(hub.address).await?;
    let (socket, _) = within(client_async(request, stream)).await??;
    Ok(socket)
}

/// The next message, past pings.
async fn next(socket: &mut WebSocketStream<TcpStream>) -> Result<Value, TestError> {
    loop {
        match within(socket.next()).await?.ok_or("the end")?? {
            Message::Text(text) => return Ok(serde_json::from_str(&text)?),
            Message::Close(_) => return Err("closed".into()),
            _ => {}
        }
    }
}

#[tokio::test]
async fn messages_come_over_a_websocket() -> TestResult {
    let hub = Hub::new().await?;
    let before = hub.say("anna", "anna", "before").await?;
    let mut phone = open(&hub, "anna", "/anna/ws?since=all").await?;
    assert_eq!(next(&mut phone).await?["event"], "open");
    assert_eq!(next(&mut phone).await?, before);
    let sent = hub.say("anna", "anna", "now").await?;
    assert_eq!(next(&mut phone).await?, sent);
    // A stop ends it properly.
    hub.stop().await?;
    assert!(matches!(
        within(phone.next()).await?,
        Some(Ok(Message::Close(_))) | None
    ));
    Ok(())
}

#[tokio::test]
async fn a_websocket_can_only_look() -> TestResult {
    let hub = Hub::new().await?;
    hub.say("anna", "anna", "before").await?;
    let mut phone = open(&hub, "anna", "/anna/ws?poll=1").await?;
    assert_eq!(next(&mut phone).await?["message"], "before");
    assert!(matches!(
        within(phone.next()).await?,
        Some(Ok(Message::Close(_)))
    ));
    Ok(())
}

#[tokio::test]
async fn a_websocket_needs_a_sign_in_and_an_upgrade() -> TestResult {
    let hub = Hub::new().await?;
    let refusal = open(&hub, "ben", "/anna/ws").await.err().ok_or("open")?;
    let refusal = refusal.downcast::<Error>()?;
    assert!(matches!(*refusal, Error::Http(answer) if answer.status() == 403));
    assert_eq!(refused(hub.get("anna", "/anna/ws")?).await?, (400, 40016));
    Ok(())
}

/// A phone that has gone without a word is not there for ever, and one that
/// answers is.
#[tokio::test]
async fn a_websocket_that_does_not_answer_ends() -> TestResult {
    let limits = Limits {
        keepalive: Duration::from_secs(1),
        ..wide()
    };
    let hub = Hub::with(HOUSEHOLD, limits).await?;
    let mut there = open(&hub, "anna", "/anna/ws").await?;
    let gone = open(&hub, "anna", "/anna/ws").await?;
    let mut gone = gone.into_inner();
    // The answers to the pings are sent while somebody reads.
    let answering = tokio::spawn(async move {
        let mut pings = 0;
        while let Some(Ok(message)) = there.next().await {
            pings += u32::from(message.is_ping());
            if pings == 3 {
                break;
            }
        }
        let _ = there.flush().await;
        (pings, there)
    });
    // This one reads and answers nothing, until the hub hangs up.
    let mut bytes = [0; 1024];
    within(async {
        loop {
            if tokio::io::AsyncReadExt::read(&mut gone, &mut bytes).await? == 0 {
                return Ok::<_, std::io::Error>(());
            }
        }
    })
    .await??;
    let (pings, mut there) = within(answering).await??;
    assert_eq!(pings, 3);
    hub.say("anna", "anna", "still there?").await?;
    assert_eq!(next(&mut there).await?["message"], "still there?");
    Ok(())
}
