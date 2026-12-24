// SPDX-License-Identifier: Apache-2.0
//! Two who talk over UDP on this computer, with a network between them that
//! loses, repeats and holds back messages (Matter core specification, 4.10 to
//! 4.12).

use crate::{TestError, TestResult};
use cave_home_matter::error::MatterError;
use cave_home_matter::im::{AttributePath, opcode};
use cave_home_matter::link::{Exchange, Link, NewSession, Session};
use cave_home_matter::session::{SessionKeys, Timing};
use cave_home_matter::tlv::Value;
use parking_lot::Mutex;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;

const SOON: Duration = Duration::from_secs(5);
const LOCAL: &str = "127.0.0.1:0";
const PROTOCOL: u16 = 1;

/// What happens to a message on its way, by its number and its bytes.
type Rule = Box<dyn FnMut(usize, &[u8]) -> Fate + Send>;

enum Fate {
    Arrives,
    IsLost,
    ArrivesTwice,
}

/// A place both sides send to, which passes on what `rule` lets through.
struct Network {
    address: SocketAddr,
    passed: Arc<Mutex<usize>>,
    running: JoinHandle<()>,
}

impl Network {
    async fn between(hub: SocketAddr, device: SocketAddr, mut rule: Rule) -> TestResult<Self> {
        let socket = UdpSocket::bind(LOCAL).await?;
        let address = socket.local_addr()?;
        let passed = Arc::new(Mutex::new(0));
        let count = passed.clone();
        let running = tokio::spawn(async move {
            let mut bytes = [0; 2048];
            while let Ok((length, from)) = socket.recv_from(&mut bytes).await {
                let to = if from == device { hub } else { device };
                let number = {
                    let mut count = count.lock();
                    *count += 1;
                    *count
                };
                let times = match rule(number, &bytes[..length]) {
                    Fate::Arrives => 1,
                    Fate::IsLost => 0,
                    Fate::ArrivesTwice => 2,
                };
                for _ in 0..times {
                    let _ = socket.send_to(&bytes[..length], to).await;
                }
            }
        });
        Ok(Self {
            address,
            passed,
            running,
        })
    }
}

impl Drop for Network {
    fn drop(&mut self) {
        self.running.abort();
    }
}

const fn keys() -> SessionKeys {
    SessionKeys {
        i2r_key: [1; 16],
        r2i_key: [2; 16],
        attestation_challenge: [3; 16],
    }
}

const fn quick() -> Timing {
    Timing {
        idle_ms: 50,
        active_ms: 50,
        threshold_ms: 4000,
    }
}

/// A hub and a device that have agreed on a session already, and what comes in
/// at the device.
struct Pair {
    hub: Session,
    device: Session,
    calls: mpsc::Receiver<Exchange>,
    /// What comes in at the hub.
    reports: mpsc::Receiver<Exchange>,
    _network: Network,
    passed: Arc<Mutex<usize>>,
}

async fn pair(rule: Rule) -> TestResult<Pair> {
    pair_with(rule, quick()).await
}

async fn pair_with(rule: Rule, timing: Timing) -> TestResult<Pair> {
    let (hub, reports) = Link::open(LOCAL.parse()?).await?;
    let (device, calls) = Link::open(LOCAL.parse()?).await?;
    let network = Network::between(hub.address()?, device.address()?, rule).await?;
    let (one, other) = (hub.reserve()?, device.reserve()?);
    let new = |peer_session, own_node, peer_node, is_initiator, address| NewSession {
        keys: keys(),
        is_initiator,
        peer_session,
        own_node,
        peer_node,
        address,
        timing,
    };
    let (one_id, other_id) = (one.id(), other.id());
    Ok(Pair {
        hub: one.begin(new(other_id, 1, 2, true, network.address)),
        device: other.begin(new(one_id, 2, 1, false, network.address)),
        calls,
        reports,
        passed: network.passed.clone(),
        _network: network,
    })
}

/// Answer each call with what was asked and `!`, and say how many there were.
fn answers(mut calls: mpsc::Receiver<Exchange>) -> JoinHandle<Result<usize, MatterError>> {
    tokio::spawn(async move {
        let mut count = 0;
        while let Some(mut call) = calls.recv().await {
            let mut question = call.receive(SOON).await?;
            if question.body == b"end" {
                break;
            }
            count += 1;
            question.body.push(b'!');
            call.send(PROTOCOL, 2, question.body).await?;
        }
        Ok(count)
    })
}

async fn ask(session: &Session, question: &str) -> Result<Vec<u8>, MatterError> {
    let mut exchange = session.exchange()?;
    exchange.send(PROTOCOL, 1, question.into()).await?;
    Ok(exchange.receive(SOON).await?.body)
}

#[tokio::test]
async fn a_question_has_an_answer() -> TestResult {
    let pair = pair(Box::new(|_, _| Fate::Arrives)).await?;
    let device = answers(pair.calls);
    for number in 0..20 {
        let question = number.to_string();
        assert_eq!(
            ask(&pair.hub, &question).await?,
            format!("{question}!").as_bytes()
        );
    }
    let last = pair.hub.exchange()?;
    last.send(PROTOCOL, 1, b"end".to_vec()).await?;
    assert_eq!(device.await??, 20);
    Ok(())
}

/// Many messages are lost, whoever has sent them. Which ones follows no rhythm,
/// or both sides could send in time with it.
#[tokio::test]
async fn what_is_lost_is_sent_again_and_arrives_once() -> TestResult {
    let pair = pair(Box::new(|number, _| {
        if [1, 2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31].contains(&number) {
            Fate::IsLost
        } else {
            Fate::Arrives
        }
    }))
    .await?;
    let device = answers(pair.calls);
    for number in 0..5 {
        let question = number.to_string();
        assert_eq!(
            ask(&pair.hub, &question).await?,
            format!("{question}!").as_bytes()
        );
    }
    let last = pair.hub.exchange()?;
    last.send(PROTOCOL, 1, b"end".to_vec()).await?;
    assert_eq!(device.await??, 5);
    Ok(())
}

#[tokio::test]
async fn what_arrives_twice_counts_once() -> TestResult {
    let pair = pair(Box::new(|_, _| Fate::ArrivesTwice)).await?;
    let device = answers(pair.calls);
    for number in 0..10 {
        let question = number.to_string();
        assert_eq!(
            ask(&pair.hub, &question).await?,
            format!("{question}!").as_bytes()
        );
    }
    let last = pair.hub.exchange()?;
    last.send(PROTOCOL, 1, b"end".to_vec()).await?;
    assert_eq!(device.await??, 10);
    Ok(())
}

/// 4.12.2.1: five times, each time with a longer wait.
#[tokio::test]
async fn nobody_calls_for_ever() -> TestResult {
    let pair = pair(Box::new(|_, _| Fate::IsLost)).await?;
    let begin = Instant::now();
    let answer = ask(&pair.hub, "anybody?").await;
    assert!(matches!(answer, Err(MatterError::Timeout)), "{answer:?}");
    assert_eq!(*pair.passed.lock(), 5);
    // 50 ms and a tenth, twice, then 1.6 times as long each time.
    let least = Duration::from_micros(55_000 + 55_000 + 88_000 + 140_800 + 225_280);
    let took = begin.elapsed();
    assert!(took >= least, "{took:?}");
    Ok(())
}

/// 4.12.5.2.2: whoever has nothing to say says at least that it has heard, soon
/// enough that nothing is sent again to a device of usual speed.
#[tokio::test]
async fn a_message_without_an_answer_is_confirmed() -> TestResult {
    let mut pair = pair(Box::new(|_, _| Fate::Arrives)).await?;
    let hub = pair.hub.clone();
    let sent =
        tokio::spawn(async move { hub.exchange()?.send(PROTOCOL, 1, b"note".to_vec()).await });
    let mut call = timeout(SOON, pair.calls.recv()).await?.ok_or("no call")?;
    assert_eq!(call.receive(SOON).await?.body, b"note");
    timeout(SOON, sent).await???;
    Ok(())
}

/// A device tells what has changed in a conversation it begins itself.
#[tokio::test]
async fn the_device_can_begin_as_well() -> TestResult {
    let mut pair = pair(Box::new(|_, _| Fate::Arrives)).await?;
    let device = pair.device.clone();
    let told = tokio::spawn(async move { ask(&device, "news").await });
    let mut report = timeout(SOON, pair.reports.recv())
        .await?
        .ok_or("no report")?;
    assert_eq!(report.session_id(), Some(pair.hub.id()));
    assert_eq!(report.receive(SOON).await?.body, b"news");
    report.send(PROTOCOL, 1, b"thanks".to_vec()).await?;
    assert_eq!(told.await??, b"thanks");
    Ok(())
}

/// A device that moves keeps its session: whoever has its key is the device.
#[tokio::test]
async fn a_device_with_another_address_is_followed() -> TestResult {
    let mut pair = pair(Box::new(|_, _| Fate::Arrives)).await?;
    let before = pair.hub.address().ok_or("no session")?;
    // The same device, through another way.
    let hub_address = pair.hub.link_address()?;
    pair.device.moves_to(hub_address);
    let device = pair.device.clone();
    let told = tokio::spawn(async move { ask(&device, "news").await });
    let mut report = timeout(SOON, pair.reports.recv())
        .await?
        .ok_or("no report")?;
    report.receive(SOON).await?;
    assert_ne!(pair.hub.address().ok_or("no session")?, before);
    report.send(PROTOCOL, 1, b"thanks".to_vec()).await?;
    told.await??;
    Ok(())
}

#[tokio::test]
async fn a_closed_session_takes_and_gives_nothing() -> TestResult {
    let pair = pair(Box::new(|_, _| Fate::Arrives)).await?;
    let mut waiting = pair.device.exchange()?;
    pair.hub.close().await;
    assert!(pair.hub.exchange().is_err());
    assert!(!pair.hub.is_open());
    // The other side is told, and whoever waits there does not any longer.
    let answer = timeout(SOON, waiting.receive(Duration::from_secs(60))).await?;
    assert!(answer.is_err());
    assert!(!pair.device.is_open());
    Ok(())
}

/// Before there is a session: each side finds the other one by a number that
/// was thought of for this conversation.
#[tokio::test]
async fn two_strangers_can_talk() -> TestResult {
    let (hub, _reports) = Link::open(LOCAL.parse()?).await?;
    let (device, calls) = Link::open(LOCAL.parse()?).await?;
    let device_side = answers(calls);
    for question in ["one", "two"] {
        let mut exchange = hub.call(device.address()?, quick());
        assert_eq!(exchange.session_id(), None);
        exchange.send(PROTOCOL, 1, question.into()).await?;
        let answer = exchange.receive(SOON).await?;
        assert_eq!(answer.body, format!("{question}!").as_bytes());
    }
    let exchange = hub.call(device.address()?, quick());
    exchange.send(PROTOCOL, 1, b"end".to_vec()).await?;
    assert_eq!(device_side.await??, 2);
    Ok(())
}

/// Noise on the network changes nothing.
#[tokio::test]
async fn what_is_no_message_is_not_heard() -> TestResult {
    let pair = pair(Box::new(|_, _| Fate::Arrives)).await?;
    let noise = UdpSocket::bind(LOCAL).await?;
    let hub_address = pair.hub.link_address()?;
    for bytes in [&b""[..], b"noise", &[0; 1280], &[0xFF; 64]] {
        noise.send_to(bytes, hub_address).await?;
    }
    let device = answers(pair.calls);
    assert_eq!(ask(&pair.hub, "still there?").await?, b"still there?!");
    device.abort();
    Ok::<(), TestError>(())
}

/// What has come before is said to have arrived, and nobody sees it again.
#[tokio::test]
async fn a_message_that_comes_again_is_not_read_again() -> TestResult {
    let mut pair = pair(Box::new(|_, _| Fate::ArrivesTwice)).await?;
    let hub = pair.hub.clone();
    let sent = tokio::spawn(async move { hub.exchange()?.send(PROTOCOL, 1, b"on".to_vec()).await });
    let mut call = timeout(SOON, pair.calls.recv()).await?.ok_or("no call")?;
    assert_eq!(call.receive(SOON).await?.body, b"on");
    let again = call.receive(Duration::from_millis(400)).await;
    assert!(matches!(again, Err(MatterError::Timeout)), "{again:?}");
    sent.await??;
    Ok(())
}

/// 4.12.2.1: a device that has just said something is awake, and one that has
/// been silent may sleep. Each has a time of its own.
#[tokio::test]
async fn a_message_is_sent_again_when_the_device_can_hear_it() -> TestResult {
    let is_lost = Arc::new(Mutex::new(false));
    let rule = is_lost.clone();
    let next = move |_: usize, _: &[u8]| {
        if std::mem::take(&mut *rule.lock()) {
            Fate::IsLost
        } else {
            Fate::Arrives
        }
    };
    let slow = 20_000;
    let awake = Timing {
        idle_ms: slow,
        ..quick()
    };
    let pair = pair_with(Box::new(next.clone()), awake).await?;
    let _device = answers(pair.calls);
    ask(&pair.hub, "one").await?;
    *is_lost.lock() = true;
    timeout(SOON, ask(&pair.hub, "two")).await??;

    let asleep = Timing {
        active_ms: slow,
        ..quick()
    };
    let pair = pair_with(Box::new(next), asleep).await?;
    let _device = answers(pair.calls);
    *is_lost.lock() = true;
    timeout(SOON, ask(&pair.hub, "one")).await??;
    Ok(())
}

/// An answer that comes when nobody waits for it any more is no new call.
#[tokio::test]
async fn a_late_answer_is_not_a_question() -> TestResult {
    let mut pair = pair(Box::new(|_, _| Fate::Arrives)).await?;
    let question = pair.hub.exchange()?;
    question.send(PROTOCOL, 1, b"anybody?".to_vec()).await?;
    drop(question);
    let mut call = timeout(SOON, pair.calls.recv()).await?.ok_or("no call")?;
    call.receive(SOON).await?;
    call.send(PROTOCOL, 2, b"yes".to_vec()).await?;
    assert!(pair.reports.try_recv().is_err());
    Ok(())
}

#[tokio::test]
async fn what_does_not_fit_in_a_message_is_not_sent() -> TestResult {
    let pair = pair(Box::new(|_, _| Fate::Arrives)).await?;
    let sent = pair.hub.exchange()?.send(PROTOCOL, 1, vec![0; 1280]).await;
    assert!(
        matches!(sent, Err(MatterError::InvalidMessageLength)),
        "{sent:?}"
    );
    assert_eq!(*pair.passed.lock(), 0);
    Ok(())
}

/// Everybody in the network can begin a conversation, so there is an end to how
/// many are remembered.
#[tokio::test]
async fn there_is_room_for_so_many_strangers() -> TestResult {
    let (hub, _reports) = Link::open(LOCAL.parse()?).await?;
    let (device, _calls) = Link::open(LOCAL.parse()?).await?;
    let mut all = tokio::task::JoinSet::new();
    for _ in 0..40 {
        let exchange = hub.call(device.address()?, quick());
        all.spawn(async move { exchange.send(PROTOCOL, 1, b"hello".to_vec()).await });
    }
    let heard = all.join_all().await;
    assert_eq!(heard.iter().filter(|sent| sent.is_ok()).count(), 32);
    Ok(())
}

/// Whoever reports something can want to hear that it was understood.
#[tokio::test]
async fn an_answer_is_confirmed_if_the_device_wants_that() -> TestResult {
    let mut pair = pair(Box::new(|_, _| Fate::Arrives)).await?;
    let hub = pair.hub.clone();
    let asked = tokio::spawn(async move { hub.read(&[AttributePath::ALL]).await });
    let mut call = timeout(SOON, pair.calls.recv()).await?.ok_or("no call")?;
    let question = call.receive(SOON).await?;
    let report = Value::structure([(1, Some(Value::Array(vec![])))]);
    call.send(question.protocol, opcode::REPORT_DATA, report.to_bytes())
        .await?;
    let answer = call.receive(SOON).await?;
    assert_eq!(answer.opcode, opcode::STATUS_RESPONSE);
    asked.await??;
    Ok(())
}

/// The numbers of the messages mean something else in every protocol.
#[tokio::test]
async fn an_answer_in_another_protocol_is_none() -> TestResult {
    let mut pair = pair(Box::new(|_, _| Fate::Arrives)).await?;
    let hub = pair.hub.clone();
    let asked = tokio::spawn(async move { hub.read(&[AttributePath::ALL]).await });
    let mut call = timeout(SOON, pair.calls.recv()).await?.ok_or("no call")?;
    call.receive(SOON).await?;
    // The hub does not say that it wants more, so this is the last message.
    let report = Value::structure([(4, Some(Value::Bool(true)))]).to_bytes();
    call.send(0x1234, opcode::REPORT_DATA, report).await?;
    assert!(asked.await?.is_err());
    Ok(())
}

/// The device has much to do. What it could not take in it does not confirm, so
/// that it comes again.
#[tokio::test]
async fn a_call_there_is_no_room_for_comes_again() -> TestResult {
    let (hub, _reports) = Link::open(LOCAL.parse()?).await?;
    let (device, _calls) = Link::open(LOCAL.parse()?).await?;
    let (one, other) = (hub.reserve()?, device.reserve()?);
    let (one_id, other_id) = (one.id(), other.id());
    let new = |peer_session, own_node, peer_node, is_initiator, address| NewSession {
        keys: keys(),
        is_initiator,
        peer_session,
        own_node,
        peer_node,
        address,
        timing: quick(),
    };
    let (room, mut called) = mpsc::channel(1);
    let hub_side = one.begin(new(other_id, 1, 2, true, device.address()?));
    let _device_side = other.begin_with(new(one_id, 2, 1, false, hub.address()?), room);
    let mut sent = tokio::task::JoinSet::new();
    for name in [b"one", b"two"] {
        let exchange = hub_side.exchange()?;
        sent.spawn(async move { exchange.send(PROTOCOL, 1, name.to_vec()).await });
    }
    tokio::time::sleep(Duration::from_millis(80)).await;
    let mut heard = Vec::new();
    for _ in 0..2 {
        let mut call = timeout(SOON, called.recv()).await?.ok_or("no call")?;
        heard.push(call.receive(SOON).await?.body);
    }
    heard.sort_unstable();
    assert_eq!(heard, [b"one", b"two"]);
    assert!(sent.join_all().await.iter().all(Result::is_ok));
    Ok(())
}

/// A device can ask for an hour before a message is sent again. Whoever wants
/// something of it does not wait for that.
#[tokio::test(start_paused = true)]
async fn a_question_has_an_end_also_for_a_device_that_sleeps() -> TestResult {
    let slow = Timing {
        idle_ms: 3_600_000,
        active_ms: 3_600_000,
        threshold_ms: 4000,
    };
    let pair = pair_with(Box::new(|_, _| Fate::IsLost), slow).await?;
    let begin = tokio::time::Instant::now();
    let asked = pair.hub.read(&[AttributePath::ALL]).await;
    assert!(matches!(asked, Err(MatterError::Timeout)), "{asked:?}");
    assert!(begin.elapsed() <= Duration::from_secs(31));
    Ok(())
}
