// SPDX-License-Identifier: Apache-2.0
//! `cave-home` as a process.

use crate::address::own_address;
use crate::{TestError, WAIT};
use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, TcpListener};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::timeout;

/// `cave-home run` for this computer alone. It is ended when this is dropped.
pub struct Program {
    process: Child,
    /// The lines it prints. There are no more when it has ended.
    lines: UnboundedReceiver<String>,
    printed: Vec<String>,
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Three ports of `address` that nobody uses.
fn free_ports(address: Ipv4Addr) -> std::io::Result<[String; 3]> {
    // All of them are open at the same time, so they differ.
    let open = [(); 3].map(|()| TcpListener::bind((address, 0)));
    let mut ports = [const { String::new() }; 3];
    for (port, listener) in ports.iter_mut().zip(open) {
        *port = listener?.local_addr()?.port().to_string();
    }
    Ok(ports)
}

impl Program {
    /// Start the home with its data in `folder`, and wait until it runs.
    pub async fn run(folder: &Path) -> Result<Self, TestError> {
        let address = own_address();
        let [own, devices, page] = free_ports(address)?;
        let address = address.to_string();
        let mut process = Command::new("sh")
            .args(["-c", "exec \"$0\" \"$@\" 2>&1"])
            .arg(env!("CARGO_BIN_EXE_cave-home"))
            .args(["run", "--bind", &address, "--port", &own])
            .args(["--device-bind", &address, "--device-port", &devices])
            .args(["--portal-bind", &address, "--portal-port", &page])
            .arg("--data-dir")
            .arg(folder)
            .stdout(Stdio::piped())
            .spawn()?;
        let output = process.stdout.take().ok_or("no output")?;
        let (sender, lines) = unbounded_channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let mut program = Self {
            process,
            lines,
            printed: Vec::new(),
        };
        program.wait_for("the page of your home is at").await?;
        Ok(program)
    }

    async fn line(&mut self) -> Result<Option<String>, TestError> {
        let line = timeout(WAIT, self.lines.recv()).await;
        let line = line.map_err(|_| format!("no line: {:#?}", self.printed))?;
        self.printed.extend(line.clone());
        Ok(line)
    }

    /// A line with `text` in it, one that is there already or the next one.
    pub async fn wait_for(&mut self, text: &str) -> Result<String, TestError> {
        if let Some(line) = self.printed.iter().find(|line| line.contains(text)) {
            return Ok(line.clone());
        }
        while let Some(line) = self.line().await? {
            if line.contains(text) {
                return Ok(line);
            }
        }
        Err(format!("it ended without `{text}`: {:#?}", self.printed).into())
    }

    /// Press Ctrl-C, and wait until it has stopped in order. Returns everything
    /// it has printed.
    pub async fn stop(mut self) -> Result<Vec<String>, TestError> {
        let process = self.process.id().to_string();
        let sent = Command::new("kill")
            .args(["-s", "INT", &process])
            .status()?;
        assert!(sent.success());
        self.wait_for("home stopped cleanly").await?;
        while self.line().await?.is_some() {}
        let status = self.process.wait()?;
        assert!(status.success(), "{status}: {:#?}", self.printed);
        Ok(std::mem::take(&mut self.printed))
    }
}

/// What `cave-home <arguments>` says, and whether it ends well.
pub fn cave_home(arguments: &[&str]) -> Result<(String, bool), TestError> {
    let output = Command::new(env!("CARGO_BIN_EXE_cave-home"))
        .args(arguments)
        .output()?;
    let said = [output.stdout, output.stderr].concat();
    Ok((String::from_utf8(said)?, output.status.success()))
}
