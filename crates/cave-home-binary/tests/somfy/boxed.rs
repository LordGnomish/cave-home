// SPDX-License-Identifier: Apache-2.0
//! A box from Somfy with an awning and a wind sensor, as small as it can be.

use crate::TestError;
use serde_json::{Value, json};
use std::io::{Error, ErrorKind};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::PrivateKeyDer;

pub const TOKEN: &str = "0123example4567";

const AWNING: &str = "io://1234-1234-1234/1";
const WIND: &str = "io://1234-1234-1234/2";

#[derive(Default)]
struct Inside {
    /// What whoever listens has not heard yet, `None` if nobody does.
    news: Option<Vec<Value>>,
    commands: Vec<String>,
}

pub struct Boxed {
    pub address: SocketAddr,
    inside: Arc<Mutex<Inside>>,
    server: JoinHandle<()>,
}

impl Drop for Boxed {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn open(inside: &Mutex<Inside>) -> MutexGuard<'_, Inside> {
    inside.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Boxed {
    pub async fn start() -> Result<Self, TestError> {
        let made = rcgen::generate_simple_self_signed(vec!["gateway.example".to_owned()])?;
        let key = PrivateKeyDer::try_from(made.signing_key.serialize_der())?;
        let provider = cave_home_freeathome::tls::provider();
        let config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(vec![made.cert.der().clone()], key)?;
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let inside = Arc::new(Mutex::new(Inside::default()));
        let shared = inside.clone();
        let server = tokio::spawn(async move {
            let mut guests = JoinSet::new();
            while let Ok((stream, _)) = listener.accept().await {
                guests.spawn(talk(acceptor.clone(), stream, shared.clone()));
            }
        });
        Ok(Self {
            address,
            inside,
            server,
        })
    }

    /// The wind blows so fast, in metres per second.
    pub fn blows(&self, speed: f64) {
        let event = json!({
            "name": "DeviceStateChangedEvent", "deviceURL": WIND,
            "deviceStates": [{ "name": "core:WindSpeedState", "type": 2, "value": speed }],
        });
        open(&self.inside)
            .news
            .iter_mut()
            .for_each(|news| news.push(event.clone()));
    }

    pub fn commands(&self) -> Vec<String> {
        open(&self.inside).commands.clone()
    }

    pub fn listeners(&self) -> usize {
        usize::from(open(&self.inside).news.is_some())
    }
}

async fn talk(
    acceptor: TlsAcceptor,
    stream: TcpStream,
    inside: Arc<Mutex<Inside>>,
) -> std::io::Result<()> {
    let mut stream = acceptor.accept(stream).await?;
    let mut buffer = Vec::new();
    loop {
        let text = String::from_utf8_lossy(&buffer).into_owned();
        let whole = text.split_once("\r\n\r\n").and_then(|(head, body)| {
            let mut lines = head.lines().map(str::to_lowercase);
            let length = lines.find_map(|line| {
                let value = line.strip_prefix("content-length:")?;
                value.trim().parse::<usize>().ok()
            });
            (body.len() >= length.unwrap_or_default()).then_some((head, body))
        });
        let Some((head, body)) = whole else {
            if stream.read_buf(&mut buffer).await? == 0 {
                return Ok(());
            }
            continue;
        };
        let first = head.lines().next().unwrap_or_default();
        let path = first.split(' ').nth(1).unwrap_or_default();
        let path = path.trim_start_matches("/enduser-mobile-web/1/enduserAPI/");
        let is_known = head.contains(&format!("Bearer {TOKEN}"));
        if !is_known && path != "apiVersion" {
            return Err(Error::from(ErrorKind::PermissionDenied));
        }
        let said = answer(&mut open(&inside), path, body).to_string();
        let length = said.len();
        let said = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n{said}");
        stream.write_all(said.as_bytes()).await?;
        stream.flush().await?;
        buffer.clear();
    }
}

fn answer(inside: &mut Inside, path: &str, body: &str) -> Value {
    match path {
        "apiVersion" => json!({ "protocolVersion": "2026.1.1-1" }),
        "setup" => json!({ "devices": [
            {
                "deviceURL": AWNING, "label": "Store banne", "available": true,
                "definition": {
                    "uiClass": "Awning", "widgetName": "PositionableHorizontalAwning",
                    "commands": [{ "commandName": "deploy" }, { "commandName": "undeploy" }],
                    "states": [{ "name": "core:OpenClosedState" }],
                },
                "states": [{ "name": "core:OpenClosedState", "type": 3, "value": "open" }],
            },
            {
                "deviceURL": WIND, "label": "Roof", "available": true,
                "definition": {
                    "uiClass": "WindSensor", "widgetName": "WindSpeedSensor",
                    "commands": [], "states": [{ "name": "core:WindSpeedState" }],
                },
                "states": [{ "name": "core:WindSpeedState", "type": 2, "value": 1.5 }],
            },
        ]}),
        "events/register" => {
            inside.news = Some(Vec::new());
            json!({ "id": "listener" })
        }
        "events/listener/fetch" => {
            json!(inside.news.as_mut().map(std::mem::take).unwrap_or_default())
        }
        "events/listener/unregister" => {
            inside.news = None;
            json!([])
        }
        "exec/apply" => {
            let order: Value = serde_json::from_str(body).unwrap_or_default();
            let command = &order["actions"][0]["commands"][0]["name"];
            let command = command.as_str().unwrap_or_default().to_owned();
            inside.commands.push(command);
            let event = json!({
                "name": "ExecutionStateChangedEvent", "execId": "exec", "newState": "COMPLETED",
            });
            inside
                .news
                .iter_mut()
                .for_each(|news| news.push(event.clone()));
            json!({ "execId": "exec" })
        }
        _ => Value::Null,
    }
}
