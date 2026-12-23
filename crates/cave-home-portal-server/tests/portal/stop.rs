// SPDX-License-Identifier: Apache-2.0
//! The end: nothing of the Portal runs any more, and its port is free.

use crate::client::Client;
use crate::support::{Does, Hub, Scratch, TestResult, settings, within};
use cave_home_automation::SupportsResponse;
use cave_home_automation::service::service_handler;
use cave_home_hub::{Home, HomeConfig};
use cave_home_portal_server::PreparedPortal;
use serde_json::json;
use std::net::UdpSocket;
use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::{Notify, oneshot};
use tokio::task::yield_now;

#[tokio::test]
async fn a_stop_closes_every_connection_and_frees_the_port() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let address = hub.address;
    let mut silent = hub.client().await?;
    let mut idle = hub.client().await?;
    idle.send("GET /attic HTTP/1.1\r\nHost: hub\r\n\r\n")
        .await?;
    assert_eq!(idle.answer().await?.status, 404);

    hub.stop().await?;
    TcpListener::bind(address).await?;
    assert_eq!(silent.rest().await?, "");
    assert_eq!(idle.rest().await?, "");
    Ok(())
}

/// Somebody presses a button, and then the hub stops. The device still does it,
/// and the browser hears that.
#[tokio::test]
async fn an_answer_that_comes_during_the_stop_is_heard() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (asked, may_answer) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let device = (asked.clone(), may_answer.clone());
    let handler = service_handler(move |_| {
        let (asked, may_answer) = device.clone();
        async move {
            asked.notify_one();
            may_answer.notified().await;
            Ok(None)
        }
    });
    let services = hub.home.services();
    services.register("scene", "turn_on", handler, None, SupportsResponse::None);
    let scene = hub.add("scene", "Evening", Some(("unknown", json!({}))))?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/").await?.token()?;
    let origin = format!("http://{}", hub.address);
    let fields = [("entity", &*scene), ("action", "run"), ("token", &*token)];
    let mut client = hub.client().await?;
    client
        .send(browser.form("/action", &origin, &fields))
        .await?;
    within(asked.notified()).await?;

    let address = hub.address;
    let answer = async {
        // Nobody gets in any more, so the stop has begun.
        while Client::connect(address).await.is_ok() {
            yield_now().await;
        }
        may_answer.notify_one();
        client.answer().await
    };
    let (stopped, answer) = tokio::join!(hub.stop(), answer);
    stopped?;
    assert_eq!(answer?.leads_to(), Some("/"));
    Ok(())
}

#[tokio::test]
async fn the_portal_runs_until_its_caller_says_so() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (address, home) = (hub.address, hub.home.clone());
    let mut client = hub.client().await?;
    let (say, said) = oneshot::channel::<()>();
    let running = tokio::spawn(hub.portal.run_until(async {
        let _ = said.await;
    }));
    client
        .send("GET /attic HTTP/1.1\r\nHost: hub\r\n\r\n")
        .await?;
    assert_eq!(client.answer().await?.status, 404);
    assert!(!running.is_finished());

    say.send(()).map_err(|()| "the Portal has ended")?;
    within(running).await???;
    TcpListener::bind(address).await?;
    within(home.stop()).await??;
    Ok(())
}

/// Whoever starts a Portal and forgets it leaves nothing behind.
#[tokio::test]
async fn a_portal_that_is_only_dropped_ends_as_well() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut client = hub.client().await?;
    client
        .send("GET /attic HTTP/1.1\r\nHost: hub\r\n\r\n")
        .await?;
    assert_eq!(client.answer().await?.status, 404);
    let (address, home) = (hub.address, hub.home.clone());
    drop(hub);
    // The port is closed before the last connection is.
    assert_eq!(client.rest().await?, "");
    TcpListener::bind(address).await?;
    within(home.stop()).await??;
    Ok(())
}

/// Requests that are being answered have a few seconds. Then the stop goes on
/// without them.
#[tokio::test]
async fn a_device_that_does_not_answer_holds_up_no_stop() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (lamp, mut asked) = hub.add_switched("light", "Lamp", "off", Does::NotAnswer)?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/").await?.token()?;
    let pressed = tokio::spawn(async move {
        let fields = [
            ("entity", &*lamp),
            ("action", "turn_on"),
            ("token", &*token),
        ];
        let answer = browser.post("/action", &fields).await;
        answer.map_err(|error| error.to_string())
    });
    within(asked.recv()).await?.ok_or("nobody was asked")?;
    let address = hub.address;
    let begun = Instant::now();
    hub.stop().await?;
    let took = begun.elapsed();
    assert!(took >= Duration::from_secs(5), "{took:?}");
    TcpListener::bind(address).await?;
    let answer = within(pressed).await??;
    assert!(answer.is_err(), "the stop has waited for it: {answer:?}");
    Ok(())
}

#[tokio::test]
async fn a_listening_socket_that_cannot_be_used_ends_it_with_a_sentence() -> TestResult {
    // No socket that connections arrive at: accept(2) says so as soon as
    // there is something to be read.
    let socket = UdpSocket::bind("127.0.0.1:0")?;
    socket.set_nonblocking(true)?;
    let address = socket.local_addr()?;
    let listener = std::net::TcpListener::from(OwnedFd::from(socket));
    let listener = TcpListener::from_std(listener)?;

    let folder = Scratch::new()?;
    let prepared = PreparedPortal::prepare(settings(folder.path()).0)?;
    let home = Home::start(HomeConfig {
        data_dir: folder.path().to_owned(),
    })?;
    let portal = prepared.start(listener, home.clone());
    UdpSocket::bind("127.0.0.1:0")?.send_to(b"hello", address)?;
    let ended = within(portal.run_until(std::future::pending())).await?;
    let error = ended.err().ok_or("it ended without an error")?;
    let says = error.to_string();
    assert!(
        says.starts_with("the page of your home can no longer be opened"),
        "{says}"
    );
    within(home.stop()).await??;
    Ok(())
}
