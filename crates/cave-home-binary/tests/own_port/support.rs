// SPDX-License-Identifier: Apache-2.0
//! A home for the tests, and requests to it.

use crate::address::own_address;
use crate::client::{Answer, Client};
use cave_home_binary::node::LocalNode;
use cave_home_binary::server::{RuntimeConfig, run_until_on_listener};
use std::future::Future;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects one to be quick.
const WAIT: Duration = Duration::from_secs(60);

/// Take `step`, or fail the test when it is not done within [`WAIT`].
pub async fn within<F: Future>(what: &str, step: F) -> Result<F::Output, TestError> {
    timeout(WAIT, step)
        .await
        .map_err(|_| format!("{what}: not within {} seconds", WAIT.as_secs()).into())
}

/// Where the pods of the tests are.
pub const PODS: &str = "/api/v1/namespaces/default/pods";

/// A pod called `name`.
pub fn pod(name: &str) -> String {
    format!(
        r#"{{"apiVersion":"v1","kind":"Pod","metadata":{{"name":"{name}"}},"spec":{{"containers":[{{"name":"c","image":"x"}}]}}}}"#
    )
}

/// A running home without anything for the household.
pub struct Home {
    pub address: SocketAddr,
    stop: oneshot::Sender<()>,
    running: JoinHandle<std::io::Result<()>>,
}

impl Home {
    pub async fn start() -> Result<Self, TestError> {
        let listener = TcpListener::bind((own_address(), 0)).await?;
        let address = listener.local_addr()?;
        let config = RuntimeConfig::server(LocalNode::new("hub-01", "127.0.0.1"));
        let (stop, stopped) = oneshot::channel();
        let running = tokio::spawn(run_until_on_listener(config, listener, async {
            let _ = stopped.await;
        }));
        Ok(Self {
            address,
            stop,
            running,
        })
    }

    /// Stop it, and wait until it has stopped.
    pub async fn stop(self) -> TestResult {
        let _ = self.stop.send(());
        within("the stop of the home", self.running).await???;
        // Its port is free at once.
        TcpListener::bind(self.address).await?;
        Ok(())
    }

    /// The first line `line` of a request, the header every request has, and
    /// `headers`, each of them with the end of its line.
    pub fn head(&self, line: &str, headers: &str) -> String {
        format!("{line} HTTP/1.1\r\nHost: {}\r\n{headers}\r\n", self.address)
    }

    /// A request with `body`, which is JSON, and `headers`.
    pub fn with_body(&self, line: &str, headers: &str, body: &str) -> String {
        let length = body.len();
        let headers =
            format!("Content-Type: application/json\r\nContent-Length: {length}\r\n{headers}");
        self.head(line, &headers) + body
    }

    /// The request that makes the pod `name`.
    pub fn create(&self, name: &str) -> String {
        self.with_body(&format!("POST {PODS}"), "", &pod(name))
    }

    /// Send `request` on a connection of its own, and return the answer, which
    /// must be the only one.
    pub async fn ask(&self, request: impl AsRef<[u8]>) -> Result<Answer, TestError> {
        let mut client = Client::connect(self.address).await?;
        client.send(request).await?;
        let answer = client.answer().await?;
        let rest = client.rest().await?;
        if rest.is_empty() {
            Ok(answer)
        } else {
            Err(format!("after {answer:?} came {rest:?}").into())
        }
    }

    /// Whether there is a pod called `name`.
    pub async fn has_pod(&self, name: &str) -> Result<bool, TestError> {
        let answer = self
            .ask(self.head(&format!("GET {PODS}/{name}"), ""))
            .await?;
        match answer.status {
            200 => Ok(true),
            404 => Ok(false),
            _ => Err(format!("{answer:?}").into()),
        }
    }
}
