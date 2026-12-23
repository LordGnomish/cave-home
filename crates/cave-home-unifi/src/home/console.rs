// SPDX-License-Identifier: Apache-2.0
//! The way to the console that Network and Protect share: one account, one
//! certificate, one session.

use super::StartError;
use super::memory::Memory;
use crate::auth::Credentials;
use crate::client::ConsoleClient;
use crate::console::Console;
use crate::error::{Result, UnifiError};
use crate::tls::{ConsoleCertificate, Fingerprint};
use crate::transport::ReqwestTransport;
use crate::ws::{TungsteniteConnector, WsConnection, WsConnector, WsRequest};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// How long a console may take to answer (Home Assistant gives it 10 seconds
/// as well: `components/unifi/hub/api.py`, release 2026.5.2).
pub const ANSWER_LIMIT: Duration = Duration::from_secs(10);

/// One port of the console with the certificate it has to have.
pub struct Gate {
    /// The address and the port, as the file knows them.
    address: String,
    pub certificate: Arc<ConsoleCertificate>,
    memory: Arc<Memory>,
    /// A person has given the certificate, so there is nothing to remember.
    is_given: bool,
}

impl Gate {
    /// # Errors
    /// [`StartError::Memory`]
    pub fn new(
        address: String,
        given: Option<Fingerprint>,
        memory: Arc<Memory>,
    ) -> std::result::Result<Self, StartError> {
        let known = match given {
            Some(given) => Some(given),
            None => memory.certificate(&address)?,
        };
        let certificate = known.map_or_else(ConsoleCertificate::first, ConsoleCertificate::known);
        Ok(Self {
            address,
            certificate,
            memory,
            is_given: given.is_some(),
        })
    }

    /// The console has been there: remember its certificate, and whatever else
    /// is new.
    pub fn is_open(&self) {
        if let Some(certificate) = self.certificate.fingerprint().filter(|_| !self.is_given) {
            self.memory.remember_certificate(&self.address, certificate);
        }
        self.keep();
    }

    /// The file in which its certificate is remembered, `None` if a person has
    /// given it.
    pub fn file(&self) -> Option<PathBuf> {
        (!self.is_given).then(|| self.memory.path().to_owned())
    }

    /// Write what is new without holding up anybody.
    pub fn keep(&self) {
        drop(self.kept());
    }

    /// Write what is new. It is in the file when the answer is there.
    pub fn kept(&self) -> tokio::task::JoinHandle<()> {
        let memory = self.memory.clone();
        tokio::task::spawn_blocking(move || memory.save())
    }

    pub fn transport(&self) -> std::result::Result<ReqwestTransport, StartError> {
        ReqwestTransport::trusting(&self.certificate, ANSWER_LIMIT)
            .map_err(|error| StartError::Connection(error.to_string()))
    }

    pub fn connector(&self) -> TungsteniteConnector {
        TungsteniteConnector::trusting(&self.certificate)
    }
}

/// The console, and somebody who is signed in there.
pub struct Station {
    pub client: ConsoleClient<ReqwestTransport>,
    connector: TungsteniteConnector,
    pub gate: Gate,
    /// Whether the home has a key instead of a name and a password.
    pub has_key: bool,
}

impl Station {
    /// # Errors
    /// [`StartError::Connection`]
    pub fn new(
        console: Console,
        sign_in: Credentials,
        gate: Gate,
    ) -> std::result::Result<Self, StartError> {
        Ok(Self {
            has_key: sign_in.is_api_key(),
            client: ConsoleClient::new(console, gate.transport()?, sign_in),
            connector: gate.connector(),
            gate,
        })
    }

    /// Open the stream of messages at `url`. If the session has ended, sign in
    /// again.
    ///
    /// # Errors
    /// The console does not answer or refuses.
    pub async fn listen(&self, url: String) -> Result<Box<dyn WsConnection>> {
        let request = || WsRequest {
            url: url.clone(),
            headers: self.client.session_headers(),
        };
        let number = self.client.session_number();
        match self.connector.connect(request()).await {
            Err(UnifiError::Unauthorized(_)) => {
                self.client.renew(number).await?;
                self.connector.connect(request()).await
            }
            other => other,
        }
    }
}

/// For the tests of what does not go over the wire: a home, and a console that
/// nobody asks.
#[cfg(test)]
pub mod parts {
    use super::super::hands::Hands;
    use super::{Arc, Console, Credentials, Gate, Memory, PathBuf, Station};
    use crate::testing::TestError;
    use cave_home_hub::{Home, HomeConfig};
    use std::sync::atomic::{AtomicU32, Ordering};
    use tokio::runtime::Handle;
    use tokio::sync::watch;

    /// Tells the folders of one test process apart.
    static NUMBER: AtomicU32 = AtomicU32::new(0);

    pub struct Parts {
        pub home: Home,
        pub memory: Arc<Memory>,
        pub station: Arc<Station>,
        pub hands: Hands,
        folder: PathBuf,
        _stop: watch::Sender<bool>,
    }

    impl Parts {
        pub fn new() -> Result<Self, TestError> {
            let number = NUMBER.fetch_add(1, Ordering::Relaxed);
            let name = format!("cave-home-unifi-parts-{}-{number}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            std::fs::create_dir_all(&folder)?;
            let home = Home::start(HomeConfig {
                data_dir: folder.clone(),
            })?;
            let memory = Arc::new(Memory::open(&folder)?);
            let console = Console::unifi_os("192.0.2.1");
            let gate = Gate::new(console.place(), None, memory.clone())?;
            let sign_in = Credentials::password("home", "x");
            let (stop, stopped) = watch::channel(false);
            Ok(Self {
                home,
                memory,
                station: Arc::new(Station::new(console, sign_in, gate)?),
                hands: Hands::new(Handle::current(), stopped),
                folder,
                _stop: stop,
            })
        }

        pub async fn stop(self) -> Result<(), TestError> {
            self.home.stop().await?;
            Ok(std::fs::remove_dir_all(self.folder)?)
        }
    }
}
