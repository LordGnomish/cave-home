// SPDX-License-Identifier: Apache-2.0
//! What a hub runs for the household, on top of the control plane: the message
//! broker for its devices, and the home core with the rules.
//!
//! [`crate::server`] starts and stops it in three steps:
//!
//! 1. [`PreparedHousehold::prepare`] opens the ports and sees to the files.
//!    Whatever can go wrong is known then, and nothing runs yet, so that a home
//!    does not run in part.
//! 2. [`PreparedHousehold::start`] starts the parts in the order of
//!    [`crate::bootstrap::Plan`]: each one finds those it relies on.
//! 3. [`Household::run_until`] stops them the other way round, whatever the
//!    reason is.

use crate::automations;
use crate::log::log_line;
use crate::messaging::Messaging;
use crate::server::{RuntimeConfig, bind};
use crate::sign_in::SignIn;
use cave_home_hub::{DataFolder, Home, HomeError, PreparedHome};
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use tokio::net::TcpListener;

/// Take the data folder, before anything in it is read or created: one program
/// at a time writes the files of a home. `None` for a node that keeps none.
pub fn take_folder(cfg: &RuntimeConfig) -> io::Result<Option<DataFolder>> {
    let home = cfg.home_core.as_ref().map(|home| &home.data_dir);
    let devices = cfg
        .device_messaging
        .as_ref()
        .map(|devices| &devices.data_dir);
    let taken = home.or(devices).map(DataFolder::take).transpose();
    taken.map_err(io::Error::other)
}

/// What device messaging starts with.
struct Devices {
    listener: TcpListener,
    address: SocketAddr,
    sign_in: SignIn,
}

/// A household that can start.
pub struct PreparedHousehold {
    devices: Option<Devices>,
    /// The home core, and the folder with the rules.
    home: Option<(PreparedHome, PathBuf)>,
}

impl PreparedHousehold {
    /// Open the port for the devices, unless `listener` is it, and see to the
    /// files in `folder`, which has been taken for it. A part that `cfg` does
    /// not name is left out.
    ///
    /// # Errors
    /// A port is taken, or a file cannot be used, as a sentence for the person
    /// at the hub.
    pub async fn prepare(
        cfg: &RuntimeConfig,
        folder: Option<&DataFolder>,
        listener: Option<TcpListener>,
    ) -> io::Result<Self> {
        let devices = match &cfg.device_messaging {
            Some(messaging) => {
                let (address, port) = (&messaging.bind_addr, messaging.bind_port);
                let listener = match listener {
                    Some(listener) => listener,
                    None => bind(address, port, "--device-port").await?,
                };
                Some(Devices {
                    address: listener.local_addr()?,
                    listener,
                    sign_in: SignIn::load_or_create(&messaging.data_dir)
                        .map_err(io::Error::other)?,
                })
            }
            None => None,
        };
        let home = match (&cfg.home_core, folder) {
            (Some(core), Some(folder)) => {
                let home = Home::prepare_in(folder, core.clone()).map_err(io::Error::other)?;
                Some((home, core.data_dir.clone()))
            }
            _ => None,
        };
        Ok(Self { devices, home })
    }

    /// Start its parts, one after the other. `started` is given the home core
    /// as soon as it runs, before the rules are read.
    pub fn start(self, started: impl FnOnce(&Home)) -> Household {
        let messaging = self.devices.map(start_messaging);
        let home = self.home.map(|(home, folder)| {
            let home = start_home(home);
            started(&home);
            automations::follow(&home, &folder, log_line);
            home
        });
        Household { messaging, home }
    }
}

/// Start device messaging and say where the devices connect and where their
/// sign-in is. What the sign-in is, is not said.
fn start_messaging(devices: Devices) -> Messaging {
    let Devices {
        listener,
        address,
        sign_in,
    } = devices;
    let which = if sign_in.is_new() {
        "a new sign-in"
    } else {
        "the sign-in"
    };
    let messaging = Messaging::start(listener, &sign_in);
    log_line(&format!(
        "{which} for your devices is in {}",
        sign_in.path().display()
    ));
    log_line(&format!("your devices can connect to {address}"));
    messaging
}

/// Start the home core and say where the file is that it keeps. There is none
/// before the home knows something.
fn start_home(prepared: PreparedHome) -> Home {
    let home = prepared.start();
    log_line(&format!(
        "what your home knows about its devices and rooms is kept in {}",
        home.file_path().display()
    ));
    home
}

/// A household that runs.
pub struct Household {
    messaging: Option<Messaging>,
    home: Option<Home>,
}

impl Household {
    /// Run until `end` resolves or the port for the devices cannot be used any
    /// more. Then stop everything, and return when nothing of it runs any more.
    ///
    /// # Errors
    /// The port cannot be used any more, or what the home knows could not be
    /// saved. It has stopped all the same.
    pub async fn run_until<E>(self, end: E) -> io::Result<()>
    where
        E: Future<Output = ()>,
    {
        let Self {
            mut messaging,
            home,
        } = self;
        tokio::select! {
            () = end => {}
            () = ends_by_itself(&mut messaging) => {}
        }
        let saved = stop_home(home).await;
        let messaging = stop_messaging(messaging).await;
        messaging.and(saved)
    }
}

/// Wait until the port for the devices cannot be used any more.
async fn ends_by_itself(messaging: &mut Option<Messaging>) {
    match messaging {
        Some(messaging) => messaging.ends_by_itself().await,
        None => std::future::pending().await,
    }
}

/// Disconnect the devices, if the node has any.
async fn stop_messaging(messaging: Option<Messaging>) -> io::Result<()> {
    let Some(messaging) = messaging else {
        return Ok(());
    };
    let outcome = messaging.stop().await;
    log_line("your devices are disconnected");
    outcome
}

/// Stop the home core, if the node has one. The log says at once when
/// something could not be saved: the stop goes on, and may end with another
/// error than this one.
async fn stop_home(home: Option<Home>) -> io::Result<()> {
    let Some(home) = home else {
        return Ok(());
    };
    let stopped: Result<(), HomeError> = home.stop().await;
    match &stopped {
        Ok(()) => log_line("what your home knows about its devices and rooms is saved"),
        Err(error) => log_line(&error.to_string()),
    }
    stopped.map_err(io::Error::other)
}
