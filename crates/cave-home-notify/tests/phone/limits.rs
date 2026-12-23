// SPDX-License-Identifier: Apache-2.0
//! No device takes the server away from the others.

use crate::support::{HOUSEHOLD, Hub, TestError, TestResult, good, refused, wide, within};
use cave_home_notify::Limits;
use serde_json::json;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};

/// Everything the hub says until it hangs up.
async fn rest(stream: &mut TcpStream) -> Result<String, TestError> {
    let mut said = Vec::new();
    match within(stream.read_to_end(&mut said)).await? {
        Ok(_) => {}
        // It hung up with something of ours unread.
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
        Err(error) => return Err(error.into()),
    }
    Ok(String::from_utf8_lossy(&said).into_owned())
}

#[tokio::test]
async fn a_message_has_a_size() -> TestResult {
    let hub = Hub::new().await?;
    let longest = "x".repeat(4096);
    let sent = hub.say("anna", "anna", &longest).await?;
    assert_eq!(sent["message"], longest);
    let request = hub.post("anna", "/anna")?.body("x".repeat(4097));
    assert_eq!(refused(request).await?, (400, 40014));
    let long = format!(
        "{{\"topic\":\"anna\",\"message\":\"{}\"}}",
        "x".repeat(20_000)
    );
    let request = hub.post("anna", "/")?.body(long);
    assert_eq!(refused(request).await?, (413, 41303));
    let request = hub.get(
        "anna",
        &format!("/anna/publish?message={}", "x".repeat(4097)),
    )?;
    assert_eq!(refused(request).await?, (400, 40014));
    // Headers as well.
    let mut stream = TcpStream::connect(hub.address).await?;
    let request = format!(
        "GET /v1/health HTTP/1.1\r\nHost: a\r\nX-A: {}\r\n\r\n",
        "x".repeat(100_000)
    );
    let _ = stream.write_all(request.as_bytes()).await;
    assert!(rest(&mut stream).await?.starts_with("HTTP/1.1 431"));
    Ok(())
}

#[tokio::test]
async fn requests_have_a_pace_for_each_account() -> TestResult {
    let limits = Limits {
        requests: 3,
        ..Limits::default()
    };
    let hub = Hub::with(HOUSEHOLD, limits).await?;
    for _ in 0..3 {
        hub.say("anna", "anna", "a").await?;
    }
    let answer = hub.post("anna", "/anna")?.body("a").send().await?;
    assert_eq!(answer.status(), 429);
    let wait: u64 = answer.headers()["retry-after"].to_str()?.parse()?;
    assert!((1..=5).contains(&wait), "{wait}");
    assert_eq!(
        refused(hub.get("anna", "/anna/json?poll=1")?).await?,
        (429, 42901)
    );
    // Ben has not done anything yet, and the health of the hub is free.
    hub.say("ben", "ben", "b").await?;
    for _ in 0..10 {
        good(hub.http.get(hub.url("/v1/health"))).await?;
    }
    Ok(())
}

#[tokio::test]
async fn an_address_has_so_many_connections() -> TestResult {
    let limits = Limits {
        connections_of_one: 3,
        ..wide()
    };
    let hub = Hub::with(HOUSEHOLD, limits).await?;
    let mut held = Vec::new();
    for _ in 0..3 {
        let mut stream = TcpStream::connect(hub.address).await?;
        stream
            .write_all(b"GET /v1/health HTTP/1.1\r\nHost: a\r\n\r\n")
            .await?;
        let mut one = [0; 1];
        within(stream.read_exact(&mut one)).await??;
        held.push(stream);
    }
    let mut stream = TcpStream::connect(hub.address).await?;
    assert_eq!(rest(&mut stream).await?, "");
    // Another device is let in, from another address of this computer.
    let socket = TcpSocket::new_v4()?;
    socket.bind("127.0.0.2:0".parse()?)?;
    let mut other = within(socket.connect(hub.address)).await??;
    other
        .write_all(b"GET /v1/health HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n")
        .await?;
    assert!(rest(&mut other).await?.starts_with("HTTP/1.1 200"));
    // And there is room again when one has gone.
    assert!(held.pop().is_some() && held.len() == 2);
    within(async {
        while hub.http.get(hub.url("/v1/health")).send().await.is_err() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn an_account_listens_so_many_times() -> TestResult {
    let limits = Limits {
        streams_of_one: 2,
        ..wide()
    };
    let hub = Hub::with(HOUSEHOLD, limits).await?;
    let first = hub.stream("anna", "/anna/json").await?;
    let _second = hub.stream("anna", "/anna/raw").await?;
    assert_eq!(refused(hub.get("anna", "/anna/json")?).await?, (429, 42903));
    let _other = hub.stream("ben", "/ben/json").await?;
    drop(first);
    within(async {
        while hub.stream("anna", "/anna/json").await.is_err() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    Ok(())
}

/// Whoever says nothing, or half of something, is not waited for.
#[tokio::test]
async fn a_connection_that_says_nothing_ends() -> TestResult {
    let limits = Limits {
        patience: Duration::from_millis(200),
        ..wide()
    };
    let hub = Hub::with(HOUSEHOLD, limits).await?;
    let token = hub.token("anna")?;
    for said in [
        String::new(),
        "GET /v1/hea".to_owned(),
        format!(
            "POST /anna HTTP/1.1\r\nHost: a\r\nAuthorization: Bearer {token}\r\nContent-Length: 5\r\n\r\nab"
        ),
        // One request, and then nothing.
        "GET /v1/health HTTP/1.1\r\nHost: a\r\n\r\n".to_owned(),
    ] {
        let mut stream = TcpStream::connect(hub.address).await?;
        stream.write_all(said.as_bytes()).await?;
        rest(&mut stream).await?;
    }
    assert_eq!(hub.poll("anna", "/anna/json?poll=1").await?.len(), 0);
    // A stream is not quiet in that sense: the phone has said all it has to.
    let mut phone = hub.stream("anna", "/anna/json").await?;
    tokio::time::sleep(Duration::from_millis(600)).await;
    hub.say("anna", "anna", "a").await?;
    assert_eq!(phone.message().await?["message"], "a");
    Ok(())
}

/// Whoever does not read is not written to for ever, and holds nobody up.
#[tokio::test]
async fn a_phone_that_does_not_read_ends() -> TestResult {
    let limits = Limits {
        patience: Duration::from_secs(1),
        ..wide()
    };
    let hub = Hub::with(HOUSEHOLD, limits).await?;
    let socket = TcpSocket::new_v4()?;
    socket.set_recv_buffer_size(4096)?;
    let mut deaf = within(socket.connect(hub.address)).await??;
    let request = format!(
        "GET /anna/json HTTP/1.1\r\nHost: a\r\nAuthorization: Bearer {}\r\n\r\n",
        hub.token("anna")?
    );
    deaf.write_all(request.as_bytes()).await?;
    let mut other = hub.stream("anna", "/anna/json").await?;
    assert_eq!(hub.notifications.connections(), 2);
    let button = json!({ "action": "http", "label": "a", "url": "https://example.org",
                         "body": "x".repeat(14_000) });
    let message = json!({ "topic": "anna", "actions": [button] }).to_string();
    // As many as fit between the two, and then until the hub has had enough.
    within(async {
        while hub.notifications.connections() != 1 {
            let send = || async { good(hub.post("anna", "/")?.body(message.clone())).await };
            tokio::try_join!(
                send(),
                send(),
                send(),
                send(),
                send(),
                send(),
                send(),
                send()
            )?;
            for _ in 0..8 {
                other.message().await?;
            }
        }
        Ok::<_, TestError>(())
    })
    .await??;
    let _ = rest(&mut deaf).await?;
    Ok(())
}
