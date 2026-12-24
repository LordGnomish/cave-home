// SPDX-License-Identifier: Apache-2.0
//! A small `OpenGarage` for the tests, with a door that needs the test to
//! arrive.

use crate::support::TestError;
use crate::wire::{answer, next};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::task::{JoinHandle, JoinSet};

pub const KEY: &str = "example&key";

struct Inside {
    /// What it says of itself.
    state: Value,
    /// What it answers to an order.
    result: Value,
    /// It answers everything with this.
    says: Option<String>,
    /// It takes so long for the answer to an order.
    slow: Duration,
    /// What it was asked besides how it is.
    orders: Vec<String>,
}

pub struct OpenGarage {
    pub address: SocketAddr,
    inside: Arc<Mutex<Inside>>,
    server: JoinHandle<()>,
}

impl Drop for OpenGarage {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl OpenGarage {
    /// One at a door that is closed.
    pub async fn start() -> Result<Self, TestError> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let inside = Arc::new(Mutex::new(Inside {
            state: json!({
                "dist": 23, "door": 0, "vehicle": 1, "rcnt": 5, "fwv": 127,
                "name": "My OpenGarage", "mac": "00:00:5E:00:53:01", "cid": 1, "rssi": -61,
                "temp": 11.5, "humid": 60.0,
            }),
            result: json!({ "result": 1 }),
            says: None,
            slow: Duration::ZERO,
            orders: Vec::new(),
        }));
        Ok(Self {
            address,
            server: serve(listener, inside.clone()),
            inside,
        })
    }

    pub fn is(&self, name: &str, value: impl Into<Value>) {
        self.inside.lock().state[name] = value.into();
    }

    pub fn forgets(&self, name: &str) {
        if let Some(state) = self.inside.lock().state.as_object_mut() {
            state.remove(name);
        }
    }

    pub fn answers(&self, result: i64) {
        self.inside.lock().result = json!({ "result": result });
    }

    pub fn says(&self, text: Option<&str>) {
        self.inside.lock().says = text.map(str::to_owned);
    }

    pub fn is_slow(&self, slow: Duration) {
        self.inside.lock().slow = slow;
    }

    pub fn orders(&self) -> Vec<String> {
        self.inside.lock().orders.clone()
    }

    pub async fn goes_away(&mut self) {
        self.server.abort();
        let _ = (&mut self.server).await;
    }

    pub async fn comes_back(&mut self) -> Result<(), TestError> {
        let listener = loop {
            match TcpListener::bind(self.address).await {
                Ok(listener) => break listener,
                Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
            }
        };
        self.server = serve(listener, self.inside.clone());
        Ok(())
    }
}

fn serve(listener: TcpListener, inside: Arc<Mutex<Inside>>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut guests = JoinSet::new();
        while let Ok((mut stream, _)) = listener.accept().await {
            let inside = inside.clone();
            guests.spawn(async move {
                let mut buffer = Vec::new();
                while let Ok(Some(question)) = next(&mut stream, &mut buffer).await {
                    let is_order = question.path.starts_with("/cc");
                    let slow = inside.lock().slow;
                    let said = {
                        let mut inside = inside.lock();
                        if is_order {
                            let (method, path) = (&question.method, &question.path);
                            let order = format!("{method} {path} {}", question.body);
                            inside.orders.push(order.trim_end().to_owned());
                        }
                        let said = if is_order {
                            &inside.result
                        } else {
                            &inside.state
                        };
                        inside.says.clone().unwrap_or_else(|| said.to_string())
                    };
                    if is_order {
                        tokio::time::sleep(slow).await;
                    }
                    if answer(&mut stream, 200, &said).await.is_err() {
                        return;
                    }
                }
            });
        }
    })
}
