// SPDX-License-Identifier: Apache-2.0
//! Who has to wait for whom: nobody, but for the moment in which the broker
//! deals with one packet or one call. Compiled only with `--features runtime`.
//!
//! The calls of a client inside the process are futures, and a program may
//! begin one and turn to something else before it is done: a pinned
//! `publish` next to `next` in a `select!`, several of them in a set. How long
//! it does so is its own matter, and the devices of the home do not notice.
//!
//! The other way round nobody has the machine for himself. A program that
//! publishes in a loop and a device that sends a great many packets at once
//! give the others their turn in between.
#![cfg(feature = "runtime")]

use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::hooks::{BrokerHook, PublishDecision, PublishEvent};
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{Accepted, LocalClientError, Server};
use futures_util::{FutureExt, SinkExt, StreamExt};
use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::coop::consume_budget;
use tokio::task::yield_now;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// Upper bound for any single step. Where the clock of a test is paused it is
/// over as soon as nothing can happen any more.
const WAIT: Duration = Duration::from_secs(30);

async fn within<F: Future>(what: &str, step: F) -> Result<F::Output, TestError> {
    timeout(WAIT, step)
        .await
        .map_err(|_| format!("{what}: not within {} seconds", WAIT.as_secs()).into())
}

/// A broker that anyone may use.
fn broker() -> Broker {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    Broker::new(BrokerConfig::default(), auth)
}

fn server() -> Server {
    Server::new(broker())
}

/// A task may do so much in one turn before Tokio has it wait for the next one.
/// Use that up: whatever this task awaits now is not done at once, although
/// nobody else is in its way.
fn use_up_this_turn() {
    while consume_budget().now_or_never().is_some() {}
}

// ---- calls that are begun ---------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn a_publish_that_is_begun_and_left_holds_up_nobody() -> TestResult {
    let server = server();
    let mut hub = server.local_client("hub").await?;
    hub.subscribe("t").await?;
    let publisher = hub.publisher();

    let mut sending = pin!(publisher.publish("t", "first", QoS::AtMostOnce));
    use_up_this_turn();
    // Begun, and not done. The program turns to something else.
    assert!(sending.as_mut().now_or_never().is_none());
    yield_now().await;
    let other = within("another client", server.local_client("other")).await??;
    let commands = other.publisher();
    commands.publish("t", "second", QoS::AtMostOnce).await?;

    // It is done when the program comes back to it.
    assert!(sending.await.is_ok());
    for payload in ["second", "first"] {
        let message = within("a message", hub.next()).await?;
        assert_eq!(message.ok_or("no message")?.payload, payload);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_subscribe_that_is_begun_and_left_holds_up_nobody() -> TestResult {
    let server = server();
    let hub = server.local_client("hub").await?;
    let other = server.local_client("other").await?;
    let publisher = other.publisher();

    let mut subscribing = pin!(hub.subscribe("t"));
    use_up_this_turn();
    assert!(subscribing.as_mut().now_or_never().is_none());
    yield_now().await;
    // Nobody is subscribed yet, and nobody has to wait for it.
    for accepted in [Accepted::NoSubscribers, Accepted::ForSubscribers] {
        let sending = publisher.publish("t", "x", QoS::AtMostOnce);
        let answer = within("another client", sending).await?;
        assert_eq!(answer, Ok(accepted));
        // Done when the program comes back to it.
        if accepted == Accepted::NoSubscribers {
            subscribing.as_mut().await?;
        }
    }
    Ok(())
}

/// "If the future is dropped before it is done, the server is stopped all the
/// same": from the moment at which it is polled for the first time.
#[tokio::test(start_paused = true)]
async fn a_stop_that_is_begun_has_stopped_the_server() -> TestResult {
    let server = server();
    let mut hub = server.local_client("hub").await?;
    {
        let stopping = pin!(server.stop());
        use_up_this_turn();
        // Whether or not it is done at once.
        let _ = stopping.now_or_never();
    }
    yield_now().await;
    let another = server.local_client("other").await;
    assert_eq!(another.err(), Some(LocalClientError::Closed));
    assert_eq!(within("the end of the client", hub.next()).await?, None);
    Ok(())
}

// ---- a hook with a mistake ------------------------------------------------------------------

/// It takes every message for one that has a payload.
struct Careless;

impl BrokerHook for Careless {
    fn on_publish(&self, event: &PublishEvent<'_>) -> PublishDecision {
        match event.payload[0] {
            b'!' => PublishDecision::Reject,
            _ => PublishDecision::Accept,
        }
    }
}

/// A hook is called while the broker is at work. When it panics, what it was
/// asked about is not done, and that is all.
#[tokio::test]
async fn a_hook_that_panics_holds_up_nobody() -> TestResult {
    let server = Server::new(broker().with_hook(Arc::new(Careless)));
    let hub = server.local_client("hub").await?;
    let publisher = hub.publisher();
    let sending = tokio::spawn({
        let publisher = publisher.clone();
        async move { publisher.publish("t", "", QoS::AtMostOnce).await }
    });
    let sent = within("a message without a payload", sending).await?;
    assert!(sent.is_err_and(|error| error.is_panic()));

    let mut other = within("another client", server.local_client("other")).await??;
    within("a subscription", other.subscribe("t")).await??;
    for (payload, answer) in [
        ("x", Ok(Accepted::ForSubscribers)),
        ("!", Err(LocalClientError::Rejected)),
    ] {
        let sending = publisher.publish("t", payload, QoS::AtMostOnce);
        assert_eq!(within("a message", sending).await?, answer);
    }
    let message = within("the message", other.next()).await?;
    assert_eq!(message.ok_or("no message")?.payload, "x");
    // It leaves, and its name is free.
    drop(other);
    within("the client again", server.local_client("other")).await??;
    within("the stop", server.stop()).await?;
    Ok(())
}

/// A device whose packet the hook panics on. The hook is another piece of the
/// program, and its mistake is not the device's: that message is refused, and the
/// device is served as before.
#[tokio::test]
async fn a_hook_that_panics_on_a_packet_of_a_device_costs_it_nothing_else() -> TestResult {
    let server = Arc::new(Server::new(broker().with_hook(Arc::new(Careless))));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let accepting = server.clone();
    tokio::spawn(async move { accepting.serve_tcp(listener).await });
    let mut hub = server.local_client("hub").await?;
    hub.subscribe("t").await?;

    let mut device = TcpStream::connect(address).await?;
    // CONNECT of "a" with Clean Start 1 (5.0 §3.1), and a Will on "t".
    let connect = b"\x10\x15\x00\x04MQTT\x05\x06\x00\x00\x00\x00\x01a\x00\x00\x01t\x00\x01w";
    device.write_all(connect).await?;
    let mut connack = [0; 2];
    within("the CONNACK", device.read_exact(&mut connack)).await??;
    let mut rest = vec![0; usize::from(connack[1])];
    within("the CONNACK", device.read_exact(&mut rest)).await??;
    assert_eq!((connack[0], rest[1]), (0x20, 0x00));

    // An empty message at QoS 1 and 2: PUBACK and PUBREC with 0x83,
    // Implementation specific error (§3.4.2.1, §3.5.2.1).
    for (first, answer) in [(0x32, 0x40), (0x34, 0x50)] {
        let publish = [first, 0x06, 0x00, 0x01, b't', 0x00, 0x07, 0x00];
        device.write_all(&publish).await?;
        let mut ack = [0; 6];
        within("the answer", device.read_exact(&mut ack)).await??;
        assert_eq!(ack, [answer, 0x04, 0x00, 0x07, 0x83, 0x00]);
    }
    // And one the hook has no trouble with.
    device
        .write_all(&[0x30, 0x05, 0x00, 0x01, b't', 0x00, b'x'])
        .await?;
    let message = within("the message", hub.next()).await?;
    assert_eq!(message.ok_or("no message")?.payload, "x");
    // When it goes the broker hears of it.
    drop(device);
    let will = within("the Will", hub.next()).await?;
    assert_eq!(will.ok_or("no Will")?.payload, "w");
    within("the stop", server.stop()).await?;
    Ok(())
}

// ---- turns ------------------------------------------------------------------------------------

/// On the one thread of this test another task runs when the program lets it.
#[tokio::test]
async fn a_program_that_publishes_in_a_loop_lets_others_run() -> TestResult {
    let server = server();
    let hub = server.local_client("hub").await?;
    let publisher = hub.publisher();
    let other = tokio::spawn(async {});
    for _ in 0..10_000 {
        if other.is_finished() {
            return Ok(());
        }
        publisher.publish("t", "x", QoS::AtMostOnce).await?;
    }
    Err("10 000 messages were published before another task ran".into())
}

#[tokio::test]
async fn a_program_that_subscribes_in_a_loop_lets_others_run() -> TestResult {
    let server = server();
    let hub = server.local_client("hub").await?;
    let other = tokio::spawn(async {});
    for _ in 0..10_000 {
        if other.is_finished() {
            return Ok(());
        }
        hub.subscribe("t").await?;
    }
    Err("10 000 subscriptions were made before another task ran".into())
}

/// A WebSocket message holds any number of packets (5.0 and 3.1.1
/// `[MQTT-6.0.0-2]`), and the answer to each waits for the writer of the same
/// connection. 100 000 answers are more than may wait: they are written while
/// the message is worked through.
#[tokio::test]
async fn the_answers_to_a_great_many_packets_are_written_in_between() -> TestResult {
    const PACKETS: usize = 100_000;
    // CONNECT with Clean Start or Clean Session and the client identifier "c";
    // the CONNACK that accepts begins with 0x20.
    let v5 = b"\x10\x0e\x00\x04MQTT\x05\x02\x00\x00\x00\x00\x01c";
    let v311 = b"\x10\x0d\x00\x04MQTT\x04\x02\x00\x00\x00\x01c";
    for connect in [&v5[..], &v311[..]] {
        let server = server();
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        tokio::spawn(async move { server.serve_ws(listener).await });
        let stream = TcpStream::connect(address).await?;
        let url = format!("ws://{address}/mqtt");
        let (mut device, _) = tokio_tungstenite::client_async(url, stream).await?;
        device
            .send(Message::Binary(connect.to_vec().into()))
            .await?;
        let connack = within("the CONNACK", device.next()).await?;
        let connack = connack.ok_or("closed instead of a CONNACK")??;
        assert_eq!(connack.into_data().first(), Some(&0x20));

        let pingreq = [0xc0, 0x00].repeat(PACKETS);
        device.send(Message::Binary(pingreq.into())).await?;
        let mut answers = 0;
        while answers < 2 * PACKETS {
            let answer = within("the next answer", device.next()).await?;
            let answer = answer.ok_or("closed instead of an answer")??;
            assert!(matches!(answer, Message::Binary(_)), "{answer:?}");
            answers += answer.into_data().len();
        }
        assert_eq!(answers, 2 * PACKETS);
    }
    Ok(())
}
