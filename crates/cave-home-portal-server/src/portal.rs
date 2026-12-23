// SPDX-License-Identifier: Apache-2.0
//! The Portal from its start to its stop.

use crate::accept::Arrivals;
use crate::connection;
use crate::error::PortalError;
use crate::guests::Guests;
use crate::limits::{CONNECTIONS, TIME_TO_FINISH};
use crate::settings::{DeviceAccess, Log, PortalConfig};
use crate::sign_in::SignIn;
use crate::site::Site;
use cave_home_hub::Home;
use std::fmt;
use std::future::{Future, ready};
use std::io;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::timeout;

/// A Portal that can start: its files are there, and nothing of it runs yet.
#[derive(Debug)]
#[must_use = "the Portal has not been started"]
pub struct PreparedPortal {
    sign_in: SignIn,
    device_sign_in: DeviceAccess,
    log: Log,
}

/// The running Portal.
///
/// It is to be stopped, by [`run_until`](Self::run_until) or
/// [`stop`](Self::stop). One that is only dropped ends as well, a moment
/// later.
pub struct Portal {
    stop: watch::Sender<bool>,
    serving: JoinHandle<io::Result<()>>,
}

impl PreparedPortal {
    /// See to the files of the Portal in the data folder. The first start
    /// makes up the sign-in for the people of the home.
    ///
    /// # Errors
    /// The Portal cannot start, for a reason that is a sentence for the person
    /// at the hub. A file that is there has not been changed.
    pub fn prepare(config: PortalConfig) -> Result<Self, PortalError> {
        let PortalConfig {
            data_dir,
            device_sign_in,
            log,
        } = config;
        Ok(Self {
            sign_in: SignIn::load_or_create(&data_dir)?,
            device_sign_in,
            log,
        })
    }

    /// The sign-in for the people of the home: where its file is, and whether
    /// this start has made it.
    #[must_use]
    pub const fn sign_in(&self) -> &SignIn {
        &self.sign_in
    }

    /// Show `home` to everybody who connects to `listener` and signs in.
    ///
    /// # Panics
    /// Outside a runtime of tokio.
    #[must_use = "a Portal that nobody holds ends"]
    pub fn start(self, listener: TcpListener, home: Home) -> Portal {
        let Self {
            sign_in,
            device_sign_in,
            log,
        } = self;
        let site = Arc::new(Site {
            sign_in,
            device_sign_in,
            home,
            log,
        });
        let (stop, stopping) = Ending::new();
        Portal {
            stop,
            serving: tokio::spawn(serve(listener, site, stopping)),
        }
    }
}

impl Portal {
    /// Run until `end` resolves or the listening socket cannot be used any
    /// more, and stop: no browser gets in, open pages lose their stream,
    /// requests that are being answered have a few seconds, and then every
    /// connection is closed. When this returns the port is free and nothing of
    /// the Portal runs any more.
    ///
    /// # Errors
    /// The listening socket could not be used, as a sentence for the person at
    /// the hub.
    pub async fn run_until<E>(self, end: E) -> io::Result<()>
    where
        E: Future<Output = ()>,
    {
        let Self { stop, mut serving } = self;
        let ended_early = tokio::select! {
            () = end => None,
            ended = &mut serving => Some(ended),
        };
        let ended = if let Some(ended) = ended_early {
            ended
        } else {
            let _ = stop.send(true);
            serving.await
        };
        // A panic, or an error of the listening socket.
        ended
            .map_err(io::Error::other)
            .and_then(std::convert::identity)
            .map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("the page of your home can no longer be opened: {error}"),
                )
            })
    }

    /// Stop now, as [`run_until`](Self::run_until) does at its end.
    ///
    /// # Errors
    /// The listening socket could not be used some time before.
    pub async fn stop(self) -> io::Result<()> {
        self.run_until(ready(())).await
    }
}

impl fmt::Debug for Portal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Portal").finish_non_exhaustive()
    }
}

/// Tells everybody who has one when something ends.
#[derive(Clone)]
pub struct Ending(watch::Receiver<bool>);

impl Ending {
    /// Send `true` to begin the end. To drop the sender has the same effect.
    pub fn new() -> (watch::Sender<bool>, Self) {
        let (sender, receiver) = watch::channel(false);
        (sender, Self(receiver))
    }

    /// Wait until it begins.
    pub async fn begins(&mut self) {
        let _ = self.0.wait_for(|ends| *ends).await;
    }
}

/// Take what arrives at `listener` until the Portal is `stopping` or the socket
/// cannot be used, and then end everything that has come from it.
async fn serve(listener: TcpListener, site: Arc<Site>, mut stopping: Ending) -> io::Result<()> {
    let (close, closing) = Ending::new();
    let room = Arc::new(Semaphore::new(CONNECTIONS));
    let guests = Guests::default();
    let mut arrivals = Arrivals::new(site.log.clone());
    let mut connections = JoinSet::new();
    let ended = loop {
        while connections.try_join_next().is_some() {}
        // Whoever comes while there is no room waits at the system, in the
        // queue of the listening socket.
        let arrival = async {
            let place = room.clone().acquire_owned().await;
            let (stream, address) = arrivals.next(|| listener.accept()).await?;
            Ok((stream, address.ip(), place))
        };
        let (stream, address, place) = tokio::select! {
            biased;
            () = stopping.begins() => break Ok(()),
            arrival = arrival => match arrival {
                Ok(arrival) => arrival,
                Err(error) => break Err(error),
            },
        };
        let Some(guest) = guests.welcome(address) else {
            continue;
        };
        // An event is small, and nothing is to wait for a second one.
        let _ = stream.set_nodelay(true);
        let (site, closing) = (site.clone(), closing.clone());
        connections.spawn(async move {
            connection::serve(stream, address, site, closing).await;
            drop((guest, place));
        });
    };
    drop(listener);
    let _ = close.send(true);
    let finished = async { while connections.join_next().await.is_some() {} };
    if timeout(TIME_TO_FINISH, finished).await.is_err() {
        connections.shutdown().await;
    }
    ended
}
