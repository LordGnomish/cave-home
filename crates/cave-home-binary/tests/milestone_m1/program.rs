// SPDX-License-Identifier: Apache-2.0
//! `cave-home` as a process, and what a person learns from what it prints.

use crate::address::own_address;
use crate::support::{TestError, within};
use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

/// `cave-home run` for this computer alone. It is ended when this is dropped.
pub struct Program {
    process: Child,
    /// Where the home's own port is.
    pub own: SocketAddr,
    /// The lines it prints. There are no more when it has ended.
    lines: UnboundedReceiver<String>,
    /// Those that have been read.
    pub printed: Vec<String>,
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// The ports of the home itself, of its devices and of its page, none of which
/// is in use on `address`.
fn free_ports(address: Ipv4Addr) -> std::io::Result<[u16; 3]> {
    // All of them are open at the same time, so they differ.
    let open = [(); 3].map(|()| TcpListener::bind((address, 0)));
    let mut ports = [0; 3];
    for (port, listener) in ports.iter_mut().zip(open) {
        *port = listener?.local_addr()?.port();
    }
    Ok(ports)
}

impl Program {
    /// Start the home with its data in `data_dir`, and wait until it has said
    /// where its page is.
    pub async fn run(data_dir: &Path, options: &[&str]) -> Result<Self, TestError> {
        let mut program = Self::start(data_dir, options)?;
        program.wait_for("the page of your home is at").await?;
        Ok(program)
    }

    fn start(data_dir: &Path, options: &[&str]) -> Result<Self, TestError> {
        let address = own_address();
        let ports = free_ports(address)?;
        let own = (address, ports[0]).into();
        let address = address.to_string();
        let [api, devices, page] = ports.map(|port| port.to_string());
        // What it says on its error output is about its end, and is for the
        // same person.
        let mut process = Command::new("sh")
            .args(["-c", "exec \"$0\" \"$@\" 2>&1"])
            .arg(env!("CARGO_BIN_EXE_cave-home"))
            .args(["run", "--bind", &address, "--port", &api])
            .args(["--device-bind", &address, "--device-port", &devices])
            .args(["--portal-bind", &address, "--portal-port", &page])
            .arg("--data-dir")
            .arg(data_dir)
            .args(options)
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
        Ok(Self {
            process,
            own,
            lines,
            printed: Vec::new(),
        })
    }

    /// The next line it prints, `None` when it has ended.
    async fn line(&mut self) -> Result<Option<String>, TestError> {
        let line = within("a line of the program", self.lines.recv()).await?;
        self.printed.extend(line.clone());
        Ok(line)
    }

    /// The next line with `text` in it.
    pub async fn wait_for(&mut self, text: &str) -> Result<String, TestError> {
        while let Some(line) = self.line().await? {
            if line.contains(text) {
                return Ok(line);
            }
        }
        Err(format!("it ended without `{text}`: {:#?}", self.printed).into())
    }

    /// The line with `text` that it has printed already.
    pub fn said(&self, text: &str) -> Result<&str, TestError> {
        let line = self.printed.iter().find(|line| line.contains(text));
        line.map(String::as_str)
            .ok_or_else(|| format!("no `{text}` in {:#?}", self.printed).into())
    }

    /// Where the page of the home is: the address a person types.
    pub fn page(&self) -> Result<SocketAddr, TestError> {
        let line = self.said("the page of your home is at")?;
        let address = line
            .split_whitespace()
            .find_map(|word| word.strip_prefix("http://"))
            .ok_or("no address")?;
        Ok(address.parse()?)
    }

    /// What a person enters in a device with Tasmota.
    pub fn for_devices(&self) -> Result<Access, TestError> {
        let line = self.said("your devices can connect to")?;
        let after = |word: &str| {
            let mut words = line.split_whitespace().skip_while(|next| *next != word);
            let value = words.nth(1).map(|value| value.trim_end_matches([',', '.']));
            value.ok_or_else(|| format!("no {word} in: {line}"))
        };
        let sign_in = SignIn::read(&path_in(self.said("sign-in for your devices is in")?)?)?;
        // The name is in the line as well, and is the same.
        assert_eq!(after("User")?, sign_in.name);
        Ok(Access {
            broker: SocketAddr::new(after("Host")?.parse()?, after("Port")?.parse()?),
            sign_in,
        })
    }

    /// The sign-in for the people of the home.
    pub fn for_people(&self) -> Result<SignIn, TestError> {
        SignIn::read(&path_in(self.said("sign-in for your family is in")?)?)
    }

    /// Press Ctrl-C, and wait until it has stopped in order. Returns everything
    /// it has printed.
    pub async fn stop(mut self) -> Result<Vec<String>, TestError> {
        let sent = Command::new("kill")
            .args(["-s", "INT", &self.process.id().to_string()])
            .status()?;
        assert!(sent.success());
        self.wait_for("home stopped cleanly").await?;
        while self.line().await?.is_some() {}
        let status = self.process.wait()?;
        assert!(status.success(), "{status}: {:#?}", self.printed);
        Ok(std::mem::take(&mut self.printed))
    }
}

/// The file that `line` ends with.
fn path_in(line: &str) -> Result<PathBuf, TestError> {
    let start = line
        .find('/')
        .ok_or_else(|| format!("no file in: {line}"))?;
    Ok(PathBuf::from(&line[start..]))
}

/// A name and a password as they stand in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignIn {
    pub name: String,
    pub password: String,
}

impl SignIn {
    /// Those in the file at `path`.
    pub fn read(path: &Path) -> Result<Self, TestError> {
        let text = std::fs::read_to_string(path)?;
        let value = |key: &str| {
            let value = text.lines().find_map(|line| line.strip_prefix(key));
            value
                .map(|value| value.trim().to_owned())
                .ok_or_else(|| format!("no line with `{key}`"))
        };
        Ok(Self {
            name: value("name:")?,
            password: value("password:")?,
        })
    }
}

/// What is entered in the settings of a device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Access {
    pub broker: SocketAddr,
    pub sign_in: SignIn,
}

/// What `cave-home <arguments>` prints. It must end well.
pub fn says(arguments: &[&str]) -> Result<String, TestError> {
    let output = Command::new(env!("CARGO_BIN_EXE_cave-home"))
        .args(arguments)
        .output()?;
    let said = String::from_utf8(output.stdout)?;
    let wrong = String::from_utf8(output.stderr)?;
    assert!(output.status.success(), "{arguments:?}: {said}{wrong}");
    Ok(said)
}
