// SPDX-License-Identifier: Apache-2.0
//! Device messaging: the broker of `cave-home-mqtt`, inside this process.
//!
//! The household's devices connect to it on the address of `--device-bind`, over
//! plain TCP on the port of `--device-port` and encrypted on another one
//! ([`DeviceSettings`](crate::configuration::DeviceSettings)), and sign in with the
//! one [`SignIn`] of the home. Nobody connects without it, and whoever has it
//! may send and receive everything: there are no rights for single devices
//! yet.
//!
//! This is [`Component::Broker`](crate::Component::Broker) of the bring-up
//! plan ([`crate::bootstrap`]). It starts after the control plane and stops
//! before it. Whatever speaks to the devices starts after it and stops before
//! it, and does that as a client inside this process ([`Messaging::client`]).
//!
//! When there is no room for another device at the moment, it waits and goes
//! on by itself ([`Server`], "What ends a listener"). The log does not mention
//! that, because the [`Server`] does not report it; it does for the home's own
//! port.

use crate::configuration::Unencrypted;
use crate::sign_in::SignIn;
use cave_home_mqtt::broker::auth::{AclAction, Authenticator};
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::runtime::{LocalClient, Server};
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::task::{JoinError, JoinHandle};
use tokio_rustls::TlsAcceptor;

/// What device messaging needs to know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessagingConfig {
    /// The address the devices connect to.
    pub bind_addr: String,
    /// The port the devices connect to.
    pub bind_port: u16,
    /// The data folder, where the sign-in is.
    pub data_dir: PathBuf,
}

/// The ports for the devices, of which there is one at least.
pub(crate) struct Ports {
    /// The one without encryption, and who can use it.
    pub plain: Option<(TcpListener, Unencrypted)>,
    pub encrypted: Option<(TcpListener, TlsAcceptor)>,
}

/// Device messaging, running.
pub(crate) struct Messaging {
    server: Arc<Server>,
    /// The accept loop.
    serving: JoinHandle<io::Result<()>>,
    /// How that has ended, if it has before the stop.
    ended: Option<Result<io::Result<()>, JoinError>>,
}

/// Clients of device messaging inside this program.
#[derive(Clone)]
pub struct Clients(Arc<Server>);

impl Clients {
    /// A client for the part of the program that is called `name`. It needs no
    /// sign-in.
    ///
    /// # Errors
    /// Another part has this name.
    pub(crate) async fn client(&self, name: &str) -> io::Result<LocalClient> {
        let client = self.0.local_client(name).await;
        client.map_err(io::Error::other)
    }
}

/// Where a lock of Nuki listens to what it is to do. Only the home itself tells
/// it, and no device has to.
const FOR_THE_HOME: [&str; 3] = ["nuki/+/lockAction", "nuki/+/lock", "nuki/+/unlock"];

impl Messaging {
    /// Take devices on `ports` that sign in with `sign_in`.
    pub(crate) fn start(ports: Ports, sign_in: &SignIn) -> Self {
        let mut auth = Authenticator::default();
        auth.set_anonymous(false);
        auth.add_user(sign_in.name(), sign_in.password().as_bytes());
        auth.set_default_allow(true);
        for topic in FOR_THE_HOME {
            auth.deny(sign_in.name(), AclAction::Publish, topic);
        }
        let server = Arc::new(Server::new(Broker::new(BrokerConfig::default(), auth)));
        let accepting = server.clone();
        let serving = tokio::spawn(async move {
            let Ports { plain, encrypted } = ports;
            let plain = async {
                match plain {
                    None => Ok(()),
                    Some((listener, Unencrypted::From(networks))) => {
                        let may_come =
                            move |address| networks.iter().any(|network| network.has(address));
                        accepting.serve_tcp_for(listener, may_come).await
                    }
                    Some((listener, _)) => accepting.serve_tcp(listener).await,
                }
            };
            let encrypted = async {
                match encrypted {
                    None => Ok(()),
                    Some((listener, acceptor)) => accepting.serve_tls(listener, acceptor).await,
                }
            };
            tokio::try_join!(plain, encrypted).map(|_| ())
        });
        Self {
            server,
            serving,
            ended: None,
        }
    }

    /// The way in for the parts of the program that speak to the devices.
    pub(crate) fn clients(&self) -> Clients {
        Clients(self.server.clone())
    }

    /// Wait until the listening socket cannot be used any more. As long as it
    /// can, this waits, and can be given up and asked again.
    pub(crate) async fn ends_by_itself(&mut self) {
        if self.ended.is_none() {
            self.ended = Some((&mut self.serving).await);
        }
    }

    /// Disconnect every device ([`Server::stop`]). Whatever relies on the
    /// devices has been stopped before. When this returns the port is free and
    /// nothing of device messaging runs any more.
    ///
    /// # Errors
    /// The error that says that the listening socket cannot be used
    /// ([`Server::serve_tcp`]).
    pub(crate) async fn stop(self) -> io::Result<()> {
        let Self {
            server,
            serving,
            ended,
        } = self;
        server.stop().await;
        let ended = match ended {
            Some(ended) => ended,
            None => serving.await,
        };
        // A panic in the accept loop, or an error of the listener.
        ended
            .map_err(io::Error::other)
            .and_then(std::convert::identity)
            .map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!(
                        "your devices can no longer connect to your home ({error}) — restart your \
                         hub"
                    ),
                )
            })
    }
}
