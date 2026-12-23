// SPDX-License-Identifier: Apache-2.0
//! Devices for the tests. They answer as devices do.

use crate::dns::{Data, Message, Name, kind};
use crate::ports::Ports;
use crate::testing::Answer;
use parking_lot::Mutex;
use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, UdpSocket};
use tokio::task::AbortHandle;

const MDNS: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);

/// Ends its task when it is dropped.
#[derive(Debug)]
struct Task(AbortHandle);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A socket that hears `group` at `port` and sends there, in the network of
/// `own`, next to others that do the same.
pub fn listen(group: Ipv4Addr, own: Ipv4Addr, port: u16) -> io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    #[cfg(not(target_os = "linux"))]
    socket.set_reuse_port(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&SockAddr::from(SocketAddrV4::new(
        Ipv4Addr::UNSPECIFIED,
        port,
    )))?;
    socket.join_multicast_v4(&group, &own)?;
    socket.set_multicast_if_v4(&own)?;
    UdpSocket::from_std(socket.into())
}

/// Devices that announce themselves over mDNS: all of them at one socket.
#[derive(Debug)]
pub struct Announcers {
    socket: Arc<UdpSocket>,
    answers: Arc<Mutex<Vec<Answer>>>,
    questions: Arc<Mutex<Vec<Message>>>,
    target: SocketAddr,
    _task: Task,
}

impl Announcers {
    pub fn start(ports: Ports, answers: Vec<Answer>) -> io::Result<Self> {
        Self::start_at(Ipv4Addr::LOCALHOST, ports, answers)
    }

    pub fn start_at(own: Ipv4Addr, ports: Ports, answers: Vec<Answer>) -> io::Result<Self> {
        let socket = Arc::new(listen(MDNS, own, ports.mdns)?);
        let target = SocketAddr::from((MDNS, ports.mdns));
        let answers = Arc::new(Mutex::new(answers));
        let questions = Arc::new(Mutex::new(Vec::new()));
        let task = tokio::spawn({
            let (socket, answers) = (Arc::clone(&socket), Arc::clone(&answers));
            let questions = Arc::clone(&questions);
            async move {
                let mut buffer = vec![0; 9000];
                while let Ok((length, _)) = socket.recv_from(&mut buffer).await {
                    let bytes = buffer.get(..length).unwrap_or_default();
                    let Some(message) = Message::read(bytes).ok().filter(|m| !m.is_answer) else {
                        continue;
                    };
                    questions.lock().push(message.clone());
                    let answers = answers.lock().clone();
                    let asked = answers.iter().filter(|one| is_asked(one, &message));
                    for (at, answer) in asked.enumerate() {
                        let _ = socket.send_to(&answer.bytes(), target).await;
                        if at % 20 == 19 {
                            // Devices do not all speak in the same moment.
                            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                        }
                    }
                }
            }
        });
        Ok(Self {
            socket,
            answers,
            questions,
            target,
            _task: Task(task.abort_handle()),
        })
    }

    /// Say this without being asked.
    pub async fn say(&self, bytes: &[u8]) -> io::Result<()> {
        self.socket.send_to(bytes, self.target).await?;
        Ok(())
    }

    /// From now on, these are there.
    pub async fn are_now(&self, answers: Vec<Answer>) {
        let bytes: Vec<_> = answers.iter().map(Answer::bytes).collect();
        *self.answers.lock() = answers;
        for bytes in bytes {
            // Without a cable nobody hears it.
            let _ = self.say(&bytes).await;
        }
    }

    /// The device with this name says goodbye and does not answer any more.
    pub async fn leave(&self, name: &str) {
        let mut leaving = Vec::new();
        self.answers.lock().retain(|answer| {
            let stays = answer.name != name;
            if !stays {
                leaving.push(answer.goodbye().bytes());
            }
            stays
        });
        for bytes in leaving {
            let _ = self.say(&bytes).await;
        }
    }

    /// The questions so far.
    pub fn questions(&self) -> Vec<Message> {
        self.questions.lock().clone()
    }
}

fn is_asked(answer: &Answer, message: &Message) -> bool {
    let service = Name::of(&answer.service);
    let is_known = message.records.iter().any(|record| {
        matches!(&record.data, Data::Ptr(name)
            if record.name == service && name.first() == answer.name)
    });
    message.questions.iter().any(|question| {
        (question.name == service && question.kind == kind::PTR && !is_known)
            || (question.name.first() == answer.name && question.name.is_directly_in(&service))
            || question.name == Name::of(&answer.host)
    })
}

/// A page at `address` that says `body` to everybody, and counts who asks.
#[derive(Debug)]
pub struct Page {
    pub place: SocketAddr,
    pub visits: Arc<Mutex<Vec<String>>>,
    _task: Task,
}

impl Page {
    pub async fn start(address: Ipv4Addr, body: &str) -> io::Result<Self> {
        let listener = TcpListener::bind((address, 0)).await?;
        let place = listener.local_addr()?;
        let visits = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&visits);
        let answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0; 2048];
                let length = stream.read(&mut request).await.unwrap_or(0);
                let text = String::from_utf8_lossy(request.get(..length).unwrap_or_default());
                seen.lock()
                    .push(text.lines().next().unwrap_or("").to_owned());
                let _ = stream.write_all(answer.as_bytes()).await;
            }
        });
        Ok(Self {
            place,
            visits,
            _task: Task(task.abort_handle()),
        })
    }
}

/// A device at `address` that hears `group` and gives `answer` to the sender
/// of every message for which it has one.
#[derive(Debug)]
pub struct Neighbour {
    _task: Task,
}

impl Neighbour {
    pub fn start(
        address: Ipv4Addr,
        group: SocketAddrV4,
        answer: impl Fn(&[u8]) -> Option<Vec<u8>> + Send + 'static,
    ) -> io::Result<Self> {
        Self::start_in(Ipv4Addr::LOCALHOST, address, group, answer)
    }

    /// The same, hearing the network of `own`.
    pub fn start_in(
        own: Ipv4Addr,
        address: Ipv4Addr,
        group: SocketAddrV4,
        answer: impl Fn(&[u8]) -> Option<Vec<u8>> + Send + 'static,
    ) -> io::Result<Self> {
        let ears = listen(*group.ip(), own, group.port())?;
        let mouth = std::net::UdpSocket::bind((address, 0))?;
        mouth.set_nonblocking(true)?;
        let mouth = UdpSocket::from_std(mouth)?;
        let task = tokio::spawn(async move {
            let mut buffer = vec![0; 2048];
            while let Ok((length, from)) = ears.recv_from(&mut buffer).await {
                if let Some(answer) = answer(buffer.get(..length).unwrap_or_default()) {
                    let _ = mouth.send_to(&answer, from).await;
                }
            }
        });
        Ok(Self {
            _task: Task(task.abort_handle()),
        })
    }
}
