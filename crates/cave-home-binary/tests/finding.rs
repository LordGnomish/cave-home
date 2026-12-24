// SPDX-License-Identifier: Apache-2.0
//! The program finds a device that introduces itself, says so once, and
//! `cave-home found` says what to do with it.
//!
//! The device is on this computer, and speaks at the port that all devices use.
//! Where another program has that port for itself, or nothing can be sent to
//! everybody, the test says that it was not tried.

mod address;
mod scratch;

use address::own_address;
use scratch::Scratch;
use serde_json::Value;
use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, UdpSocket};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

/// Upper bound for anything that has to happen.
const WAIT: Duration = Duration::from_secs(60);

const EVERYBODY: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);

/// Tells the bridges of one test process apart.
static NUMBER: AtomicU8 = AtomicU8::new(0);

/// A Hue bridge that introduces itself twice a second until it is dropped.
struct Bridge {
    ends: Arc<AtomicBool>,
    /// Its id, which no other test run has.
    id: String,
}

impl Bridge {
    /// `None` where it cannot speak to anybody.
    fn start(at: Ipv4Addr) -> Result<Option<Self>, TestError> {
        let Ok(socket) = mouth() else {
            return Ok(None);
        };
        // Two tests of this program are two bridges as well.
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let process = std::process::id() & 0xffff;
        let id = format!("02005efffe{process:04x}{number:02x}");
        let message = introduction(&id, at);
        socket.set_read_timeout(Some(Duration::from_secs(1)))?;
        if socket.send_to(&message, EVERYBODY).is_err() || !hears(&socket, &message) {
            return Ok(None);
        }
        let ends = Arc::new(AtomicBool::new(false));
        let over = ends.clone();
        thread::spawn(move || {
            while !over.load(Ordering::Relaxed) {
                let _ = socket.send_to(&message, EVERYBODY);
                thread::sleep(Duration::from_millis(500));
            }
        });
        Ok(Some(Self { ends, id }))
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.ends.store(true, Ordering::Relaxed);
    }
}

/// A socket at the port of all devices, on this computer.
fn mouth() -> std::io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    let here = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, EVERYBODY.port());
    socket.bind(&SockAddr::from(here))?;
    socket.join_multicast_v4(EVERYBODY.ip(), &Ipv4Addr::LOCALHOST)?;
    socket.set_multicast_if_v4(&Ipv4Addr::LOCALHOST)?;
    Ok(socket.into())
}

/// Whether `message` comes back within a second or so.
fn hears(socket: &UdpSocket, message: &[u8]) -> bool {
    let mut buffer = [0; 9000];
    let begun = Instant::now();
    while begun.elapsed() < Duration::from_secs(2) {
        if let Ok((length, _)) = socket.recv_from(&mut buffer) {
            if buffer[..length] == *message {
                return true;
            }
        }
    }
    false
}

/// What the bridge says: that it is there, where, and what its id is.
fn introduction(id: &str, at: Ipv4Addr) -> Vec<u8> {
    let name = |text: &str| -> Vec<u8> {
        let mut bytes = Vec::new();
        for label in text.split('.') {
            bytes.push(u8::try_from(label.len()).unwrap_or(u8::MAX));
            bytes.extend(label.bytes());
        }
        bytes.push(0);
        bytes
    };
    let record = |of: &str, kind: u8, data: &[u8]| -> Vec<u8> {
        let length = u16::try_from(data.len()).unwrap_or(u16::MAX);
        let head = [0, kind, 0, 1, 0, 0, 0x11, 0x94];
        [&name(of)[..], &head, &length.to_be_bytes(), data].concat()
    };
    let instance = format!("Test {id}._hue._tcp.local");
    let host = format!("{id}.local");
    let text = format!("bridgeid={id}");
    let text = [&[u8::try_from(text.len()).unwrap_or(0)], text.as_bytes()].concat();
    let place = [&[0, 0, 0, 0, 0x01, 0xbb][..], &name(&host)].concat();
    [
        vec![0, 0, 0x84, 0, 0, 0, 0, 4, 0, 0, 0, 0],
        record("_hue._tcp.local", 12, &name(&instance)),
        record(&instance, 33, &place),
        record(&instance, 16, &text),
        record(&host, 1, &at.octets()),
    ]
    .concat()
}

/// `cave-home run` for this computer alone.
struct Program {
    process: Child,
    lines: Receiver<String>,
    printed: Vec<String>,
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Program {
    fn start(folder: &Path) -> Result<Self, TestError> {
        let address = own_address();
        let open = [(); 3].map(|()| TcpListener::bind((address, 0)));
        let mut ports = Vec::new();
        for listener in &open {
            let listener = listener.as_ref().map_err(ToString::to_string)?;
            ports.push(listener.local_addr()?.port().to_string());
        }
        drop(open);
        let address = address.to_string();
        let mut process = Command::new(env!("CARGO_BIN_EXE_cave-home"))
            .args(["run", "--bind", &address, "--port", &ports[0]])
            .args(["--device-bind", &address, "--device-port", &ports[1]])
            .args(["--portal-bind", &address, "--portal-port", &ports[2]])
            .arg("--data-dir")
            .arg(folder)
            .stdout(Stdio::piped())
            .spawn()?;
        let output = process.stdout.take().ok_or("no output")?;
        let (sender, lines) = channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            process,
            lines,
            printed: Vec::new(),
        })
    }

    /// The next line with all of `parts` in it.
    fn wait_for(&mut self, parts: &[&str]) -> Result<String, TestError> {
        let end = Instant::now() + WAIT;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(line) => {
                    self.printed.push(line.clone());
                    if parts.iter().all(|part| line.contains(part)) {
                        return Ok(line);
                    }
                }
                Err(error) => return Err(format!("{error}: {:#?}", self.printed).into()),
            }
        }
    }

    /// Press Ctrl-C, and wait for its end. Returns all that it has printed.
    fn stop(mut self) -> Result<Vec<String>, TestError> {
        let id = self.process.id().to_string();
        assert!(
            Command::new("kill")
                .args(["-s", "INT", &id])
                .status()?
                .success()
        );
        loop {
            match self.lines.recv_timeout(WAIT) {
                Ok(line) => self.printed.push(line),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(error) => return Err(error.into()),
            }
        }
        assert!(self.process.wait()?.success(), "{:#?}", self.printed);
        Ok(std::mem::take(&mut self.printed))
    }
}

/// What `cave-home found` prints with these arguments.
fn found(folder: &Path, arguments: &[&str]) -> Result<String, TestError> {
    let output = Command::new(env!("CARGO_BIN_EXE_cave-home"))
        .arg("found")
        .args(arguments)
        .arg("--data-dir")
        .arg(folder)
        .output()?;
    assert!(output.status.success(), "{output:?}");
    Ok(String::from_utf8(output.stdout)?)
}

/// The standing of the device with this unique id in the list for programs.
fn standing(folder: &Path, id: &str) -> Result<Option<String>, TestError> {
    let all: Value = serde_json::from_str(&found(folder, &["--json"])?)?;
    let all = all.as_array().ok_or("no list")?;
    let name = format!("hue_bridge:{id}");
    let one = all.iter().find(|one| one["id"] == name.as_str());
    Ok(one
        .and_then(|one| one["standing"].as_str())
        .map(str::to_owned))
}

fn until(what: &str, mut is_so: impl FnMut() -> Result<bool, TestError>) -> TestResult {
    let begun = Instant::now();
    while !is_so()? {
        if begun.elapsed() > WAIT {
            return Err(format!("never: {what}").into());
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// Says to the person at the test what could not be tried on this computer.
fn not_here() -> std::io::Result<()> {
    // Written past the test runner, which only shows what failing tests print.
    let what = "a device that introduces itself to the program";
    writeln!(std::io::stderr(), "not tried on this computer: {what}")
}

fn looks_here(folder: &Path) -> std::io::Result<()> {
    let settings = "finder:\n  interfaces: [lo, lo0]\n";
    std::fs::write(folder.join("configuration.yaml"), settings)
}

#[test]
fn a_bridge_that_introduces_itself_is_named_once_with_what_to_do() -> TestResult {
    let at = own_address();
    let Some(bridge) = Bridge::start(at)? else {
        return Ok(not_here()?);
    };
    let home = Scratch::new()?;
    let folder = home.path();
    looks_here(folder)?;
    let name = format!("Test {}", bridge.id);
    let mut program = Program::start(folder)?;
    let line = program.wait_for(&["new at home", &name])?;
    let command = format!(
        "sudo cave-home hue pair {at} --data-dir {}",
        folder.display()
    );
    assert!(line.contains(&command), "{line}");

    until("it is in the list", || {
        Ok(found(folder, &[])?.contains(&format!("Hue bridge \"{name}\" at {at}")))
    })?;
    let list = found(folder, &[])?;
    assert!(list.contains(&command), "{list}");
    assert_eq!(standing(folder, &bridge.id)?.as_deref(), Some("new"));

    // Somebody does not want it, while the home runs and after a restart.
    let id = format!("hue_bridge:{}", bridge.id);
    found(folder, &["--ignore", &id])?;
    assert!(!found(folder, &[])?.contains(&name));
    // The home has noticed that, and has not written its own list over it.
    thread::sleep(Duration::from_secs(5));
    assert_eq!(standing(folder, &bridge.id)?.as_deref(), Some("ignored"));
    let printed = program.stop()?;
    let named = printed.iter().filter(|line| line.contains(&name)).count();
    assert_eq!(named, 1, "{printed:#?}");

    let mut program = Program::start(folder)?;
    program.wait_for(&["the page of your home is at"])?;
    found(folder, &["--notice", &id])?;
    until("it is new again", || {
        Ok(standing(folder, &bridge.id)?.as_deref() == Some("new"))
    })?;
    // Somebody pairs it, which leaves this file, while the home runs.
    let certificate = "ab".repeat(32);
    let paired = format!(
        r#"{{"version": 1, "host": "{at}", "bridge_id": "{}", "application_key": "example",
        "certificate": "{certificate}"}}"#,
        bridge.id.replace("fffe", "")
    );
    std::fs::write(folder.join("hue-bridge.json"), paired)?;
    until("it is at home", || {
        Ok(standing(folder, &bridge.id)?.as_deref() == Some("at_home"))
    })?;
    let printed = program.stop()?;
    assert!(
        !printed.iter().any(|line| line.contains(&name)),
        "it was in the log before: {printed:#?}"
    );
    Ok(())
}

#[test]
fn a_home_for_this_computer_alone_looks_nowhere_unless_somebody_says_where() -> TestResult {
    let Some(bridge) = Bridge::start(own_address())? else {
        return Ok(not_here()?);
    };
    let home = Scratch::new()?;
    let mut program = Program::start(home.path())?;
    program.wait_for(&["the page of your home is at"])?;
    thread::sleep(Duration::from_secs(4));
    let printed = program.stop()?;
    assert!(!printed.iter().any(|line| line.contains(&bridge.id)));
    assert!(found(home.path(), &[])?.contains("has not looked around yet"));
    Ok(())
}
