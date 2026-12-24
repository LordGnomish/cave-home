// SPDX-License-Identifier: Apache-2.0
//! A free@home system in the home of the program: what stands in
//! `configuration.yaml`, what a person reads, and a rule that switches a lamp.
//!
//! The system is a small one of its own on this computer, with the answers of the
//! local API as its documentation has them
//! (<https://developer.eu.mybuildings.abb.com/fah_local>).

mod address;
mod scratch;

use address::own_address;
use futures_util::{SinkExt as _, StreamExt as _};
use scratch::Scratch;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs::{self, Permissions};
use std::future::Future;
use std::net::{SocketAddr, TcpListener as Listener};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader, Lines};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, ChildStdout, Command};
use tokio::sync::broadcast;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{sleep, timeout};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::PrivateKeyDer;
use tokio_rustls::server::TlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects anything to happen quickly.
const WAIT: Duration = Duration::from_secs(60);

async fn within<F: Future>(what: &str, step: F) -> Result<F::Output, TestError> {
    timeout(WAIT, step)
        .await
        .map_err(|_| format!("{what}: not within {} seconds", WAIT.as_secs()).into())
}

const UUID: &str = "00000000-0000-0000-0000-000000000000";
const NAME: &str = "example-user";
const PASSWORD: &str = "example-word";
/// Both of them, as they are sent.
const SIGNED: &str = "Basic ZXhhbXBsZS11c2VyOmV4YW1wbGUtd29yZA==";

/// What everybody who is connected with the system shares.
struct Inner {
    /// How each output is, by its address.
    outputs: Mutex<HashMap<String, String>>,
    /// The commands so far: an address and a value.
    written: Mutex<Vec<(String, String)>>,
    /// How many requests had the right name and password.
    signed: Mutex<usize>,
    /// How many of the next connections it ends at once.
    hangs_up: Mutex<usize>,
    says: broadcast::Sender<String>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The central unit of a free@home system. It is gone when this is dropped.
struct System {
    inner: Arc<Inner>,
    address: SocketAddr,
    running: JoinHandle<()>,
}

impl Drop for System {
    fn drop(&mut self) {
        self.running.abort();
    }
}

/// One that has made itself a certificate.
fn certificate() -> Result<TlsAcceptor, TestError> {
    let key = rcgen::KeyPair::generate()?;
    let about = rcgen::CertificateParams::new(vec!["free-at-home.example.com".to_owned()])?;
    let certificate = about.self_signed(&key)?;
    let key = PrivateKeyDer::try_from(key.serialize_der())?;
    let config = ServerConfig::builder_with_provider(cave_home_freeathome::tls::provider())
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![certificate.der().clone()], key)?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

async fn serve(listener: TcpListener, acceptor: TlsAcceptor, inner: Arc<Inner>) {
    let mut open = JoinSet::new();
    while let Ok((socket, _)) = listener.accept().await {
        let still = locked(&inner.hangs_up).checked_sub(1);
        if let Some(still) = still {
            *locked(&inner.hangs_up) = still;
            continue;
        }
        let (acceptor, inner) = (acceptor.clone(), inner.clone());
        open.spawn(async move { inner.connection(acceptor.accept(socket).await.ok()?).await });
    }
}

impl System {
    async fn start() -> Result<Self, TestError> {
        let outputs = [("LAMP00000001.ch0000", "0"), ("PUMP00000002.ch0000", "0")];
        let outputs = outputs.map(|(channel, value)| (format!("{channel}.odp0000"), value.into()));
        let inner = Arc::new(Inner {
            outputs: Mutex::new(HashMap::from(outputs)),
            written: Mutex::default(),
            signed: Mutex::default(),
            hangs_up: Mutex::default(),
            says: broadcast::channel(64).0,
        });
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let running = tokio::spawn(serve(listener, certificate()?, inner.clone()));
        Ok(Self {
            inner,
            address,
            running,
        })
    }

    /// Another one is at the same address from now on.
    async fn is_replaced(&mut self) -> TestResult {
        self.running.abort();
        let _ = (&mut self.running).await;
        let listener = TcpListener::bind(self.address).await?;
        self.running = tokio::spawn(serve(listener, certificate()?, self.inner.clone()));
        Ok(())
    }

    fn signed(&self) -> usize {
        *locked(&self.inner.signed)
    }

    /// Wait until somebody has written `value` to `address`.
    async fn is_told(&self, address: &str, value: &str) -> TestResult {
        let expected = (address.to_owned(), value.to_owned());
        within("a command", async {
            while !locked(&self.inner.written).contains(&expected) {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
    }

    /// Wait until nobody listens any more.
    async fn is_left(&self) -> TestResult {
        within("the end of the connection", async {
            while self.inner.says.receiver_count() > 0 {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
    }
}

impl Inner {
    async fn connection(&self, mut socket: TlsStream<TcpStream>) -> Option<()> {
        let mut read = Vec::new();
        loop {
            let end = loop {
                if let Some(end) = read.windows(4).position(|end| end == b"\r\n\r\n") {
                    break end + 4;
                }
                if socket.read_buf(&mut read).await.ok()? == 0 {
                    return None;
                }
            };
            let head = String::from_utf8(read.drain(..end).collect()).ok()?;
            let mut lines = head.lines();
            let mut first = lines.next()?.split(' ');
            let (method, path) = (first.next()?.to_owned(), first.next()?.to_owned());
            let headers = lines.filter_map(|line| line.split_once(": "));
            let headers: HashMap<_, _> = headers
                .map(|(name, value)| (name.to_lowercase(), value.to_owned()))
                .collect();
            let length = headers.get("content-length");
            let length: usize = length.map_or(Some(0), |length| length.parse().ok())?;
            while read.len() < length {
                if socket.read_buf(&mut read).await.ok()? == 0 {
                    return None;
                }
            }
            let body = String::from_utf8(read.drain(..length).collect()).ok()?;
            let is_signed = headers.get("authorization").is_some_and(|by| by == SIGNED);
            *locked(&self.signed) += usize::from(is_signed);
            if is_signed && path == "/fhapi/v1/api/ws" {
                return self
                    .listener(socket, headers.get("sec-websocket-key")?)
                    .await;
            }
            let (status, body) = if is_signed {
                self.answer(&method, &path, &body)
            } else {
                (401, String::new())
            };
            let length = body.len();
            let answer = format!("HTTP/1.1 {status} X\r\nContent-Length: {length}\r\n\r\n{body}");
            socket.write_all(answer.as_bytes()).await.ok()?;
            socket.flush().await.ok()?;
        }
    }

    async fn listener(&self, mut socket: TlsStream<TcpStream>, key: &str) -> Option<()> {
        let mut said = self.says.subscribe();
        let key = derive_accept_key(key.as_bytes());
        let head = format!(
            "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
             Sec-WebSocket-Accept: {key}\r\n\r\n"
        );
        socket.write_all(head.as_bytes()).await.ok()?;
        let mut socket = WebSocketStream::from_raw_socket(socket, Role::Server, None).await;
        loop {
            tokio::select! {
                text = said.recv() => socket.send(Message::Text(text.ok()?.into())).await.ok()?,
                frame = socket.next() => drop(frame?.ok()?),
            }
        }
    }

    fn answer(&self, method: &str, path: &str, body: &str) -> (u16, String) {
        let rest = path.strip_prefix("/fhapi/v1/api/rest/").unwrap_or_default();
        let point = rest.strip_prefix(&format!("datapoint/{UUID}/"));
        match (method, rest, point) {
            ("GET", "configuration", _) => (200, self.house().to_string()),
            ("PUT", _, Some(address)) => {
                let written = (address.to_owned(), body.to_owned());
                locked(&self.written).push(written);
                self.says(&address.replace("idp", "odp"), body);
                (200, json!({ UUID: { "result": "OK" } }).to_string())
            }
            _ => (404, String::new()),
        }
    }

    /// The output at `address` is `value` from now on, and everybody hears it.
    fn says(&self, address: &str, value: &str) {
        locked(&self.outputs).insert(address.to_owned(), value.to_owned());
        let message = json!({ UUID: {
            "datapoints": { address.replace('.', "/"): value }, "devices": {},
            "devicesAdded": [], "devicesRemoved": [], "scenesTriggered": {},
        } });
        let _ = self.says.send(message.to_string());
    }

    /// A lamp and a pump that can be switched, in two rooms, and a bell in none.
    fn house(&self) -> Value {
        let outputs = locked(&self.outputs);
        let device = |serial: &str, name: &str, function: &str, room: Option<&str>| {
            let floor = room.map(|_| "01");
            let value = outputs.get(&format!("{serial}.ch0000.odp0000"));
            json!({
                "displayName": name, "floor": floor, "room": room, "unresponsive": false,
                "channels": { "ch0000": {
                    "displayName": name, "functionID": function, "floor": floor, "room": room,
                    "inputs": {
                        "idp0000": { "pairingID": 1, "value": "0" },
                        "idp0001": { "pairingID": 17, "value": "0" },
                    },
                    "outputs": { "odp0000": { "pairingID": 256, "value": value } },
                    "parameters": {},
                } },
            })
        };
        json!({ UUID: {
            "sysapName": "Example house",
            "floorplan": { "floors": { "01": { "name": "Ground floor", "rooms": {
                "01": { "name": "Kitchen" }, "02": { "name": "Garden" },
            } } } },
            "devices": {
                "LAMP00000001": device("LAMP00000001", "Ceiling", "0012", Some("01")),
                "PUMP00000002": device("PUMP00000002", "Pump", "0007", Some("02")),
                "BELL00000003": device("BELL00000003", "Bell", "0007", None),
            },
        } })
    }
}

/// `cave-home run` for this computer alone. It is ended when this is dropped.
struct Program {
    process: Child,
    lines: Lines<BufReader<ChildStdout>>,
    printed: Vec<String>,
}

impl Program {
    async fn run(folder: &Path) -> Result<Self, TestError> {
        let address = own_address();
        // All of them are open at the same time, so they differ.
        let open = [(); 3].map(|()| Listener::bind((address, 0)));
        let mut ports = Vec::new();
        for listener in &open {
            let listener = listener.as_ref().map_err(ToString::to_string)?;
            ports.push(listener.local_addr()?.port().to_string());
        }
        drop(open);
        let mut command = Command::new("sh");
        // What it says on its error output is for the same person.
        command
            .args(["-c", "exec \"$0\" \"$@\" 2>&1"])
            .arg(env!("CARGO_BIN_EXE_cave-home"))
            .arg("run")
            .arg("--data-dir")
            .arg(folder);
        let options = ["", "device-", "portal-"];
        for (part, port) in options.into_iter().zip(&ports) {
            command
                .arg(format!("--{part}bind"))
                .arg(address.to_string());
            command.arg(format!("--{part}port")).arg(port);
        }
        command.stdout(Stdio::piped()).kill_on_drop(true);
        let mut process = command.spawn()?;
        let output = process.stdout.take().ok_or("no output")?;
        let mut program = Self {
            process,
            lines: BufReader::new(output).lines(),
            printed: Vec::new(),
        };
        program.says("the page of your home is at").await?;
        Ok(program)
    }

    /// Wait until it has printed a line with `text` in it.
    async fn says(&mut self, text: &str) -> TestResult {
        while !self.printed.iter().any(|line| line.contains(text)) {
            let line = within(text, self.lines.next_line()).await??;
            let line = line.ok_or_else(|| format!("no `{text}`: {:#?}", self.printed))?;
            self.printed.push(line);
        }
        Ok(())
    }

    /// Have it stop as the system does. Nobody has read the sign-in until then.
    /// Returns everything that it has printed.
    async fn stop(mut self) -> Result<Vec<String>, TestError> {
        let id = self.process.id().ok_or("it has ended")?;
        let sent = Command::new("kill").arg(id.to_string()).status().await?;
        assert!(sent.success());
        self.says("home stopped cleanly").await?;
        assert!(within("its end", self.process.wait()).await??.success());
        for line in &self.printed {
            for word in [NAME, PASSWORD, "another-word", "did not end in time"] {
                assert!(!line.contains(word), "{line}");
            }
        }
        Ok(self.printed)
    }
}

/// What `cave-home <command>` says about the home in `folder`.
async fn said(command: &str, folder: &Path) -> Result<String, TestError> {
    let mut program = Command::new(env!("CARGO_BIN_EXE_cave-home"));
    let output = program.arg(command).arg("--data-dir").arg(folder);
    let output = output.output().await?;
    let said = [output.stdout, output.stderr].concat();
    Ok(String::from_utf8(said)?)
}

/// A folder with the settings for `system`. The rule is one that everybody can
/// see: when the pump goes on, so does the lamp.
fn home_with(system: &System) -> Result<Scratch, TestError> {
    let folder = Scratch::new()?;
    fs::set_permissions(folder.path(), Permissions::from_mode(0o700))?;
    let text = format!(
        "freeathome:
  host: {}
  username: !secret name
  password: !secret word
automation:
  - alias: Light for the pump
    triggers:
      - trigger: state
        entity_id: switch.pump
        to: 'on'
    actions:
      - action: light.turn_on
        target:
          entity_id: light.ceiling
        data:
          brightness_pct: 40
",
        system.address
    );
    fs::write(folder.path().join("configuration.yaml"), text)?;
    write_the_password(&folder, PASSWORD)?;
    Ok(folder)
}

fn write_the_password(folder: &Scratch, password: &str) -> TestResult {
    let path = folder.path().join("secrets.yaml");
    fs::write(&path, format!("name: {NAME}\nword: {password}\n"))?;
    fs::set_permissions(path, Permissions::from_mode(0o600))?;
    Ok(())
}

#[tokio::test]
async fn everything_in_the_house_is_in_the_home_and_a_rule_switches_a_lamp() -> TestResult {
    let system = System::start().await?;
    let folder = home_with(&system)?;
    let checked = said("check-config", folder.path()).await?;
    assert!(checked.contains("is all right"), "{checked}");
    let mut home = Program::run(folder.path()).await?;
    home.says("your home connects to your free@home system at 127.0.0.1")
        .await?;
    home.says("your home follows 1 rule").await?;
    // Both are there as soon as the home knows them.
    within("the lamp and the pump", async {
        while !said("devices", folder.path())
            .await?
            .contains("switch.pump")
        {
            sleep(Duration::from_millis(50)).await;
        }
        Ok::<_, TestError>(())
    })
    .await??;
    let devices = said("devices", folder.path()).await?;
    for (id, room) in [("light.ceiling", "Kitchen"), ("switch.pump", "Garden")] {
        let line = devices.lines().find(|line| line.contains(id));
        assert!(line.is_some_and(|line| line.contains(room)), "{devices}");
    }
    // Somebody switches the pump at the wall.
    system.inner.says("PUMP00000002.ch0000.odp0000", "1");
    system.is_told("LAMP00000001.ch0000.idp0001", "40").await?;
    // Whoever misses the bell reads why it is not in the home.
    home.says(
        "one thing of free@home is in no room and not shown — what you want in your home needs",
    )
    .await?;
    assert!(!devices.contains("bell"), "{devices}");
    home.stop().await?;
    system.is_left().await
}

/// With a wrong password nobody is remembered. With the right one it is the
/// system of this home, and another one at its address learns nothing.
#[tokio::test]
async fn the_system_that_takes_the_password_is_the_one_of_the_home() -> TestResult {
    let mut system = System::start().await?;
    let folder = home_with(&system)?;
    write_the_password(&folder, "another-word")?;
    let remembered = folder.path().join(cave_home_freeathome::home::FILE_NAME);
    let mut home = Program::run(folder.path()).await?;
    home.says("does not accept the name or the password")
        .await?;
    home.stop().await?;
    assert!(!remembered.exists());

    write_the_password(&folder, PASSWORD)?;
    let home = Program::run(folder.path()).await?;
    within("the file about the system", async {
        while !remembered.exists() {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    home.stop().await?;

    system.is_replaced().await?;
    let signed = system.signed();
    let mut home = Program::run(folder.path()).await?;
    home.says("This is not the free@home system that you added")
        .await?;
    home.says("if you have replaced or reset your free@home system, write `certificate: ")
        .await?;
    home.stop().await?;
    assert_eq!(system.signed(), signed);
    Ok(())
}

/// The rest of the home starts without it.
#[tokio::test]
async fn a_mistake_costs_only_this_part() -> TestResult {
    let system = System::start().await?;
    let folder = home_with(&system)?;
    let remembered = folder.path().join(cave_home_freeathome::home::FILE_NAME);
    fs::write(&remembered, "nothing of use")?;
    let mut home = Program::run(folder.path()).await?;
    home.says("your home starts without your free@home system, and tries it again")
        .await?;
    // It is put right while the home runs.
    fs::remove_file(&remembered)?;
    home.says("your free@home system works now").await?;
    home.stop().await?;

    let folder = home_with(&system)?;
    let path = folder.path().join("configuration.yaml");
    let text = fs::read_to_string(&path)?;
    fs::write(&path, text.replace("host: ", "host: https://a:b@"))?;
    let checked = said("check-config", folder.path()).await?;
    let expected = "configuration.yaml, line 2: `host` has a sign-in in it";
    assert!(checked.contains(expected), "{checked}");
    assert!(!checked.contains("a:b"), "{checked}");
    let mut home = Program::run(folder.path()).await?;
    home.says(expected).await?;
    home.stop().await?;
    Ok(())
}

/// How many of the lines have `text` in them.
fn count(printed: &[String], text: &str) -> usize {
    printed.iter().filter(|line| line.contains(text)).count()
}

/// A home that tries it again and again does not say each time that it connects.
#[tokio::test]
async fn it_connects_once_and_says_so_once() -> TestResult {
    let system = System::start().await?;
    let folder = home_with(&system)?;
    let remembered = folder.path().join(cave_home_freeathome::home::FILE_NAME);
    fs::write(&remembered, "nothing of use")?;
    let mut home = Program::run(folder.path()).await?;
    home.says("your home starts without your free@home system, and tries it again")
        .await?;
    // It is tried after one second, and after two more.
    sleep(Duration::from_millis(3500)).await;
    fs::remove_file(&remembered)?;
    home.says("your free@home system works now").await?;
    let printed = home.stop().await?;
    let connects = "your home connects to your free@home system";
    assert_eq!(count(&printed, connects), 1, "{printed:#?}");
    let place = |text| printed.iter().position(|line| line.contains(text));
    assert!(
        place("starts without your free@home") < place(connects),
        "{printed:#?}"
    );
    Ok(())
}

/// The names in the home are in its language, and the log is in English.
#[tokio::test]
async fn the_log_is_in_one_language() -> TestResult {
    let system = System::start().await?;
    let folder = home_with(&system)?;
    let path = folder.path().join("configuration.yaml");
    let text = fs::read_to_string(&path)?;
    fs::write(path, format!("homeassistant:\n  language: de\n{text}"))?;
    write_the_password(&folder, "another-word")?;
    let mut home = Program::run(folder.path()).await?;
    home.says("does not accept the name or the password")
        .await?;
    let printed = home.stop().await?;
    assert_eq!(count(&printed, "does not accept"), 1, "{printed:#?}");
    assert_eq!(count(&printed, "Dein"), 0, "{printed:#?}");
    Ok(())
}

/// The first try comes too early, and the second one a second later is right.
#[tokio::test]
async fn a_system_that_is_there_a_moment_later_is_no_trouble() -> TestResult {
    let system = System::start().await?;
    let folder = home_with(&system)?;
    *locked(&system.inner.hangs_up) = 1;
    let mut home = Program::run(folder.path()).await?;
    home.says("your home connects to your free@home system")
        .await?;
    within("the connection", async {
        while system.inner.says.receiver_count() == 0 {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    assert_eq!(*locked(&system.inner.hangs_up), 0);
    // Somebody looks every two seconds how it is.
    sleep(Duration::from_millis(2500)).await;
    let printed = home.stop().await?;
    assert_eq!(count(&printed, "is not responding"), 0, "{printed:#?}");
    assert_eq!(count(&printed, "there again"), 0, "{printed:#?}");
    Ok(())
}
