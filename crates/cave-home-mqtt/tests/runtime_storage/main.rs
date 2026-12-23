// SPDX-License-Identifier: Apache-2.0
//! What is there again after a restart of the server, over real sockets and with
//! real files; and what a disk that is slow or broken does to the devices, which
//! is nothing. Compiled only with `--features runtime`.
//!
//! Every test with a [`Version`] runs for both. What exactly is kept, and that a
//! power cut at any moment does no harm to it, is in the program `storage`.
#![cfg(feature = "runtime")]

mod device;
mod disk;
mod killed;
mod log;
mod restart;

use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::runtime::{LocalClient, Server};
use cave_home_mqtt::storage::{Disk, SaveTimes};
use device::{Device, Version};
use std::fs;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult<T = ()> = Result<T, TestError>;

/// Upper bound for any single step: a broker that does not answer fails the
/// test instead of hanging it.
const WAIT: Duration = Duration::from_secs(60);

/// Take `step`, or fail the test when it is not done within [`WAIT`].
async fn within<F: Future>(what: &str, step: F) -> TestResult<F::Output> {
    timeout(WAIT, step)
        .await
        .map_err(|_| format!("{what}: not within {} seconds", WAIT.as_secs()).into())
}

/// Look until `is_so`.
async fn until(what: &str, is_so: impl Fn() -> bool + Send + Sync) -> TestResult {
    within(what, async {
        while !is_so() {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
}

/// A thousandth of the usual times and less, so that nobody has to wait.
const QUICK: SaveTimes = SaveTimes {
    soon: Duration::from_millis(1),
    apart: Duration::from_millis(20),
    later: Duration::from_millis(50),
};

/// A folder of its own for one test. It goes with the test.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-server-{}-{number}", std::process::id());
        Self(std::env::temp_dir().join(name))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A server on a port of the loopback interface, and a client inside its
/// process.
struct Home {
    server: Arc<Server>,
    address: SocketAddr,
    hub: LocalClient,
    serving: JoinHandle<io::Result<()>>,
}

fn open_server() -> Server {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    Server::new(Broker::new(BrokerConfig::default(), auth))
}

impl Home {
    async fn of(server: Server) -> TestResult<Self> {
        let server = Arc::new(server);
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let hub = server.local_client("hub").await?;
        let accepting = server.clone();
        let serving = tokio::spawn(async move { accepting.serve_tcp(listener).await });
        Ok(Self {
            server,
            address,
            hub,
            serving,
        })
    }

    async fn on(disk: impl Disk + 'static, times: SaveTimes) -> TestResult<Self> {
        // Before the server can write to it.
        log::installed();
        let server = open_server().with_save_times(times).with_storage(disk)?;
        Self::of(server).await
    }

    async fn stop(self) -> TestResult {
        within("the stop", self.server.stop()).await?;
        within("the end of the listener", self.serving).await???;
        Ok(())
    }

    /// The device `client_id` connects, and `session_present` is what the CONNACK
    /// says.
    async fn device(
        &self,
        version: Version,
        client_id: &str,
        session_present: bool,
    ) -> TestResult<Device> {
        Device::connect(self.address, version, client_id, session_present).await
    }
}
