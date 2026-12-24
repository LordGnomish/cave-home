// SPDX-License-Identifier: Apache-2.0
//! Asks a real ntfy server the questions of `tests/phone/recorded/ntfy.jsonl`,
//! and writes its answers down there. The tests ask the server of this crate the
//! same and compare.
//!
//! ```text
//! cargo run -p cave-home-notify --example record_ntfy -- /path/to/ntfy
//! ```
//!
//! ntfy is started here with a folder of its own, on this computer only.
//! Each line but the first is one question, `ask`, with the `answer` to it. A new
//! question is a line with `ask` alone. Where this home answers something else on
//! purpose, `here` has its status, its number for what is wrong, and why.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

type Error = Box<dyn std::error::Error + Send + Sync>;

const FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/phone/recorded/ntfy.jsonl"
);

/// The password of everybody here, for as long as the program runs.
const PASSWORD: &str = "for-the-recording";

/// The time at which every recording begins: when it was made is nobody's matter, and
/// two of them can be compared.
const BEGINNING: u64 = 1_700_000_000;

/// The times of a recording are not longer than this after its beginning.
const LONGEST: u64 = 30 * 24 * 60 * 60;

/// Who may do what, as in the household of the tests.
const ACCESS: &[(&str, &str, &str)] = &[
    ("anna", "anna", "rw"),
    ("ben", "ben", "rw"),
    ("gate", "doorbell", "wo"),
    ("anna", "doorbell", "ro"),
    ("ben", "doorbell", "ro"),
    ("everyone", "weather", "rw"),
    ("everyone", "garden", "rw"),
    ("everyone", "cellar", "rw"),
    ("everyone", "attic", "rw"),
];

/// A server that ends with this program, and the folder it has.
struct Server {
    child: std::process::Child,
    folder: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    let program = std::env::args().nth(1).ok_or("where is ntfy?")?;
    let folder = std::env::temp_dir().join(format!("record-ntfy-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let version = output(Command::new(&program).arg("--version"))?;
    let version = version.trim().rsplit(' ').next().unwrap_or_default();
    let port = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port();
    let address = format!("127.0.0.1:{port}");
    let settings = settings(&folder, &address)?;
    let child = Command::new(&program)
        .args(["serve", "--config"])
        .arg(&settings)
        .stderr(Stdio::null())
        .spawn()?;
    let server = Server { child, folder };
    let http = reqwest::Client::builder()
        .no_proxy()
        .pool_max_idle_per_host(0)
        .build()?;
    let mut tries = 0;
    while http
        .get(format!("http://{address}/v1/health"))
        .send()
        .await
        .is_err()
    {
        tries += 1;
        if tries > 100 {
            return Err("ntfy does not answer".into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    allow(&program, &settings)?;
    let began = now()?;
    let mut lines = vec![json!({ "server": "ntfy", "version": version }).to_string()];
    for line in std::fs::read_to_string(FILE)?.lines() {
        let line: Value = serde_json::from_str(line)?;
        let Some(ask) = line.get("ask") else { continue };
        let answer = answer(&http, &address, ask).await?;
        let mut told = json!({ "ask": ask, "answer": answer });
        if let Some(here) = line.get("here") {
            told["here"] = here.clone();
        }
        lines.push(told.to_string());
    }
    std::fs::write(FILE, moved(&(lines.join("\n") + "\n"), began))?;
    drop(server);
    println!("{} answers of ntfy {version}", lines.len() - 1);
    Ok(())
}

/// `text` with its times as if the recording had begun at [`BEGINNING`] and not at
/// `began`.
fn moved(text: &str, began: u64) -> String {
    let mut moved = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(|c: char| c.is_ascii_digit()) {
        let (before, number) = rest.split_at(start);
        let end = number.find(|c: char| !c.is_ascii_digit());
        let (number, after) = number.split_at(end.unwrap_or(number.len()));
        moved.push_str(before);
        match number.parse::<u64>() {
            Ok(time) if (began..began + LONGEST).contains(&time) => {
                moved.push_str(&(time - began + BEGINNING).to_string());
            }
            _ => moved.push_str(number),
        }
        rest = after;
    }
    moved + rest
}

/// The settings of the server: nobody may do anything that is not in [`ACCESS`],
/// and nobody has to wait.
fn settings(folder: &Path, address: &str) -> Result<PathBuf, Error> {
    let file = folder.join("server.yml");
    let text = json!({
        "listen-http": address,
        "base-url": format!("http://{address}"),
        "cache-file": folder.join("cache.db"),
        "auth-file": folder.join("auth.db"),
        "auth-default-access": "deny-all",
        "visitor-request-limit-burst": 100_000,
        "visitor-auth-failure-limit-burst": 100_000,
    });
    // JSON is YAML.
    std::fs::write(&file, text.to_string())?;
    Ok(file)
}

fn allow(program: &str, settings: &Path) -> Result<(), Error> {
    for name in ["anna", "ben", "gate"] {
        output(
            Command::new(program)
                .args(["user", "--config"])
                .arg(settings)
                .args(["add", name])
                .env("NTFY_PASSWORD", PASSWORD),
        )?;
    }
    for (name, topic, may) in ACCESS {
        output(
            Command::new(program)
                .args(["access", "--config"])
                .arg(settings)
                .args([name, topic, may]),
        )?;
    }
    Ok(())
}

fn output(command: &mut Command) -> Result<String, Error> {
    let done = command.output()?;
    if done.status.success() {
        return Ok(String::from_utf8(done.stdout)?);
    }
    Err(String::from_utf8_lossy(&done.stderr).into_owned().into())
}

fn now() -> Result<u64, Error> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

/// What the server says to `ask`.
async fn answer(http: &reqwest::Client, address: &str, ask: &Value) -> Result<Value, Error> {
    let text = |name: &str| ask[name].as_str();
    let method = text("method").unwrap_or("GET").parse::<reqwest::Method>()?;
    let path = text("path").ok_or("a question without a path")?;
    let mut request = http.request(method, format!("http://{address}{path}"));
    if let Some(name) = text("as") {
        request = request.basic_auth(name, Some(PASSWORD));
    }
    for (name, value) in ask["headers"].as_object().into_iter().flatten() {
        request = request.header(name, value.as_str().ok_or("a header is a text")?.as_bytes());
    }
    if let Some(body) = text("body") {
        request = request.body(body.to_owned());
    }
    let at = now()?;
    let given = request.send().await?;
    let status = given.status().as_u16();
    let kind = given.headers().get("content-type");
    let kind = kind.map(|kind| kind.to_str()).transpose()?;
    let kind = kind.map(str::to_owned);
    Ok(json!({ "at": at, "status": status, "type": kind, "body": given.text().await? }))
}
