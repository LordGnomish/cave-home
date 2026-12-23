// SPDX-License-Identifier: Apache-2.0
//! The home's own port: where programs on this computer, `cavehomectl` and
//! `kubectl` among them, ask for what [`crate::apirest`] has. It is for them and
//! for nothing else ([`who`]).

mod answer;
mod connection;
mod watch;
mod who;

use self::who::Names;
use crate::accept::Arrivals;
use crate::log::log_line;
use crate::network::name_of_this_computer;
use crate::server::{SharedRegistry, TlsListener};
use std::io;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::watch as flag;

/// What every connection needs.
struct Port {
    registry: SharedRegistry,
    names: Names,
    /// What encrypts the connections, if they are.
    tls: Option<TlsListener>,
    /// Flips when the home stops.
    shutdown: flag::Receiver<bool>,
}

/// Take what arrives at `listener` until `shutdown` flips, or until the
/// listening socket cannot be used, which is an error. It goes on after every
/// other error of `accept` ([`crate::accept`]), and the log says once when
/// there is no room for another connection and once when there is again.
///
/// With `tls` every connection is encrypted, and whoever has no certificate is
/// turned away if one is asked for. `chosen` is what a person has opened the
/// port on, an address or a name.
pub async fn serve(
    listener: TcpListener,
    registry: SharedRegistry,
    mut shutdown: flag::Receiver<bool>,
    tls: Option<TlsListener>,
    chosen: &str,
) -> io::Result<()> {
    let address = listener.local_addr()?.ip();
    let port = Arc::new(Port {
        registry,
        names: Names::new(chosen, address, name_of_this_computer),
        tls,
        shutdown: shutdown.clone(),
    });
    let mut arrivals = Arrivals::new(log_line);
    loop {
        // The flag flips, or nobody is left who could flip it.
        let stop = async {
            let _ = shutdown.wait_for(|stop| *stop).await;
        };
        let Some((stream, _peer)) = arrivals.next(|| listener.accept(), stop).await? else {
            return Ok(());
        };
        let port = port.clone();
        tokio::spawn(async move { port.talk_to(stream).await });
    }
}
