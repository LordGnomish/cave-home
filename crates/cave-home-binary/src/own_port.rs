// SPDX-License-Identifier: Apache-2.0
//! The home's own port: where programs on this computer, `cavehomectl` and
//! `kubectl` among them, ask for what [`crate::apirest`] has.

mod answer;
mod connection;
mod watch;

use crate::accept::Arrivals;
use crate::log::log_line;
use crate::server::{SharedRegistry, TlsListener};
use std::io;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::watch as flag;

/// What every connection needs.
struct Port {
    registry: SharedRegistry,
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
/// turned away if one is asked for.
pub async fn serve(
    listener: TcpListener,
    registry: SharedRegistry,
    mut shutdown: flag::Receiver<bool>,
    tls: Option<TlsListener>,
) -> io::Result<()> {
    let port = Arc::new(Port {
        registry,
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
