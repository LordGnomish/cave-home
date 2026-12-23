// SPDX-License-Identifier: Apache-2.0
//! A simulated light strip with WLED, as far as the program needs one: what
//! strips say and take is tested in cave-home-lighting-wled, whose `SOURCES.md`
//! lists the pages of the public documentation. No firmware was looked at. What
//! it says is of a home of ours.

use crate::address::own_address;
use crate::support::{TestError, within};
use serde_json::{Value, json};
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
    pub fn press(&self) {
        self.is_on.fetch_xor(true, Ordering::Relaxed);
    }

    /// Wait for the next question on `page`. Returns what was sent with it.
    pub async fn is_asked(&mut self, page: &str) -> Result<String, TestError> {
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
