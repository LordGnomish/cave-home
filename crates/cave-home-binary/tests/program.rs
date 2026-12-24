// SPDX-License-Identifier: Apache-2.0
//! The program itself, `cave-home`, started as a person starts it: what it
//! prints and how it ends.

mod address;
mod ports;
mod scratch;

use address::own_address;
use cave_home_binary::sign_in::FILE_NAME;
use cave_home_binary::system;
use ports::free_port;
use scratch::Scratch;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Output, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

/// Words that stay out of what this program says about the devices of the
/// household (Charter §6.3, ADR-007, docs/ui-language.md).
/// The folder with what the home makes for its encrypted connections.
const CERTIFICATES: &str = "certificates";

const TECHNICAL: [&str; 6] = ["mqtt", "broker", "topic", "client", "credential", "token"];

/// The file with the sign-in for the people of the home.
const FAMILY: &str = "portal-sign-in.txt";
/// What the entities of the home are for. Every home has two of its own, about its
/// copies.
const ABILITIES: &str = "what-devices-can-do.json";

/// `cave-home <name>` with the home's own port at `api`, the one for the
/// devices at `devices` and its data in `data_dir`. The page of the home is on
/// a free port next to that for the devices. Without one the program says that
/// there is none: 0 is no port.
fn start_at(name: &str, data_dir: &Path, api: SocketAddr, devices: SocketAddr) -> Command {
    let page = free_port(devices.ip()).unwrap_or(0);
    let mut command = Command::new(env!("CARGO_BIN_EXE_cave-home"));
    command
        .args([name, "--bind", &api.ip().to_string()])
        .args(["--port", &api.port().to_string()])
        .args(["--device-bind", &devices.ip().to_string()])
        .args(["--device-port", &devices.port().to_string()])
        .args(["--portal-bind", &devices.ip().to_string()])
        .args(["--portal-port", &page.to_string()])
        .arg("--data-dir")
        .arg(data_dir);
    command
}

/// Two different ports on `address` that nobody listens on.
fn free_places(address: Ipv4Addr) -> std::io::Result<(SocketAddr, SocketAddr)> {
    let place = || free_port(address.into()).map(|port| (address, port).into());
    Ok((place()?, place()?))
}

/// What `command` has printed when it has ended by itself. One that goes on is
/// ended, and that is an error.
fn output_of(command: &mut Command) -> Result<Output, TestError> {
    let mut program = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let begun = Instant::now();
    while program.try_wait()?.is_none() {
        if begun.elapsed() > WAIT {
            program.kill()?;
            let output = program.wait_with_output()?;
            return Err(format!("it has not ended: {output:?}").into());
        }
        thread::sleep(Duration::from_millis(5));
    }
    Ok(program.wait_with_output()?)
}

/// How many lines the program says before it looks at the home: that it starts,
/// and what there is to say about the Linux of this computer.
fn before_the_home() -> usize {
    1 + usize::from(system::remark(&system::release()).is_some())
}

/// The program ended with a failing exit code. Returns what it said.
fn refused(output: &Output) -> String {
    assert!(!output.status.success(), "{:?}", output.status);
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn a_port_that_is_taken_ends_the_program_with_a_message() -> TestResult {
    let data_dir = Scratch::new()?;
    let (free, taken) = free_places(own_address())?;
    let _listener = TcpListener::bind(taken)?;
    let message = refused(&output_of(&mut start_at(
        "server",
        data_dir.path(),
        free,
        taken,
    ))?);
    assert!(message.contains(&taken.port().to_string()), "{message}");
    for word in TECHNICAL {
        assert!(!message.to_ascii_lowercase().contains(word), "{message}");
    }
    Ok(())
}

#[test]
fn one_port_for_both_ends_the_program_with_a_message() -> TestResult {
    let data_dir = Scratch::new()?;
    let one = (own_address(), 4321).into();
    let message = refused(&output_of(&mut start_at(
        "server",
        data_dir.path(),
        one,
        one,
    ))?);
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

    let (api, devices) = free_places(own_address())?;
    let output = output_of(&mut start_at("server", data_dir.path(), api, devices))?;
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
    // Warnings and errors of its parts are in the log of the home.
    let detail = text.lines().find(|line| line.starts_with("Detail:"));
    assert!(detail.is_some_and(|line| line.ends_with(" warn")), "{text}");
    Ok(())
}

/// What the program says when the home itself starts, with the file, and when
/// it has stopped.
const KEPT: &str = "what your home knows about its devices and rooms is kept in";
const SAVED: &str = "what your home knows about its devices and rooms is saved";

/// The program, as soon as devices can connect. Its output belongs to the test.
struct Started {
    program: Child,
    output: BufReader<ChildStdout>,
    /// What it has printed so far.
    printed: String,
    /// Where the devices connect.
    devices: SocketAddr,
}

impl Started {
    /// `cave-home server` with its data in `data_dir`. It also says what
    /// happens under the hood.
    fn server(data_dir: &Path) -> Result<Self, TestError> {
        let (api, devices) = free_places(own_address())?;
        let mut program = start_at("server", data_dir, api, devices)
            .args(["--log-level", "info"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut output = BufReader::new(program.stdout.take().ok_or("no output")?);
        let mut printed = String::new();
        while !printed.contains("your devices can connect") {
            if output.read_line(&mut printed)? == 0 {
                return Err(refused(&program.wait_with_output()?).into());
            }
        }
        assert!(printed.contains(&devices.to_string()), "{printed}");
        Ok(Self {
            program,
            output,
            printed,
            devices,
        })
    }
}

/// Ask `program` to end, as an init system does.
fn terminate(program: &Child) -> TestResult {
    send(program, "TERM")
}

/// Send `program` this signal.
fn send(program: &Child, signal: &str) -> TestResult {
    let killed = Command::new("kill")
        .args(["-s", signal, &program.id().to_string()])
        .status()?;
    assert!(killed.success());
    Ok(())
}

#[test]
fn a_signal_stops_the_program_in_order_and_the_password_is_never_printed() -> TestResult {
    let data_dir = Scratch::new()?;
    let mut home = Started::server(data_dir.path())?;
    // A device that has connected and not said anything yet.
    let mut device = TcpStream::connect(home.devices)?;

    terminate(&home.program)?;
    let mut printed = home.printed;
    home.output.read_to_string(&mut printed)?;
    let output = home.program.wait_with_output()?;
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
    // The same for the family.
    let path = data_dir.path().join(FAMILY);
    assert!(printed.contains(&*path.to_string_lossy()), "{printed}");
    let sign_in = fs::read_to_string(&path)?;
    let password = sign_in
        .lines()
        .find_map(|line| line.strip_prefix("password: "))
        .ok_or("no password in the file")?;
    assert!(!printed.contains(password));

    // The devices come after the parts they rely on, and go before them. The
    // home itself relies on the devices, and its page on the home.
    let position = |text: &str| {
        printed
            .find(text)
            .ok_or_else(|| format!("`{text}` was not printed: {printed}"))
    };
    assert!(position("apiserver listening")? < position("your devices can connect")?);
    assert!(position("your devices can connect")? < position(KEPT)?);
    assert!(position(KEPT)? < position("the page of your home is at")?);
    assert!(
        position("the page of your home is at")? < position("the page of your home is closed")?
    );
    assert!(position("the page of your home is closed")? < position(SAVED)?);
    assert!(position(SAVED)? < position("your devices are disconnected")?);
    assert!(position("your devices are disconnected")? < position("apiserver drained")?);
    assert!(position("apiserver drained")? < position("home stopped cleanly")?);
    for line in printed.lines().filter(|line| line.contains("your devices")) {
        for word in TECHNICAL {
            assert!(!line.to_ascii_lowercase().contains(word), "{line}");
        }
    }
    Ok(())
}

/// As in `cave-home run | tee log.txt`, where Ctrl-C ends `tee` as well: the
/// program has things to say, and nobody reads them.
#[test]
fn a_home_whose_log_nobody_reads_any_more_goes_on_and_stops_in_order() -> TestResult {
    let data_dir = Scratch::new()?;
    let home = Started::server(data_dir.path())?;
    drop(home.output);
    terminate(&home.program)?;
    let output = home.program.wait_with_output()?;
    assert_eq!(String::from_utf8(output.stderr)?, "");
    assert!(output.status.success(), "{:?}", output.status);
    Ok(())
}

/// Start a home that has more to say than a pipe can hold, and wait until it
/// answers although nobody reads that.
fn with_a_full_log(data_dir: &Path) -> Result<Child, TestError> {
    // Each of them is a line.
    let many: Vec<String> = (0..5000).map(|n| format!("number_{n}: 1\n")).collect();
    fs::write(data_dir.join("configuration.yaml"), many.concat())?;
    let (api, devices) = free_places(own_address())?;
    let mut command = start_at("run", data_dir, api, devices);
    until_it_answers(command.stdout(Stdio::piped()), api)
}

/// Start the home of `command`, and wait until it answers at `api`. Nobody
/// reads what it says.
fn until_it_answers(command: &mut Command, api: SocketAddr) -> Result<Child, TestError> {
    let mut program = command.spawn()?;
    let begun = Instant::now();
    let mut answer = String::new();
    while !answer.starts_with("HTTP/1.1 200") {
        if let Some(status) = program.try_wait()? {
            return Err(format!("it has ended: {status}").into());
        }
        if begun.elapsed() > WAIT {
            program.kill()?;
            return Err("it waits for whoever reads its log".into());
        }
        thread::sleep(Duration::from_millis(5));
        answer.clear();
        if let Ok(mut home) = connect(api) {
            write!(home, "GET /healthz HTTP/1.1\r\nHost: {api}\r\n\r\n")?;
            let _ = home.read_to_string(&mut answer);
        }
    }
    Ok(program)
}

/// The end waits a moment for whoever reads the last lines, and then it does not
/// wait any longer.
#[test]
fn a_log_that_nobody_reads_does_not_keep_a_home_from_its_end() -> TestResult {
    let data_dir = Scratch::new()?;
    let mut program = with_a_full_log(data_dir.path())?;
    let begun = Instant::now();
    terminate(&program)?;
    assert!(program.wait()?.success());
    // Sooner would mean that nobody could have read them.
    assert!(begun.elapsed() >= Duration::from_secs(2));
    Ok(())
}

/// A pipe holds a few hundred lines. Whoever reads them can be slow, or stopped
/// with Ctrl-S, and that is no reason for a lamp to stay dark.
#[test]
fn a_log_that_nobody_reads_for_a_while_holds_up_no_home() -> TestResult {
    let data_dir = Scratch::new()?;
    let mut program = with_a_full_log(data_dir.path())?;
    // Now somebody reads.
    let output = program.stdout.take().ok_or("no output")?;
    let reading = thread::spawn(move || {
        let lines = BufReader::new(output).lines().map_while(Result::ok);
        lines.collect::<Vec<String>>()
    });
    terminate(&program)?;
    let printed = reading.join().map_err(|_| "nobody could read it")?;
    assert!(program.wait()?.success());
    // Every line is there or counted, and hundreds at a time.
    let missing = printed.iter().filter_map(|line| {
        let line = line.strip_prefix("cave-home: ")?;
        line.split_once(" lines are missing here")?.0.parse().ok()
    });
    let missing: Vec<usize> = missing.collect();
    assert!((1..=2).contains(&missing.len()), "{missing:?}");
    let there = printed.iter().filter(|line| line.contains("`number_"));
    assert!(there.count() + missing.iter().sum::<usize>() >= 5000);
    let last = printed.last().ok_or("it said nothing")?;
    assert_eq!(last, "cave-home: home stopped cleanly");
    // The first ones are all there, in their order.
    for n in 0..500 {
        let line = format!("`number_{n}` yet");
        assert!(printed.iter().any(|one| one.ends_with(&line)), "{line}");
    }
    Ok(())
}

/// The window of its terminal is closed, or somebody sends the signal with
/// which other services read their settings again. For a home it is a stop.
#[test]
fn a_home_that_is_hung_up_stops_in_order() -> TestResult {
    let (here, data_dir) = (own_address(), Scratch::new()?);
    let home = Home::start_as(data_dir.path(), here, here, |api, devices| {
        let home = start_at("run", data_dir.path(), api, devices);
        // Also when the tests themselves are started with `nohup`.
        let mut command = Command::new("env");
        command.arg("--default-signal=HUP");
        command.arg(home.get_program()).args(home.get_args());
        command
    })?;
    home.stop_by("HUP")?;
    Ok(())
}

/// Whoever has started it with `nohup` wants it to go on without them.
#[test]
fn a_home_that_nobody_can_hang_up_goes_on() -> TestResult {
    let (here, data_dir) = (own_address(), Scratch::new()?);
    let mut home = Home::start_as(data_dir.path(), here, here, |api, devices| {
        limited(
            "trap '' HUP",
            &start_at("run", data_dir.path(), api, devices),
        )
    })?;
    let mut lamp = home.lamp("lamp")?;
    send(&home.program, "HUP")?;
    // A stop disconnects the lamp long before the last of these.
    for _ in 0..2000 {
        lamp.expect_served()?;
    }
    home.expect_running()?;
    home.stop()?;
    Ok(())
}

/// As with `cave-home run >> log.txt` on a full disk. Each of its lines is
/// lost, the first like all others, and nothing else.
#[test]
fn a_home_without_room_for_its_log_starts_and_stops_in_order() -> TestResult {
    for name in ["run", "agent"] {
        let data_dir = Scratch::new()?;
        let (api, devices) = free_places(own_address())?;
        let mut command = start_at(name, data_dir.path(), api, devices);
        let mut program = until_it_answers(into_a_full_disk(&mut command)?, api)?;
        terminate(&program)?;
        let status = program.wait()?;
        assert!(status.success(), "{name}: {status}");
    }
    // Nobody can read either why a home has not started. It ends as always.
    let damaged = Scratch::new()?;
    fs::write(damaged.path().join(cave_home_hub::FILE_NAME), "")?;
    let (api, devices) = free_places(own_address())?;
    let mut command = start_at("run", damaged.path(), api, devices);
    let status = into_a_full_disk(&mut command)?.status()?;
    assert_eq!(status.code(), Some(1), "{status}");
    Ok(())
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

/// `command`, started by a shell that has done `limits` before.
fn limited(limits: &str, command: &Command) -> Command {
    let mut limited = Command::new("sh");
    limited
        .args(["-c", &format!("{limits}; exec \"$0\" \"$@\" 2>&1")])
        .arg(command.get_program())
        .args(command.get_args());
    limited
}

/// `command`, started with a limit of `files` on the files it may have open.
fn with_open_files(files: usize, command: &Command) -> Command {
    limited(&format!("ulimit -n {files}"), command)
}

/// `command`, started as on a computer whose disk is full: it cannot write
/// anything into a file.
fn with_a_full_disk(command: &Command) -> Command {
    // The limit on the size of a file is an error only where its signal is
    // left out (setrlimit(2), RLIMIT_FSIZE).
    limited("trap '' XFSZ; ulimit -f 0", command)
}

/// `command`, with a file on a full disk for everything it says: there is room
/// for none of it (full(4)).
fn into_a_full_disk(command: &mut Command) -> std::io::Result<&mut Command> {
    let full = fs::OpenOptions::new().write(true).open("/dev/full")?;
    Ok(command.stdout(full.try_clone()?).stderr(full))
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
    /// connect. Both ports are on one address.
    fn start(data_dir: &Path) -> Result<Self, TestError> {
        let here = own_address();
        Self::start_at("server", data_dir, here, here)
    }

    /// [`Self::start`] for `cave-home <name>`, with the home's own port on the
    /// address `api` and the one for the devices on `devices`.
    fn start_at(
        name: &str,
        data_dir: &Path,
        api: Ipv4Addr,
        devices: Ipv4Addr,
    ) -> Result<Self, TestError> {
        Self::start_as(data_dir, api, devices, |api, devices| {
            with_open_files(FILES, &start_at(name, data_dir, api, devices))
        })
    }

    /// The home that `command` starts, given the addresses of its two ports.
    fn start_as(
        data_dir: &Path,
        api: Ipv4Addr,
        devices: Ipv4Addr,
        command: impl FnOnce(SocketAddr, SocketAddr) -> Command,
    ) -> Result<Self, TestError> {
        let (api, other) = free_places(api)?;
        let devices = (devices, other.port()).into();
        let mut program = command(api, devices).stdout(Stdio::piped()).spawn()?;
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
        home.wait_for("your devices can connect")?;
        let sign_in = fs::read_to_string(data_dir.join(FILE_NAME))?;
        let value = |key: &str| {
            sign_in
                .lines()
                .find_map(|line| line.strip_prefix(key))
                .map(str::to_owned)
                .ok_or_else(|| format!("no line with `{key}`"))
        };
        home.login = (value("name: ")?, value("password: ")?);
        Ok(home)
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
        let mut answer = [0_u8; 4];
        lamp.0.read_exact(&mut answer)?;
        if answer != [0x20, 0x02, 0x00, 0x00] {
            return Err(format!("the lamp is not let in: {answer:?}").into());
        }
        Ok(lamp)
    }

    /// `GET /healthz` must be answered with 200.
    fn expect_healthy(&self) -> TestResult {
        let mut stream = connect(self.api)?;
        let request = format!("GET /healthz HTTP/1.1\r\nHost: {}\r\n\r\n", self.api);
        stream.write_all(request.as_bytes())?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer)?;
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        Ok(())
    }

    /// Send the program SIGTERM, and expect it to stop in order. Returns
    /// everything it has printed.
    fn stop(self) -> Result<Vec<String>, TestError> {
        self.stop_by("TERM")
    }

    /// The same with another signal.
    fn stop_by(mut self, signal: &str) -> Result<Vec<String>, TestError> {
        send(&self.program, signal)?;
        self.wait_for(SAVED)?;
        self.wait_for("your devices are disconnected")?;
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

/// The lamps of a household have a name and a password already, from the home
/// they had before. Nobody has to type anything into them.
#[test]
fn the_devices_can_have_a_name_and_a_password_of_the_household() -> TestResult {
    let data_dir = Scratch::new()?;
    let path = data_dir.path().join(FILE_NAME);
    fs::write(&path, "name: Haus am See\npassword: 12 Lampen im Garten\n")?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    let mut home = Home::start(data_dir.path())?;
    let line = home.printed.last().ok_or("it said nothing")?;
    assert!(
        line.contains(", User Haus am See, and the password"),
        "{line}"
    );
    home.lamp("lamp")?.expect_served()?;
    // Nobody else gets in, the name of other homes included.
    let own = home.login.clone();
    for (name, password) in [("home", &*own.1), (&*own.0, "12 lampen im garten")] {
        home.login = (name.to_owned(), password.to_owned());
        assert!(home.lamp("lamp").is_err(), "{name} {password}");
    }
    let printed = home.stop()?;
    assert!(!printed.concat().contains(&own.1), "{printed:#?}");
    Ok(())
}

/// A person who has written a password into one of the two files that is too
/// short reads what a password needs, and which file it is.
#[test]
fn a_password_that_is_too_short_ends_the_program_with_what_to_do() -> TestResult {
    for (file, whose) in [(FILE_NAME, "your devices"), (FAMILY, "your family")] {
        let data_dir = Scratch::new()?;
        let path = data_dir.path().join(file);
        fs::write(&path, "name: us\npassword: 12345678\n")?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let (api, devices) = free_places(own_address())?;
        let output = output_of(&mut start_at("run", data_dir.path(), api, devices))?;
        let message = refused(&output);
        assert_eq!(output.status.code(), Some(1), "{message}");
        assert_eq!(message.lines().count(), 1, "{message}");
        let expected = format!(
            "the password for {whose} in `{}` is too short",
            path.display()
        );
        assert!(message.contains(&expected), "{message}");
        assert!(message.contains("15 to 64 characters"), "{message}");
        assert!(!message.contains("12345678"), "{message}");
        // The check says so before somebody starts the home again.
        let mut check = Command::new(env!("CARGO_BIN_EXE_cave-home"));
        check.args(["check-config", "--data-dir"]);
        let output = output_of(check.arg(data_dir.path()))?;
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(refused(&output).contains(&expected), "{output:?}");
    }
    Ok(())
}

/// The most likely slip of the first hour. The lamp tries again and again, and
/// the log says it once.
#[test]
fn a_lamp_with_a_wrong_password_is_one_line_in_the_log() -> TestResult {
    let data_dir = Scratch::new()?;
    let mut home = Home::start(data_dir.path())?;
    let right = home.login.clone();
    home.login.1 = right.1.replace('-', "");
    for _ in 0..3 {
        // CONNACK with return code 4 (§3.2.2.3).
        let refused = home.lamp("porch").err().ok_or("it was let in")?;
        assert!(refused.to_string().contains("[32, 2, 0, 4]"), "{refused}");
    }
    let typed = std::mem::replace(&mut home.login, right.clone());
    home.lamp("porch")?.expect_served()?;
    let printed = home.stop()?;
    let about: Vec<&String> = printed
        .iter()
        .filter(|line| line.contains("could not"))
        .collect();
    assert_eq!(
        about,
        [
            "cave-home: a device at 127.0.0.1 could not sign in to your home: its user name or its \
          password is wrong"
        ]
    );
    for private in [&typed.1, &right.1, "porch"] {
        assert!(!printed.iter().any(|line| line.contains(private)));
    }
    Ok(())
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
    let (api, devices) = (own_address(), own_address());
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
    let (here, data_dir) = (own_address(), Scratch::new()?);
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

/// Everything a person reads, for a home that starts for the first time, and
/// for one that has started before. On a computer whose Linux is older than what
/// a home is made for, that is one line of it. It is about what to do next, in the words
/// of the home, and fits on one screen.
#[test]
fn what_a_person_reads_from_the_start_to_the_stop() -> TestResult {
    let (here, data_dir) = (own_address(), Scratch::new()?);
    let file = |name: &str| data_dir.path().join(name).display().to_string();
    for sign_in in ["a new sign-in", "the sign-in"] {
        let mut home = Home::start_at("run", data_dir.path(), here, here)?;
        home.wait_for("the page of your home is at")?;
        let page = home.printed.last().and_then(|line| {
            let words = line.split_whitespace();
            words
                .into_iter()
                .find(|word| word.starts_with(&format!("http://{here}:")))
        });
        let page = page.ok_or("no address")?.to_owned();
        let devices = home.devices;
        let expected = [
            "Starting your home (Ctrl-C to stop)…".to_owned(),
            format!("{sign_in} for your devices is in {}", file(FILE_NAME)),
            format!(
                "your devices can connect to {devices} — in the settings of a device with \
                 Tasmota: Host {}, Port {}, User home, and the password from that file; one that can \
                 encrypt its connection takes port 8883",
                devices.ip(),
                devices.port()
            ),
            format!("{KEPT} {}", file(cave_home_hub::FILE_NAME)),
            format!(
                "your home follows no rules yet: it looks for them in {}",
                file(RULES)
            ),
            format!("{sign_in} for your family is in {}", file(FAMILY)),
            format!("the page of your home is at {page} — only this computer can open it"),
            "the page of your home is closed".to_owned(),
            SAVED.to_owned(),
            "your devices are disconnected".to_owned(),
            "home stopped cleanly".to_owned(),
        ];
        let mut expected = expected.to_vec();
        if let Some(remark) = system::remark(&system::release()) {
            expected.insert(1, remark);
        }
        let printed = home.stop()?;
        let mut printed = printed.iter().map(String::as_str);
        assert_eq!(printed.next(), Some(&*expected[0]));
        let lines: Vec<&str> = printed
            .map(|line| line.strip_prefix("cave-home: ").unwrap_or(line))
            .collect();
        assert_eq!(lines, expected[1..]);
    }
    Ok(())
}

#[test]
fn run_ends_as_server_does_when_the_home_cannot_start() -> TestResult {
    let here = own_address();
    let listener = TcpListener::bind((here, 0))?;
    let taken = listener.local_addr()?;
    let (free, other) = free_places(here)?;
    let (empty, damaged) = (Scratch::new()?, Scratch::new()?);
    fs::write(damaged.path().join(FILE_NAME), "name: home\n")?;
    let strangers = Scratch::new()?;
    fs::write(strangers.path().join(FAMILY), "name: family\n")?;
    let nameless = Scratch::new()?;
    fs::write(nameless.path().join(cave_home_hub::FILE_NAME), "")?;

    let cases = [
        ("the home's own port is taken", &empty, taken, free),
        ("the port for the devices is taken", &empty, free, taken),
        ("one port for both", &empty, free, free),
        ("port 0", &empty, (here, 0).into(), free),
        ("a damaged sign-in", &damaged, free, other),
        ("a damaged sign-in of the family", &strangers, free, other),
        ("damaged names and rooms", &nameless, free, other),
    ];
    for (case, data_dir, api, devices) in cases {
        let run = output_of(&mut start_at("run", data_dir.path(), api, devices))?;
        let server = output_of(&mut start_at("server", data_dir.path(), api, devices))?;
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
    let (api, devices) = free_places(own_address())?;
    let newer = format!("{{\"version\":{}}}", cave_home_hub::FILE_VERSION + 1);
    for (content, reason) in [
        ("rooms", "are damaged — "),
        ("{\n  \"version\": 1,\n}\n", "are damaged near line 3 — "),
        (&*newer, "newer version"),
    ] {
        fs::write(&path, content)?;
        let output = output_of(&mut start_at("run", data_dir.path(), api, devices))?;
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
        assert_eq!(printed.lines().count(), before_the_home(), "{printed}");
        assert_eq!(fs::read_to_string(&path)?, content);
    }
    Ok(())
}

/// Nobody can make a folder there, and the system says that something above it
/// is missing.
#[test]
fn a_data_folder_that_cannot_be_ends_the_program_with_a_message() -> TestResult {
    let path = Path::new("/proc/cave-home-data");
    let (api, devices) = free_places(own_address())?;
    let output = output_of(&mut start_at("run", path, api, devices))?;
    let message = refused(&output);
    assert_eq!(output.status.code(), Some(1), "{message}");
    assert_eq!(message.lines().count(), 1, "{message}");
    let expected = "the data folder `/proc/cave-home-data` cannot be written";
    assert!(message.contains(expected), "{message}");
    Ok(())
}

/// Both of its ports are others, as the message about a port that is taken
/// advises. Only the folder is the same.
#[test]
fn a_second_home_on_the_same_data_folder_does_not_start() -> TestResult {
    let data_dir = Scratch::new()?;
    let here = own_address();
    let mut first = Home::start_at("run", data_dir.path(), here, here)?;
    let (api, devices) = free_places(own_address())?;
    let second = output_of(&mut start_at("run", data_dir.path(), api, devices))?;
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
    assert_eq!(printed.lines().count(), before_the_home(), "{printed}");
    first.expect_healthy()?;

    // Now it ends without a stop, as with a power cut. Nothing it has left is
    // in the way of the next one.
    first.program.kill()?;
    first.program.wait()?;
    let next = Home::start_at("run", data_dir.path(), here, here)?;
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
    // Opened once and held: a program that another test starts at this moment
    // inherits a listener, and a port that is let go may still be in use.
    let address = own_address();
    let api = TcpListener::bind((address, 0))?;
    let devices = TcpListener::bind((address, 0))?;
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
    // A running home has these and none of the others.
    let starts = [
        "Home foundation",
        "Device messaging",
        "Automations and rules",
        "Connected devices",
        "Home dashboard",
    ];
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
    let here = own_address();
    let (api, devices) = ((here, 0).into(), (here, 4002).into());
    let output = start_at("run", scratch.path(), api, devices)
        .arg("--plan")
        .output()?;
    let message = refused(&output);
    assert_eq!(output.status.code(), Some(1));
    assert!(message.contains("port"), "{message}");
    assert!(output.stdout.is_empty(), "{output:?}");
    Ok(())
}

// ---- the rules in a file -----------------------------------------------------------------

/// The file with the rules of a home, in its data folder.
const RULES: &str = "automations.yaml";

/// A rule of a home of ours: the switch on the wall toggles the lamp at the
/// stairs.
fn rule(alias: &str) -> String {
    [
        &format!("- alias: \"{alias}\""),
        "  triggers:",
        "    - trigger: state",
        "      entity_id: switch.stairs",
        "      to: \"on\"",
        "  actions:",
        "    - action: light.toggle",
        "      target:",
        "        entity_id: light.stairs",
        "",
    ]
    .join("\n")
}

/// A data folder of a home that knows the lamp and the switch of [`rule`]
/// from before, and a room.
fn home_with_stairs() -> Result<Scratch, TestError> {
    let data_dir = Scratch::new()?;
    let known = data_dir.path().join(cave_home_hub::FILE_NAME);
    let content = r#"{ "version": 1, "rooms": [{ "id": "hall", "name": "Hall" }],
        "devices": [], "entities": [
        { "entity_id": "light.stairs", "platform": "test", "unique_id": "1", "name": "Stairs" },
        { "entity_id": "switch.stairs", "platform": "test", "unique_id": "2", "name": "Wall" }
    ] }"#;
    fs::write(&known, content)?;
    fs::set_permissions(&known, fs::Permissions::from_mode(0o600))?;
    Ok(data_dir)
}

/// What `cave-home run` says about rules, from its start to its stop, with
/// its data in `data_dir`.
fn about_rules(data_dir: &Path) -> Result<Vec<String>, TestError> {
    let here = own_address();
    lines_about_rules(Home::start_at("run", data_dir, here, here)?)
}

/// What `home` has said about rules when it has stopped.
fn lines_about_rules(home: Home) -> Result<Vec<String>, TestError> {
    let printed = home.stop()?;
    let lines: Vec<String> = printed
        .into_iter()
        .filter(|line| line.contains("rule") || line.contains("automations"))
        .collect();
    for line in &lines {
        assert!(line.starts_with("cave-home: "), "{line}");
        for word in TECHNICAL.iter().chain(&UNDER_THE_HOOD) {
            assert!(!line.to_ascii_lowercase().contains(word), "{line}");
        }
    }
    Ok(lines)
}

#[test]
fn a_home_without_a_file_for_rules_starts_and_says_where_it_would_be() -> TestResult {
    let data_dir = home_with_stairs()?;
    let path = data_dir.path().join(RULES);
    let said = about_rules(data_dir.path())?;
    assert_eq!(said.len(), 1, "{said:#?}");
    assert!(said[0].contains("follows no rules"), "{said:#?}");
    assert!(said[0].contains(&*path.to_string_lossy()), "{said:#?}");
    // The file is for a person to make.
    assert!(!path.exists());
    Ok(())
}

#[test]
fn a_home_says_how_many_rules_it_follows_after_every_start() -> TestResult {
    let turned_off = rule("In summer") + "  initial_state: false\n";
    let nothing = "# There is nothing here yet.\n";
    let texts = [
        (rule("Stairs"), "follows 1 rule from"),
        (rule("Stairs") + &rule("Attic"), "follows 2 rules from"),
        (rule("Stairs") + &turned_off, "follows 1 rule from"),
        (turned_off, "follows no rules"),
        (nothing.to_owned(), "follows no rules"),
        (String::new(), "follows no rules"),
    ];
    let data_dir = home_with_stairs()?;
    let path = data_dir.path().join(RULES);
    for (text, expected) in texts {
        fs::write(&path, &text)?;
        for _start in 0..2 {
            let said = about_rules(data_dir.path())?;
            assert_eq!(said.len(), 1, "{text}: {said:#?}");
            assert!(said[0].contains(expected), "{text}: {said:#?}");
            assert!(said[0].contains(&*path.to_string_lossy()), "{said:#?}");
            // A rule that is turned off is there, and does nothing.
            let is_off = text.contains("initial_state");
            assert_eq!(said[0].contains("turned off"), is_off, "{text}: {said:#?}");
            assert_eq!(fs::read_to_string(&path)?, text);
        }
    }
    Ok(())
}

#[test]
fn a_field_that_changes_nothing_is_one_line() -> TestResult {
    let data_dir = home_with_stairs()?;
    let text = rule("Stairs") + "  max: 4\n" + &rule("Attic") + "  max: 3\n";
    fs::write(data_dir.path().join(RULES), text)?;
    let said = about_rules(data_dir.path())?;
    assert_eq!(said.len(), 2, "{said:#?}");
    // Both of its lines, in the words of the reader.
    let note = format!("cave-home: {RULES}: `max` of a rule has no effect here (lines 10, 20)");
    assert_eq!(said[0], note);
    assert!(said[1].contains("follows 2 rules from"), "{said:#?}");
    Ok(())
}

/// The home runs and follows none of the rules in the file at `path`, and the
/// last of the lines in `said` says so, and what to do.
fn expect_no_rules_until_corrected(said: &[String], path: &Path) -> TestResult {
    let last = said.last().ok_or("nothing about rules")?;
    assert!(last.contains("follows no rules until"), "{said:#?}");
    expect_what_to_do(last, path);
    Ok(())
}

/// `line` says what to do about the file at `path`.
fn expect_what_to_do(line: &str, path: &Path) {
    // Whoever reads this in the log of the system is not the user the home
    // runs as.
    let command = format!("`sudo cave-home check-automations {}`", path.display());
    assert!(line.contains(&command), "{line}");
    assert!(line.contains("start your home again"), "{line}");
}

#[test]
fn a_file_with_slips_stops_no_home_and_every_slip_is_a_line() -> TestResult {
    let data_dir = home_with_stairs()?;
    let path = data_dir.path().join(RULES);
    let slips = rule("Stairs")
        .replace("triggers", "trigers")
        .replace("target", "targets");
    fs::write(&path, rule("Attic") + &slips)?;
    let said = about_rules(data_dir.path())?;
    assert_eq!(
        said[..2],
        [
            "cave-home: automations.yaml, line 11, rule \"Stairs\": `trigers` is not a field of a \
             rule; did you mean `triggers`?",
            "cave-home: automations.yaml, line 17, rule \"Stairs\": `targets` is not a field of an \
             `action` step; did you mean `target`?",
        ]
    );
    // Nor does it follow the rule without a slip.
    assert_eq!(said.len(), 3, "{said:#?}");
    expect_no_rules_until_corrected(&said, &path)
}

/// Puts something in the place of the file with the rules.
type Put = fn(&Path) -> std::io::Result<()>;

#[test]
fn a_file_that_cannot_be_read_stops_no_home_and_is_one_line() -> TestResult {
    let cases: [(&str, Put, &str); 6] = [
        ("a folder", |path| fs::create_dir(path), "is not a file"),
        // Whoever opened it would wait for somebody who writes.
        (
            "a pipe",
            |path| Command::new("mkfifo").arg(path).status().map(|_| ()),
            "is not a file",
        ),
        (
            "a link to itself",
            |path| std::os::unix::fs::symlink(path, path),
            "cannot be read",
        ),
        // What editors write in Turkey without UTF-8, and `Unicode` text of
        // Windows.
        (
            "ISO 8859-9",
            |path| fs::write(path, b"# Kap\xfd\n- alias: Ak\xfeam\n"),
            "line 1: ",
        ),
        (
            "a letter further down",
            |path| fs::write(path, b"# Stairs\n\n- alias: Ak\xfeam\n"),
            "line 3: ",
        ),
        (
            "UTF-16",
            |path| fs::write(path, b"\xff\xfe-\0 \0a\0:\0 \0b\0\n\0"),
            "line 1: ",
        ),
    ];
    for (what, put, expected) in cases {
        let data_dir = home_with_stairs()?;
        let path = data_dir.path().join(RULES);
        put(&path)?;
        let said = about_rules(data_dir.path())?;
        assert_eq!(said.len(), 2, "{what}: {said:#?}");
        assert!(said[0].contains(RULES), "{what}: {said:#?}");
        assert!(said[0].contains(expected), "{what}: {said:#?}");
        if expected.starts_with("line") {
            assert!(said[0].contains("UTF-8"), "{what}: {said:#?}");
        }
        expect_no_rules_until_corrected(&said, &path)?;
    }
    Ok(())
}

#[test]
fn the_largest_file_is_followed_and_nothing_beyond_it_is_read() -> TestResult {
    const LARGEST: usize = 1024 * 1024;
    let data_dir = home_with_stairs()?;
    let path = data_dir.path().join(RULES);
    let mut text = String::new();
    let mut count = 0;
    loop {
        let next = rule(&format!("Stairs {}", count + 1));
        if text.len() + next.len() >= LARGEST {
            break;
        }
        text += &next;
        count += 1;
    }
    // A remark takes the rest.
    text.push('#');
    text.extend(std::iter::repeat_n('.', LARGEST - text.len()));
    assert_eq!(text.len(), LARGEST);
    fs::write(&path, &text)?;
    let said = about_rules(data_dir.path())?;
    assert_eq!(said.len(), 1, "{said:#?}");
    let expected = format!("follows {count} rules from");
    assert!(said[0].contains(&expected), "{said:#?}");

    // One byte more, a letter of two bytes that stands on the limit, and so
    // much that no computer would hold it.
    let two_bytes = text[..LARGEST - 1].to_owned() + "é";
    let here = own_address();
    for (content, size) in [
        (text + ".", LARGEST + 1),
        (two_bytes, LARGEST + 1),
        (String::new(), 1 << 40),
    ] {
        let data_dir = home_with_stairs()?;
        let path = data_dir.path().join(RULES);
        fs::write(&path, content)?;
        fs::OpenOptions::new()
            .write(true)
            .open(&path)?
            .set_len(u64::try_from(size)?)?;
        // A program that read all of it would end before the computer has a
        // problem: it has 4 GiB to itself, address space and not memory.
        let home = Home::start_as(data_dir.path(), here, here, |api, devices| {
            let run = start_at("run", data_dir.path(), api, devices);
            limited("ulimit -v 4194304", &run)
        })?;
        let said = lines_about_rules(home)?;
        assert_eq!(said.len(), 2, "{size}: {said:#?}");
        assert!(said[0].contains("up to 1048576 bytes"), "{said:#?}");
        expect_no_rules_until_corrected(&said, &path)?;
    }
    Ok(())
}

/// Somebody finds out in the evening that the computer goes by the time of
/// Greenwich, and puts that right. Nobody has to start the home again.
#[test]
fn a_home_goes_by_the_time_zone_that_somebody_has_put_right() -> TestResult {
    let (here, data_dir, computer) = (own_address(), Scratch::new()?, Scratch::new()?);
    // `TZ` can name a link such as `/etc/localtime`.
    let link = computer.path().join("localtime");
    let put_right = |zone: &str| {
        let new = computer.path().join("new");
        symlink(format!("/usr/share/zoneinfo/{zone}"), &new)?;
        fs::rename(new, &link)
    };
    put_right("Etc/UTC")?;
    let mut home = Home::start_as(data_dir.path(), here, here, |api, devices| {
        let mut command = start_at("run", data_dir.path(), api, devices);
        command.env("TZ", format!(":{}", link.display()));
        command
    })?;
    put_right("Asia/Kathmandu")?;
    home.wait_for("time zone")?;
    let said = home.printed.last().cloned().ok_or("it said nothing")?;
    let expected = "cave-home: the time zone of this computer has changed: it is ";
    assert!(said.starts_with(expected), "{said}");
    let expected = " now in Asia/Kathmandu, and your rules go by that — start your home again so \
                    that schedules and what it counts by the day do too";
    assert!(said.ends_with(expected), "{said}");
    let printed = home.stop()?;
    let about = printed.iter().filter(|line| line.contains("time zone"));
    assert_eq!(about.count(), 1, "{printed:#?}");
    Ok(())
}

// ---- a mistake in the file, and the rules from before ------------------------------------

/// The copy the home keeps of the last rules without a mistake.
const COPY: &str = "automations.last-good.yaml";

/// [`rule`] with a slip in its second line.
fn slip(alias: &str) -> String {
    rule(alias).replace("triggers", "trigers")
}

/// The names of everything in `folder`.
fn names_in(folder: &Path) -> std::io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(folder)? {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    Ok(names)
}

/// The home follows `count` rules that it had before, and the last of the
/// lines in `said` says so, where they are, and what to do.
fn expect_the_rules_from_before(said: &[String], data_dir: &Path, count: &str) -> TestResult {
    let last = said.last().ok_or("nothing about rules")?;
    assert!(last.contains(&format!("follows the {count} ")), "{said:#?}");
    let copy = data_dir.join(COPY);
    assert!(last.contains(&*copy.to_string_lossy()), "{said:#?}");
    expect_what_to_do(last, &data_dir.join(RULES));
    Ok(())
}

#[test]
fn after_a_mistake_the_home_follows_the_rules_from_before() -> TestResult {
    let data_dir = home_with_stairs()?;
    let path = data_dir.path().join(RULES);
    let copy = data_dir.path().join(COPY);
    // Of two texts without a mistake it is the later one.
    for text in [rule("Attic"), rule("Stairs") + &rule("Hall")] {
        fs::write(&path, &text)?;
        assert_eq!(about_rules(data_dir.path())?.len(), 1);
        assert_eq!(fs::read_to_string(&copy)?, text);
    }
    let before = fs::read(&copy)?;
    let mistakes: [(Vec<u8>, usize, &str); 4] = [
        ((rule("Attic") + &slip("Hall")).into_bytes(), 1, "line 11"),
        ((slip("Attic") + &slip("Hall")).into_bytes(), 2, "line 2"),
        (b"- alias: Ak\xfeam\n".to_vec(), 1, "UTF-8"),
        (vec![b'#'; 1024 * 1024 + 1], 1, "too much text"),
    ];
    for (text, lines, expected) in mistakes {
        fs::write(&path, &text)?;
        for _start in 0..2 {
            let said = about_rules(data_dir.path())?;
            assert_eq!(said.len(), lines + 1, "{said:#?}");
            assert!(said[0].contains(expected), "{said:#?}");
            expect_the_rules_from_before(&said, data_dir.path(), "2 rules")?;
            assert_eq!(fs::read(&copy)?, before);
            assert_eq!(fs::read(&path)?, text);
        }
    }
    // Something else in the place of the file is no different.
    fs::remove_file(&path)?;
    fs::create_dir(&path)?;
    let said = about_rules(data_dir.path())?;
    expect_the_rules_from_before(&said, data_dir.path(), "2 rules")?;
    // The file is all right again.
    fs::remove_dir(&path)?;
    fs::write(&path, rule("Attic"))?;
    let said = about_rules(data_dir.path())?;
    assert_eq!(said.len(), 1, "{said:#?}");
    assert!(said[0].contains("follows 1 rule from"), "{said:#?}");
    assert_eq!(fs::read_to_string(&copy)?, rule("Attic"));
    Ok(())
}

#[test]
fn the_copy_is_for_its_owner_only_and_written_when_the_text_has_changed() -> TestResult {
    let data_dir = home_with_stairs()?;
    let path = data_dir.path().join(RULES);
    let copy = data_dir.path().join(COPY);
    // A person can let others read the file, and what an interrupted start
    // has left behind is in nobody's way.
    fs::write(&path, rule("Stairs"))?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
    let unfinished = data_dir.path().join(format!(".{COPY}.unfinished"));
    fs::write(&unfinished, "- alias: St")?;
    let start = || -> Result<(u64, u32), TestError> {
        assert_eq!(about_rules(data_dir.path())?.len(), 1);
        assert_eq!(fs::read(&copy)?, fs::read(&path)?);
        let names = [
            COPY,
            RULES,
            CERTIFICATES,
            FILE_NAME,
            cave_home_hub::FILE_NAME,
            FAMILY,
            ABILITIES,
        ];
        assert_eq!(names_in(data_dir.path())?, names);
        let found = fs::metadata(&copy)?;
        // Another file has another number.
        Ok((found.ino(), found.permissions().mode() & 0o7777))
    };
    let (first, mode) = start()?;
    assert_eq!(mode, 0o600);
    assert_eq!(start()?, (first, 0o600));
    // It is made private again, and follows the text.
    fs::set_permissions(&copy, fs::Permissions::from_mode(0o644))?;
    let (private, mode) = start()?;
    assert_ne!(private, first);
    assert_eq!(mode, 0o600);
    fs::write(&path, rule("Hallway"))?;
    let (changed, mode) = start()?;
    assert_ne!(changed, private);
    assert_eq!(mode, 0o600);
    Ok(())
}

#[test]
fn without_a_file_or_a_rule_in_it_the_home_follows_none_and_keeps_the_copy() -> TestResult {
    let data_dir = home_with_stairs()?;
    let path = data_dir.path().join(RULES);
    let copy = data_dir.path().join(COPY);
    fs::write(&path, rule("Stairs"))?;
    about_rules(data_dir.path())?;
    let without: [Put; 3] = [
        |path| fs::write(path, ""),
        |path| fs::write(path, "# None at the moment.\n[]\n"),
        |path| fs::remove_file(path),
    ];
    for change in without {
        change(&path)?;
        let said = about_rules(data_dir.path())?;
        assert_eq!(said.len(), 1, "{said:#?}");
        assert!(said[0].contains("follows no rules"), "{said:#?}");
        // The person may not have meant it.
        assert!(said[0].contains(&*path.to_string_lossy()), "{said:#?}");
        let back = format!("`sudo cp {} {}`", copy.display(), path.display());
        assert!(said[0].contains(&back), "{said:#?}");
        assert_eq!(fs::read_to_string(&copy)?, rule("Stairs"));
    }
    Ok(())
}

#[test]
fn a_copy_that_cannot_be_used_is_a_line_and_stops_no_home() -> TestResult {
    let copies: [Put; 3] = [
        |path| fs::write(path, slip("Stairs")),
        |path| fs::create_dir(path),
        |path| std::os::unix::fs::symlink(path, path),
    ];
    for put in copies {
        let data_dir = home_with_stairs()?;
        let path = data_dir.path().join(RULES);
        fs::write(&path, slip("Stairs") + &slip("Hall"))?;
        put(&data_dir.path().join(COPY))?;
        let said = about_rules(data_dir.path())?;
        assert_eq!(said.len(), 4, "{said:#?}");
        assert!(said[2].contains(COPY), "{said:#?}");
        expect_no_rules_until_corrected(&said, &path)?;
    }
    Ok(())
}

#[test]
fn a_copy_that_cannot_be_written_is_a_line_and_stops_no_home() -> TestResult {
    let data_dir = home_with_stairs()?;
    let here = own_address();
    // The first start writes the sign-in for the devices.
    about_rules(data_dir.path())?;
    fs::write(data_dir.path().join(RULES), rule("Stairs"))?;
    let home = Home::start_as(data_dir.path(), here, here, |api, devices| {
        with_a_full_disk(&start_at("run", data_dir.path(), api, devices))
    })?;
    let said = lines_about_rules(home)?;
    assert_eq!(said.len(), 2, "{said:#?}");
    assert!(said[0].contains(COPY), "{said:#?}");
    assert!(said[1].contains("follows 1 rule from"), "{said:#?}");
    // Nothing that looks like the rules is left.
    let names = [
        RULES,
        CERTIFICATES,
        FILE_NAME,
        cave_home_hub::FILE_NAME,
        FAMILY,
        ABILITIES,
    ];
    assert_eq!(names_in(data_dir.path())?, names);
    Ok(())
}

// ---- rules about something the home does not have ----------------------------------------

/// What a home says when it does not know an entity.
const UNKNOWN: &str = "yet — check the name, `cave-home devices` lists them; if the device is \
                       still to come, the rule works as soon as it is there";

/// The same about a room.
const UNKNOWN_ROOM: &str = "yet — check the name; if the room is still to come, the rule works as \
                            soon as it is there";

/// [`rule`] for the room or the rooms `rooms` instead of the lamp.
fn for_a_room(alias: &str, rooms: &str) -> String {
    rule(alias).replace("entity_id: light.stairs", &format!("area_id: {rooms}"))
}

/// A rule without a name that begins with a number and a template, neither of
/// them of something the home of [`home_with_stairs`] has.
const DUSK: &str = r#"- triggers:
    - trigger: numeric_state
      entity_id: sensor.daylight
      below: 20
  conditions:
    - "{{ is_state('sun.sun', 'below_horizon') and states('light.stairs') == 'off' }}"
  actions:
    - action: light.turn_on
      target:
        entity_id: light.stairs
      data:
        profile: relax
"#;

/// A rule can look at another one of the same file, and turn it off.
#[test]
fn the_home_knows_the_rules_of_the_file() -> TestResult {
    let data_dir = home_with_stairs()?;
    let looks = rule("Looks").replace("light.toggle", "automation.turn_off");
    let looks = looks.replace("light.stairs", "[automation.later, automation.never]");
    fs::write(data_dir.path().join(RULES), looks + &rule("Later"))?;
    let said = about_rules(data_dir.path())?;
    let never = format!("your home does not know `automation.never` {UNKNOWN}");
    let expected = format!("cave-home: automations.yaml, line 1, rule \"Looks\": {never}");
    assert_eq!(said[..said.len() - 1], [expected]);
    Ok(())
}

#[test]
fn what_the_home_does_not_have_is_said_once_and_the_rules_are_followed() -> TestResult {
    let data_dir = home_with_stairs()?;
    let turned_off = rule("Garden").replace("light.stairs", "light.pond");
    let text = [
        rule("Stairs"),
        rule("Hall").replace("light.stairs", "light.hal"),
        rule("Attic").replace("light.toggle", "light.togle"),
        rule("Cellar").replace("light.stairs", "light.hal"),
        rule("Porch").replace("light.stairs", "light.hal"),
        DUSK.to_owned(),
        for_a_room("Loft", "[loft, hall]"),
        turned_off + "  initial_state: false\n",
    ]
    .concat();
    fs::write(data_dir.path().join(RULES), text)?;
    for _start in 0..2 {
        let said = about_rules(data_dir.path())?;
        let expected = [
            // Three rules have the same slip.
            format!(
                "line 10, rule \"Hall\" and 2 more rules: your home does not know `light.hal` {UNKNOWN}"
            ),
            "line 19, rule \"Attic\": your home has no action `light.togle` yet, and the rule \
             stops at that step"
                .to_owned(),
            format!("line 46, rule 6: your home does not know `sensor.daylight` {UNKNOWN}"),
            format!("line 46, rule 6: your home does not know `sun.sun` {UNKNOWN}"),
            "line 46, rule 6: light.turn_on does not take `profile`, and the rule stops at that \
             step"
                .to_owned(),
            format!(
                "line 58, rule \"Loft\": your home does not know the room `loft` {UNKNOWN_ROOM}"
            ),
        ];
        let expected = expected.map(|line| format!("cave-home: automations.yaml, {line}"));
        assert_eq!(said[..said.len() - 1], expected);
        let last = said.last().ok_or("nothing about rules")?;
        assert!(last.contains("follows 7 rules from"), "{said:#?}");
    }
    Ok(())
}

/// The page of the home and `cave-home devices` show the name of a room. A rule
/// goes by its id, which stays when somebody gives it another name. So the line
/// has what to write, and not that the home does not know the room.
#[test]
fn a_room_that_is_called_by_its_name_is_said_with_what_to_write() -> TestResult {
    let data_dir = home_with_stairs()?;
    let known = data_dir.path().join(cave_home_hub::FILE_NAME);
    let rooms = r#""rooms": [{ "id": "hall", "name": "Entrance" },
        { "id": "living_room", "name": "Living room" }]"#;
    let content = fs::read_to_string(&known)?;
    let before = r#""rooms": [{ "id": "hall", "name": "Hall" }]"#;
    assert!(content.contains(before), "{content}");
    fs::write(&known, content.replace(before, rooms))?;
    let text = [
        for_a_room("Evening", "Living room"),
        for_a_room("Night", "[living room, hall, loft]"),
        for_a_room("Morning", "Living room"),
        for_a_room("Noon", "\"entrance\""),
    ]
    .concat();
    fs::write(data_dir.path().join(RULES), text)?;
    let said = about_rules(data_dir.path())?;
    let expected = [
        "line 1, rule \"Evening\" and 1 more rule: the room `Living room` is `living_room` in a \
         rule: write `area_id: living_room`"
            .to_owned(),
        "line 10, rule \"Night\": the room `living room` is `living_room` in a rule: write \
         `area_id: living_room`"
            .to_owned(),
        format!("line 10, rule \"Night\": your home does not know the room `loft` {UNKNOWN_ROOM}"),
        "line 28, rule \"Noon\": the room `entrance` is `hall` in a rule: write `area_id: hall`"
            .to_owned(),
    ];
    let expected = expected.map(|line| format!("cave-home: automations.yaml, {line}"));
    assert_eq!(said[..said.len() - 1], expected);
    Ok(())
}

/// A general action takes everything and passes it on to the kinds of whatever
/// it is for. What ends the rule there, or does nothing, is said at the start as
/// for every other action.
#[test]
fn what_a_general_action_does_in_vain_is_said_at_the_start() -> TestResult {
    let data_dir = home_with_stairs()?;
    let known = data_dir.path().join(cave_home_hub::FILE_NAME);
    let content = fs::read_to_string(&known)?;
    let list = r#""entities": ["#;
    let (before, after) = content.split_once(list).ok_or("no entities")?;
    let door =
        r#"{ "entity_id": "lock.door", "platform": "test", "unique_id": "3", "name": "Door" }"#;
    let group =
        r#"{ "entity_id": "group.all", "platform": "test", "unique_id": "4", "name": "All" }"#;
    fs::write(&known, format!("{before}{list}{door},{group},{after}"))?;
    let general = |alias: &str, step: &str| {
        let rule = rule(alias);
        let before = rule.split("  actions:").next().unwrap_or_default();
        format!("{before}  actions:\n    - {{ action: homeassistant.{step} }}\n")
    };
    let (lamp, hall) = (
        "target: { entity_id: light.stairs }",
        "target: { area_id: hall }",
    );
    let both = "target: { entity_id: [light.stairs, switch.stairs] }";
    let all = "target: { entity_id: [light.stairs, lock.door, switch.stairs] }";
    let text = [
        // Nothing takes this.
        general(
            "Slip",
            &format!("turn_on, {lamp}, data: {{ brightnes: 7 }}"),
        ),
        general(
            "Hall",
            &format!("turn_on, {hall}, data: {{ brightnes: 7 }}"),
        ),
        // A lamp takes it, and nothing so bright.
        general(
            "Glare",
            &format!("turn_on, {lamp}, data: {{ brightness_pct: 400 }}"),
        ),
        // A lamp takes it, and a plug does not. One in a room is not told.
        general(
            "Both",
            &format!("turn_on, {both}, data: {{ brightness_pct: 40 }}"),
        ),
        general(
            "Room",
            &format!("turn_on, {hall}, data: {{ brightness_pct: 40 }}"),
        ),
        // The others go off.
        general("Away", &format!("turn_off, {all}")),
        general("Nobody", "turn_off"),
        // On purpose.
        general("None", "turn_off, target: { entity_id: none }"),
        general("Night", &format!("toggle, {both}")),
        // It may be one that can be switched, as soon as it is there.
        general("Shed", "turn_off, target: { entity_id: lock.shed }"),
        // This one is for lamps, and passes nothing on.
        general(
            "Plug",
            "turn_on, target: { entity_id: switch.stairs }, data: { brightness_pct: 40 }",
        )
        .replace("homeassistant.", "light."),
        // It is for everything in there.
        general("Group", "turn_off, target: { entity_id: group.all }"),
    ];
    fs::write(data_dir.path().join(RULES), text.concat())?;
    let said = about_rules(data_dir.path())?;
    let expected = [
        "line 1, rule \"Slip\" and 1 more rule: homeassistant.turn_on does not take `brightnes`, \
         and the rule stops at that step",
        "line 15, rule \"Glare\": light.turn_on takes 0 to 100 for `brightness_pct`, and the rule \
         stops at that step",
        "line 22, rule \"Both\": switch.turn_on does not take `brightness_pct`, and the rule stops \
         at that step",
        "line 36, rule \"Away\": `homeassistant.turn_off` does nothing for `lock.door`: there is no \
         `lock.turn_off`",
        "line 43, rule \"Nobody\": `homeassistant.turn_off` does nothing without an `entity_id` or \
         an `area_id`: whom it is for",
        "line 64, rule \"Shed\": your home does not know `lock.shed` yet — check the name, \
         `cave-home devices` lists them; if the device is still to come, the rule works as soon as \
         it is there",
        "line 71, rule \"Plug\": `light.turn_on` does nothing for `switch.stairs`, it is for names \
         that begin with `light.`",
    ];
    let expected = expected.map(|line| format!("cave-home: automations.yaml, {line}"));
    assert_eq!(said[..said.len() - 1], expected);
    Ok(())
}

#[test]
fn what_the_home_has_is_not_worth_a_line() -> TestResult {
    let data_dir = home_with_stairs()?;
    let text = [
        rule("Everything").replace("light.stairs", "all"),
        rule("Nothing").replace("light.stairs", "none"),
        rule("Both")
            .replace("light.toggle", "homeassistant.toggle")
            .replace("light.stairs", "[light.stairs, switch.stairs]"),
        rule("Dim") + "      data:\n        brightness_pct: 30\n",
        for_a_room("Hall", "hall"),
        for_a_room("Nowhere", "none"),
    ]
    .concat();
    fs::write(data_dir.path().join(RULES), text)?;
    let said = about_rules(data_dir.path())?;
    assert_eq!(said.len(), 1, "{said:#?}");
    assert!(said[0].contains("follows 6 rules from"), "{said:#?}");
    Ok(())
}

#[test]
fn nothing_is_said_about_what_the_rules_from_before_name() -> TestResult {
    let data_dir = home_with_stairs()?;
    let path = data_dir.path().join(RULES);
    fs::write(&path, rule("Hall").replace("light.stairs", "light.hal"))?;
    assert_eq!(about_rules(data_dir.path())?.len(), 2);
    fs::write(&path, slip("Hall"))?;
    let said = about_rules(data_dir.path())?;
    assert_eq!(said.len(), 2, "{said:#?}");
    expect_the_rules_from_before(&said, data_dir.path(), "1 rule")
}

#[test]
fn a_long_list_of_what_the_home_does_not_have_is_cut() -> TestResult {
    const MOST: usize = 50;
    let data_dir = home_with_stairs()?;
    let path = data_dir.path().join(RULES);
    // A name goes on in the next line, and an id for a long time.
    let long = "a".repeat(200);
    for more in [0, 1, 30] {
        let ids: Vec<String> = (1..MOST + more).map(|n| format!("light.l{n}")).collect();
        let ids = format!("[light.{long}, {}]", ids.join(", "));
        let text = rule("Stairs\\nand hall").replace("light.stairs", &ids);
        fs::write(&path, text)?;
        let said = about_rules(data_dir.path())?;
        assert_eq!(said.len(), MOST + 1 + usize::from(more > 0), "{said:#?}");
        let first = &said[0];
        assert!(first.contains("rule \"Stairs and hall\": "), "{first}");
        assert!(first.contains("`light.aaa"), "{first}");
        assert!(first.contains("aaa…`"), "{first}");
        assert!(first.len() < 300, "{first}");
        if more > 0 {
            let rest = &said[MOST];
            assert!(rest.contains(&format!("{more} more")), "{rest}");
        }
    }
    Ok(())
}

/// The check does not know the home, and is as short about what would do nothing
/// in every one.
#[test]
fn a_long_list_of_what_would_do_nothing_is_cut_and_counted() -> TestResult {
    const MOST: usize = 50;
    let data_dir = Scratch::new()?;
    let path = data_dir.path().join(RULES);
    for more in [0, 1, 10] {
        let ids: Vec<String> = (0..MOST + more).map(|n| format!("switch.s{n}")).collect();
        let text = rule("Stairs").replace("light.stairs", &format!("[{}]", ids.join(", ")));
        fs::write(&path, text)?;
        let (said, code) = check(&[&path.to_string_lossy()])?;
        let said: Vec<&str> = said.lines().collect();
        assert_eq!(code, 1, "{said:#?}");
        assert_eq!(said.len(), MOST + usize::from(more > 0) + 1, "{said:#?}");
        if more > 0 {
            let rest = said[MOST];
            assert!(rest.contains(&format!("{more} more")), "{rest}");
        }
    }
    Ok(())
}

// ---- the rules without a home ------------------------------------------------------------

/// `cave-home check-automations` with `arguments`: what it prints and its exit
/// code.
fn check(arguments: &[&str]) -> Result<(String, i32), TestError> {
    let output = Command::new(env!("CARGO_BIN_EXE_cave-home"))
        .arg("check-automations")
        .args(arguments)
        .output()?;
    let code = output.status.code().ok_or("it was ended by a signal")?;
    // What a person has to do something about is on the error output.
    let (said, nothing) = if code == 0 {
        (output.stdout, output.stderr)
    } else {
        (output.stderr, output.stdout)
    };
    assert_eq!(String::from_utf8(nothing)?, "");
    let said = String::from_utf8(said)?;
    for word in TECHNICAL.iter().chain(&UNDER_THE_HOOD) {
        assert!(!said.to_ascii_lowercase().contains(word), "{said}");
    }
    Ok((said, code))
}

/// A rule by the sun.
const AT_SUNSET: &str = "\
- alias: Evening
  triggers:
    - trigger: sun
      event: sunset
  actions:
    - action: light.turn_on
      target:
        entity_id: light.stairs
";

/// Everything in `folder`, with its content.
fn everything_in(folder: &Path) -> std::io::Result<Vec<(String, Vec<u8>)>> {
    let mut everything = Vec::new();
    for name in names_in(folder)? {
        let content = fs::read(folder.join(&name)).unwrap_or_default();
        everything.push((name, content));
    }
    Ok(everything)
}

#[test]
fn the_rules_can_be_checked_without_a_home() -> TestResult {
    let turned_off = rule("In summer") + "  initial_state: false\n";
    let all_right = [
        (rule("Stairs"), "is all right: 1 rule."),
        (rule("Stairs") + &rule("Attic"), "is all right: 2 rules."),
        (
            rule("Stairs") + &turned_off,
            "is all right: 1 rule, and 1 more is turned off.",
        ),
        (
            turned_off,
            "is all right: no rules, and 1 more is turned off.",
        ),
        ("# Nothing yet.\n".to_owned(), "is all right: no rules."),
    ];
    let data_dir = Scratch::new()?;
    let folder = data_dir.path().to_string_lossy();
    let path = data_dir.path().join(RULES);
    let other = data_dir.path().join("new rules.yaml");
    for (text, expected) in all_right {
        fs::write(&path, &text)?;
        fs::write(&other, &text)?;
        let before = everything_in(data_dir.path())?;
        let (said, code) = check(&["--data-dir", &folder])?;
        assert_eq!(code, 0, "{said}");
        let expected = format!("{expected} Your home reads the file when it starts.\n");
        assert_eq!(said, format!("{} {expected}", path.display()));
        // Or any other file, wherever the data of the home is.
        let named = other.to_string_lossy();
        for arguments in [&[&*named][..], &["--data-dir", "/nowhere", &named]] {
            let (said, code) = check(arguments)?;
            assert_eq!(code, 0, "{said}");
            assert_eq!(said, format!("{} {expected}", other.display()));
        }
        assert_eq!(everything_in(data_dir.path())?, before);
    }
    Ok(())
}

#[test]
fn a_check_says_what_the_log_of_the_home_says() -> TestResult {
    let texts: [Vec<u8>; 6] = [
        (rule("Stairs") + "  max: 4\n").into_bytes(),
        // Written without a mistake, and still the home does not take it: it
        // does not know where it is, and so not when the sun sets there.
        (rule("Stairs") + AT_SUNSET).into_bytes(),
        (slip("Attic") + &slip("Hall").replace("target", "targets")).into_bytes(),
        b"- alias: Ak\xfeam\n".to_vec(),
        vec![b'#'; 1024 * 1024 + 1],
        b"alias: Stairs\n".to_vec(),
    ];
    for text in texts {
        let data_dir = home_with_stairs()?;
        let path = data_dir.path().join(RULES);
        fs::write(&path, text)?;
        let folder = data_dir.path().to_string_lossy();
        let before = everything_in(data_dir.path())?;
        let (said, code) = check(&["--data-dir", &folder])?;
        assert_eq!(everything_in(data_dir.path())?, before);
        let mut said: Vec<&str> = said.lines().collect();
        let mut log = about_rules(data_dir.path())?;
        // The last line of each is about the rules as a whole.
        let last = said.pop().ok_or("it said nothing")?;
        let is_followed = log
            .pop()
            .is_some_and(|line| line.contains("follows 1 rule"));
        assert_eq!(code, i32::from(!is_followed), "{last}");
        assert!(last.contains(&*path.to_string_lossy()), "{last}");
        assert!(!said.is_empty(), "{last}");
        let said: Vec<String> = said
            .iter()
            .map(|line| format!("cave-home: {line}"))
            .collect();
        assert_eq!(said, log);
    }
    Ok(())
}

/// `command`, run by somebody for whom the files of the home are closed. Root
/// gets everywhere, and gives that up here (capabilities(7)).
fn by_somebody_else(command: &Command) -> std::io::Result<Command> {
    if fs::metadata("/proc/self")?.uid() != 0 {
        let mut same = Command::new(command.get_program());
        same.args(command.get_args());
        return Ok(same);
    }
    let mut without = Command::new("setpriv");
    without
        .args(["--bounding-set", "-dac_override,-dac_read_search"])
        .arg(command.get_program())
        .args(command.get_args());
    Ok(without)
}

/// The home reads its rules well, and nothing about them has to change. Nobody
/// knows then whether there are any.
#[test]
fn a_check_by_somebody_who_may_not_read_the_rules_says_what_to_type() -> TestResult {
    let data_dir = Scratch::new()?;
    let path = data_dir.path().join(RULES);
    let mut command = Command::new(env!("CARGO_BIN_EXE_cave-home"));
    command.arg("check-automations").arg(&path);
    let expected = format!(
        "the rules in `{}` are for the user your home runs as: put `sudo` in front of this \
         command\n",
        path.display()
    );
    let closed = fs::Permissions::from_mode(0o000);
    let is_closed = |path: &Path| -> TestResult {
        fs::set_permissions(path, closed.clone())?;
        let output = by_somebody_else(&command)?.output();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        let output = output?;
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(String::from_utf8(output.stderr)?, expected);
        assert_eq!(String::from_utf8(output.stdout)?, "");
        Ok(())
    };
    is_closed(data_dir.path())?;
    fs::write(&path, slip("Stairs"))?;
    is_closed(data_dir.path())?;
    is_closed(&path)
}

/// The log of the home has the command that helps. The one who may not read the
/// file is the home here.
#[test]
fn rules_that_are_closed_to_the_home_are_one_line_with_what_to_type() -> TestResult {
    let data_dir = home_with_stairs()?;
    let path = data_dir.path().join(RULES);
    fs::write(&path, rule("Stairs"))?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000))?;
    let here = own_address();
    let home = Home::start_as(data_dir.path(), here, here, |api, devices| {
        let run = start_at("run", data_dir.path(), api, devices);
        by_somebody_else(&run).unwrap_or(run)
    })?;
    let said = lines_about_rules(home)?;
    assert_eq!(said.len(), 2, "{said:#?}");
    let expected = format!(
        "cave-home: `{0}` is closed to the user your home runs as — `sudo chmod a+r {0}` opens it",
        path.display()
    );
    assert_eq!(said[0], expected);
    expect_no_rules_until_corrected(&said, &path)
}

/// Every lamp and plug that cannot be dimmed is a `switch`, so a rule from
/// somewhere else has the wrong action for it more often than not. Nothing
/// happens then, and the lamp is all right.
#[test]
fn an_action_for_another_kind_of_device_is_said_at_the_start_and_by_the_check() -> TestResult {
    let data_dir = home_with_stairs()?;
    let path = data_dir.path().join(RULES);
    let to = |alias: &str, action: &str, id: &str| {
        let rule = rule(alias).replace("light.toggle", action);
        rule.replace("light.stairs", id)
    };
    let text = [
        to("Porch", "light.toggle", "[light.stairs, switch.stairs]"),
        to("Hall", "switch.turn_on", "light.stairs"),
        // Twice the same mistake.
        to("Attic", "light.toggle", "switch.stairs"),
        // What helps is no other action here.
        to("Cellar", "light.turn_on", "switch.stairs") + "      data:\n        effect: rain\n",
        // All right: each for its own kind, and what is for every kind.
        to("Bath", "switch.toggle", "switch.stairs"),
        to(
            "Loft",
            "homeassistant.toggle",
            "[light.stairs, switch.stairs]",
        ),
        to("Porch 2", "light.turn_off", "all"),
    ]
    .concat();
    fs::write(&path, text)?;
    let expected = [
        "automations.yaml, line 1, rule \"Porch\" and 1 more rule: `light.toggle` does nothing for \
         `switch.stairs`, it is for names that begin with `light.` — write `homeassistant.toggle`, \
         which is for every kind",
        "automations.yaml, line 10, rule \"Hall\": `switch.turn_on` does nothing for \
         `light.stairs`, it is for names that begin with `switch.` — write \
         `homeassistant.turn_on`, which is for every kind",
        "automations.yaml, line 28, rule \"Cellar\": `light.turn_on` does nothing for \
         `switch.stairs`, it is for names that begin with `light.`",
    ];
    let said = about_rules(data_dir.path())?;
    let in_the_log = expected.map(|line| format!("cave-home: {line}"));
    assert_eq!(said[..said.len() - 1], in_the_log);
    let last = said.last().ok_or("nothing about rules")?;
    assert!(last.contains("follows 7 rules from"), "{said:#?}");

    let (said, code) = check(&[&path.to_string_lossy()])?;
    let expected = format!(
        "{}\nyour home would follow 7 rules from {}, and part of that would do nothing\n",
        expected.join("\n"),
        path.display()
    );
    assert_eq!((said, code), (expected, 1));
    Ok(())
}

/// A person writes `script.flash` with whatever that script asks for, a lamp for
/// example. It is not for a script what `light.toggle` has it for.
#[test]
fn what_a_rule_gives_a_script_is_no_action_for_another_kind() -> TestResult {
    let data_dir = Scratch::new()?;
    let path = data_dir.path().join(RULES);
    for (action, code) in [("script.flash", 0), ("script.turn_on", 1)] {
        let text = rule("Porch").replace("light.toggle", action);
        fs::write(&path, text.replace("target:", "data:"))?;
        let (said, found) = check(&[&path.to_string_lossy()])?;
        assert_eq!(found, code, "{action}: {said}");
    }
    Ok(())
}

#[test]
fn a_check_without_a_file_to_check_fails() -> TestResult {
    let data_dir = Scratch::new()?;
    let folder = data_dir.path().join("home");
    let path = folder.join(RULES);
    let named = data_dir.path().join("rules.yaml");
    for (arguments, missing) in [
        (["--data-dir", &folder.to_string_lossy()].as_slice(), &path),
        (&[&*named.to_string_lossy()], &named),
    ] {
        let (said, code) = check(arguments)?;
        assert_eq!(code, 1, "{said}");
        let expected = format!("there is no file `{}`\n", missing.display());
        assert_eq!(said, expected);
    }
    // It has not made one, nor a folder for it.
    assert_eq!(names_in(data_dir.path())?, [""; 0]);

    fs::create_dir(&folder)?;
    fs::create_dir(&path)?;
    let (said, code) = check(&["--data-dir", &folder.to_string_lossy()])?;
    assert_eq!(code, 1, "{said}");
    assert!(said.contains("is not a file"), "{said}");
    // The data folder is looked at as `run` does.
    let (said, code) = check(&["--data-dir", "home"])?;
    assert_eq!(code, 1, "{said}");
    assert!(said.contains("full path"), "{said}");
    Ok(())
}

#[test]
fn the_rules_can_be_checked_while_the_home_runs() -> TestResult {
    let data_dir = home_with_stairs()?;
    let path = data_dir.path().join(RULES);
    let folder = data_dir.path().to_string_lossy();
    fs::write(&path, rule("Stairs"))?;
    let here = own_address();
    let mut home = Home::start_at("run", data_dir.path(), here, here)?;
    home.wait_for("follows 1 rule from")?;
    let copy = fs::read(data_dir.path().join(COPY))?;
    for (text, expected) in [(slip("Stairs"), 1), (rule("Hall"), 0)] {
        fs::write(&path, text)?;
        let (said, code) = check(&["--data-dir", &folder])?;
        assert_eq!(code, expected, "{said}");
        home.expect_healthy()?;
        // What the home goes back to is its own business.
        assert_eq!(fs::read(data_dir.path().join(COPY))?, copy);
    }
    home.stop()?;
    Ok(())
}

// ---- what the devices are called in a rule -----------------------------------------------

/// A data folder of a home that knows a few things, saved by the home core.
fn home_with_a_kitchen() -> Result<Scratch, TestError> {
    let data_dir = Scratch::new()?;
    let home = cave_home_hub::Home::start(cave_home_hub::HomeConfig {
        data_dir: data_dir.path().to_owned(),
    })?;
    let plug = cave_home_hub::DeviceInfo {
        name: Some("Plug".to_owned()),
        identifiers: [("test".to_owned(), "plug".to_owned())].into(),
        ..Default::default()
    };
    let add = |domain: &str, name: &str, device| {
        home.add_entity(
            cave_home_hub::NewEntity {
                platform: "test".to_owned(),
                unique_id: name.to_owned(),
                domain: domain.to_owned(),
                name: name.to_owned(),
                device,
            },
            None,
        )
    };
    let kitchen = home.areas().create("Kitchen")?;
    let hall = home.areas().create("Hall")?;
    // Its room is that of its device; the light has one of its own.
    let kettle = add("switch", "Kettle", Some(plug))?;
    let device = home
        .entities()
        .get(&kettle)
        .and_then(|entity| entity.device_id);
    let device = device.ok_or("no device")?;
    home.devices().set_area(&device, Some(&kitchen.id))?;
    let ceiling = add("light", "Ceiling", None)?;
    home.entities().set_area(&ceiling, Some(&hall.id))?;
    // Somebody has given it another name, and its id has stayed.
    home.entities().rename(&ceiling, Some("Hall light"))?;
    // Neither a room nor one line.
    add("sensor", "Out\nside", None)?;
    tokio::runtime::Runtime::new()?.block_on(home.stop())?;
    Ok(data_dir)
}

/// What `cave-home devices` says about the home of [`home_with_a_kitchen`].
const KITCHEN: &str = "\
What your devices are called in a rule, and on the page of your home:

  light.ceiling    Hall light, Hall
  sensor.outside   Out side
  switch.kettle    Kettle, Kitchen
";

/// The same while it runs.
const KITCHEN_WITH_THE_COPIES: &str = "\
What your devices are called in a rule, and on the page of your home:

  binary_sensor.backup_problem   Backup problem
  light.ceiling                  Hall light, Hall
  sensor.last_backup             Last backup
  sensor.outside                 Out side
  switch.kettle                  Kettle, Kitchen
";

/// `cave-home devices` for the home with its data in `data_dir`: what it says,
/// and its exit code.
fn devices(data_dir: &Path) -> Result<(String, i32), TestError> {
    let output = Command::new(env!("CARGO_BIN_EXE_cave-home"))
        .args(["devices", "--data-dir"])
        .arg(data_dir)
        .output()?;
    let code = output.status.code().ok_or("it was ended by a signal")?;
    let (said, nothing) = if code == 0 {
        (output.stdout, output.stderr)
    } else {
        (output.stderr, output.stdout)
    };
    assert_eq!(String::from_utf8(nothing)?, "");
    Ok((String::from_utf8(said)?, code))
}

#[test]
fn the_devices_are_listed_with_what_they_are_called_in_a_rule() -> TestResult {
    let data_dir = home_with_a_kitchen()?;
    let before = everything_in(data_dir.path())?;
    assert_eq!(devices(data_dir.path())?, (KITCHEN.to_owned(), 0));
    assert_eq!(everything_in(data_dir.path())?, before);

    // The home may run meanwhile, and has the folder for itself. It says something
    // about its copies, which a rule can use as well, and saves that in a moment.
    let here = own_address();
    let home = Home::start_at("run", data_dir.path(), here, here)?;
    let begun = Instant::now();
    let said = loop {
        let (said, code) = devices(data_dir.path())?;
        assert_eq!(code, 0, "{said}");
        if said == KITCHEN_WITH_THE_COPIES || begun.elapsed() > WAIT {
            break said;
        }
        thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(said, KITCHEN_WITH_THE_COPIES);
    home.stop()?;
    Ok(())
}

/// The home remembers a lamp that is without its light at the moment, for when
/// it has it again. Until then no rule can use it.
#[test]
fn what_is_out_of_the_home_at_the_moment_is_not_listed() -> TestResult {
    let data_dir = home_with_a_kitchen()?;
    let home = cave_home_hub::Home::start(cave_home_hub::HomeConfig {
        data_dir: data_dir.path().to_owned(),
    })?;
    let attic = cave_home_hub::NewEntity {
        platform: "test".to_owned(),
        unique_id: "attic".to_owned(),
        domain: "light".to_owned(),
        name: "Attic".to_owned(),
        device: None,
    };
    home.add(attic, None)?.remove()?;
    tokio::runtime::Runtime::new()?.block_on(home.stop())?;
    let written = fs::read_to_string(data_dir.path().join(cave_home_hub::FILE_NAME))?;
    assert!(written.contains("light.attic"), "{written}");
    assert_eq!(devices(data_dir.path())?, (KITCHEN.to_owned(), 0));
    Ok(())
}

#[test]
fn a_home_that_knows_no_device_yet_lists_none() -> TestResult {
    let scratch = Scratch::new()?;
    let empty = scratch.path().join("empty");
    let without_devices = scratch.path().join("home");
    fs::create_dir(&without_devices)?;
    let nothing = r#"{ "version": 1, "rooms": [], "devices": [], "entities": [] }"#;
    fs::write(without_devices.join(cave_home_hub::FILE_NAME), nothing)?;
    // After its first start it says something about its copies, and that is no device.
    let started = scratch.path().join("started");
    fs::create_dir(&started)?;
    let itself = r#"{ "version": 1, "rooms": [], "devices": [], "entities": [
        { "entity_id": "binary_sensor.backup_problem", "platform": "backup",
          "unique_id": "problem", "name": "Backup problem" }
    ] }"#;
    fs::write(started.join(cave_home_hub::FILE_NAME), itself)?;
    for data_dir in [&empty, &without_devices, &started] {
        let (said, code) = devices(data_dir)?;
        assert_eq!(code, 0, "{said}");
        assert!(said.contains("does not know a device yet"), "{said}");
        // Whoever has a home elsewhere sees where this one is.
        assert!(said.contains(&*data_dir.to_string_lossy()), "{said}");
    }
    assert!(!empty.exists());
    Ok(())
}

#[test]
fn names_that_cannot_be_read_are_a_message() -> TestResult {
    let cases: [(Put, &str); 6] = [
        (|path| fs::write(path, "rooms"), "are damaged — "),
        (
            |path| fs::write(path, "{ \"version\": 1 }"),
            "are damaged — ",
        ),
        (
            |path| fs::write(path, "{\n  \"version\": 1,\n}\n"),
            "are damaged near line 3 — ",
        ),
        (
            |path| fs::write(path, "{ \"version\": 99 }"),
            "newer version",
        ),
        (|path| fs::create_dir(path), "cannot be read"),
        (
            |path| std::os::unix::fs::symlink(path, path),
            "cannot be read",
        ),
    ];
    for (put, expected) in cases {
        let data_dir = Scratch::new()?;
        let path = data_dir.path().join(cave_home_hub::FILE_NAME);
        put(&path)?;
        let (said, code) = devices(data_dir.path())?;
        assert_eq!(code, 1, "{said}");
        assert_eq!(said.lines().count(), 1, "{said}");
        assert!(said.contains(expected), "{expected}: {said}");
        assert!(said.contains(&*path.to_string_lossy()), "{said}");
        for word in TECHNICAL.iter().chain(&UNDER_THE_HOOD) {
            assert!(!said.to_ascii_lowercase().contains(word), "{said}");
        }
    }
    Ok(())
}

// ---- what the parts of the home say ------------------------------------------------------

/// The home core cannot save what it knows, and it says so itself: until the
/// stop nobody else in the program hears of it.
#[test]
fn what_a_part_of_the_home_says_is_in_the_log_like_every_other_line() -> TestResult {
    let here = own_address();
    for level in [None, Some("error"), Some("trace")] {
        let data_dir = Scratch::new()?;
        // The first start writes the sign-in for the devices.
        about_rules(data_dir.path())?;
        // Names and rooms that others can read are written again.
        let known = data_dir.path().join(cave_home_hub::FILE_NAME);
        let nothing = r#"{ "version": 1, "rooms": [], "devices": [], "entities": [] }"#;
        fs::write(&known, nothing)?;
        fs::set_permissions(&known, fs::Permissions::from_mode(0o644))?;
        let mut home = Home::start_as(data_dir.path(), here, here, |api, devices| {
            let mut command = start_at("run", data_dir.path(), api, devices);
            if let Some(level) = level {
                command.args(["--log-level", level]);
            }
            with_a_full_disk(&command)
        })?;
        home.wait_for("not saved yet")?;
        let line = "cave-home: the names and rooms are not saved yet: File too large (os error 27)";
        assert_eq!(home.printed.last().map(String::as_str), Some(line));
        home.expect_healthy()?;

        // It cannot save them at the stop either.
        terminate(&home.program)?;
        while let Ok(line) = home.lines.recv_timeout(WAIT) {
            home.printed.push(line);
        }
        assert_eq!(home.program.wait()?.code(), Some(1), "{level:?}");
        let said = home
            .printed
            .iter()
            .filter(|line| line.contains("not saved yet"));
        assert_eq!(said.count(), 1, "{:#?}", home.printed);
    }
    Ok(())
}

// ---- a Hue bridge ------------------------------------------------------------------------

/// The file about the bridge that somebody has paired with the home.
const BRIDGE: &str = "hue-bridge.json";

/// What `cave-home run` says about a Hue bridge, from its start to its stop.
fn about_the_bridge(data_dir: &Path, wait_for: &str) -> Result<Vec<String>, TestError> {
    let here = own_address();
    let mut home = Home::start_at("run", data_dir, here, here)?;
    home.wait_for(wait_for)?;
    home.expect_healthy()?;
    let printed = home.stop()?;
    let about = printed.into_iter().filter(|line| line.contains("bridge"));
    Ok(about.collect())
}

/// Leave the file in `data_dir` that a pairing leaves there, of a bridge at an
/// address where nobody listens.
fn pair_a_bridge_that_is_away(data_dir: &Path) -> TestResult {
    let (address, _) = free_places(own_address())?;
    let certificate = "00".repeat(32);
    let bridge = format!(
        r#"{{ "version": 1, "host": "{address}", "bridge_id": "00005e005308",
              "application_key": "a-key-of-this-test", "certificate": "{certificate}" }}"#
    );
    // Whoever looks for it finds all of it.
    let unfinished = data_dir.join("bridge.new");
    fs::write(&unfinished, bridge)?;
    fs::set_permissions(&unfinished, fs::Permissions::from_mode(0o600))?;
    fs::rename(&unfinished, data_dir.join(BRIDGE))?;
    Ok(())
}

/// What the person at the bridge reads about one that does not answer.
const AWAY: &str = "cave-home: Your Hue bridge is not responding. Check that it has power and is \
                    connected to your home network. If it is and stays silent for some minutes, \
                    add the bridge again.";

/// The home starts at once and goes on without it: a bridge can have no power,
/// or start later.
#[test]
fn a_hue_bridge_that_was_paired_is_a_part_of_the_home_also_when_it_is_away() -> TestResult {
    let data_dir = Scratch::new()?;
    pair_a_bridge_that_is_away(data_dir.path())?;
    let said = about_the_bridge(data_dir.path(), "is not responding")?;
    assert_eq!(said.len(), 3, "{said:#?}");
    assert_eq!(said[0], "cave-home: your home connects to your Hue bridge");
    // Two parts of the home say the others, and either can be the first.
    let is_there = |is_it: &dyn Fn(&str) -> bool| said[1..].iter().any(|line| is_it(line));
    let reason = |line: &str| line.contains("the bridge is not there");
    assert!(is_there(&reason), "{said:#?}");
    assert!(is_there(&|line| line == AWAY), "{said:#?}");
    assert!(
        !is_there(&|line| line.contains("a-key-of-this-test")),
        "{said:#?}"
    );
    Ok(())
}

/// Nobody has to start the home again because they have paired a bridge.
#[test]
fn a_hue_bridge_that_is_paired_while_the_home_runs_is_a_part_of_it() -> TestResult {
    let data_dir = Scratch::new()?;
    let here = own_address();
    let mut home = Home::start_at("run", data_dir.path(), here, here)?;
    home.wait_for("your home follows no rules yet")?;
    pair_a_bridge_that_is_away(data_dir.path())?;
    home.wait_for("your home connects to your Hue bridge")?;
    home.wait_for("is not responding")?;
    home.stop()?;
    Ok(())
}

#[test]
fn a_hue_bridge_that_cannot_be_used_is_a_line_and_stops_no_home() -> TestResult {
    let data_dir = Scratch::new()?;
    let path = data_dir.path().join(BRIDGE);
    fs::write(&path, "{}")?;
    let said = about_the_bridge(data_dir.path(), "without your Hue bridge")?;
    let line = format!(
        "cave-home: your home starts without your Hue bridge, and tries it again: the Hue bridge \
         in `{}` is damaged — pair the bridge again",
        path.display()
    );
    assert_eq!(said, [line]);
    assert_eq!(fs::read_to_string(&path)?, "{}");
    Ok(())
}

// ---- what a home says about other computers ----------------------------------------------

#[test]
fn a_home_for_this_computer_says_nothing_about_others() -> TestResult {
    let data_dir = Scratch::new()?;
    // All of 127.0.0.0/8 is this computer, not only 127.0.0.1.
    let home = Home::start_at("run", data_dir.path(), own_address(), own_address())?;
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
    let invite = "invite-from-the-other-home";
    // The command, as it is typed, and what did not happen.
    let commands: [(&[&str], &str, &str); 3] = [
        (&["status"], "`status`", "nothing was changed"),
        (&["node", "list"], "`node list`", "nothing was changed"),
        (
            &["node", "join", invite],
            "`node join`",
            "nothing was changed",
        ),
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
