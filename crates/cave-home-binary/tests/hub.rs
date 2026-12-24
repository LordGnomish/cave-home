// SPDX-License-Identifier: Apache-2.0
//! A hub from its start to its stop, inside the process of the test: its
//! ports, its files, and in which order its parts start and stop. The whole of
//! milestone M1, with the program as a process, is in `milestone_m1`.
//!
//! The hub is the real runtime with real sockets on free ports of this
//! computer. The devices are simulated here: their packets are written out
//! in bytes from the packet layouts of the two OASIS Standards, "3.1.1"
//! (29 October 2014) and "5.0" (7 March 2019), and what they receive is
//! compared byte by byte. The topics are those of the public documentation
//! of Tasmota: `cmnd/…` for commands, `stat/…` for answers. A lamp that the
//! home itself asks for something is added by the test ([`Lamp`]).
//!
//! No test expects anything to happen quickly: [`WAIT`] is the upper bound
//! of every step.

mod address;
mod scratch;

use address::own_address;
use cave_home_binary::Component;
use cave_home_binary::cli::ServeRole;
use cave_home_binary::config::{Config, ConfigLayer, Layer, NodeRole};
use cave_home_binary::server::{
    Listeners, RuntimeConfig, run_until, run_until_on_listeners, run_until_on_listeners_with_home,
};
use cave_home_binary::sign_in::FILE_NAME;
use cave_home_hub::{
    Attributes, BoxFuture, Command, Context, Control, ControlError, DataFolder, Event, EventOrigin,
    NewEntity, Refused,
};
use scratch::Scratch;
use serde_json::json;
use std::collections::BTreeSet;
use std::future::Future;
use std::io::ErrorKind;
use std::io::Write as _;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::timeout;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// Upper bound for any single step.
const WAIT: Duration = Duration::from_secs(60);

/// The file with the sign-in for the people of the home.
const FAMILY: &str = "portal-sign-in.txt";

/// Take `step`, or fail the test when it is not done within [`WAIT`].
async fn within<F: Future>(what: &str, step: F) -> Result<F::Output, TestError> {
    timeout(WAIT, step)
        .await
        .map_err(|_| format!("{what}: not within {} seconds", WAIT.as_secs()).into())
}

// ---- the hub ----------------------------------------------------------------------

/// The settings of a node on 127.0.0.1 with its data in `data_dir`, as the
/// command line would give them.
fn settings(role: NodeRole, data_dir: &Path) -> ConfigLayer {
    let mut flags = ConfigLayer::empty(Layer::Flags);
    flags.role = Some(role);
    flags.data_dir = Some(data_dir.to_string_lossy().into_owned());
    flags.bind_addr = Some("127.0.0.1".to_owned());
    flags.device_addr = Some("127.0.0.1".to_owned());
    flags.portal_addr = Some("127.0.0.1".to_owned());
    flags
}

/// What `cave-home <role>` starts with these settings, with the page of the
/// home on a free port if none is given.
fn runtime_config(role: ServeRole, flags: &ConfigLayer) -> Result<RuntimeConfig, TestError> {
    let config = Config::resolve_standard(
        &ConfigLayer::empty(Layer::File),
        &ConfigLayer::empty(Layer::Env),
        flags,
    )?;
    let mut config = RuntimeConfig::for_role(role, &config);
    if let (Some(page), None) = (&mut config.page, flags.portal_port) {
        page.bind_port = 0;
    }
    Ok(config)
}

/// The sign-in for the household's devices, as a person reads it in the
/// file in the data folder.
#[derive(Debug, PartialEq, Eq)]
struct Login {
    name: String,
    password: String,
}

impl Login {
    fn read_from(data_dir: &Path) -> Result<Self, TestError> {
        let text = std::fs::read_to_string(data_dir.join(FILE_NAME))?;
        let value = |key: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(key))
                .map(|value| value.trim().to_owned())
                .ok_or_else(|| format!("no line with `{key}`"))
        };
        Ok(Self {
            name: value("name:")?,
            password: value("password:")?,
        })
    }
}

/// The open ports of a hub: its own one, and the one for the devices. That of
/// its page it opens itself.
const fn ports(own: TcpListener, devices: Option<TcpListener>) -> Listeners {
    Listeners {
        own,
        devices,
        page: None,
    }
}

/// A running hub.
struct Home {
    /// Where the hub answers `/healthz`.
    api: SocketAddr,
    /// Where the devices connect.
    devices: SocketAddr,
    /// Where its page is.
    page: SocketAddr,
    login: Login,
    /// The home core that runs in it.
    core: cave_home_hub::Home,
    stop: oneshot::Sender<()>,
    running: JoinHandle<std::io::Result<()>>,
}

impl Home {
    /// Boot a hub on free ports with its data in `data_dir`.
    async fn boot(data_dir: &Path) -> Result<Self, TestError> {
        let config = runtime_config(ServeRole::Server, &settings(NodeRole::Hub, data_dir))?;
        Self::boot_as(config, data_dir).await
    }

    /// Boot what `config` says, which has everything a hub has.
    async fn boot_as(config: RuntimeConfig, data_dir: &Path) -> Result<Self, TestError> {
        // Bound here, so that the test knows the ports.
        let here = own_address();
        let api_listener = TcpListener::bind((here, 0)).await?;
        let device_listener = TcpListener::bind((here, 0)).await?;
        let page_listener = TcpListener::bind((here, 0)).await?;
        let api = api_listener.local_addr()?;
        let devices = device_listener.local_addr()?;
        let page = page_listener.local_addr()?;
        let (stop, stopped) = oneshot::channel();
        let (sender, core) = oneshot::channel();
        let listeners = Listeners {
            page: Some(page_listener),
            ..ports(api_listener, Some(device_listener))
        };
        let running = tokio::spawn(run_until_on_listeners_with_home(
            config,
            listeners,
            |core: &cave_home_hub::Home| {
                let _ = sender.send(core.clone());
            },
            async {
                let _ = stopped.await;
            },
        ));
        let healthy = healthz(api).await?;
        assert!(healthy.starts_with("HTTP/1.1 200"), "{healthy}");
        Ok(Self {
            api,
            devices,
            page,
            // Written before the hub answers anything.
            login: Login::read_from(data_dir)?,
            core: within("the start of the home core", core).await??,
            stop,
            running,
        })
    }

    /// Stop the hub and wait until it has stopped.
    async fn stop(self) -> TestResult {
        let _ = self.stop.send(());
        within("the stop of the hub", self.running).await???;
        // Its ports are free at once.
        for address in [self.api, self.devices, self.page] {
            TcpListener::bind(address).await?;
        }
        Ok(())
    }
}

/// The answer to `GET /healthz`.
async fn healthz(api: SocketAddr) -> Result<String, TestError> {
    within("/healthz", async {
        let mut stream = TcpStream::connect(api).await?;
        let request = format!("GET /healthz HTTP/1.1\r\nHost: {api}\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await?;
        Ok(answer)
    })
    .await?
}

// ---- the devices ------------------------------------------------------------------

/// A two-byte length and the bytes (3.1.1 §1.5.3, 5.0 §1.5.4).
fn field(text: &str) -> Vec<u8> {
    let mut out = u16::try_from(text.len())
        .unwrap_or(u16::MAX)
        .to_be_bytes()
        .to_vec();
    out.extend_from_slice(text.as_bytes());
    out
}

/// A packet whose body is shorter than 128 bytes, so that the Remaining
/// Length is one byte (3.1.1 §2.2.3, 5.0 §1.5.5).
fn packet(first: u8, body: &[&[u8]]) -> Result<Vec<u8>, TestError> {
    let body = body.concat();
    let length = u8::try_from(body.len())?;
    if length > 127 {
        return Err("the body needs a longer Remaining Length".into());
    }
    let mut out = vec![first, length];
    out.extend(body);
    Ok(out)
}

/// PUBLISH at `QoS` 0 from a 5.0 client, without properties (§3.3), with a
/// payload of any length: the Remaining Length takes as many bytes as it
/// needs (§1.5.5).
fn publish(topic: &str, payload: &[u8]) -> Vec<u8> {
    let topic = field(topic);
    let mut left = topic.len() + 1 + payload.len();
    let mut out = vec![0x30];
    loop {
        let digit = u8::try_from(left % 128).unwrap_or(0);
        left /= 128;
        if left == 0 {
            out.push(digit);
            break;
        }
        out.push(digit | 0x80);
    }
    out.extend(topic);
    out.push(0x00);
    out.extend_from_slice(payload);
    out
}

/// The CONNECT of the lamp, MQTT 3.1.1 (§3.1): Clean Session, Keep Alive 30
/// seconds, and the user name and the password if it has some.
fn lamp_connect(login: Option<(&str, &str)>) -> Result<Vec<u8>, TestError> {
    let (flags, login) = login.map_or_else(
        || (0x02, Vec::new()),
        |(name, password)| (0xc2, [field(name), field(password)].concat()),
    );
    packet(
        0x10,
        &[
            &[0x00, 0x04, b'M', b'Q', b'T', b'T'], // protocol name
            &[0x04],                               // protocol level 4
            &[flags],                              // user name, password, Clean Session
            &[0x00, 0x1e],                         // Keep Alive 30
            &[0x00, 0x04, b'l', b'a', b'm', b'p'], // client identifier
            &login,
        ],
    )
}

/// The CONNECT of the wall display, MQTT 5.0 (§3.1): Clean Start, Keep
/// Alive 30 seconds, no properties.
fn display_connect(login: Option<(&str, &str)>) -> Result<Vec<u8>, TestError> {
    let (flags, login) = login.map_or_else(
        || (0x02, Vec::new()),
        |(name, password)| (0xc2, [field(name), field(password)].concat()),
    );
    packet(
        0x10,
        &[
            &[0x00, 0x04, b'M', b'Q', b'T', b'T'], // protocol name
            &[0x05],                               // protocol version 5
            &[flags],                              // user name, password, Clean Start
            &[0x00, 0x1e],                         // Keep Alive 30
            &[0x00],                               // Property Length 0
            &[0x00, 0x07, b'd', b'i', b's', b'p', b'l', b'a', b'y'], // client identifier
            &login,
        ],
    )
}

/// Something in the household that is connected to the hub.
struct Device(TcpStream);

impl Device {
    async fn connect(devices: SocketAddr) -> Result<Self, TestError> {
        Ok(Self(
            within("a connection to the hub", TcpStream::connect(devices)).await??,
        ))
    }

    /// The simulated lamp, signed in.
    async fn lamp(home: &Home) -> Result<Self, TestError> {
        let mut lamp = Self::connect(home.devices).await?;
        let login = (home.login.name.as_str(), home.login.password.as_str());
        lamp.send(&lamp_connect(Some(login))?).await?;
        // CONNACK: Session Present 0, return code 0 (3.1.1 §3.2).
        lamp.expect(&[0x20, 0x02, 0x00, 0x00]).await?;
        Ok(lamp)
    }

    /// The wall display, signed in.
    async fn display(home: &Home) -> Result<Self, TestError> {
        let mut display = Self::connect(home.devices).await?;
        let login = (home.login.name.as_str(), home.login.password.as_str());
        display.send(&display_connect(Some(login))?).await?;
        // CONNACK: Session Present 0, Reason Code 0, and five bytes of
        // properties: Maximum Packet Size (0x27) 8 MiB (5.0 §3.2).
        display
            .expect(&[0x20, 0x08, 0x00, 0x00, 0x05, 0x27, 0x00, 0x80, 0x00, 0x00])
            .await?;
        Ok(display)
    }

    async fn send(&mut self, bytes: &[u8]) -> TestResult {
        Ok(within("sending", self.0.write_all(bytes)).await??)
    }

    /// The next bytes from the hub must be `expected`.
    async fn expect(&mut self, expected: &[u8]) -> TestResult {
        let mut received = vec![0_u8; expected.len()];
        within("an answer of the hub", self.0.read_exact(&mut received)).await??;
        assert_eq!(received, expected);
        Ok(())
    }

    /// The hub must send `last` and then end the connection.
    async fn expect_end_after(&mut self, last: &[u8]) -> TestResult {
        let mut received = Vec::new();
        within(
            "the end of the connection",
            self.0.read_to_end(&mut received),
        )
        .await??;
        assert_eq!(received, last);
        Ok(())
    }
}

// ---- a fresh box boots, and a lamp signs in -------------------------------------------

/// The lamp and the display signed in at `home`; a command and an answer go
/// through the hub, one in each direction.
async fn a_lamp_is_switched(home: &Home) -> Result<(Device, Device), TestError> {
    let mut lamp = Device::lamp(home).await?;
    // SUBSCRIBE to cmnd/lamp/POWER at QoS 0, packet identifier 1 (3.1.1
    // §3.8), and the SUBACK (§3.9).
    lamp.send(&packet(
        0x82,
        &[&[0x00, 0x01], &field("cmnd/lamp/POWER"), &[0x00]],
    )?)
    .await?;
    lamp.expect(&[0x90, 0x03, 0x00, 0x01, 0x00]).await?;

    let mut display = Device::display(home).await?;
    // SUBSCRIBE to stat/lamp/# without properties (5.0 §3.8), and the
    // SUBACK (§3.9).
    display
        .send(&packet(
            0x82,
            &[&[0x00, 0x02], &[0x00], &field("stat/lamp/#"), &[0x00]],
        )?)
        .await?;
    display
        .expect(&[0x90, 0x04, 0x00, 0x02, 0x00, 0x00])
        .await?;

    // The display switches the lamp on: PUBLISH at QoS 0, for the 3.1.1
    // lamp without the property block of 5.0 (§3.3 in both).
    let command = field("cmnd/lamp/POWER");
    display
        .send(&packet(0x30, &[&command, &[0x00], b"ON"])?)
        .await?;
    lamp.expect(&packet(0x30, &[&command, b"ON"])?).await?;
    // The lamp answers.
    let answer = field("stat/lamp/POWER");
    lamp.send(&packet(0x30, &[&answer, b"ON"])?).await?;
    display
        .expect(&packet(0x30, &[&answer, &[0x00], b"ON"])?)
        .await?;
    Ok((lamp, display))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fresh_box_boots_and_a_lamp_is_switched_through_the_hub() -> TestResult {
    let data_dir = Scratch::new()?;
    let home = Home::boot(data_dir.path()).await?;
    let (mut lamp, mut display) = a_lamp_is_switched(&home).await?;

    // The hub does everything else as before.
    let healthy = healthz(home.api).await?;
    assert!(healthy.starts_with("HTTP/1.1 200"), "{healthy}");

    // The hub stops: the 5.0 display is sent DISCONNECT with Reason Code
    // 0x8B, Server shutting down (5.0 §3.14.2.1), the 3.1.1 lamp nothing,
    // and both connections end.
    home.stop().await?;
    display.expect_end_after(&[0xe0, 0x02, 0x8b, 0x00]).await?;
    lamp.expect_end_after(&[]).await
}

/// Nobody writes anything for it: it signs in, and says that it is a lock.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lock_of_nuki_that_signs_in_is_in_the_home() -> TestResult {
    let data_dir = Scratch::new()?;
    let home = Home::boot(data_dir.path()).await?;
    let mut lock = Device::display(&home).await?;
    for (name, value) in [
        ("connected", "true"),
        ("deviceType", "4"),
        ("name", "Front door"),
        ("state", "1"),
    ] {
        let topic = format!("nuki/2B00F1C4/{name}");
        lock.send(&publish(&topic, value.as_bytes())).await?;
    }
    let is_locked = async {
        while !home.core.states().is_state("lock.front_door", "locked") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    within("the lock in the home", is_locked).await?;
    home.stop().await
}

/// Whichever name the household has chosen for its devices.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_home_tells_a_lock_what_to_do() -> TestResult {
    let (usual, chosen) = (Scratch::new()?, Scratch::new()?);
    let mut file = cave_home_files::create(&chosen.path().join(FILE_NAME))?;
    file.write_all(b"name: workshop\npassword: since.2019.in.every.lamp\n")?;
    for (data_dir, name) in [(&usual, "home"), (&chosen, "workshop")] {
        only_the_home_tells_it(data_dir.path(), name).await?;
    }
    Ok(())
}

/// What another device says on the topics for that goes nowhere.
async fn only_the_home_tells_it(data_dir: &Path, name: &str) -> TestResult {
    let home = Home::boot(data_dir).await?;
    assert_eq!(home.login.name, name);
    let mut lamp = Device::lamp(&home).await?;
    let mut lock = Device::display(&home).await?;
    // SUBSCRIBE to everything about this lock at QoS 0, and the SUBACK.
    let all = field("nuki/2B00F1C4/#");
    lock.send(&packet(0x82, &[&[0x00, 0x02], &[0x00], &all, &[0x00]])?)
        .await?;
    lock.expect(&[0x90, 0x04, 0x00, 0x02, 0x00, 0x00]).await?;
    let words = [("lockAction", "1"), ("lock", "true"), ("unlock", "true")];
    for (name, value) in words.into_iter().chain([("deviceType", "4")]) {
        let topic = field(&format!("nuki/2B00F1C4/{name}"));
        lamp.send(&packet(0x30, &[&topic, value.as_bytes()])?)
            .await?;
    }
    // Only the last one arrives. A lamp can say that.
    lock.expect(&publish("nuki/2B00F1C4/deviceType", b"4"))
        .await?;

    for (name, value) in [("connected", "true"), ("state", "1")] {
        let word = publish(&format!("nuki/2B00F1C4/{name}"), value.as_bytes());
        lock.send(&word).await?;
        lock.expect(&word).await?;
    }
    let is_there = async {
        while !home.core.states().is_state("lock.nuki_2b00f1c4", "locked") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    within("the lock in the home", is_there).await?;
    let services = home.core.services().clone();
    let asked = tokio::spawn(async move {
        let data = json!({ "entity_id": "lock.nuki_2b00f1c4" });
        let call = services.call("lock", "unlock", Some(data), None, false);
        call.await.map(drop)
    });
    lock.expect(&publish("nuki/2B00F1C4/lockAction", b"1"))
        .await?;
    lock.send(&publish("nuki/2B00F1C4/commandResponse", b"0"))
        .await?;
    within("the answer of the lock", asked).await???;
    home.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restarted_hub_accepts_the_same_sign_in() -> TestResult {
    let data_dir = Scratch::new()?;
    let first = Home::boot(data_dir.path()).await?;
    let login = Login::read_from(data_dir.path())?;
    first.stop().await?;

    let second = Home::boot(data_dir.path()).await?;
    assert_eq!(second.login, login);
    // A lamp that was set up before the restart comes back with what it
    // has stored.
    let (_lamp, _display) = a_lamp_is_switched(&second).await?;
    second.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nobody_connects_without_the_sign_in() -> TestResult {
    let data_dir = Scratch::new()?;
    let home = Home::boot(data_dir.path()).await?;
    let (name, password) = (home.login.name.clone(), home.login.password.clone());
    // All of the password but its last character.
    let almost = &password[..password.len() - 1];
    let refused = [
        None,
        Some((name.as_str(), "")),
        Some((name.as_str(), "not-the-password")),
        Some((name.as_str(), almost)),
        Some(("somebody", password.as_str())),
        Some(("", "")),
    ];
    for login in refused {
        // CONNACK with return code 0x04, bad user name or password (3.1.1
        // §3.2.2.3), then the end.
        let mut lamp = Device::connect(home.devices).await?;
        lamp.send(&lamp_connect(login)?).await?;
        lamp.expect_end_after(&[0x20, 0x02, 0x00, 0x04]).await?;
        // CONNACK with Reason Code 0x86, Bad User Name or Password, and no
        // properties (5.0 §3.2.2.2), then the end.
        let mut display = Device::connect(home.devices).await?;
        display.send(&display_connect(login)?).await?;
        display
            .expect_end_after(&[0x20, 0x03, 0x00, 0x86, 0x00])
            .await?;
    }
    // The right one still works.
    Device::lamp(&home).await?;
    home.stop().await
}

// ---- the home itself --------------------------------------------------------------------

/// A lamp as the adapter of its family sees it: it notes what the home asks
/// it for, and says by itself what it has done.
struct Lamp(mpsc::UnboundedSender<Command>);

impl Control for Lamp {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let asked = self.0.send(command);
        Box::pin(async move { asked.map_err(|_| ControlError::NotSupported) })
    }
}

/// Something of `domain` that is called `name`.
fn entity(domain: &str, name: &str) -> NewEntity {
    NewEntity {
        platform: "test".to_owned(),
        unique_id: name.to_owned(),
        domain: domain.to_owned(),
        name: name.to_owned(),
        device: None,
    }
}

/// Wait until the automation `id` has run `times` times and can run again: it
/// runs once at a time (`mode: single` in Home Assistant), so a button that is
/// pressed before that may have been pressed for nothing.
async fn has_run(core: &cave_home_hub::Home, id: &str, times: u64) -> TestResult {
    let (sender, mut over) = mpsc::unbounded_channel();
    let start = move |_: &Event| {
        let sender = sender.clone();
        tokio::spawn(async move { sender.send(()) });
    };
    let _listening = core.bus().async_listen_dyn("test", Arc::new(start));
    let mut run = None;
    while run != Some(times) {
        run = core.automations().get(id).map(|rule| rule.run_count);
        // A run is counted in its last step. The home core has one thread, so
        // that step is over when a new task has its turn.
        let data = json!({});
        let test = Event::new("test".to_owned(), data, EventOrigin::Local, Context::new());
        core.bus().fire(test);
        over.recv().await.ok_or("the home core has ended")?;
    }
    Ok(())
}

/// A lamp that is off and a button, and what the lamp is asked for.
struct LampAndButton {
    lamp: String,
    button: String,
    asked: mpsc::UnboundedReceiver<Command>,
}

impl LampAndButton {
    fn add_to(core: &cave_home_hub::Home) -> Result<Self, TestError> {
        let (sender, asked) = mpsc::unbounded_channel();
        let lamp = entity("light", "Lamp");
        let lamp = core.add_entity(lamp, Some(Arc::new(Lamp(sender))))?;
        let button = core.add_entity(entity("binary_sensor", "Button"), None)?;
        core.report(&lamp, "off", Attributes::new())?;
        Ok(Self {
            lamp,
            button,
            asked,
        })
    }

    /// Press the button three times: each time the automation `id` has to
    /// toggle the lamp.
    async fn expect_toggled(&mut self, core: &cave_home_hub::Home, id: &str) -> TestResult {
        let (on, off) = (Command::ON, Command::OFF);
        let asked_for = [(on.clone(), "on"), (off, "off"), (on, "on")];
        for (times, (expected, state)) in (1..).zip(asked_for) {
            core.report(&self.button, "on", Attributes::new())?;
            let command = within("the automation", self.asked.recv()).await?;
            assert_eq!(command, Some(expected));
            // The lamp does it and says so.
            core.report(&self.lamp, state, Attributes::new())?;
            core.report(&self.button, "off", Attributes::new())?;
            let run = has_run(core, id, times);
            within("the end of its run", run).await??;
        }
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_automation_toggles_a_lamp_from_a_state_change_event() -> TestResult {
    let data_dir = Scratch::new()?;
    let home = Home::boot(data_dir.path()).await?;
    let mut things = LampAndButton::add_to(&home.core)?;
    home.core.automations().add(serde_json::from_value(json!({
        "id": "button",
        "triggers": [{ "platform": "state", "entity_id": things.button, "to": "on" }],
        "actions": [{
            "action": "service",
            "domain": "light",
            "service": "toggle",
            "data": { "entity_id": things.lamp },
        }],
    }))?)?;
    things.expect_toggled(&home.core, "button").await?;
    // Everything else is as it was.
    let (_lamp, _display) = a_lamp_is_switched(&home).await?;
    home.stop().await
}

/// What a person writes in the file with the rules of the home.
const RULE: &str = r#"
- id: button
  alias: "The button switches the lamp"
  triggers:
    - trigger: state
      entity_id: binary_sensor.button
      to: "on"
  actions:
    - action: light.toggle
      target:
        entity_id: light.lamp
"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rule_from_the_file_toggles_a_lamp_after_every_start() -> TestResult {
    let data_dir = Scratch::new()?;
    // The third text has a mistake in it, and the home goes on with the rule
    // it had before.
    let mistake = RULE.replace("light.toggle", "light.stairs.toggle");
    for text in [RULE, RULE, &mistake] {
        std::fs::write(data_dir.path().join("automations.yaml"), text)?;
        let home = Home::boot(data_dir.path()).await?;
        let rule = home.core.automations().get("button");
        assert!(rule.is_some(), "the home does not follow the rule");
        // At the first start the lamp and the button are new to the home, and
        // come when it follows the rule already.
        let mut things = LampAndButton::add_to(&home.core)?;
        things.expect_toggled(&home.core, "button").await?;
        home.stop().await?;
    }
    Ok(())
}

/// What connects the devices to the home core has its turn before the rules:
/// these then find the devices there are.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whoever_is_given_the_home_core_has_it_before_the_rules() -> TestResult {
    let data_dir = Scratch::new()?;
    std::fs::write(data_dir.path().join("automations.yaml"), RULE)?;
    let hub = settings(NodeRole::Hub, data_dir.path());
    let mut config = runtime_config(ServeRole::Server, &hub)?;
    if let Some(messaging) = &mut config.device_messaging {
        messaging.bind_port = 0;
    }
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let mut followed = None;
    let started = |core: &cave_home_hub::Home| followed = Some(core.automations().list().len());
    let running =
        run_until_on_listeners_with_home(config, ports(listener, None), started, async {});
    within("a start and a stop", running).await??;
    assert_eq!(followed, Some(0));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restarted_hub_knows_its_names_and_rooms() -> TestResult {
    let data_dir = Scratch::new()?;
    let first = Home::boot(data_dir.path()).await?;
    let lamp = first.core.add_entity(entity("light", "Lamp"), None)?;
    let kitchen = first.core.areas().create("Kitchen")?;
    first.core.entities().rename(&lamp, Some("Ceiling"))?;
    first.core.entities().set_area(&lamp, Some(&kitchen.id))?;
    first.stop().await?;

    let second = Home::boot(data_dir.path()).await?;
    let state = second.core.states().get(&lamp).ok_or("no lamp")?;
    assert_eq!(state.name(), "Ceiling");
    assert_eq!(second.core.entities().area_of(&lamp), Some(kitchen));
    second.stop().await
}

/// Rules by the clock and by the sun ask the clock of the home, and that one is
/// not the clock of the computer if somebody has written something else.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_home_goes_by_the_time_zone_and_the_place_in_its_settings() -> TestResult {
    let data_dir = Scratch::new()?;
    let text = "homeassistant: {latitude: 35.68, longitude: 139.69, time_zone: Asia/Tokyo}\n";
    std::fs::write(data_dir.path().join("configuration.yaml"), text)?;
    let hub = Home::boot(data_dir.path()).await?;
    let clock = hub.core.clock();
    assert_eq!(clock.zone(), Some("Asia/Tokyo"));
    let place = clock.place().ok_or("it does not know where it is")?;
    assert!((place.latitude() - 35.68).abs() < 1e-9);
    hub.stop().await
}

/// The sun belongs to the home, and a KNX installation is a connected device,
/// which this part of a home may not have.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_home_without_connected_devices_has_the_sun_alone() -> TestResult {
    // Nobody listens there.
    let nobody = TcpListener::bind((own_address(), 0)).await?.local_addr()?;
    let text = format!(
        "homeassistant: {{latitude: 48.21, longitude: 16.37}}\nknx:\n  tunneling_tcp: {{host: \
         {}, port: {}}}\n  light: [{{name: Hall, address: 1/0/1}}]\n",
        nobody.ip(),
        nobody.port()
    );
    for (connected_devices, expected) in [
        (true, &["light.hall", "sun.sun", "zone.home"][..]),
        (false, &["sun.sun", "zone.home"]),
    ] {
        let data_dir = Scratch::new()?;
        std::fs::write(data_dir.path().join("configuration.yaml"), &text)?;
        let config = runtime_config(ServeRole::Server, &settings(NodeRole::Hub, data_dir.path()))?;
        let config = RuntimeConfig {
            connected_devices,
            ..config
        };
        let hub = Home::boot_as(config, data_dir.path()).await?;
        let states = hub.core.states().all(None);
        let mut known: Vec<String> = states.iter().map(|one| one.entity_id.clone()).collect();
        known.sort();
        assert_eq!(known, expected);
        hub.stop().await?;
    }
    Ok(())
}

/// What a node with these settings starts and stops again: whether it has a
/// home core.
async fn has_a_home_core(role: ServeRole, flags: &ConfigLayer) -> Result<bool, TestError> {
    let mut config = runtime_config(role, flags)?;
    if let Some(messaging) = &mut config.device_messaging {
        messaging.bind_port = 0;
    }
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let mut found = None;
    let running = run_until_on_listeners_with_home(
        config,
        ports(listener, None),
        |core: &cave_home_hub::Home| found = Some(core.clone()),
        async {},
    );
    within("a start and a stop", running).await??;
    if let Some(core) = &found {
        assert_eq!(core.areas().create("Hall"), Err(Refused::Stopped));
    }
    Ok(found.is_some())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_home_core_runs_where_the_household_starts_its_home() -> TestResult {
    let data_dir = Scratch::new()?;
    let hub = settings(NodeRole::Hub, data_dir.path());
    assert!(has_a_home_core(ServeRole::Server, &hub).await?);
    let secondary = settings(NodeRole::Secondary, data_dir.path());
    assert!(has_a_home_core(ServeRole::Server, &secondary).await?);
    // It does not need the port for the devices.
    let mut alone = hub.clone();
    alone.components = Some(BTreeSet::from([Component::Orchestration, Component::Core]));
    assert!(has_a_home_core(ServeRole::Server, &alone).await?);

    assert!(!has_a_home_core(ServeRole::Agent, &hub).await?);
    assert!(!has_a_home_core(ServeRole::Etcd, &hub).await?);
    let helper = settings(NodeRole::Ml, data_dir.path());
    assert!(!has_a_home_core(ServeRole::Server, &helper).await?);
    let mut without = hub;
    without.components = Some(BTreeSet::from([
        Component::Orchestration,
        Component::Broker,
    ]));
    assert!(!has_a_home_core(ServeRole::Server, &without).await?);
    Ok(())
}

/// Whatever a node keeps in the data folder, one program at a time does that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_node_with_files_does_not_start_when_its_folder_is_taken() -> TestResult {
    let data_dir = Scratch::new()?;
    let taken = DataFolder::take(data_dir.path())?;
    let hub = settings(NodeRole::Hub, data_dir.path());
    let hub_with = |part| {
        let mut flags = hub.clone();
        flags.components = Some(BTreeSet::from([Component::Orchestration, part]));
        flags
    };
    for flags in [
        &hub,
        &hub_with(Component::Core),
        &hub_with(Component::Broker),
    ] {
        let started = has_a_home_core(ServeRole::Server, flags).await;
        let error = started.err().ok_or("it has started")?;
        assert!(error.to_string().contains("another cave-home"), "{error}");
    }
    // Before anything was read or created.
    assert_eq!(std::fs::read_dir(data_dir.path())?.count(), 0);
    // These keep nothing in there.
    let helper = settings(NodeRole::Ml, data_dir.path());
    has_a_home_core(ServeRole::Agent, &hub).await?;
    has_a_home_core(ServeRole::Etcd, &hub).await?;
    has_a_home_core(ServeRole::Server, &helper).await?;
    drop(taken);
    assert!(has_a_home_core(ServeRole::Server, &hub).await?);
    Ok(())
}

// ---- where no device connects ---------------------------------------------------------

/// Start a node whose port for the devices is in use, by this test: it
/// starts only if it does not want that port.
async fn starts_without_a_port_for_devices(role: ServeRole, flags: &ConfigLayer) -> TestResult {
    let taken = TcpListener::bind("127.0.0.1:0").await?;
    let mut flags = flags.clone();
    flags.device_port = Some(taken.local_addr()?.port());
    let config = runtime_config(role, &flags)?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let api = listener.local_addr()?;
    let (stop, stopped) = oneshot::channel::<()>();
    let running = tokio::spawn(run_until_on_listeners(
        config,
        ports(listener, None),
        async {
            let _ = stopped.await;
        },
    ));
    let healthy = healthz(api).await?;
    assert!(healthy.starts_with("HTTP/1.1 200"), "{healthy}");
    let _ = stop.send(());
    within("the stop of the node", running).await???;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_hub_with_device_messaging_opens_a_port_for_devices() -> TestResult {
    let data_dir = Scratch::new()?;
    let hub = settings(NodeRole::Hub, data_dir.path());
    let helper = settings(NodeRole::Ml, data_dir.path());
    let mut without = hub.clone();
    without.components = Some(BTreeSet::from([Component::Orchestration, Component::Core]));

    starts_without_a_port_for_devices(ServeRole::Agent, &hub).await?;
    starts_without_a_port_for_devices(ServeRole::Etcd, &hub).await?;
    starts_without_a_port_for_devices(ServeRole::Server, &helper).await?;
    starts_without_a_port_for_devices(ServeRole::Server, &without).await?;
    // None of them made a sign-in either.
    assert!(!data_dir.path().join(FILE_NAME).exists());

    // The hub does want it.
    let refused = starts_without_a_port_for_devices(ServeRole::Server, &hub).await;
    assert!(refused.is_err());
    Ok(())
}

/// The home core has to be there for a page, and nothing else: whoever has no
/// devices sees an empty home.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_hub_with_a_home_core_has_a_page() -> TestResult {
    let data_dir = Scratch::new()?;
    // Whoever wants a page does not start: something else has its port.
    let taken = TcpListener::bind("127.0.0.1:0").await?;
    let on = |role, components: Option<&[Component]>| {
        let mut flags = settings(role, data_dir.path());
        flags.portal_port = taken.local_addr().ok().map(|address| address.port());
        flags.components = components.map(|components| components.iter().copied().collect());
        flags
    };
    let (foundation, core) = (Component::Orchestration, Component::Core);
    let hub = on(NodeRole::Hub, None);
    let without = [
        (ServeRole::Agent, hub.clone()),
        (ServeRole::Etcd, hub.clone()),
        (ServeRole::Server, on(NodeRole::Secondary, None)),
        (ServeRole::Server, on(NodeRole::Ml, None)),
        (
            ServeRole::Server,
            on(NodeRole::Hub, Some(&[foundation, core])),
        ),
        (
            ServeRole::Server,
            on(NodeRole::Hub, Some(&[foundation, Component::Portal])),
        ),
    ];
    for (role, flags) in &without {
        has_a_home_core(*role, flags).await?;
    }
    // None of them made a sign-in for the family either.
    assert!(!data_dir.path().join(FAMILY).exists());

    let alone = on(NodeRole::Hub, Some(&[foundation, core, Component::Portal]));
    for flags in [hub, alone] {
        let refused = has_a_home_core(ServeRole::Server, &flags).await;
        let error = refused.err().ok_or("it has started")?;
        assert!(error.to_string().contains("`--portal-port`"), "{error}");
    }
    Ok(())
}

// ---- a start that does not succeed ------------------------------------------------------

/// Run a hub that is expected not to start, and return why.
async fn start_is_refused(config: RuntimeConfig) -> Result<std::io::Error, TestError> {
    within(
        "the end of the start",
        run_until(config, std::future::pending()),
    )
    .await?
    .err()
    .ok_or_else(|| "the hub started".into())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_port_that_is_taken_stops_the_start_and_is_named() -> TestResult {
    let data_dir = Scratch::new()?;
    let hub = settings(NodeRole::Hub, data_dir.path());
    let taken = TcpListener::bind("127.0.0.1:0").await?;
    let port = taken.local_addr()?.port();

    // The port for the devices.
    let mut config = runtime_config(ServeRole::Server, &hub)?;
    config.bind_port = 0;
    if let Some(messaging) = &mut config.device_messaging {
        messaging.bind_port = port;
    }
    let error = start_is_refused(config).await?;
    assert_eq!(error.kind(), ErrorKind::AddrInUse);
    let message = error.to_string();
    assert!(message.contains(&port.to_string()), "{message}");
    assert!(message.contains("--device-port"), "{message}");

    // The port of the home itself.
    let mut config = runtime_config(ServeRole::Server, &hub)?;
    config.bind_port = port;
    if let Some(messaging) = &mut config.device_messaging {
        messaging.bind_port = 0;
    }
    let error = start_is_refused(config).await?;
    assert_eq!(error.kind(), ErrorKind::AddrInUse);
    let message = error.to_string();
    assert!(message.contains(&port.to_string()), "{message}");
    assert!(message.contains("--port"), "{message}");

    // The one of its page.
    let mut config = runtime_config(ServeRole::Server, &hub)?;
    config.bind_port = 0;
    if let Some(messaging) = &mut config.device_messaging {
        messaging.bind_port = 0;
    }
    if let Some(page) = &mut config.page {
        page.bind_port = port;
    }
    let error = start_is_refused(config).await?;
    assert_eq!(error.kind(), ErrorKind::AddrInUse);
    let message = error.to_string();
    assert!(message.contains(&port.to_string()), "{message}");
    assert!(message.contains("`--portal-port`"), "{message}");

    // None of these starts got as far as a sign-in.
    for file in [FILE_NAME, FAMILY] {
        assert!(!data_dir.path().join(file).exists(), "{file}");
    }
    Ok(())
}

/// One that others can read is not damaged, and somebody may have seen it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_in_that_cannot_be_used_stops_the_start() -> TestResult {
    // The one for the devices, and the one for the family.
    for file in [FILE_NAME, FAMILY] {
        a_file_open_to_others_stops_the_start(file).await?;
    }
    Ok(())
}

/// The home makes up another one, and the person can put the old one right.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_damaged_sign_in_is_put_aside_and_the_home_starts() -> TestResult {
    let data_dir = Scratch::new()?;
    let home = Home::boot(data_dir.path()).await?;
    let first = Login::read_from(data_dir.path())?;
    home.stop().await?;
    let (path, family) = (
        data_dir.path().join(FILE_NAME),
        data_dir.path().join(FAMILY),
    );
    for (number, content) in ["name: home\n", "name: home\npassword: too-short\n"]
        .into_iter()
        .enumerate()
    {
        std::fs::write(&path, content)?;
        std::fs::write(&family, content)?;
        let home = Home::boot(data_dir.path()).await?;
        let (_lamp, _display) = a_lamp_is_switched(&home).await?;
        assert_ne!(Login::read_from(data_dir.path())?, first);
        assert!(std::fs::read_to_string(&family)?.contains("password: "));
        home.stop().await?;
        let which = if number == 0 { "" } else { "-2" };
        for name in ["device-sign-in", "portal-sign-in"] {
            let aside = data_dir.path().join(format!("{name}.damaged{which}.txt"));
            assert_eq!(std::fs::read_to_string(aside)?, content);
        }
    }
    Ok(())
}

async fn a_file_open_to_others_stops_the_start(file: &str) -> TestResult {
    let data_dir = Scratch::new()?;
    let path = data_dir.path().join(file);
    std::fs::write(&path, "name: home\npassword: aaaa-aaaa-aaaa-aaaa\n")?;
    std::fs::set_permissions(&path, PermissionsExt::from_mode(0o644))?;
    let config = runtime_config(ServeRole::Server, &settings(NodeRole::Hub, data_dir.path()))?;
    let here = own_address();
    let api_listener = TcpListener::bind((here, 0)).await?;
    let device_listener = TcpListener::bind((here, 0)).await?;
    let (api, devices) = (api_listener.local_addr()?, device_listener.local_addr()?);
    let start = run_until_on_listeners(
        config,
        ports(api_listener, Some(device_listener)),
        std::future::pending(),
    );
    let error = within("the end of the start", start)
        .await?
        .err()
        .ok_or("the hub started")?;
    assert!(error.to_string().contains(file), "{error}");
    // Nothing of the hub is left running.
    TcpListener::bind(api).await?;
    TcpListener::bind(devices).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn names_and_rooms_of_a_newer_program_stop_the_start() -> TestResult {
    let data_dir = Scratch::new()?;
    let path = data_dir.path().join(cave_home_hub::FILE_NAME);
    std::fs::write(&path, "{ \"version\": 99 }")?;
    let config = runtime_config(ServeRole::Server, &settings(NodeRole::Hub, data_dir.path()))?;
    let here = own_address();
    let api_listener = TcpListener::bind((here, 0)).await?;
    let device_listener = TcpListener::bind((here, 0)).await?;
    let (api, devices) = (api_listener.local_addr()?, device_listener.local_addr()?);
    let mut started = false;
    let start = run_until_on_listeners_with_home(
        config,
        ports(api_listener, Some(device_listener)),
        |_: &cave_home_hub::Home| started = true,
        std::future::pending(),
    );
    let error = within("the end of the start", start)
        .await?
        .err()
        .ok_or("the hub started")?;
    assert!(!started);
    assert!(
        error.to_string().contains(&*path.to_string_lossy()),
        "{error}"
    );
    // Nothing of the hub is left running, and the file is as it was.
    TcpListener::bind(api).await?;
    TcpListener::bind(devices).await?;
    assert_eq!(std::fs::read_to_string(&path)?, "{ \"version\": 99 }");
    Ok(())
}

/// Without the names a rule may be about another device than before. So the
/// home starts, and its rules wait until a person has looked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn damaged_names_and_rooms_are_put_aside_and_the_rules_wait() -> TestResult {
    let data_dir = Scratch::new()?;
    let path = data_dir.path().join(cave_home_hub::FILE_NAME);
    let aside = data_dir.path().join("names-and-rooms.damaged.json");
    let rules = data_dir.path().join("automations.yaml");
    std::fs::write(
        rules,
        "- alias: Evening\n  triggers:\n    - trigger: time\n      at: \"20:00\"\n  actions:\n    \
         - action: light.turn_on\n      target:\n        entity_id: light.hall\n",
    )?;
    let damaged = "{ \"version\": 1, \"rooms\": [";
    std::fs::write(&path, damaged)?;
    // The second time nothing is damaged any more, and nobody has looked yet.
    for _ in 0..2 {
        let home = Home::boot(data_dir.path()).await?;
        assert_eq!(std::fs::read_to_string(&aside)?, damaged);
        assert_eq!(home.core.automations().list().len(), 0);
        home.stop().await?;
    }
    std::fs::remove_file(&aside)?;
    let home = Home::boot(data_dir.path()).await?;
    assert_eq!(home.core.automations().list().len(), 1);
    home.stop().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hub_that_cannot_save_names_and_rooms_stops_in_order_with_an_error() -> TestResult {
    let scratch = Scratch::new()?;
    let data_dir = scratch.path().join("home");
    let home = Home::boot(&data_dir).await?;
    let mut display = Device::display(&home).await?;
    // The folder is gone, and something else has its name.
    std::fs::remove_dir_all(&data_dir)?;
    std::fs::write(&data_dir, "")?;
    home.core.areas().create("Kitchen")?;

    let Home {
        api,
        devices,
        stop,
        running,
        ..
    } = home;
    let _ = stop.send(());
    display.expect_end_after(&[0xe0, 0x02, 0x8b, 0x00]).await?;
    let error = within("the stop of the hub", running)
        .await??
        .err()
        .ok_or("the hub stopped without an error")?;
    assert!(
        error.to_string().contains(cave_home_hub::FILE_NAME),
        "{error}"
    );
    TcpListener::bind(api).await?;
    TcpListener::bind(devices).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hub_that_ends_by_itself_stops_its_home_core_as_well() -> TestResult {
    // One of its three sockets cannot be used.
    let says = [
        "your home has stopped: its own network port can no longer be used",
        "your devices can no longer connect",
        "the page of your home",
    ];
    for (fails, says) in says.into_iter().enumerate() {
        let data_dir = Scratch::new()?;
        let config = runtime_config(ServeRole::Server, &settings(NodeRole::Hub, data_dir.path()))?;
        let mut sockets = Vec::new();
        for _ in 0..3 {
            sockets.push(TcpListener::bind("127.0.0.1:0").await?);
        }
        let (failing, address) = unusable_listener()?;
        sockets[fails] = failing;
        let mut sockets = sockets.into_iter();
        let listeners = Listeners {
            own: sockets.next().ok_or("no socket")?,
            devices: sockets.next(),
            page: sockets.next(),
        };
        let (sender, core) = oneshot::channel();
        let running = tokio::spawn(run_until_on_listeners_with_home(
            config,
            listeners,
            |core: &cave_home_hub::Home| {
                let _ = sender.send(core.clone());
            },
            std::future::pending(),
        ));
        let core = within("the start of the home core", core).await??;
        core.areas().create("Kitchen")?;
        std::net::UdpSocket::bind("127.0.0.1:0")?.send_to(b"hello", address)?;
        let ended = within("the end of the hub", running).await??;
        let error = ended.err().ok_or("the hub stopped without an error")?;
        let error = error.to_string();
        assert!(error.contains(says), "{error}");
        assert!(error.ends_with("restart your hub"), "{error}");
        // It has stopped in order: what it knew is saved.
        assert_eq!(core.areas().create("Hall"), Err(Refused::Stopped));
        assert!(data_dir.path().join(cave_home_hub::FILE_NAME).exists());
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hub_that_can_take_no_more_devices_stops_with_an_error() -> TestResult {
    let data_dir = Scratch::new()?;
    let config = runtime_config(ServeRole::Server, &settings(NodeRole::Hub, data_dir.path()))?;
    let api_listener = TcpListener::bind((own_address(), 0)).await?;
    let api = api_listener.local_addr()?;
    // A listener that fails as soon as something arrives: underneath is a
    // socket that takes datagrams and no connections.
    let socket = std::net::UdpSocket::bind("127.0.0.1:0")?;
    socket.set_nonblocking(true)?;
    let address = socket.local_addr()?;
    let failing = std::net::TcpListener::from(std::os::fd::OwnedFd::from(socket));
    let failing = TcpListener::from_std(failing)?;
    let running = tokio::spawn(run_until_on_listeners(
        config,
        ports(api_listener, Some(failing)),
        std::future::pending(),
    ));
    healthz(api).await?;
    std::net::UdpSocket::bind("127.0.0.1:0")?.send_to(b"hello", address)?;

    // Half a hub is not kept running: it stops in order, with an error.
    let error = within("the end of the hub", running)
        .await??
        .err()
        .ok_or("the hub stopped without an error")?;
    assert!(error.to_string().contains("your devices"), "{error}");
    TcpListener::bind(api).await?;
    Ok(())
}

/// A socket that takes datagrams and no connections, in the place of a
/// listener: `accept` fails with an error of the socket itself as soon as
/// something arrives at the address.
fn unusable_listener() -> Result<(TcpListener, SocketAddr), TestError> {
    let socket = std::net::UdpSocket::bind("127.0.0.1:0")?;
    socket.set_nonblocking(true)?;
    let address = socket.local_addr()?;
    let listener = std::net::TcpListener::from(std::os::fd::OwnedFd::from(socket));
    Ok((TcpListener::from_std(listener)?, address))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hub_whose_own_port_cannot_be_used_stops_with_an_error() -> TestResult {
    let data_dir = Scratch::new()?;
    let config = runtime_config(ServeRole::Server, &settings(NodeRole::Hub, data_dir.path()))?;
    let (failing, address) = unusable_listener()?;
    let device_listener = TcpListener::bind((own_address(), 0)).await?;
    let devices = device_listener.local_addr()?;
    let running = tokio::spawn(run_until_on_listeners(
        config,
        ports(failing, Some(device_listener)),
        std::future::pending(),
    ));
    std::net::UdpSocket::bind("127.0.0.1:0")?.send_to(b"hello", address)?;

    within("the end of the hub", running)
        .await??
        .err()
        .ok_or("the hub stopped without an error")?;
    // Device messaging has been stopped as well.
    TcpListener::bind(devices).await?;
    Ok(())
}

// ---- the order of a stop --------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_home_answers_while_a_stop_waits_for_a_device_that_does_not_read() -> TestResult {
    let data_dir = Scratch::new()?;
    let home = Home::boot(data_dir.path()).await?;
    let mut lamp = Device::lamp(&home).await?;
    lamp.send(&packet(
        0x82,
        &[&[0x00, 0x01], &field("stat/all"), &[0x00]],
    )?)
    .await?;
    lamp.expect(&[0x90, 0x03, 0x00, 0x01, 0x00]).await?;
    // From here on the lamp does not read. 12 messages of 1 MiB are on
    // their way to it: less than waits for a device at most, more than its
    // connection holds.
    let mut display = Device::display(&home).await?;
    let message = publish("stat/all", &vec![0x5a; 1024 * 1024]);
    for _ in 0..12 {
        display.send(&message).await?;
    }
    // The hub has taken all of them once PINGREQ is answered with PINGRESP
    // (5.0 §3.12, §3.13).
    display.send(&[0xc0, 0x00]).await?;
    display.expect(&[0xd0, 0x00]).await?;

    let Home {
        api,
        devices,
        page,
        core,
        stop,
        running,
        ..
    } = home;
    core.areas().create("Kitchen")?;
    let _ = stop.send(());
    // The display is disconnected: the devices are being stopped, and that
    // lasts as long as the lamp is given to read, five seconds.
    display.expect_end_after(&[0xe0, 0x02, 0x8b, 0x00]).await?;
    // The home core, which speaks to the devices, has stopped before them, and
    // the page, which shows the home, before that.
    assert_eq!(core.areas().create("Hall"), Err(Refused::Stopped));
    assert!(TcpStream::connect(page).await.is_err());
    // The data folder is not free before everything has.
    assert!(DataFolder::take(data_dir.path()).is_err());
    // One of them is for a hub that stops everything else at the same time
    // or before: its own port is closed by then.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let healthy = healthz(api).await?;
    assert!(healthy.starts_with("HTTP/1.1 200"), "{healthy}");
    assert!(!running.is_finished(), "nothing waited for the lamp");

    within("the stop of the hub", running).await???;
    TcpListener::bind(api).await?;
    TcpListener::bind(devices).await?;
    DataFolder::take(data_dir.path())?;
    drop(lamp);
    Ok(())
}
