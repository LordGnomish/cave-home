// SPDX-License-Identifier: Apache-2.0
//! A piece of the network between the hub and a device, which can be cut.

use crate::TestResult;
use parking_lot::Mutex;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::net::UdpSocket;
use tokio::task::JoinHandle;

pub struct Relay {
    pub address: SocketAddr,
    is_cut: Arc<AtomicBool>,
    device: Arc<Mutex<Option<SocketAddr>>>,
    running: JoinHandle<()>,
}

impl Relay {
    pub async fn new() -> TestResult<Self> {
        let socket = UdpSocket::bind("127.0.0.1:0").await?;
        let address = socket.local_addr()?;
        let is_cut = Arc::new(AtomicBool::new(false));
        let device = Arc::new(Mutex::new(None));
        let (cut, there) = (is_cut.clone(), device.clone());
        let running = tokio::spawn(async move {
            let mut bytes = [0; 2048];
            let mut hub = None;
            loop {
                let Ok((length, from)) = socket.recv_from(&mut bytes).await else {
                    continue;
                };
                let device = *there.lock();
                let to = if Some(from) == device {
                    hub
                } else {
                    hub = Some(from);
                    device
                };
                if let Some(to) = to.filter(|_| !cut.load(Ordering::Relaxed)) {
                    let _ = socket.send_to(&bytes[..length], to).await;
                }
            }
        });
        Ok(Self {
            address,
            is_cut,
            device,
            running,
        })
    }

    /// The device at the other end.
    pub fn leads_to(&self, device: SocketAddr) {
        *self.device.lock() = Some(device);
    }

    pub fn cut(&self, is_cut: bool) {
        self.is_cut.store(is_cut, Ordering::Relaxed);
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.running.abort();
    }
}
