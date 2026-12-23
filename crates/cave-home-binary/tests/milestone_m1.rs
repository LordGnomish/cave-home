// SPDX-License-Identifier: Apache-2.0
//! The beginning of the acceptance test of milestone M1 (ROADMAP.md): "a
//! fresh box boots, a Tasmota lamp pairs over MQTT, the Portal shows it, and
//! an automation can toggle it from a state-change event".
//!
//! What is covered so far: a fresh box boots with an empty data folder, and
//! a simulated lamp signs in and talks to another device through the hub.
//! The next steps have their place in [`Home`] (what a running hub offers)
//! and [`Device`] (what something in the household does).
//!
//! The hub is the real runtime with real sockets on free ports of
//! 127.0.0.1. The devices are simulated here: their packets are written out
//! in bytes from the packet layouts of the two OASIS Standards, "3.1.1"
//! (29 October 2014) and "5.0" (7 March 2019), and what they receive is
//! compared byte by byte. The topics are those of the public documentation
//! of Tasmota: `cmnd/…` for commands, `stat/…` for answers.
//!
//! No test expects anything to happen quickly: [`WAIT`] is the upper bound
//! of every step.

mod scratch;

use cave_home_binary::Component;
use cave_home_binary::cli::ServeRole;
use cave_home_binary::config::{Config, ConfigLayer, Layer, NodeRole};
use cave_home_binary::server::{RuntimeConfig, run_until, run_until_on_listeners};
use cave_home_binary::sign_in::FILE_NAME;
use scratch::Scratch;
use std::collections::BTreeSet;
use std::future::Future;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// Upper bound for any single step.
const WAIT: Duration = Duration::from_secs(60);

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
    flags
}

/// What `cave-home <role>` starts with these settings.
fn runtime_config(role: ServeRole, flags: &ConfigLayer) -> Result<RuntimeConfig, TestError> {
    let config = Config::resolve_standard(
        &ConfigLayer::empty(Layer::File),
        &ConfigLayer::empty(Layer::Env),
        flags,
    )?;
    Ok(RuntimeConfig::for_role(role, &config))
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

/// A running hub.
struct Home {
    /// Where the hub answers `/healthz`.
    api: SocketAddr,
    /// Where the devices connect.
    devices: SocketAddr,
    login: Login,
    stop: oneshot::Sender<()>,
    running: JoinHandle<std::io::Result<()>>,
}

impl Home {
    /// Boot a hub on free ports with its data in `data_dir`.
    async fn boot(data_dir: &Path) -> Result<Self, TestError> {
        let config = runtime_config(ServeRole::Server, &settings(NodeRole::Hub, data_dir))?;
        // Bound here, so that the test knows the ports.
        let api_listener = TcpListener::bind("127.0.0.1:0").await?;
        let device_listener = TcpListener::bind("127.0.0.1:0").await?;
        let api = api_listener.local_addr()?;
        let devices = device_listener.local_addr()?;
        let (stop, stopped) = oneshot::channel();
        let running = tokio::spawn(run_until_on_listeners(
            config,
            api_listener,
            Some(device_listener),
            async {
                let _ = stopped.await;
            },
        ));
        let healthy = healthz(api).await?;
        assert!(healthy.starts_with("HTTP/1.1 200"), "{healthy}");
        Ok(Self {
            api,
            devices,
            // Written before the hub answers anything.
            login: Login::read_from(data_dir)?,
            stop,
            running,
        })
    }

    /// Stop the hub and wait until it has stopped.
    async fn stop(self) -> TestResult {
        let _ = self.stop.send(());
        within("the stop of the hub", self.running).await???;
        // Both ports are free at once.
        TcpListener::bind(self.api).await?;
        TcpListener::bind(self.devices).await?;
        Ok(())
    }
}

/// The answer to `GET /healthz`.
async fn healthz(api: SocketAddr) -> Result<String, TestError> {
    within("/healthz", async {
        let mut stream = TcpStream::connect(api).await?;
        stream
            .write_all(b"GET /healthz HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n")
            .await?;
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
    let running = tokio::spawn(run_until_on_listeners(config, listener, None, async {
        let _ = stopped.await;
    }));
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

    // Neither start got as far as a sign-in.
    assert!(!data_dir.path().join(FILE_NAME).exists());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_in_that_cannot_be_used_stops_the_start() -> TestResult {
    let data_dir = Scratch::new()?;
    std::fs::write(data_dir.path().join(FILE_NAME), "name: home\n")?;
    let config = runtime_config(ServeRole::Server, &settings(NodeRole::Hub, data_dir.path()))?;
    let api_listener = TcpListener::bind("127.0.0.1:0").await?;
    let device_listener = TcpListener::bind("127.0.0.1:0").await?;
    let (api, devices) = (api_listener.local_addr()?, device_listener.local_addr()?);
    let start = run_until_on_listeners(
        config,
        api_listener,
        Some(device_listener),
        std::future::pending(),
    );
    let error = within("the end of the start", start)
        .await?
        .err()
        .ok_or("the hub started")?;
    assert!(error.to_string().contains(FILE_NAME), "{error}");
    // Nothing of the hub is left running.
    TcpListener::bind(api).await?;
    TcpListener::bind(devices).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hub_that_can_take_no_more_devices_stops_with_an_error() -> TestResult {
    let data_dir = Scratch::new()?;
    let config = runtime_config(ServeRole::Server, &settings(NodeRole::Hub, data_dir.path()))?;
    let api_listener = TcpListener::bind("127.0.0.1:0").await?;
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
        api_listener,
        Some(failing),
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
    let device_listener = TcpListener::bind("127.0.0.1:0").await?;
    let devices = device_listener.local_addr()?;
    let running = tokio::spawn(run_until_on_listeners(
        config,
        failing,
        Some(device_listener),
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
        stop,
        running,
        ..
    } = home;
    let _ = stop.send(());
    // The display is disconnected: the devices are being stopped, and that
    // lasts as long as the lamp is given to read, five seconds.
    display.expect_end_after(&[0xe0, 0x02, 0x8b, 0x00]).await?;
    // One of them is for a hub that stops everything else at the same time
    // or before: its own port is closed by then.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let healthy = healthz(api).await?;
    assert!(healthy.starts_with("HTTP/1.1 200"), "{healthy}");
    assert!(!running.is_finished(), "nothing waited for the lamp");

    within("the stop of the hub", running).await???;
    TcpListener::bind(api).await?;
    TcpListener::bind(devices).await?;
    drop(lamp);
    Ok(())
}
