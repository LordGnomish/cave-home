// SPDX-License-Identifier: Apache-2.0
//! Finding a bridge in the home network, and again at another address.

use super::bridge::TestBridge;
use super::house::{House, connect, house, quick};
use super::support::{TestError, TestResult, within};
use crate::home::devices::Pace;
use crate::home::finding::{FindError, FoundBridge, Heard, among, directory, mdns};
use crate::home::{HueStatus, PairedBridge};
use parking_lot::Mutex;
use serde_json::json;
use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};
use tokio::task::JoinHandle;

const LISTEN: Duration = Duration::from_millis(300);

fn name(text: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    for label in text.split('.') {
        bytes.push(u8::try_from(label.len()).unwrap_or(0));
        bytes.extend_from_slice(label.as_bytes());
    }
    bytes.push(0);
    bytes
}

fn record(of: &str, kind: u16, data: &[u8]) -> Vec<u8> {
    let mut bytes = name(of);
    bytes.extend_from_slice(&kind.to_be_bytes());
    // Class IN, with the bit that says that nobody else has it.
    bytes.extend_from_slice(&0x8001_u16.to_be_bytes());
    bytes.extend_from_slice(&120_u32.to_be_bytes());
    bytes.extend_from_slice(&u16::try_from(data.len()).unwrap_or(0).to_be_bytes());
    bytes.extend_from_slice(data);
    bytes
}

/// What a bridge at `address` answers whoever asks for bridges.
pub fn announcement(address: SocketAddr, id: &str, model: &str) -> Vec<u8> {
    let instance = "Hue Bridge - 005301._hue._tcp.local";
    let mut place = vec![0, 0, 0, 0];
    place.extend_from_slice(&address.port().to_be_bytes());
    place.extend(name("bridge.local"));
    let mut about = Vec::new();
    for text in [format!("bridgeid={id}"), format!("modelid={model}")] {
        about.push(u8::try_from(text.len()).unwrap_or(0));
        about.extend_from_slice(text.as_bytes());
    }
    let ip = match address.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        std::net::IpAddr::V6(_) => [0; 4],
    };
    let mut message = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 3];
    message.extend(record("_hue._tcp.local", 12, &name(instance)));
    message.extend(record(instance, 33, &place));
    message.extend(record(instance, 16, &about));
    message.extend(record("bridge.local", 1, &ip));
    message
}

/// Devices in the home network that answer every question with these.
struct Network {
    address: SocketAddr,
    answers: Arc<Mutex<Vec<Vec<u8>>>>,
    running: JoinHandle<()>,
}

impl Network {
    async fn of(answers: Vec<Vec<u8>>) -> Result<Self, TestError> {
        let socket = UdpSocket::bind("127.0.0.1:0").await?;
        let address = socket.local_addr()?;
        let answers = Arc::new(Mutex::new(answers));
        let says = answers.clone();
        let running = tokio::spawn(async move {
            let mut question = [0; 1500];
            while let Ok((length, from)) = socket.recv_from(&mut question).await {
                if question[..length] != mdns::question()[..] {
                    continue;
                }
                let answers = says.lock().clone();
                for answer in answers {
                    let _ = socket.send_to(&answer, from).await;
                }
            }
        });
        Ok(Self {
            address,
            answers,
            running,
        })
    }
}

impl Drop for Network {
    fn drop(&mut self) {
        self.running.abort();
    }
}

fn found(bridge: &TestBridge) -> FoundBridge {
    FoundBridge {
        host: bridge.host(),
        bridge_id: "00005e005301".to_owned(),
        is_too_old: false,
    }
}

#[tokio::test]
async fn a_bridge_in_the_home_network_is_found() -> TestResult {
    let bridge = TestBridge::start(Vec::new()).await?;
    let address: SocketAddr = bridge.host().parse()?;
    let nobody: SocketAddr = "127.0.0.1:9".parse()?;
    let network = Network::of(vec![
        b"nonsense".to_vec(),
        announcement(address, "00005EFFFE005301", "BSB002"),
        // One that does not answer, and a round one, which cannot be used.
        announcement(nobody, "00005EFFFE005302", "BSB002"),
        announcement(nobody, "00005EFFFE005303", "BSB001"),
    ])
    .await?;
    let heard = within(mdns::ask(network.address, LISTEN, |_| false)).await??;
    let round = FoundBridge {
        host: nobody.to_string(),
        bridge_id: "00005e005303".to_owned(),
        is_too_old: true,
    };
    let mut expected = vec![found(&bridge), round];
    expected.sort_by(|one, other| one.host.cmp(&other.host));
    assert_eq!(within(among(heard)).await??, expected);
    // One of them has a cable and is in the Wi-Fi as well: it is one bridge.
    let twice = |port: u16| Heard {
        ip: address.ip(),
        port,
        bridge_id: None,
        model: None,
    };
    let mut three = Vec::new();
    for _ in 0..3 {
        three.push(TestBridge::start(Vec::new()).await?);
    }
    // The other one is between the two addresses, in the order they come in.
    three.sort_by_key(TestBridge::host);
    three[1].behave(|manners| {
        manners.config = Some(json!({"bridgeid": "00005EFFFE005304"}).to_string());
    });
    let mut ports = Vec::new();
    for bridge in &three {
        ports.push(bridge.host().parse::<SocketAddr>()?.port());
    }
    let several = within(among(ports.into_iter().map(twice).collect())).await??;
    let ids: Vec<&str> = several.iter().map(|one| one.bridge_id.as_str()).collect();
    assert_eq!(ids.len(), 2, "{ids:?}");
    // Nobody has been asked for a key.
    assert!(bridge.seen().iter().all(|request| request.method == "GET"));
    assert!(bridge.seen().iter().all(|request| request.key.is_none()));
    Ok(())
}

/// One device tells of many places, and the bridge comes after it.
#[tokio::test]
async fn a_bridge_is_heard_beside_somebody_who_says_a_lot() -> TestResult {
    let mut answers = Vec::new();
    for port in 1000..1200 {
        let place = SocketAddr::from(([192, 0, 2, 1], port));
        answers.push(announcement(place, "00005EFFFE005301", "BSB002"));
    }
    let network = Network::of(answers).await?;
    let heard = within(mdns::ask(network.address, LISTEN, |_| false)).await??;
    assert_eq!(heard.len(), 4);
    Ok(())
}

/// The home looks for a bridge that it knows, and many devices tell of others.
#[tokio::test]
async fn the_bridge_that_is_looked_for_is_heard_beside_all_others() -> TestResult {
    let place = |port: u16| SocketAddr::from(([192, 0, 2, 1], port));
    let socket = UdpSocket::bind("127.0.0.1:0").await?;
    let address = socket.local_addr()?;
    let answering = tokio::spawn(async move {
        let mut question = [0; 1500];
        let (_, from) = socket.recv_from(&mut question).await?;
        for device in 2..42 {
            let device = UdpSocket::bind(SocketAddr::from(([127, 0, 0, device], 0))).await?;
            for port in 1000..1004 {
                let answer = announcement(place(port), "00005EFFFE005302", "BSB002");
                device.send_to(&answer, from).await?;
            }
        }
        // One says several places for it, before it speaks itself.
        for (device, ports) in [(50, 1..5), (51, 5..6)] {
            let device = UdpSocket::bind(SocketAddr::from(([127, 0, 0, device], 0))).await?;
            for port in ports {
                let answer = announcement(place(port), "00005EFFFE005301", "BSB002");
                device.send_to(&answer, from).await?;
            }
        }
        Ok::<_, std::io::Error>(())
    });
    let is_wanted = |heard: &Heard| heard.id().as_deref() == Some("00005e005301");
    let heard = within(mdns::ask(address, LISTEN, is_wanted)).await??;
    answering.await??;
    let ports: Vec<u16> = heard
        .iter()
        .filter(|one| is_wanted(one))
        .map(|one| one.port)
        .collect();
    // What each device says first comes before what others say in addition.
    assert_eq!(ports, [1, 5, 2, 3, 4]);
    Ok(())
}

#[tokio::test]
async fn no_more_than_sixteen_places_are_looked_at() -> TestResult {
    let mut bridges = Vec::new();
    let mut heard = Vec::new();
    for number in 0..18 {
        let bridge = TestBridge::start(Vec::new()).await?;
        let id = format!("00005EFFFE0053{number:02X}");
        bridge.behave(|manners| manners.config = Some(json!({ "bridgeid": id }).to_string()));
        let address: SocketAddr = bridge.host().parse()?;
        heard.push(Heard {
            ip: address.ip(),
            port: address.port(),
            bridge_id: None,
            model: None,
        });
        bridges.push(bridge);
    }
    assert_eq!(within(among(heard)).await??.len(), 16);
    let asked = bridges.iter().filter(|bridge| !bridge.seen().is_empty());
    assert_eq!(asked.count(), 16);
    Ok(())
}

/// It is there and in trouble. That is no other address.
#[tokio::test]
async fn a_bridge_is_not_looked_for_where_it_is() -> TestResult {
    let mut house = House::start(house(1, &["Kitchen"])).await?;
    within(house.devices.stop()).await?;
    let address = house.bridge.host().parse()?;
    let network = Network::of(vec![announcement(address, "00005EFFFE005301", "BSB002")]).await?;
    let pace = Pace {
        network: network.address,
        listen: LISTEN,
        search_gap: Duration::from_millis(100),
        ..quick()
    };
    house
        .bridge
        .behave(|manners| manners.resources = Some("nonsense".to_owned()));
    house.devices = connect(&house.folder, &house.home, pace)?;
    house
        .until("the home knows", || house.status() == HueStatus::Away)
        .await?;
    tokio::time::sleep(LISTEN * 4).await;
    let seen = house.bridge.seen();
    let asked = seen.iter().filter(|one| one.path.ends_with("/bridge"));
    assert_eq!(asked.count(), 0);
    house.stop().await
}

#[tokio::test]
async fn a_network_without_a_bridge_says_so() -> TestResult {
    let network = Network::of(vec![b"nonsense".to_vec()]).await?;
    let heard = within(mdns::ask(network.address, LISTEN, |_| false)).await??;
    let none = within(among(heard)).await?;
    assert!(matches!(none, Err(FindError::NothingFound)), "{none:?}");
    // What is there is a printer.
    let printer = TestBridge::start(Vec::new()).await?;
    printer.behave(|manners| manners.config = Some("{}".to_owned()));
    let answer = announcement(printer.host().parse()?, "00005EFFFE005301", "BSB002");
    network.answers.lock().push(answer);
    let heard = within(mdns::ask(network.address, LISTEN, |_| false)).await??;
    let none = within(among(heard)).await?;
    assert!(matches!(none, Err(FindError::NothingFound)), "{none:?}");
    Ok(())
}

/// Hue itself, for the test over plain HTTP, that answers once with `body`.
async fn hue_says(status: &str, body: String) -> Result<String, TestError> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await?;
        let _ = socket.read(&mut [0; 1500]).await?;
        socket.write_all(head.as_bytes()).await?;
        socket.write_all(body.as_bytes()).await
    });
    Ok(format!("http://{address}/"))
}

#[tokio::test]
async fn hue_knows_the_bridges_of_a_home() -> TestResult {
    let bridge = TestBridge::start(Vec::new()).await?;
    let address: SocketAddr = bridge.host().parse()?;
    let list = json!([
        {"id": "00005efffe005301", "internalipaddress": address.ip(), "port": address.port()},
        {"id": "00005efffe005302", "internalipaddress": "no address/at all", "port": 443},
        {"id": 5},
    ]);
    let client = reqwest::Client::builder().no_proxy().build()?;
    let url = hue_says("200 OK", list.to_string()).await?;
    let heard = within(directory(&client, &url)).await??;
    assert_eq!(within(among(heard)).await??, [found(&bridge)]);

    for (status, body) in [("429 Too Many Requests", ""), ("200 OK", "<html>")] {
        let url = hue_says(status, body.to_owned()).await?;
        let error = within(directory(&client, &url)).await?;
        assert!(
            matches!(error, Err(FindError::HueNotReachable)),
            "{error:?}"
        );
    }
    let url = hue_says("200 OK", "[]".to_owned()).await?;
    let heard = within(directory(&client, &url)).await??;
    assert_eq!(heard, []);
    Ok(())
}

/// The home network has given the bridge another address.
#[tokio::test]
async fn a_bridge_is_found_again_at_its_new_address() -> TestResult {
    let mut house = House::start(house(1, &["Kitchen"])).await?;
    within(house.devices.stop()).await?;
    let network = Network::of(Vec::new()).await?;
    let pace = Pace {
        network: network.address,
        listen: LISTEN,
        search_gap: Duration::from_millis(100),
        ..quick()
    };
    house.devices = connect(&house.folder, &house.home, pace)?;
    house.is("light.lamp_1", "off").await?;

    let before = house.bridge.host();
    house.bridge.moves().await?;
    house
        .until("the home knows", || house.status() == HueStatus::Away)
        .await?;
    // Another bridge says that it is this one.
    let other = TestBridge::start(Vec::new()).await?;
    let id = "00005EFFFE005301";
    let answer = |bridge: &TestBridge| -> Result<Vec<u8>, TestError> {
        Ok(announcement(bridge.host().parse()?, id, "BSB002"))
    };
    network.answers.lock().push(answer(&other)?);
    tokio::time::sleep(LISTEN * 3).await;
    assert_eq!(house.status(), HueStatus::Away);
    assert!(other.seen().is_empty(), "{:?}", other.seen());

    network.answers.lock().push(answer(&house.bridge)?);
    house.is("light.lamp_1", "off").await?;
    house
        .light("turn_on", json!({"entity_id": "light.lamp_1"}))
        .await?;
    house.is("light.lamp_1", "on").await?;
    // The next start knows it as well.
    assert_ne!(house.bridge.host(), before);
    let paired = PairedBridge::load(house.folder.path())?;
    assert_eq!(paired.host(), house.bridge.host());
    house.stop().await
}

#[test]
fn a_person_reads_what_the_matter_is() {
    use crate::home::{Language, StoredError};
    let path = std::path::PathBuf::from("/example/file");
    let reason = || std::io::Error::other("a reason for the log");
    let mut texts = BTreeSet::new();
    for language in Language::ALL {
        let mut sentences = vec![
            FindError::NothingFound.message(language),
            FindError::HueNotReachable.message(language),
        ];
        for error in [
            StoredError::NotPaired,
            StoredError::Unreadable {
                path: path.clone(),
                reason: reason(),
            },
            StoredError::Damaged { path: path.clone() },
            StoredError::Newer { path: path.clone() },
        ] {
            sentences.push(error.message(language));
        }
        for text in sentences {
            assert!(text.matches(['.', '!']).count() >= 2, "{text}");
            for word in ["key", "API", "TLS", "IP", "HTTP", "mDNS", "file", "log"] {
                assert!(!text.contains(word), "`{word}` in: {text}");
            }
            assert!(texts.insert(text), "twice: {text}");
        }
        // One or two words for each state of the bridge.
        let states = [
            HueStatus::Connecting,
            HueStatus::Connected,
            HueStatus::Away,
            HueStatus::PairAgain,
            HueStatus::OtherBridge,
            HueStatus::Stopped,
        ];
        for state in states {
            let label = state.label(language);
            assert!(
                label.chars().count() <= 24 && !label.ends_with('.'),
                "{label}"
            );
            assert!(texts.insert(label), "twice: {label}");
        }
    }
}

/// Another bridge that was paired meanwhile keeps what is known of it.
#[tokio::test]
async fn a_bridge_that_was_paired_meanwhile_stays() -> TestResult {
    let mut house = House::start(house(1, &["Kitchen"])).await?;
    within(house.devices.stop()).await?;
    let network = Network::of(Vec::new()).await?;
    let pace = Pace {
        network: network.address,
        listen: LISTEN,
        search_gap: Duration::from_millis(100),
        ..quick()
    };
    house.devices = connect(&house.folder, &house.home, pace)?;
    house.is("light.lamp_1", "off").await?;
    let other = TestBridge::start(Vec::new()).await?;
    other.behave(|manners| {
        manners.pressed = true;
        manners.config = Some(json!({"bridgeid": "00005EFFFE005304"}).to_string());
    });
    let paired = within(PairedBridge::pair(house.folder.path(), &other.host())).await??;

    house.bridge.goes_away().await;
    house.is("light.lamp_1", "unavailable").await?;
    house.bridge.moves().await?;
    let address = house.bridge.host().parse()?;
    let answer = announcement(address, "00005EFFFE005301", "BSB002");
    network.answers.lock().push(answer);
    house.is("light.lamp_1", "off").await?;
    let all: Result<Vec<_>, _> = PairedBridge::all(house.folder.path()).into_iter().collect();
    let all = all?;
    assert_eq!(all[0].host(), house.bridge.host());
    assert_eq!(all[1], paired);
    house.stop().await
}

/// The search for a bridge has a limit, however many places are named.
#[tokio::test]
async fn a_search_is_over_soon() -> TestResult {
    let mut house = House::start(house(1, &["Kitchen"])).await?;
    within(house.devices.stop()).await?;
    // They take a connection and say nothing.
    let mut silent = Vec::new();
    for _ in 0..20 {
        silent.push(TcpListener::bind("127.0.0.1:0").await?);
    }
    let mut answers = Vec::new();
    for listener in &silent {
        let address = listener.local_addr()?;
        answers.push(announcement(address, "00005EFFFE005301", "BSB002"));
    }
    let network = Network::of(answers.clone()).await?;
    let pace = Pace {
        network: network.address,
        listen: LISTEN,
        search_limit: Duration::from_secs(1),
        ..quick()
    };
    house.devices = connect(&house.folder, &house.home, pace)?;
    house.is("light.lamp_1", "off").await?;
    house.bridge.goes_away().await;
    house.is("light.lamp_1", "unavailable").await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    house.bridge.comes_back().await?;
    let back = Instant::now();
    house.is("light.lamp_1", "off").await?;
    assert!(
        back.elapsed() < Duration::from_secs(4),
        "{:?}",
        back.elapsed()
    );

    // It is found among them when it is one of the first.
    house.bridge.goes_away().await;
    house.is("light.lamp_1", "unavailable").await?;
    within(house.devices.stop()).await?;
    house.bridge.moves().await?;
    let address = house.bridge.host().parse()?;
    answers.insert(3, announcement(address, "00005EFFFE005301", "BSB002"));
    network.answers.lock().clone_from(&answers);
    house.devices = connect(&house.folder, &house.home, pace)?;
    house.is("light.lamp_1", "off").await?;
    house.stop().await
}

#[tokio::test]
async fn an_id_of_a_bridge_has_12_or_16_digits() -> TestResult {
    let bridge = TestBridge::start(Vec::new()).await?;
    let heard = |id: &str| Heard {
        ip: std::net::Ipv4Addr::LOCALHOST.into(),
        port: 443,
        bridge_id: Some(id.to_owned()),
        model: None,
    };
    for (id, read) in [
        ("00005EFFFE005301", Some("00005e005301")),
        ("00005E005301", Some("00005e005301")),
        ("00:00:5E:00:53:01", Some("00005e005301")),
        ("0123456789ABCDEF", Some("0123456789abcdef")),
        ("", None),
        ("00005E00530", None),
        ("00005E00530x", None),
        ("0:0005E:00530:1:0", None),
        ("00005e005301\nanother line", None),
    ] {
        assert_eq!(heard(id).id().as_deref(), read, "{id}");
        bridge.behave(|manners| manners.config = Some(json!({"bridgeid": id}).to_string()));
        let host: SocketAddr = bridge.host().parse()?;
        let place = Heard {
            port: host.port(),
            ..heard(id)
        };
        let found = within(among(vec![place])).await?;
        let ids = found
            .unwrap_or_default()
            .into_iter()
            .map(|one| one.bridge_id);
        assert_eq!(ids.collect::<Vec<_>>(), Vec::from_iter(read), "{id}");
    }
    // A bridge says it in a few words.
    let long = json!({"bridgeid": "00005EFFFE005301", "name": "x".repeat(100_000)});
    bridge.behave(|manners| manners.config = Some(long.to_string()));
    let host: SocketAddr = bridge.host().parse()?;
    let place = Heard {
        port: host.port(),
        ..heard("00005EFFFE005301")
    };
    assert!(within(among(vec![place])).await?.is_err());
    Ok(())
}
