// SPDX-License-Identifier: Apache-2.0
//! A device that speaks Modbus TCP, in bytes, written from the
//! specifications.

use cave_home_energy::testing::{TestError, TestResult, same_place, within};
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::task::{JoinHandle, JoinSet};

/// How it answers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Mood {
    #[default]
    Well,
    /// Each answer comes after this time.
    Slow(Duration),
    /// It takes questions and says nothing.
    Silent,
    /// It closes the connection instead of an answer.
    HangsUp,
    /// The same for the next question only.
    HangsUpOnce,
    /// It says that it cannot, for this reason.
    Refuses(u8),
    /// The same for what begins at this address only.
    RefusesAt(u16, u8),
    /// The same once.
    RefusesOnceAt(u16, u8),
    /// It says nothing to what begins at this address.
    SilentAt(u16),
    /// It answers with these bytes behind the number of the question.
    Says(Vec<u8>),
}

#[derive(Default)]
struct Model {
    /// The registers there are, by unit and address.
    registers: BTreeMap<(u8, u16), u16>,
    mood: Mood,
    /// Unit, function and address of every question.
    asked: Vec<(u8, u8, u16)>,
    /// Open connections, the most there have been, and how many in all.
    connections: (usize, usize, usize),
}

#[derive(Default)]
struct Shared {
    model: Mutex<Model>,
    asked_now: Notify,
    hang_up: Notify,
}

pub struct Device {
    pub address: SocketAddr,
    shared: Arc<Shared>,
    running: Option<JoinHandle<()>>,
}

impl Device {
    /// Plug it in. It has no registers yet.
    pub async fn plug_in() -> Result<Self, TestError> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let mut device = Self {
            address: listener.local_addr()?,
            shared: Arc::default(),
            running: None,
        };
        device.run(listener);
        Ok(device)
    }

    fn run(&mut self, listener: TcpListener) {
        let shared = self.shared.clone();
        self.running = Some(tokio::spawn(async move {
            let mut connections = JoinSet::new();
            while let Ok((stream, _)) = listener.accept().await {
                connections.spawn(serve(shared.clone(), stream));
                while connections.try_join_next().is_some() {}
            }
        }));
    }

    /// Take its power.
    pub async fn unplug(&mut self) {
        if let Some(running) = self.running.take() {
            running.abort();
            let _ = running.await;
        }
    }

    /// Give it power again, in the same place.
    pub async fn plug_in_again(&mut self) -> TestResult {
        let listener = same_place(self.address).await?;
        self.run(listener);
        Ok(())
    }

    /// Have `values` in the registers of `unit` from `first` on.
    pub fn put(&self, unit: u8, first: u16, values: &[u16]) {
        let mut model = self.shared.model.lock();
        for (address, value) in (first..=u16::MAX).zip(values) {
            model.registers.insert((unit, address), *value);
        }
    }

    /// Take all registers of `unit` away.
    pub fn clear(&self, unit: u8) {
        let mut model = self.shared.model.lock();
        model.registers.retain(|(of, _), _| *of != unit);
    }

    pub fn is(&self, mood: Mood) {
        self.shared.model.lock().mood = mood;
    }

    /// Close every connection.
    pub fn hang_up(&self) {
        self.shared.hang_up.notify_waiters();
    }

    /// The most connections there have been at once, and how many in all.
    pub fn connections(&self) -> (usize, usize) {
        let (_, most, all) = self.shared.model.lock().connections;
        (most, all)
    }

    pub fn asked(&self) -> Vec<(u8, u8, u16)> {
        self.shared.model.lock().asked.clone()
    }

    /// Wait until it has been asked `more` questions from now on.
    pub async fn is_asked(&self, more: usize) -> TestResult {
        let until = self.asked().len() + more;
        within("questions", async {
            loop {
                let next = self.shared.asked_now.notified();
                if self.asked().len() >= until {
                    return;
                }
                next.await;
            }
        })
        .await
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        if let Some(running) = self.running.take() {
            running.abort();
        }
    }
}

/// Counts a connection for as long as it is open.
struct Open(Arc<Shared>);

impl Open {
    fn new(shared: Arc<Shared>) -> Self {
        let mut model = shared.model.lock();
        let (now, most, all) = model.connections;
        model.connections = (now + 1, most.max(now + 1), all + 1);
        drop(model);
        Self(shared)
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.0.model.lock().connections.0 -= 1;
    }
}

async fn serve(shared: Arc<Shared>, mut stream: TcpStream) -> Option<()> {
    let _open = Open::new(shared.clone());
    stream.set_nodelay(true).ok()?;
    loop {
        let mut head = [0; 7];
        let hang_up = shared.hang_up.notified();
        tokio::select! {
            () = hang_up => return None,
            read = stream.read_exact(&mut head) => read.ok()?,
        };
        let length = usize::from(u16::from_be_bytes([head[4], head[5]]));
        let mut question = vec![0; length.checked_sub(1)?];
        stream.read_exact(&mut question).await.ok()?;
        let unit = head[6];
        let word = |at: usize| {
            Some(u16::from_be_bytes([
                *question.get(at)?,
                *question.get(at + 1)?,
            ]))
        };
        let first = word(1)?;
        let mood = {
            let mut model = shared.model.lock();
            model.asked.push((unit, question[0], first));
            model.mood.clone()
        };
        shared.asked_now.notify_waiters();
        let answer = match mood {
            Mood::Slow(time) => {
                tokio::time::sleep(time).await;
                shared.model.lock().answer(unit, &question)
            }
            Mood::RefusesAt(at, why) if at == first => vec![question[0] | 0x80, why],
            Mood::SilentAt(at) if at == first => continue,
            Mood::RefusesOnceAt(at, why) if at == first => {
                shared.model.lock().mood = Mood::Well;
                vec![question[0] | 0x80, why]
            }
            Mood::Well | Mood::RefusesAt(..) | Mood::RefusesOnceAt(..) | Mood::SilentAt(_) => {
                shared.model.lock().answer(unit, &question)
            }
            Mood::Silent => continue,
            Mood::HangsUp => return None,
            Mood::HangsUpOnce => {
                shared.model.lock().mood = Mood::Well;
                return None;
            }
            Mood::Refuses(why) => vec![question[0] | 0x80, why],
            Mood::Says(bytes) => {
                stream.write_all(&head[..2]).await.ok()?;
                stream.write_all(&bytes).await.ok()?;
                continue;
            }
        };
        let mut bytes = head[..4].to_vec();
        bytes.extend(u16::try_from(answer.len() + 1).ok()?.to_be_bytes());
        bytes.push(unit);
        bytes.extend(answer);
        // In two pieces, as it can come through a network.
        let (begin, end) = bytes.split_at(bytes.len() / 2);
        stream.write_all(begin).await.ok()?;
        stream.flush().await.ok()?;
        tokio::task::yield_now().await;
        stream.write_all(end).await.ok()?;
    }
}

impl Model {
    fn answer(&mut self, unit: u8, question: &[u8]) -> Vec<u8> {
        let function = question[0];
        let word = |at: usize| u16::from_be_bytes([question[at], question[at + 1]]);
        let (first, second) = (word(1), word(3));
        let refuse = |why| vec![function | 0x80, why];
        match function {
            3 | 4 => {
                if !(1..=125).contains(&second) {
                    return refuse(3);
                }
                let mut answer = vec![function, u8::try_from(second * 2).unwrap_or_default()];
                for address in 0..second {
                    let address = first.checked_add(address);
                    let value = address.and_then(|address| self.registers.get(&(unit, address)));
                    let Some(value) = value else {
                        return refuse(2);
                    };
                    answer.extend(value.to_be_bytes());
                }
                answer
            }
            6 => {
                let Some(value) = self.registers.get_mut(&(unit, first)) else {
                    return refuse(2);
                };
                *value = second;
                question.to_vec()
            }
            16 => {
                let bytes = question[6..].len();
                if usize::from(question[5]) != bytes || usize::from(second) * 2 != bytes {
                    return refuse(3);
                }
                for (address, value) in (first..).zip(question[6..].chunks_exact(2)) {
                    let value = u16::from_be_bytes([value[0], value[1]]);
                    self.registers.insert((unit, address), value);
                }
                question[..5].to_vec()
            }
            _ => refuse(1),
        }
    }
}
