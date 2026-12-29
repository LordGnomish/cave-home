// SPDX-License-Identifier: Apache-2.0
//! A light strip with WLED in the program: its address stands in
//! `configuration.yaml`, and a rule switches it. What else strips say and take
//! is tested in cave-home-lighting-wled, whose `SOURCES.md` lists the pages of
//! the public documentation. No firmware was looked at. What this one says is of
//! a home of ours.

use crate::address::own_address;
use crate::program::{Program, says};
use crate::scratch::Scratch;
use crate::support::{TestError, TestResult, within};
use serde_json::{Value, json};
use std::fs;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::task::JoinHandle;

/// A strip that is called `Shelf`. It is off, and does not tell of changes by
/// itself.
pub struct LightStrip {
    pub address: SocketAddr,
    is_on: Arc<AtomicBool>,
    /// The page of every question, and what was sent with it.
    asked: UnboundedReceiver<(String, String)>,
    running: JoinHandle<()>,
}

impl Drop for LightStrip {
    fn drop(&mut self) {
        self.running.abort();
    }
}

impl LightStrip {
    pub async fn plug_in() -> Result<Self, TestError> {
        let listener = TcpListener::bind((own_address(), 0)).await?;
        let address = listener.local_addr()?;
        let is_on = Arc::<AtomicBool>::default();
        let (hears, asked) = unbounded_channel();
        let light = is_on.clone();
        let running = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                // Somebody who goes away in the middle has asked nothing.
                if let Ok(question) = answer(stream, &light).await {
                    let _ = hears.send(question);
                }
            }
        });
        Ok(Self {
            address,
            is_on,
            asked,
            running,
        })
    }

    /// Press the button on the strip.
    fn press(&self) {
        self.is_on.fetch_xor(true, Ordering::Relaxed);
    }

    /// Wait for the next question on `page`. Returns what was sent with it.
    async fn is_asked(&mut self, page: &str) -> Result<String, TestError> {
        let asked = async {
            loop {
                let (asked, sent) = self.asked.recv().await?;
                if asked == page {
                    return Some(sent);
                }
            }
        };
        let sent = within(page, asked).await?;
        sent.ok_or_else(|| "the strip has ended".into())
    }
}

/// Answer the question on `stream`, and do what it asks for. Returns its page, and
/// what was sent with it.
async fn answer(stream: TcpStream, light: &AtomicBool) -> Result<(String, String), TestError> {
    let mut stream = BufReader::new(stream);
    let mut first = String::new();
    stream.read_line(&mut first).await?;
    let page = first.split_whitespace().nth(1).ok_or("no page")?;
    let mut length = 0;
    loop {
        let mut line = String::new();
        stream.read_line(&mut line).await?;
        let line = line.trim_end().to_ascii_lowercase();
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("content-length:") {
            length = value.trim().parse()?;
        }
    }
    let mut sent = vec![0; length];
    stream.read_exact(&mut sent).await?;
    let told: Value = serde_json::from_slice(&sent).unwrap_or_default();
    if let Some(on) = told["on"].as_bool() {
        light.store(on, Ordering::Relaxed);
    }
    let state = json!({
        "on": light.load(Ordering::Relaxed),
        "bri": 128,
        "seg": [{ "id": 0, "start": 0, "stop": 30 }],
    });
    let says = match page {
        "/json/si" => {
            let info = json!({ "mac": "00005e005303", "name": "Shelf", "ws": -1 });
            json!({ "state": state, "info": info })
        }
        "/json/state" => state,
        "/json/eff" => json!(["Solid"]),
        "/json/pal" => json!(["Default"]),
        "/presets.json" => json!({}),
        _ => return Err(format!("there is no page {page}").into()),
    };
    let says = says.to_string();
    let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", says.len());
    stream.write_all((head + &says).as_bytes()).await?;
    Ok((page.to_owned(), String::from_utf8(sent)?))
}

/// Its address is all there is to write. The strip says the rest itself, and the
/// rules know it by its name. One without power is a line, and comes later.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_light_strip_is_in_the_home_by_its_address() -> TestResult {
    let mut strip = LightStrip::plug_in().await?;
    let nobody = TcpListener::bind((own_address(), 0)).await?.local_addr()?;
    let settings = format!(
        "\
wled:
  - {}
  - !secret attic
automation:
  - alias: No light on the shelf
    triggers: [{{trigger: state, entity_id: light.shelf, to: \"on\"}}]
    actions: [{{action: light.turn_off, target: {{entity_id: light.shelf}}}}]
",
        strip.address
    );
    let folder = Scratch::new()?;
    fs::write(folder.path().join("configuration.yaml"), settings)?;
    let secrets = format!("attic: http://{nobody}/\n");
    fs::write(folder.path().join("secrets.yaml"), secrets)?;
    let mut home = Program::run(folder.path(), &[]).await?;
    home.said("cave-home: your home connects to your light strips")?;
    let silent = "cave-home: the light strip at the secret attic does not answer — check that it \
                  has power, and that this is still its address";
    if home.said(silent).is_err() {
        home.wait_for(silent).await?;
    }
    // The home knows that it is off, before somebody presses its button.
    for page in ["/presets.json", "/json/si", "/json/si"] {
        strip.is_asked(page).await?;
    }
    strip.press();
    let told: Value = serde_json::from_str(&strip.is_asked("/json/state").await?)?;
    assert_eq!(told["on"], json!(false));
    let printed = home.stop().await?.join("\n");
    assert!(!printed.contains(&nobody.to_string()), "{printed}");
    let place = folder.path().to_string_lossy();
    let known = says(&["devices", "--data-dir", &place])?;
    assert!(known.contains("light.shelf"), "{known}");
    Ok(())
}
