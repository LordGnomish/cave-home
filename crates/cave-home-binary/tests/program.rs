// SPDX-License-Identifier: Apache-2.0
//! The program itself, `cave-home`, started as a person starts it: what it
//! prints and how it ends.

mod scratch;

use cave_home_binary::sign_in::FILE_NAME;
use scratch::Scratch;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

/// Words that stay out of what this program says about the devices of the
/// household (Charter §6.3, ADR-007, docs/ui-language.md).
const TECHNICAL: [&str; 6] = ["mqtt", "broker", "topic", "client", "credential", "token"];

/// `cave-home server` on 127.0.0.1 with its data in `data_dir`.
fn server(data_dir: &Path, port: u16, device_port: u16) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cave-home"));
    command
        .args(["server", "--bind", "127.0.0.1"])
        .args(["--port", &port.to_string()])
        .args(["--device-port", &device_port.to_string()])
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
        let position = |text: &str| {
            printed
                .find(text)
                .ok_or_else(|| format!("`{text}` was not printed: {printed}"))
        };
        assert!(position("apiserver listening")? < position("your devices can connect")?);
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
