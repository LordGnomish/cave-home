// SPDX-License-Identifier: Apache-2.0
//! An awning behind a box from Somfy, with the program as a person starts it:
//! the settings in `configuration.yaml`, the rule in `automations.yaml`, and a
//! box on 127.0.0.1 that is written for this test.

#[path = "../address/mod.rs"]
mod address;
mod boxed;
#[path = "../scratch/mod.rs"]
mod scratch;

use address::own_address;
use boxed::{Boxed, TOKEN};
use scratch::Scratch;
use std::future::Future;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// Upper bound for any single step.
const WAIT: Duration = Duration::from_secs(60);

const RULE: &str = "
- id: awning_in
  alias: Bring the awning in when the wind rises
  triggers:
    - trigger: numeric_state
      entity_id: sensor.roof_wind_speed
      above: 10
  actions:
    - action: cover.close_cover
      target:
        entity_id: cover.terrace_awning
";

async fn within<F: Future>(what: &str, step: F) -> Result<F::Output, TestError> {
    tokio::time::timeout(WAIT, step)
        .await
        .map_err(|_| format!("{what}: not within {} seconds", WAIT.as_secs()).into())
}

/// `cave-home run`, which is ended when this is dropped.
struct Program {
    process: Child,
    lines: UnboundedReceiver<String>,
    printed: Vec<String>,
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Program {
    fn start(data_dir: &Path) -> Result<Self, TestError> {
        let address = own_address();
        // All of them are open at the same time, so they differ.
        let open = [(); 3].map(|()| TcpListener::bind((address, 0)));
        let mut ports = Vec::new();
        for listener in &open {
            let listener = listener.as_ref().map_err(ToString::to_string)?;
            ports.push(listener.local_addr()?.port().to_string());
        }
        drop(open);
        let address = address.to_string();
        let mut process = Command::new("sh")
            .args(["-c", "exec \"$0\" \"$@\" 2>&1"])
            .arg(env!("CARGO_BIN_EXE_cave-home"))
            .args(["run", "--bind", &address, "--port", &ports[0]])
            .args(["--device-bind", &address, "--device-port", &ports[1]])
            .args(["--portal-bind", &address, "--portal-port", &ports[2]])
            .arg("--data-dir")
            .arg(data_dir)
            .stdout(Stdio::piped())
            .spawn()?;
        let output = process.stdout.take().ok_or("no output")?;
        let (sender, lines) = unbounded_channel();
        std::thread::spawn(move || {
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

    async fn wait_for(&mut self, text: &str) -> TestResult {
        while let Some(line) = within(text, self.lines.recv()).await? {
            self.printed.push(line);
            if self.printed.iter().any(|line| line.contains(text)) {
                return Ok(());
            }
        }
        Err(format!("it ended without `{text}`: {:#?}", self.printed).into())
    }

    /// Press Ctrl-C, and wait until it has stopped in order.
    async fn stop(mut self) -> Result<Vec<String>, TestError> {
        let id = self.process.id().to_string();
        assert!(
            Command::new("kill")
                .args(["-s", "INT", &id])
                .status()?
                .success()
        );
        self.wait_for("home stopped cleanly").await?;
        let status = self.process.wait()?;
        assert!(status.success(), "{status}: {:#?}", self.printed);
        Ok(std::mem::take(&mut self.printed))
    }
}

/// What `cave-home <command>` says about the home in `folder`, and whether it
/// has ended well.
fn says(command: &str, folder: &Path) -> Result<(String, bool), TestError> {
    let output = Command::new(env!("CARGO_BIN_EXE_cave-home"))
        .arg(command)
        .arg("--data-dir")
        .arg(folder)
        .output()?;
    let said = [output.stdout, output.stderr].concat();
    Ok((String::from_utf8(said)?, output.status.success()))
}

fn write(folder: &Path, boxed: &Boxed, more: &str) -> TestResult {
    let port = boxed.address.port();
    let settings = format!(
        "somfy:\n  host: 127.0.0.1\n  port: {port}\n  token: !secret somfy_token\n  devices:\n    \
         Store banne:\n      name: Terrace awning\n{more}"
    );
    std::fs::write(folder.join("configuration.yaml"), settings)?;
    let secrets = format!("somfy_token: {TOKEN}\n");
    std::fs::write(folder.join("secrets.yaml"), secrets)?;
    std::fs::write(folder.join("automations.yaml"), RULE)?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_awning_comes_in_when_the_wind_rises() -> TestResult {
    let boxed = Boxed::start().await?;
    let folder = Scratch::new()?;
    write(folder.path(), &boxed, "")?;
    let (checked, is_fine) = says("check-config", folder.path())?;
    assert!(is_fine && checked.contains("is all right"), "{checked}");
    assert!(!checked.contains(TOKEN), "{checked}");

    let mut program = Program::start(folder.path())?;
    program.wait_for("follows 1 rule").await?;
    // What a rule calls them is there for everybody to read.
    let names = async {
        loop {
            let (devices, _) = says("devices", folder.path())?;
            if devices.contains("cover.terrace_awning") {
                return Ok::<_, TestError>(devices);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let devices = within("the awning has a name", names).await??;
    assert!(devices.contains("Terrace awning"), "{devices}");
    assert!(devices.contains("sensor.roof_wind_speed"), "{devices}");
    assert_eq!(boxed.commands(), [""; 0]);

    boxed.blows(14.5);
    let comes_in = async {
        while boxed.commands().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    within("the awning comes in", comes_in).await?;

    let printed = program.stop().await?;
    assert_eq!(boxed.commands(), ["undeploy"]);
    // The rule has found everything it names.
    let about = |line: &&String| line.contains("terrace_awning") || line.contains("roof_wind");
    assert_eq!(printed.iter().find(about), None);
    // It has said good-bye.
    assert_eq!(boxed.listeners(), 0);
    let token = printed.iter().find(|line| line.contains(TOKEN));
    assert_eq!(token, None);
    Ok(())
}

/// Somebody has put the file about the box right while the home runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_can_be_read_again_needs_no_new_start() -> TestResult {
    let boxed = Boxed::start().await?;
    let folder = Scratch::new()?;
    write(folder.path(), &boxed, "")?;
    let file = folder.path().join("somfy.json");
    std::fs::write(&file, "{")?;
    let mut program = Program::start(folder.path())?;
    program
        .wait_for("about your Somfy box cannot be read")
        .await?;
    assert_eq!(boxed.listeners(), 0);
    std::fs::remove_file(&file)?;
    let connects = async {
        while boxed.listeners() == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    within("it connects", connects).await?;
    let printed = program.stop().await?;
    // It says so when it does, and not each time that it has tried.
    let line = "your home connects to your Somfy box";
    let lines = printed.iter().filter(|one| one.contains(line));
    assert_eq!(lines.count(), 1, "{printed:#?}");
    Ok(())
}

/// The home starts without the box, says where the mistake is, and does not say
/// what the token is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mistake_does_not_stop_the_home() -> TestResult {
    let boxed = Boxed::start().await?;
    let folder = Scratch::new()?;
    write(folder.path(), &boxed, "  hots: 1\n")?;
    let expected = "configuration.yaml, line 8: `hots` is not a field of your Somfy box; did you \
                    mean `host`?";
    let (checked, is_fine) = says("check-config", folder.path())?;
    assert!(!is_fine && checked.contains(expected), "{checked}");
    assert!(!checked.contains(TOKEN), "{checked}");
    let mut program = Program::start(folder.path())?;
    program.wait_for(expected).await?;
    program.wait_for("the page of your home is at").await?;
    let printed = program.stop().await?.join("\n");
    assert!(printed.contains("starts without `somfy`"), "{printed}");
    assert!(!printed.contains(TOKEN), "{printed}");
    Ok(())
}
