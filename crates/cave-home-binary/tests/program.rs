// SPDX-License-Identifier: Apache-2.0
//! The program itself, `cave-home`, started as a person starts it: what it
//! prints and how it ends.

mod scratch;

use cave_home_binary::sign_in::FILE_NAME;
use scratch::Scratch;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

/// Words that stay out of what this program says about the devices of the
/// household (Charter §6.3, ADR-007, docs/ui-language.md).
const TECHNICAL: [&str; 6] = ["mqtt", "broker", "topic", "client", "credential", "token"];

/// `cave-home server` on 127.0.0.1 with its data in `data_dir`.
fn server(data_dir: &Path, port: u16, device_port: u16) -> Command {
    start("server", data_dir, port, device_port)
}

/// `cave-home <name>` on 127.0.0.1 with its data in `data_dir`.
fn start(name: &str, data_dir: &Path, port: u16, device_port: u16) -> Command {
    start_at(
        name,
        data_dir,
        (Ipv4Addr::LOCALHOST, port).into(),
        (Ipv4Addr::LOCALHOST, device_port).into(),
    )
}

/// `cave-home <name>` with the home's own port at `api`, the one for the
/// devices at `devices` and its data in `data_dir`.
fn start_at(name: &str, data_dir: &Path, api: SocketAddr, devices: SocketAddr) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cave-home"));
    command
        .args([name, "--bind", &api.ip().to_string()])
        .args(["--port", &api.port().to_string()])
        .args(["--device-bind", &devices.ip().to_string()])
        .args(["--device-port", &devices.port().to_string()])
        .arg("--data-dir")
        .arg(data_dir);
    command
}

/// Two ports nobody listens on at the moment.
fn free_ports() -> std::io::Result<(u16, u16)> {
    let one = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let other = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    Ok((one.local_addr()?.port(), other.local_addr()?.port()))
}

/// The program ended with a failing exit code. Returns what it said.
fn refused(output: &Output) -> String {
    assert!(!output.status.success(), "{:?}", output.status);
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn a_port_that_is_taken_ends_the_program_with_a_message() -> TestResult {
    let data_dir = Scratch::new()?;
    let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = taken.local_addr()?.port();
    let (free, _) = free_ports()?;
    let message = refused(&server(data_dir.path(), free, port).output()?);
    assert!(message.contains(&port.to_string()), "{message}");
    for word in TECHNICAL {
        assert!(!message.to_ascii_lowercase().contains(word), "{message}");
    }
    Ok(())
}

#[test]
fn one_port_for_both_ends_the_program_with_a_message() -> TestResult {
    let data_dir = Scratch::new()?;
    let message = refused(&server(data_dir.path(), 4321, 4321).output()?);
    assert!(message.contains("4321"), "{message}");
    assert!(message.contains("--device-port"), "{message}");
    // Nothing was begun.
    assert_eq!(fs::read_dir(data_dir.path())?.count(), 0);
    Ok(())
}

#[test]
fn a_sign_in_that_others_can_read_ends_the_program_with_a_message() -> TestResult {
    let data_dir = Scratch::new()?;
    let path = data_dir.path().join(FILE_NAME);
    let password = "acde-fhjk-mnpr-twxy-3473-acde";
    let content = format!("name: home\npassword: {password}\n");
    fs::write(&path, &content)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;

    let (port, device_port) = free_ports()?;
    let output = server(data_dir.path(), port, device_port).output()?;
    let message = refused(&output);
    assert!(message.contains(FILE_NAME), "{message}");
    assert!(!message.contains(password));
    assert!(!String::from_utf8_lossy(&output.stdout).contains(password));
    assert_eq!(fs::read_to_string(&path)?, content);
    Ok(())
}

#[test]
fn config_show_names_the_port_and_the_file_for_the_devices() -> TestResult {
    let output = Command::new(env!("CARGO_BIN_EXE_cave-home"))
        .args(["config", "show"])
        .output()?;
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout)?;
    assert!(text.contains("0.0.0.0:1883"), "{text}");
    assert!(text.contains(FILE_NAME), "{text}");
    Ok(())
}

#[test]
fn config_show_names_the_address_and_the_port_of_the_home_itself() -> TestResult {
    let output = Command::new(env!("CARGO_BIN_EXE_cave-home"))
        .args(["config", "show"])
        .output()?;
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout)?;
    assert!(text.contains("127.0.0.1:6443"), "{text}");
    Ok(())
}

/// What the program says when the home itself starts, with the file, and when
/// it has stopped.
const KEPT: &str = "what your home knows about its devices and rooms is kept in";
const SAVED: &str = "what your home knows about its devices and rooms is saved";

/// How often a start is tried again because another program took one of the
/// free ports in the meantime.
const ATTEMPTS: usize = 20;

#[test]
fn a_signal_stops_the_program_in_order_and_the_password_is_never_printed() -> TestResult {
    let data_dir = Scratch::new()?;
    for _ in 0..ATTEMPTS {
        let (port, device_port) = free_ports()?;
        let mut child = server(data_dir.path(), port, device_port)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdout = child.stdout.take().ok_or("no output")?;
        let mut stdout = BufReader::new(stdout);
        // Up to the line that says that devices can connect.
        let mut printed = String::new();
        let mut ready = None;
        while ready.is_none() {
            let mut line = String::new();
            if stdout.read_line(&mut line)? == 0 {
                break;
            }
            if line.contains("your devices can connect") {
                ready = line
                    .split_whitespace()
                    .find(|word| word.starts_with("127.0.0.1:"))
                    .map(str::to_owned);
            }
            printed.push_str(&line);
        }
        let Some(address) = ready else {
            // It ended before that: a port was taken after all.
            let message = refused(&child.wait_with_output()?);
            assert!(message.contains("already in use"), "{message}");
            continue;
        };
        // A device that has connected and not said anything yet.
        let mut device = TcpStream::connect(address)?;

        let killed = Command::new("kill")
            .args(["-s", "TERM", &child.id().to_string()])
            .status()?;
        assert!(killed.success());
        stdout.read_to_string(&mut printed)?;
        let output = child.wait_with_output()?;
        printed.push_str(&String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success(), "{:?}: {printed}", output.status);
        let mut rest = Vec::new();
        let _ = device.read_to_end(&mut rest);
        assert_eq!(rest, [0_u8; 0]);

        // Where the sign-in is, and not what it is.
        let path = data_dir.path().join(FILE_NAME);
        assert!(printed.contains(&*path.to_string_lossy()), "{printed}");
        let sign_in = fs::read_to_string(&path)?;
        let password = sign_in
            .lines()
            .find_map(|line| line.strip_prefix("password: "))
            .ok_or("no password in the file")?;
        assert!(!printed.contains(password));

        // The devices come after the parts they rely on, and go before them.
        // The home itself relies on the devices.
        let position = |text: &str| {
            printed
                .find(text)
                .ok_or_else(|| format!("`{text}` was not printed: {printed}"))
        };
        assert!(position("apiserver listening")? < position("your devices can connect")?);
        assert!(position("your devices can connect")? < position(KEPT)?);
        assert!(position(KEPT)? < position(SAVED)?);
        assert!(position(SAVED)? < position("your devices are disconnected")?);
        assert!(position("your devices are disconnected")? < position("apiserver drained")?);
        assert!(position("apiserver drained")? < position("home stopped cleanly")?);
        for line in printed.lines().filter(|line| line.contains("your devices")) {
            for word in TECHNICAL {
                assert!(!line.to_ascii_lowercase().contains(word), "{line}");
            }
        }
        return Ok(());
    }
    Err("no two free ports".into())
}

// ---- a program with room for few connections --------------------------------------

/// How many files the program may have open at the same time in the tests
/// below, network connections among them. It needs about a dozen to run.
const FILES: usize = 32;

/// Upper bound for any single step. No test expects anything to happen
/// quickly.
const WAIT: Duration = Duration::from_secs(60);

/// What the program says when it cannot take a connection to the home's own
/// port, and when it can again.
const CANNOT: &str = "cannot take new connections at the moment";
const CAN_AGAIN: &str = "can take new connections again";

/// `command`, started with a limit of `files` on the files it may have open.
fn with_open_files(files: usize, command: &Command) -> Command {
    let mut limited = Command::new("sh");
    limited
        .args(["-c", "ulimit -n \"$0\"; exec \"$@\" 2>&1"])
        .arg(files.to_string())
        .arg(command.get_program())
        .args(command.get_args());
    limited
}

/// The program, running with room for [`FILES`] open files. It is ended when
/// this is dropped.
struct Home {
    program: Child,
    /// Where it answers `/healthz`.
    api: SocketAddr,
    /// Where the devices connect.
    devices: SocketAddr,
    /// The name and the password of the devices' sign-in.
    login: (String, String),
    /// The lines it prints; the channel is closed when it has ended.
    lines: Receiver<String>,
    /// Those that have been read.
    printed: Vec<String>,
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = self.program.kill();
        let _ = self.program.wait();
    }
}

impl Home {
    /// `cave-home server` with its data in `data_dir`, as soon as devices can
    /// connect. Both ports are on 127.0.0.1.
    fn start(data_dir: &Path) -> Result<Self, TestError> {
        Self::start_at("server", data_dir, Ipv4Addr::LOCALHOST, Ipv4Addr::LOCALHOST)
    }

    /// [`Self::start`] for `cave-home <name>`, with the home's own port on the
    /// address `api` and the one for the devices on `devices`.
    fn start_at(
        name: &str,
        data_dir: &Path,
        api: Ipv4Addr,
        devices: Ipv4Addr,
    ) -> Result<Self, TestError> {
        for _ in 0..ATTEMPTS {
            let (port, device_port) = free_ports()?;
            let (api, devices) = ((api, port).into(), (devices, device_port).into());
            let mut program = with_open_files(FILES, &start_at(name, data_dir, api, devices))
                .stdout(Stdio::piped())
                .spawn()?;
            let stdout = program.stdout.take().ok_or("no output")?;
            let (sender, lines) = channel();
            thread::spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if sender.send(line).is_err() {
                        break;
                    }
                }
            });
            let mut home = Self {
                program,
                api,
                devices,
                login: (String::new(), String::new()),
                lines,
                printed: Vec::new(),
            };
            if let Err(error) = home.wait_for("your devices can connect") {
                // A port was taken after all.
                if home.printed.iter().any(|line| line.contains("in use")) {
                    continue;
                }
                return Err(error);
            }
            let sign_in = fs::read_to_string(data_dir.join(FILE_NAME))?;
            let value = |key: &str| {
                sign_in
                    .lines()
                    .find_map(|line| line.strip_prefix(key))
                    .map(str::to_owned)
                    .ok_or_else(|| format!("no line with `{key}`"))
            };
            home.login = (value("name: ")?, value("password: ")?);
            return Ok(home);
        }
        Err("no two free ports".into())
    }

    /// Read what the program prints up to a line with `text` in it.
    fn wait_for(&mut self, text: &str) -> TestResult {
        loop {
            let Ok(line) = self.lines.recv_timeout(WAIT) else {
                return Err(format!("`{text}` was not printed: {:#?}", self.printed).into());
            };
            let found = line.contains(text);
            self.printed.push(line);
            if found {
                return Ok(());
            }
        }
    }

    /// The program must not have ended.
    fn expect_running(&mut self) -> TestResult {
        self.program.try_wait()?.map_or(Ok(()), |status| {
            Err(format!("the program has ended: {status}").into())
        })
    }

    /// How many of its [`FILES`] the program has open (proc(5),
    /// `/proc/<pid>/fd`).
    fn open_files(&self) -> std::io::Result<usize> {
        let mut open = 0;
        for entry in fs::read_dir(format!("/proc/{}/fd", self.program.id()))? {
            let number = entry?.file_name().to_string_lossy().parse::<usize>();
            // One that was open before the limit was set may be above it.
            open += usize::from(number.is_ok_and(|number| number < FILES));
        }
        Ok(open)
    }

    /// Open more connections to `address` than the program has room for, and
    /// wait until it has no room left. Returns the connections.
    fn fill(&mut self, address: SocketAddr) -> Result<Vec<TcpStream>, TestError> {
        let mut connections = Vec::new();
        for _ in 0..2 * FILES {
            connections.push(TcpStream::connect(address)?);
        }
        let begun = Instant::now();
        while self.open_files()? < FILES {
            self.expect_running()?;
            if begun.elapsed() > WAIT {
                return Err("the program still has room for more connections".into());
            }
            thread::sleep(Duration::from_millis(5));
        }
        Ok(connections)
    }

    /// Wait until the program has closed the connections that are gone, and
    /// has room for a few new ones.
    fn wait_for_room(&mut self) -> TestResult {
        let begun = Instant::now();
        while self.open_files()? > FILES - 8 {
            self.expect_running()?;
            if begun.elapsed() > WAIT {
                return Err("the program has no room for new connections".into());
            }
            thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    /// A lamp that signs in under `client_id`.
    fn lamp(&self, client_id: &str) -> Result<Lamp, TestError> {
        // CONNECT, MQTT 3.1.1 (§3.1): protocol name, protocol level 4, flags
        // for user name, password and Clean Session, Keep Alive 0.
        let mut body = vec![0x00, 0x04, b'M', b'Q', b'T', b'T', 0x04, 0xc2, 0x00, 0x00];
        for text in [client_id, &self.login.0, &self.login.1] {
            body.extend(u16::try_from(text.len())?.to_be_bytes());
            body.extend(text.as_bytes());
        }
        // One byte of Remaining Length is enough for less than 128 bytes.
        let length = u8::try_from(body.len())?;
        assert!(length < 128, "{length}");
        let mut lamp = Lamp(connect(self.devices)?);
        lamp.0.write_all(&[&[0x10, length], &body[..]].concat())?;
        // CONNACK: Session Present 0, return code 0 (§3.2).
        lamp.expect([0x20, 0x02, 0x00, 0x00])?;
        Ok(lamp)
    }

    /// `GET /healthz` must be answered with 200.
    fn expect_healthy(&self) -> TestResult {
        let mut stream = connect(self.api)?;
        stream.write_all(b"GET /healthz HTTP/1.1\r\nHost: t\r\n\r\n")?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer)?;
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        Ok(())
    }

    /// Send the program SIGTERM, and expect it to stop in order. Returns
    /// everything it has printed.
    fn stop(mut self) -> Result<Vec<String>, TestError> {
        let killed = Command::new("kill")
            .args(["-s", "TERM", &self.program.id().to_string()])
            .status()?;
        assert!(killed.success());
        self.wait_for(SAVED)?;
        self.wait_for("your devices are disconnected")?;
        self.wait_for("apiserver drained")?;
        self.wait_for("home stopped cleanly")?;
        let status = self.program.wait()?;
        assert!(status.success(), "{status}");
        Ok(std::mem::take(&mut self.printed))
    }
}

/// A connection on which no wait is longer than [`WAIT`].
fn connect(address: SocketAddr) -> std::io::Result<TcpStream> {
    let stream = TcpStream::connect(address)?;
    stream.set_read_timeout(Some(WAIT))?;
    stream.set_write_timeout(Some(WAIT))?;
    Ok(stream)
}

/// A lamp that has signed in.
struct Lamp(TcpStream);

impl Lamp {
    /// The next bytes from the program must be `expected`.
    fn expect<const N: usize>(&mut self, expected: [u8; N]) -> TestResult {
        let mut received = [0_u8; N];
        self.0.read_exact(&mut received)?;
        assert_eq!(received, expected);
        Ok(())
    }

    /// PINGREQ must be answered with PINGRESP (§3.12, §3.13).
    fn expect_served(&mut self) -> TestResult {
        self.0.write_all(&[0xc0, 0x00])?;
        self.expect([0xd0, 0x00])
    }
}

#[test]
fn the_program_goes_on_when_more_devices_connect_than_it_has_room_for() -> TestResult {
    let data_dir = Scratch::new()?;
    let mut home = Home::start(data_dir.path())?;
    let mut first = home.lamp("first")?;

    let connections = home.fill(home.devices)?;
    // Some time in which the program finds that it has no room. How long
    // that takes is not what is tested: without it the rest holds as well.
    thread::sleep(Duration::from_millis(500));
    home.expect_running()?;
    // A device that is signed in is served all the while.
    first.expect_served()?;

    // The connections go, and a new device and the home's own port have
    // their turn.
    drop(connections);
    home.lamp("second")?.expect_served()?;
    home.expect_healthy()?;
    first.expect_served()?;
    home.expect_running()?;
    home.stop()?;
    Ok(())
}

#[test]
fn the_program_goes_on_when_its_own_port_has_no_room_and_says_so_once() -> TestResult {
    let data_dir = Scratch::new()?;
    let mut home = Home::start(data_dir.path())?;
    let mut first = home.lamp("first")?;

    let connections = home.fill(home.api)?;
    home.wait_for(CANNOT)?;
    home.expect_running()?;
    first.expect_served()?;

    drop(connections);
    home.expect_healthy()?;
    home.lamp("second")?.expect_served()?;
    first.expect_served()?;
    // The program may have looked for one more connection right after that of
    // `expect_healthy`, before it had closed those that are gone, and found
    // no room again. It says that it can take connections when it has taken
    // one since: here is one, now that there is room.
    home.wait_for_room()?;
    home.expect_healthy()?;
    home.wait_for(CAN_AGAIN)?;
    home.expect_running()?;

    // Each of the two lines once, in the words of the home.
    let printed = home.stop()?;
    let said: Vec<&String> = printed
        .iter()
        .filter(|line| line.contains("new connections"))
        .collect();
    assert_eq!(said.len(), 2, "{said:#?}");
    assert!(said[0].contains(CANNOT), "{said:#?}");
    assert!(said[1].contains(CAN_AGAIN), "{said:#?}");
    for line in said {
        for word in TECHNICAL {
            assert!(!line.to_ascii_lowercase().contains(word), "{line}");
        }
    }
    Ok(())
}

#[test]
fn a_signal_stops_the_program_in_order_while_it_has_no_room_for_connections() -> TestResult {
    let data_dir = Scratch::new()?;
    let mut home = Home::start(data_dir.path())?;
    let _to_the_home = home.fill(home.api)?;
    home.wait_for(CANNOT)?;
    let _to_the_devices = connect(home.devices)?;
    home.stop()?;
    Ok(())
}

// ---- the addresses of the two ports ------------------------------------------------------

#[test]
fn each_of_the_two_ports_is_on_an_address_of_its_own() -> TestResult {
    let (api, devices) = (Ipv4Addr::new(127, 0, 0, 2), Ipv4Addr::new(127, 0, 0, 3));
    let data_dir = Scratch::new()?;
    let home = Home::start_at("server", data_dir.path(), api, devices)?;
    home.expect_healthy()?;
    home.lamp("lamp")?.expect_served()?;
    // Neither port is open on the address of the other one, nor on all of
    // them: there would be no room for these two.
    TcpListener::bind((devices, home.api.port()))?;
    TcpListener::bind((api, home.devices.port()))?;
    home.stop()?;
    Ok(())
}

// ---- `run`, and its plan -----------------------------------------------------------------

/// Words for the parts under the hood, which a person who starts the home
/// does not know (Charter §6.3).
const UNDER_THE_HOOD: [&str; 5] = ["server", "node", "apiserver", "k3s", "etcd"];

#[test]
fn run_starts_the_home_and_keeps_it_running_until_it_is_told_to_stop() -> TestResult {
    let (here, data_dir) = (Ipv4Addr::LOCALHOST, Scratch::new()?);
    let mut home = Home::start_at("run", data_dir.path(), here, here)?;
    home.expect_healthy()?;
    let mut lamp = home.lamp("lamp")?;
    lamp.expect_served()?;
    home.expect_running()?;
    let printed = home.stop()?;

    // The first line is for the person who started it.
    let first = printed.first().ok_or("nothing was printed")?;
    assert!(first.contains("Starting your home"), "{first}");
    for word in UNDER_THE_HOOD {
        assert!(!first.to_ascii_lowercase().contains(word), "{first}");
    }
    Ok(())
}

#[test]
fn run_ends_as_server_does_when_the_home_cannot_start() -> TestResult {
    // An address no other test uses, so that a free port there stays free.
    let here = Ipv4Addr::new(127, 0, 0, 4);
    let listener = TcpListener::bind((here, 0))?;
    let taken = listener.local_addr()?;
    let free = TcpListener::bind((here, 0))?.local_addr()?;
    let other = TcpListener::bind((here, 0))?.local_addr()?;
    let (empty, damaged) = (Scratch::new()?, Scratch::new()?);
    fs::write(damaged.path().join(FILE_NAME), "name: home\n")?;
    let nameless = Scratch::new()?;
    fs::write(nameless.path().join(cave_home_hub::FILE_NAME), "")?;

    let cases = [
        ("the home's own port is taken", &empty, taken, free),
        ("the port for the devices is taken", &empty, free, taken),
        ("one port for both", &empty, free, free),
        ("port 0", &empty, (here, 0).into(), free),
        ("a damaged sign-in", &damaged, free, other),
        ("damaged names and rooms", &nameless, free, other),
    ];
    for (case, data_dir, api, devices) in cases {
        let run = start_at("run", data_dir.path(), api, devices).output()?;
        let server = start_at("server", data_dir.path(), api, devices).output()?;
        assert_eq!(run.status.code(), Some(1), "{case}");
        assert!(!run.stderr.is_empty(), "{case}");
        assert_eq!(run, server, "{case}");
    }
    Ok(())
}

#[test]
fn names_and_rooms_that_cannot_be_read_end_the_program_with_a_message() -> TestResult {
    let data_dir = Scratch::new()?;
    let path = data_dir.path().join(cave_home_hub::FILE_NAME);
    // An address no other test uses, so that a free port there stays free.
    let here = Ipv4Addr::new(127, 0, 0, 5);
    let api = TcpListener::bind((here, 0))?.local_addr()?;
    let devices = TcpListener::bind((here, 0))?.local_addr()?;
    for (content, reason) in [("rooms", "damaged"), ("{\"version\":2}", "newer version")] {
        fs::write(&path, content)?;
        let output = start_at("run", data_dir.path(), api, devices).output()?;
        let message = refused(&output);
        assert_eq!(output.status.code(), Some(1), "{message}");
        assert_eq!(message.lines().count(), 1, "{message}");
        assert!(message.contains(reason), "{message}");
        assert!(message.contains(&*path.to_string_lossy()), "{message}");
        for word in TECHNICAL.iter().chain(&UNDER_THE_HOOD) {
            assert!(!message.to_ascii_lowercase().contains(word), "{message}");
        }
        // Nothing of the home has run, and the file is for the person to
        // decide on.
        let printed = String::from_utf8(output.stdout)?;
        assert_eq!(printed.lines().count(), 1, "{printed}");
        assert_eq!(fs::read_to_string(&path)?, content);
    }
    Ok(())
}

/// Both of its ports are others, as the message about a port that is taken
/// advises. Only the folder is the same.
#[test]
fn a_second_home_on_the_same_data_folder_does_not_start() -> TestResult {
    let data_dir = Scratch::new()?;
    let localhost = Ipv4Addr::LOCALHOST;
    let mut first = Home::start_at("run", data_dir.path(), localhost, localhost)?;
    // An address no other test uses, so that a free port there stays free.
    let here = Ipv4Addr::new(127, 0, 0, 7);
    let api = TcpListener::bind((here, 0))?.local_addr()?;
    let devices = TcpListener::bind((here, 0))?.local_addr()?;
    let second = start_at("run", data_dir.path(), api, devices).output()?;
    let message = refused(&second);
    assert_eq!(second.status.code(), Some(1), "{message}");
    assert_eq!(message.lines().count(), 1, "{message}");
    assert!(message.contains("another cave-home"), "{message}");
    let folder = data_dir.path().to_string_lossy();
    assert!(message.contains(&*folder), "{message}");
    for word in TECHNICAL.iter().chain(&UNDER_THE_HOOD) {
        assert!(!message.to_ascii_lowercase().contains(word), "{message}");
    }
    // Nothing of it has run, and the first one does not mind.
    let printed = String::from_utf8(second.stdout)?;
    assert_eq!(printed.lines().count(), 1, "{printed}");
    first.expect_healthy()?;

    // Now it ends without a stop, as with a power cut. Nothing it has left is
    // in the way of the next one.
    first.program.kill()?;
    first.program.wait()?;
    let next = Home::start_at("run", data_dir.path(), localhost, localhost)?;
    next.expect_healthy()
}

/// What a person calls the parts of a hub, in the order they start.
const PARTS: [&str; 7] = [
    "Home foundation",
    "Device messaging",
    "Automations and rules",
    "Connected devices",
    "Cameras",
    "Voice control",
    "Home dashboard",
];

/// What `cave-home run --plan` prints for a home with its data in `data_dir`.
///
/// Both of its ports are taken all the while, by this test: a home that is
/// started ends at once, with a message.
fn plan(data_dir: &Path) -> Result<String, TestError> {
    let api = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let devices = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let output = start_at("run", data_dir, api.local_addr()?, devices.local_addr()?)
        .arg("--plan")
        .output()?;
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    Ok(String::from_utf8(output.stdout)?)
}

#[test]
fn the_plan_shows_the_parts_in_their_order_and_starts_nothing() -> TestResult {
    let scratch = Scratch::new()?;
    let data_dir = scratch.path().join("home");
    let text = plan(&data_dir)?;
    let mut lines = text.lines();
    for part in PARTS {
        // Each one below the one before.
        assert!(lines.any(|line| line.contains(part)), "{part}: {text}");
    }
    // No folder either, and so no sign-in in it.
    assert!(!data_dir.exists());
    Ok(())
}

#[test]
fn the_plan_marks_what_does_not_start_yet() -> TestResult {
    let scratch = Scratch::new()?;
    let text = plan(scratch.path())?;
    // A running home has these two and none of the others.
    let starts = ["Home foundation", "Device messaging"];
    for part in PARTS {
        let line = text
            .lines()
            .find(|line| line.contains(part))
            .ok_or_else(|| format!("no {part} in: {text}"))?;
        assert_eq!(
            line.contains("not ready yet"),
            !starts.contains(&part),
            "{line}"
        );
    }
    // It says how to start the home, with a command that there is.
    assert!(!text.contains("serve server"), "{text}");
    assert!(text.contains("`--plan`"), "{text}");
    Ok(())
}

#[test]
fn the_plan_of_settings_that_are_not_valid_is_a_message() -> TestResult {
    let scratch = Scratch::new()?;
    let output = start("run", scratch.path(), 0, 4002)
        .arg("--plan")
        .output()?;
    let message = refused(&output);
    assert_eq!(output.status.code(), Some(1));
    assert!(message.contains("port"), "{message}");
    assert!(output.stdout.is_empty(), "{output:?}");
    Ok(())
}

// ---- what a home says about other computers ----------------------------------------------

#[test]
fn a_home_for_this_computer_says_nothing_about_others() -> TestResult {
    let data_dir = Scratch::new()?;
    // All of 127.0.0.0/8 is this computer, not only 127.0.0.1.
    let own = Ipv4Addr::new(127, 0, 0, 2);
    let home = Home::start_at("run", data_dir.path(), own, Ipv4Addr::LOCALHOST)?;
    let printed = home.stop()?;
    assert!(
        !printed.iter().any(|line| line.contains("other computers")),
        "{printed:#?}"
    );
    Ok(())
}

// ---- commands that are not ready yet -----------------------------------------------------

#[test]
fn a_command_that_is_not_ready_yet_says_so_and_fails() -> TestResult {
    let scratch = Scratch::new()?;
    let copy = scratch.path().join("copy");
    let copy = copy.to_string_lossy();
    let invite = "invite-from-the-other-home";
    // The command, as it is typed, and what did not happen.
    let commands: [(&[&str], &str, &str); 6] = [
        (&["status"], "`status`", "nothing was changed"),
        (&["node", "list"], "`node list`", "nothing was changed"),
        (
            &["node", "join", invite],
            "`node join`",
            "nothing was changed",
        ),
        (&["backup"], "`backup`", "no copy was made"),
        (&["backup", &copy], "`backup`", "no copy was made"),
        (&["restore", &copy], "`restore`", "nothing was put back"),
    ];
    for (arguments, name, not_done) in commands {
        let output = Command::new(env!("CARGO_BIN_EXE_cave-home"))
            .args(arguments)
            .output()?;
        let message = refused(&output);
        assert_eq!(output.status.code(), Some(1), "{message}");
        assert!(output.stdout.is_empty(), "{output:?}");
        // One sentence that names the command and says what did not happen.
        assert_eq!(message.lines().count(), 1, "{message}");
        assert!(message.contains(name), "{message}");
        assert!(message.contains("not ready yet"), "{message}");
        assert!(message.contains(not_done), "{message}");
        // To start the home would not help.
        assert!(!message.contains("run"), "{message}");
        // An invitation is for the other home, and not for the log.
        assert!(!message.contains(invite), "{message}");
        for word in TECHNICAL.iter().chain(&["cluster", "k3s", "etcd"]) {
            assert!(!message.to_ascii_lowercase().contains(word), "{message}");
        }
    }
    // Nothing was made where the copy was to be.
    assert_eq!(fs::read_dir(scratch.path())?.count(), 0);
    Ok(())
}
