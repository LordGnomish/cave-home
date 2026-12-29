// SPDX-License-Identifier: Apache-2.0
//! Device messaging: the broker of `cave-home-mqtt`, inside this process.
//!
//! The household's devices connect to it on the address of `--device-bind`, over
//! plain TCP on the port of `--device-port` and encrypted on another one
//! ([`DeviceSettings`](crate::configuration::DeviceSettings)), and sign in with the
//! one [`SignIn`] of the home, or with one of their own ([`OwnSignIns`]). Nobody
//! connects without. Whoever has the one that is shared may send and receive
//! everything but in the name of those that have their own.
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
use crate::orders::{Orders, Taking};
use crate::own_sign_ins::OwnSignIns;
use crate::sign_in::SignIn;
use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::runtime::{LocalClient, Server};
use std::fmt::Write as _;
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
    own: Arc<OwnSignIns>,
    /// Writes them down.
    keeping: JoinHandle<()>,
    /// Commands about them reach the home as long as this is there.
    taking: Option<Taking>,
    /// The accept loop.
    serving: JoinHandle<io::Result<()>>,
    /// How that has ended, if it has before the stop.
    ended: Option<Result<io::Result<()>, JoinError>>,
}

/// Clients of device messaging inside this program.
#[derive(Clone)]
pub struct Clients {
    server: Arc<Server>,
    own: Arc<OwnSignIns>,
}

/// To whom an order for the sign-ins of single devices goes.
pub const SIGN_INS: &str = "device-sign-in";

impl Clients {
    /// A client for the part of the program that is called `name`. It needs no
    /// sign-in.
    ///
    /// # Errors
    /// Another part has this name.
    pub(crate) async fn client(&self, name: &str) -> io::Result<LocalClient> {
        let client = self.server.local_client(name).await;
        client.map_err(io::Error::other)
    }

    /// The device whose topic `topic` is, if it has a sign-in of its own and uses it.
    pub(crate) fn owner(&self, topic: &str) -> Option<String> {
        self.own.owner(topic)
    }

    /// Whether the Tasmota `called` in its topics can be the one with this hardware
    /// address ([`OwnSignIns::can_have`]).
    pub(crate) fn can_have(&self, called: &str, address: &str, is_elsewhere: bool) -> bool {
        let address = address.replace(':', "");
        self.own.can_have(called, &address, is_elsewhere)
    }

    /// Do what `words` say about the sign-ins of single devices.
    fn follow(&self, words: &[String]) -> Result<String, String> {
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        match *words {
            ["list"] => Ok(self.list()),
            ["add", name] => {
                let password = self.own.add(name)?;
                Ok(format!(
                    "Enter this in the settings of the device. It is not shown again.\n\n  \
                     User:     {name}\n  Password: {password}\n\n\
                     The device has to be called `{name}` in its topics as well: with Tasmota \
                     that is the field `Topic`, with ESPHome the name of the device. From the \
                     first time on that it signs in like this, only this device speaks as \
                     `{name}`."
                ))
            }
            ["remove", name] => {
                self.own.remove(name)?;
                self.server.send_away(name);
                Ok(format!(
                    "`{name}` cannot sign in any more. It gets in with the sign-in that all \
                     devices share, or with a new one of its own."
                ))
            }
            _ => Err("Your home does not understand this command.".to_owned()),
        }
    }

    /// Which devices have a sign-in of their own, and which share one.
    fn list(&self) -> String {
        let own = self.own.list();
        let connected = self.server.connected();
        let mut text = "Devices with a sign-in of their own:\n".to_owned();
        for device in &own {
            let is_there = connected
                .iter()
                .any(|(_, name)| name.as_ref() == Some(&device.name));
            let how = match (device.is_used, is_there) {
                (_, true) => "connected",
                (true, false) => "not connected",
                (false, false) => "has not used it yet",
            };
            let _ = writeln!(text, "  {} ({how})", device.name);
        }
        if own.is_empty() {
            text.push_str("  none\n");
        }
        text.push_str("\nConnected with the sign-in that all others share:\n");
        let has_own =
            |name: &Option<String>| own.iter().any(|own| Some(&own.name) == name.as_ref());
        let sharing: Vec<_> = connected
            .iter()
            .filter(|(_, name)| !has_own(name))
            .collect();
        for (client, _) in &sharing {
            // A device can call itself anything.
            let client: String = client.escape_debug().take(64).collect();
            let _ = writeln!(text, "  {client}");
        }
        if sharing.is_empty() {
            text.push_str("  none\n");
        }
        text.trim_end().to_owned()
    }
}

impl Messaging {
    /// Take devices on `ports` that sign in with `sign_in`, or with one of `own`.
    pub(crate) fn start(ports: Ports, sign_in: &SignIn, own: OwnSignIns) -> Self {
        let own = Arc::new(own);
        let mut auth = Authenticator::default();
        auth.set_anonymous(false);
        auth.add_user(sign_in.name(), sign_in.password().as_bytes());
        auth.set_default_allow(true);
        auth.ask(own.clone());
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
        let keep = own.clone();
        Self {
            server,
            keeping: tokio::spawn(async move { keep.keep().await }),
            own,
            taking: None,
            serving,
            ended: None,
        }
    }

    /// The way in for the parts of the program that speak to the devices.
    pub(crate) fn clients(&self) -> Clients {
        Clients {
            server: self.server.clone(),
            own: self.own.clone(),
        }
    }

    /// Take the `orders` about the sign-ins of single devices.
    pub(crate) fn take(&mut self, orders: &Orders) {
        let clients = self.clients();
        self.taking = Some(orders.take_for(SIGN_INS, move |words, _| {
            let clients = clients.clone();
            async move { clients.follow(&words) }
        }));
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
            own,
            keeping,
            taking,
            serving,
            ended,
        } = self;
        drop(taking);
        server.stop().await;
        keeping.abort();
        // One that is being written is written in full.
        let _ = keeping.await;
        own.keep_what_is_new();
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
