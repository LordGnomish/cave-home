// SPDX-License-Identifier: Apache-2.0
//! A robot at an address: enough of HTTP and of Valetudo's interface to talk to
//! the home, and to misbehave when a test wants it to.

use super::flat::Answers;
use super::support::{TestError, within};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::OwnedWriteHalf;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::{JoinHandle, JoinSet};

/// How an answer goes wrong.
#[derive(Debug, Clone)]
pub enum Wrong {
    /// It says no, and why.
    Refuses(u16, &'static str),
    /// It answers with this, whatever it is.
    Says(&'static str),
    /// It does not answer at all.
    IsSilent,
    /// It answers after this time.
    IsSlow(Duration),
    /// The answer never ends.
    IsEndless,
    /// It breaks off in the middle.
    BreaksOff,
    /// It does not say that it is Valetudo.
    IsNoRobot,
}

/// What somebody has asked the robot for: the path below `/api/v2/` and the
/// body.
pub type Order = (String, Value);

#[derive(Default)]
struct Inside {
    answers: Answers,
    wrong: BTreeMap<String, Wrong>,
    /// `Basic` with the name and the password in base64, if it wants one.
    password: Option<String>,
    /// Every request since the start: its path, and whether a password came
    /// with it.
    requests: Vec<(String, bool)>,
    /// Where the events go, with the path of the stream.
    streams: Vec<(String, OwnedWriteHalf)>,
}

pub struct TestRobot {
    pub address: SocketAddr,
    inside: Arc<Mutex<Inside>>,
    orders: UnboundedReceiver<Order>,
    serving: JoinHandle<()>,
}

async fn both_at_one_port() -> io::Result<(TcpListener, TcpListener)> {
    let here = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = here.local_addr()?.port();
    let there = TcpListener::bind(("127.0.0.2", port)).await?;
    Ok((here, there))
}

impl TestRobot {
    pub async fn start(answers: Answers) -> Result<Self, TestError> {
        let any = SocketAddr::from(([127, 0, 0, 1], 0));
        Self::start_at(any, answers).await
    }

    /// Two robots at two addresses, with the same port.
    pub async fn start_two(one: Answers, other: Answers) -> Result<(Self, Self), TestError> {
        let (here, there) = within("a port that is free at both", async {
            loop {
                // Another test can have the port of the first at the second.
                if let Ok(both) = both_at_one_port().await {
                    return both;
                }
            }
        })
        .await?;
        Ok((Self::at(here, one)?, Self::at(there, other)?))
    }

    /// A robot that comes back to its address, or another one that gets it.
    pub async fn start_at(address: SocketAddr, answers: Answers) -> Result<Self, TestError> {
        let listener = within("the address is free", async {
            loop {
                match TcpListener::bind(address).await {
                    // Another test has it for the moment.
                    Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    bound => return bound,
                }
            }
        })
        .await??;
        Self::at(listener, answers)
    }

    fn at(listener: TcpListener, answers: Answers) -> Result<Self, TestError> {
        let address = listener.local_addr()?;
        let inside = Arc::new(Mutex::new(Inside {
            answers,
            ..Inside::default()
        }));
        let (sender, orders) = unbounded_channel();
        let serving = tokio::spawn(serve(listener, inside.clone(), sender));
        Ok(Self {
            address,
            inside,
            orders,
            serving,
        })
    }

    /// Have it ask for this name and password.
    pub fn wants(&self, basic: &str) {
        self.inside.lock().password = Some(format!("Basic {basic}"));
    }

    pub fn answers(&self, path: &str, answer: Value) {
        self.inside.lock().answers.insert(path.to_owned(), answer);
    }

    pub fn goes_wrong(&self, path: &str, wrong: Wrong) {
        self.inside.lock().wrong.insert(path.to_owned(), wrong);
    }

    pub fn works_again(&self, path: &str) {
        self.inside.lock().wrong.remove(path);
    }

    /// How often `path` was asked for until now.
    pub fn times(&self, path: &str) -> usize {
        let inside = self.inside.lock();
        inside
            .requests
            .iter()
            .filter(|(one, _)| one == path)
            .count()
    }

    /// How many requests came with a password until now.
    pub fn passwords(&self) -> usize {
        let inside = self.inside.lock();
        inside
            .requests
            .iter()
            .filter(|(_, has_one)| *has_one)
            .count()
    }

    /// The next thing it is asked for.
    pub async fn order(&mut self) -> Result<Order, TestError> {
        let order = within("an order", self.orders.recv()).await?;
        order.ok_or_else(|| "the robot has ended".into())
    }

    /// What it was asked for and nobody has looked at.
    pub fn orders_so_far(&mut self) -> Vec<Order> {
        std::iter::from_fn(|| self.orders.try_recv().ok()).collect()
    }

    /// Its state is `attributes` now, and it says so.
    pub async fn becomes(&self, attributes: Vec<Value>) -> Result<(), TestError> {
        let attributes = Value::Array(attributes);
        self.answers("robot/state/attributes", attributes.clone());
        let event = format!("event: StateAttributesUpdated\ndata: {attributes}\n\n");
        self.says("robot/state/attributes/sse", event.as_bytes())
            .await
    }

    /// Its map is `map` now, and it says so.
    pub async fn has_map(&self, map: &Value) -> Result<(), TestError> {
        self.answers("robot/state/map", map.clone());
        let event = format!("event: MapUpdated\ndata: {map}\n\n");
        self.says("robot/state/map/sse", event.as_bytes()).await
    }

    /// Send `bytes` to everybody who listens to the stream `path`. Somebody has
    /// to.
    pub async fn says(&self, path: &str, bytes: &[u8]) -> Result<(), TestError> {
        within("somebody who listens", async {
            while !self.has_listener(path) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?;
        let mut streams = std::mem::take(&mut self.inside.lock().streams);
        for (stream, writer) in &mut streams {
            if stream == path {
                // Whoever has hung up hears nothing.
                let _ = writer.write_all(bytes).await;
            }
        }
        self.inside.lock().streams.append(&mut streams);
        Ok(())
    }

    fn has_listener(&self, path: &str) -> bool {
        let inside = self.inside.lock();
        inside.streams.iter().any(|(stream, _)| stream == path)
    }

    /// End every stream, and take connections again.
    pub fn hangs_up(&self) {
        self.inside.lock().streams.clear();
    }

    /// Switch it off. Returns its address, for whoever comes back to it.
    pub async fn switch_off(self) -> SocketAddr {
        self.serving.abort();
        let _ = self.serving.await;
        self.inside.lock().streams.clear();
        self.address
    }
}

async fn serve(listener: TcpListener, inside: Arc<Mutex<Inside>>, orders: UnboundedSender<Order>) {
    // They end with the robot.
    let mut open = JoinSet::new();
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        let (inside, orders) = (inside.clone(), orders.clone());
        open.spawn(async move { answer(stream, &inside, &orders).await });
        while open.try_join_next().is_some() {}
    }
}

/// A request: its method, its path below `/api/v2/`, its password and its body.
struct Request {
    method: String,
    path: String,
    password: Option<String>,
    body: Vec<u8>,
}

async fn read(stream: &mut TcpStream) -> io::Result<Request> {
    let mut bytes = Vec::new();
    let end = loop {
        if let Some(end) = bytes.windows(4).position(|four| four == b"\r\n\r\n") {
            break end;
        }
        let mut piece = [0; 1024];
        let count = stream.read(&mut piece).await?;
        if count == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        bytes.extend_from_slice(&piece[..count]);
    };
    let head = String::from_utf8_lossy(&bytes[..end]).into_owned();
    let mut body = bytes.split_off(end + 4);
    let field = |name: &str| {
        let mut lines = head.lines().filter_map(|line| line.split_once(": "));
        lines
            .find(|(field, _)| field.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.to_owned())
    };
    let length = field("content-length").and_then(|length| length.parse().ok());
    let missing = length.unwrap_or(0_usize).saturating_sub(body.len());
    let mut rest = vec![0; missing];
    stream.read_exact(&mut rest).await?;
    body.append(&mut rest);
    let mut words = head.split(' ');
    let method = words.next().unwrap_or_default().to_owned();
    let path = words.next().unwrap_or_default();
    Ok(Request {
        method,
        path: path.trim_start_matches("/api/v2/").to_owned(),
        password: field("authorization"),
        body,
    })
}

fn head(status: u16, kind: &str, length: Option<usize>) -> String {
    let length = length.map(|length| format!("Content-Length: {length}\r\n"));
    format!(
        "HTTP/1.1 {status} X\r\nX-Valetudo-Version: 2026.12.0\r\nContent-Type: {kind}\r\n\
         Connection: close\r\n{}\r\n",
        length.unwrap_or_default()
    )
}

async fn answer(
    mut stream: TcpStream,
    inside: &Mutex<Inside>,
    orders: &UnboundedSender<Order>,
) -> io::Result<()> {
    let request = read(&mut stream).await?;
    let path = request.path.clone();
    let (wrong, is_welcome, known) = {
        let mut inside = inside.lock();
        inside
            .requests
            .push((path.clone(), request.password.is_some()));
        let is_welcome = inside.password.is_none() || inside.password == request.password;
        (
            inside.wrong.get(&path).cloned(),
            is_welcome,
            inside.answers.get(&path).cloned(),
        )
    };
    if !is_welcome {
        let text = "No credentials provided";
        let head = head(401, "text/html", Some(text.len()));
        return stream.write_all(format!("{head}{text}").as_bytes()).await;
    }
    let json = "application/json";
    match wrong {
        None => {}
        Some(Wrong::Refuses(status, why)) => {
            let text = json!(why).to_string();
            let head = head(status, json, Some(text.len()));
            return stream.write_all(format!("{head}{text}").as_bytes()).await;
        }
        Some(Wrong::Says(text)) => {
            let head = head(200, json, Some(text.len()));
            return stream.write_all(format!("{head}{text}").as_bytes()).await;
        }
        Some(Wrong::IsSilent) => return std::future::pending().await,
        Some(Wrong::IsSlow(time)) => tokio::time::sleep(time).await,
        Some(Wrong::IsEndless) => {
            stream.write_all(head(200, json, None).as_bytes()).await?;
            stream.write_all(b"[").await?;
            loop {
                stream.write_all(&[b' '; 4096]).await?;
            }
        }
        Some(Wrong::BreaksOff) => {
            let head = head(200, json, Some(1000));
            return stream.write_all(format!("{head}[1, 2").as_bytes()).await;
        }
        Some(Wrong::IsNoRobot) => {
            let text = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
            return stream.write_all(text.as_bytes()).await;
        }
    }
    if path.ends_with("/sse") {
        let text = format!("{}: sse-keep-alive\n", head(200, "text/event-stream", None));
        stream.write_all(text.as_bytes()).await?;
        let (mut reader, writer) = stream.into_split();
        inside.lock().streams.push((path, writer));
        // Until whoever listens hangs up, or the robot is switched off.
        while reader.read(&mut [0; 64]).await? > 0 {}
        return Ok(());
    }
    if request.method == "PUT" {
        let body = serde_json::from_slice(&request.body).unwrap_or_default();
        let _ = orders.send((path, body));
        let head = head(200, "text/plain", Some(2));
        return stream.write_all(format!("{head}OK").as_bytes()).await;
    }
    let (status, text) = known.map_or_else(
        || (404, "<html></html>".to_owned()),
        |answer| (200, answer.to_string()),
    );
    let head = head(status, json, Some(text.len()));
    stream.write_all(format!("{head}{text}").as_bytes()).await
}
