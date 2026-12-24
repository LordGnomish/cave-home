// SPDX-License-Identifier: Apache-2.0
//! `cave-home hue` as a person types it, with bridges in the network of this
//! computer that the program has to find by itself.

mod scratch;

use scratch::Scratch;
use serde_json::{Value, json};
use socket2::{Domain, Protocol, Socket, Type};
use std::io::Write as _;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::task::{JoinHandle, spawn_blocking};
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::PrivateKeyDer;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// Where the devices of a network listen for questions (RFC 6762).
const EVERYBODY: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::new(224, 0, 0, 251)), 5353);
const SERVICE: &str = "_hue._tcp.local";
const KEY: &str = "example-key-of-this-test";

/// The programs that this run of the tests has started.
static PROGRAMS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

// ---- a bridge ----------------------------------------------------------------------------

/// A bridge on this computer that answers whoever looks for one.
struct Bridge {
    host: String,
    running: [JoinHandle<()>; 2],
}

impl Drop for Bridge {
    fn drop(&mut self) {
        for running in &self.running {
            running.abort();
        }
    }
}

impl Bridge {
    /// One whose id ends with `end`, two hexadecimal digits. Somebody presses
    /// its button when it has been asked for a key once.
    async fn start(end: &str) -> Result<Self, TestError> {
        let id = format!("00005EFFFE0053{end}");
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let acceptor = certificate()?;
        let socket = in_the_network()?;
        let answer = announcement(&id, address.port());
        let answers = tokio::spawn(async move {
            let mut question = [0; 1500];
            while let Ok((length, from)) = socket.recv_from(&mut question).await {
                let is_for_bridges = question[..length].windows(4).any(|bytes| bytes == b"_hue");
                let is_question = question[2] & 0x80 == 0;
                if is_for_bridges && is_question && is_from_here(from) {
                    let _ = socket.send_to(&answer, from).await;
                }
            }
        });
        let asked = Arc::new(AtomicUsize::new(0));
        let served = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let (acceptor, asked, id) = (acceptor.clone(), asked.clone(), id.clone());
                tokio::spawn(async move { serve(socket, acceptor, &id, &asked).await });
            }
        });
        Ok(Self {
            host: address.to_string(),
            running: [answers, served],
        })
    }
}

/// Whether this run of the tests asks from the address `from`: this process, or
/// a program that it has started. Another run on this computer hears the same
/// questions, and has bridges with the same ids. Nobody else in the network has
/// to hear of them either.
fn is_from_here(from: SocketAddr) -> bool {
    let sockets = std::fs::read_to_string("/proc/net/udp").unwrap_or_default();
    let port = format!(":{:04X}", from.port());
    let socket = sockets.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        let is_it = words.nth(1)?.ends_with(&port);
        let number = words.nth(7)?;
        is_it.then(|| format!("socket:[{number}]"))
    });
    let programs = PROGRAMS.lock().map(|programs| programs.clone());
    let mut processes = programs.unwrap_or_default();
    processes.push(std::process::id());
    let files = processes
        .iter()
        .filter_map(|process| std::fs::read_dir(format!("/proc/{process}/fd")).ok())
        .flatten()
        .filter_map(|file| std::fs::read_link(file.ok()?.path()).ok());
    let mut files = files.filter_map(|file| file.into_os_string().into_string().ok());
    std::net::UdpSocket::bind((from.ip(), 0)).is_ok()
        && socket.is_some_and(|socket| files.any(|file| file == socket))
}

fn certificate() -> Result<TlsAcceptor, TestError> {
    let key = rcgen::KeyPair::generate()?;
    let certificate = rcgen::CertificateParams::new(Vec::new())?.self_signed(&key)?;
    let key = PrivateKeyDer::try_from(key.serialize_der())?;
    let config = ServerConfig::builder_with_provider(cave_home_hue::tls::provider())
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![certificate.der().clone()], key)?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

/// A socket that hears the questions to everybody, like others on this
/// computer that may be there.
fn in_the_network() -> std::io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    socket.set_reuse_port(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, EVERYBODY.port())).into())?;
    socket.join_multicast_v4(&Ipv4Addr::new(224, 0, 0, 251), &Ipv4Addr::UNSPECIFIED)?;
    UdpSocket::from_std(socket.into())
}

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
    bytes.extend_from_slice(&[0x80, 1, 0, 0, 0, 120]);
    bytes.extend_from_slice(&u16::try_from(data.len()).unwrap_or(0).to_be_bytes());
    bytes.extend_from_slice(data);
    bytes
}

/// Where the bridge `id` is: on this computer, at `port`.
fn announcement(id: &str, port: u16) -> Vec<u8> {
    let (instance, computer) = (format!("{id}.{SERVICE}"), format!("{id}.local"));
    let mut place = vec![0, 0, 0, 0];
    place.extend_from_slice(&port.to_be_bytes());
    place.extend(name(&computer));
    let about = name(&format!("bridgeid={id}"));
    let mut message = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 3];
    message.extend(record(SERVICE, 12, &name(&instance)));
    message.extend(record(&instance, 33, &place));
    message.extend(record(&instance, 16, &about[..about.len() - 1]));
    message.extend(record(&computer, 1, &[127, 0, 0, 1]));
    message
}

/// Answer one connection as the bridge `id`. `asked` is how often it was asked
/// for a key.
async fn serve(
    socket: TcpStream,
    acceptor: TlsAcceptor,
    id: &str,
    asked: &AtomicUsize,
) -> Option<()> {
    let mut socket = acceptor.accept(socket).await.ok()?;
    let mut read = Vec::new();
    loop {
        while !is_whole(&read) {
            if socket.read_buf(&mut read).await.ok()? == 0 {
                return None;
            }
        }
        let request = String::from_utf8_lossy(&read).into_owned();
        read.clear();
        let knows = request.contains(KEY);
        let itself = json!({"id": "b", "type": "bridge", "bridge_id": id.to_lowercase()});
        let (status, body): (u16, Value) = if request.starts_with("GET /api/config ") {
            (200, json!({ "bridgeid": id }))
        } else if request.starts_with("POST /api ") {
            if asked.fetch_add(1, Ordering::SeqCst) == 0 {
                let error = json!({"type": 101, "description": "link button not pressed"});
                (200, json!([{ "error": error }]))
            } else {
                (200, json!([{"success": {"username": KEY}}]))
            }
        } else if knows && request.starts_with("GET /clip/v2/resource") {
            (200, json!({"errors": [], "data": [itself]}))
        } else {
            (403, Value::Null)
        };
        let body = body.to_string();
        let answer = format!(
            "HTTP/1.1 {status} Example\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(answer.as_bytes()).await.ok()?;
        socket.flush().await.ok()?;
    }
}

/// Whether `read` is a request with all of its body.
fn is_whole(read: &[u8]) -> bool {
    let text = String::from_utf8_lossy(read).to_lowercase();
    let Some((head, body)) = text.split_once("\r\n\r\n") else {
        return false;
    };
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"));
    let length = length.and_then(|length| length.trim().parse().ok());
    body.len() >= length.unwrap_or(0)
}

// ---- the program -------------------------------------------------------------------------

/// How `cave-home hue <arguments>` ends for the home in `folder` if somebody
/// types `answer`: whether it is content, and what it has said.
async fn hue(
    folder: &Path,
    arguments: &[&str],
    answer: &'static str,
) -> Result<(bool, String), TestError> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cave-home"));
    command
        .arg("hue")
        .args(arguments)
        .arg("--data-dir")
        .arg(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let ended = spawn_blocking(move || {
        let mut program = command.spawn()?;
        if let Ok(mut programs) = PROGRAMS.lock() {
            programs.push(program.id());
        }
        if let Some(mut typed) = program.stdin.take() {
            // Whoever asks nothing does not read it either.
            let _ = typed.write_all(answer.as_bytes());
        }
        program.wait_with_output()
    });
    let output = timeout(Duration::from_secs(60), ended).await???;
    let said = [output.stdout, output.stderr].concat();
    Ok((output.status.success(), String::from_utf8(said)?))
}

/// Whether a question to everybody comes back to this computer.
async fn hears_itself() -> bool {
    let ask = async {
        let socket = UdpSocket::bind("0.0.0.0:0").await?;
        let mut question = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        question.extend(name(SERVICE));
        question.extend_from_slice(&[0, 12, 0, 1]);
        socket.send_to(&question, EVERYBODY).await?;
        socket.recv_from(&mut [0; 1500]).await
    };
    matches!(timeout(Duration::from_secs(5), ask).await, Ok(Ok(_)))
}

/// The lines of `said` that stand for a bridge.
fn bridges(said: &str) -> Vec<Vec<&str>> {
    let lines = said.lines().filter(|line| line.starts_with("  "));
    lines
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .filter(|words| words.first().is_some_and(|word| word.parse::<u8>().is_ok()))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bridge_is_found_paired_and_forgotten() -> TestResult {
    let first = match Bridge::start("01").await {
        Ok(bridge) if hears_itself().await => bridge,
        _ => {
            println!("skipped: this network carries no question to everybody");
            return Ok(());
        }
    };
    let home = Scratch::new()?;
    let folder = home.path();
    let (is_good, said) = hue(folder, &["find"], "").await?;
    let line = ["1", &first.host, "005301"];
    if bridges(&said).len() > 1 {
        println!("skipped: there are other bridges in this network");
        return Ok(());
    }
    assert!(is_good && bridges(&said) == [line], "{said}");
    assert!(!folder.join("hue-bridge.json").exists());

    // The only one is taken, and somebody presses its button.
    let (is_good, said) = hue(folder, &["pair"], "").await?;
    assert!(is_good && said.contains("Press the big button"), "{said}");
    assert!(said.contains("belongs to your home now"), "{said}");
    let before = std::fs::read(folder.join("hue-bridge.json"))?;
    let (is_good, said) = hue(folder, &["pair"], "").await?;
    assert!(
        is_good && said.contains("belongs to your home already"),
        "{said}"
    );
    assert!(!said.contains("Press"), "{said}");

    // Two more: somebody has to say which one. The one that is there stays.
    let _second = Bridge::start("02").await?;
    let _third = Bridge::start("03").await?;
    let (is_good, said) = hue(folder, &["pair"], "").await?;
    let new: Vec<_> = bridges(&said)
        .into_iter()
        .map(|line| (line[0].to_owned(), line[2].to_owned()))
        .collect();
    assert!(!is_good && new.len() == 3, "{said}");
    assert_eq!(std::fs::read_dir(folder)?.count(), 1);
    let number = new
        .iter()
        .find(|(_, id)| id == "005303")
        .ok_or("no third")?;
    let answer = match number.0.as_str() {
        "1" => "1\n",
        "2" => "2\n",
        _ => "3\n",
    };
    let (is_good, said) = hue(folder, &["pair"], answer).await?;
    assert!(is_good, "{said}");
    assert!(said.contains("`cave-home hue forget 005301`"), "{said}");
    assert_eq!(std::fs::read(folder.join("hue-bridge.json"))?, before);
    assert!(folder.join("hue-bridge-00005e005303.json").exists());

    // Which one goes has to be said.
    let (is_good, said) = hue(folder, &["forget"], "").await?;
    assert!(
        !is_good && said.contains("005301") && said.contains("005303"),
        "{said}"
    );
    let (is_good, said) = hue(folder, &["forget", "005302"], "").await?;
    assert!(!is_good && said.contains("005301"), "{said}");
    // And somebody has to say yes.
    for answer in ["", "no\n"] {
        let (is_good, said) = hue(folder, &["forget", "005301"], answer).await?;
        assert!(
            !is_good && said.contains(&first.host) && said.contains("005301"),
            "{said}"
        );
        assert!(folder.join("hue-bridge.json").exists());
    }
    let (is_good, said) = hue(folder, &["forget", "005301"], "yes\n").await?;
    assert!(
        is_good && said.contains("forgotten the bridge 005301"),
        "{said}"
    );
    assert!(!folder.join("hue-bridge.json").exists());
    assert!(folder.join("hue-bridge-00005e005303.json").exists());
    Ok(())
}

/// A bridge whose file is missing can be forgotten beside another one.
#[tokio::test(flavor = "multi_thread")]
async fn a_bridge_that_is_missing_can_be_forgotten() -> TestResult {
    let home = Scratch::new()?;
    let folder = home.path();
    let certificate = "ab".repeat(32);
    let bridge = format!(
        r#"{{"version": 1, "host": "192.0.2.21", "bridge_id": "00005e005301",
        "application_key": "example", "certificate": "{certificate}"}}"#
    );
    std::fs::write(folder.join("hue-bridge.json"), bridge)?;
    for id in ["00005e005301", "00005e005304"] {
        std::fs::write(folder.join(format!("hue-bridge-{id}.known")), "")?;
    }
    let (is_good, said) = hue(folder, &["forget"], "").await?;
    assert!(
        !is_good && said.contains("005301") && said.contains("005304"),
        "{said}"
    );
    let mark = folder.join("hue-bridge-00005e005304.forgotten");
    let (is_good, said) = hue(folder, &["forget", "005304"], "no\n").await?;
    assert!(!is_good && said.contains("bridge 005304"), "{said}");
    assert!(!mark.exists());
    let (is_good, said) = hue(folder, &["forget", "005304"], "yes\n").await?;
    assert!(is_good && mark.exists(), "{said}");
    assert!(folder.join("hue-bridge.json").exists());

    // Which bridge a damaged file is about, nobody can say, and the lamps stay as
    // long as it is there. So nobody reads that they go.
    std::fs::write(folder.join("hue-bridge.json"), "{")?;
    let (is_good, said) = hue(folder, &["forget", "005301"], "yes\n").await?;
    assert!(!is_good && said.contains("Add the bridge again"), "{said}");
    assert!(!folder.join("hue-bridge-00005e005301.forgotten").exists());
    Ok(())
}

/// A file that is damaged is not lost without a word.
#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_file_is_put_aside_and_told() -> TestResult {
    let home = Scratch::new()?;
    let folder = home.path();
    std::fs::write(folder.join("hue-bridge.json"), "{")?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let host = listener.local_addr()?.to_string();
    let acceptor = certificate()?;
    let asked = Arc::new(AtomicUsize::new(1));
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let (acceptor, asked) = (acceptor.clone(), asked.clone());
            let id = "00005EFFFE005304";
            tokio::spawn(async move { serve(socket, acceptor, id, &asked).await });
        }
    });
    let (is_good, said) = hue(folder, &["pair", &host], "").await?;
    assert!(
        is_good && said.contains("hue-bridge.json.damaged"),
        "{said}"
    );
    let aside = std::fs::read_to_string(folder.join("hue-bridge.json.damaged"))?;
    assert_eq!(aside, "{");
    Ok(())
}
