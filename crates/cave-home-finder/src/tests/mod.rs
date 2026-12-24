// SPDX-License-Identifier: Apache-2.0
//! The finder in a small network: devices on 127.0.0.0/8 that answer over
//! real sockets. Each test has ports of its own, so they do not hear each
//! other.

mod devices;
mod finding;
mod keeping;
mod namespaces;
mod neighbours;
mod saved;

use crate::testing::Folder;
use crate::{Change, Changes, Config, Finder, Found, Interfaces, Ports};
use std::io;
use std::net::UdpSocket;
use std::time::Duration;

/// Long enough for a computer that is busy with other things.
const PATIENCE: Duration = Duration::from_secs(30);

/// Four ports that nobody uses.
fn ports() -> io::Result<Ports> {
    let sockets: Vec<UdpSocket> = (0..4)
        .map(|_| UdpSocket::bind("127.0.0.1:0"))
        .collect::<io::Result<_>>()?;
    let ports: Vec<u16> = sockets
        .iter()
        .map(|socket| Ok(socket.local_addr()?.port()))
        .collect::<io::Result<_>>()?;
    let [mdns, ssdp, knx, unifi] = ports.as_slice() else {
        return Err(io::Error::other("four ports"));
    };
    Ok(Ports {
        mdns: *mdns,
        ssdp: *ssdp,
        knx: *knx,
        unifi: *unifi,
    })
}

fn config(folder: &Folder, ports: Ports) -> Config {
    Config {
        interfaces: Interfaces::Only(vec!["lo".to_owned(), "lo0".to_owned()]),
        ports,
        sticks: None,
        settle: Duration::from_millis(300),
        ..Config::new(folder.path().to_owned())
    }
}

/// The next change for which `is_it` says yes. That a device is news comes
/// besides, and has tests of its own (`saved`).
async fn change(
    changes: &mut Changes,
    is_it: impl Fn(&Change) -> bool + Send + Sync,
) -> io::Result<Change> {
    let next = async {
        while let Some(change) = changes.next().await {
            if !matches!(change, Change::New(_)) && is_it(&change) {
                return Ok(change);
            }
        }
        Err(io::Error::other("the finder has ended"))
    };
    tokio::time::timeout(PATIENCE, next).await?
}

/// The list, as soon as it is as `is_it` wants it.
async fn list(
    finder: &Finder,
    is_it: impl Fn(&[Found]) -> bool + Send + Sync,
) -> io::Result<Vec<Found>> {
    let wait = async {
        loop {
            let list = finder.list();
            if is_it(&list) {
                return list;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(PATIENCE, wait).await.map_err(|_| {
        let there: Vec<_> = finder.list().into_iter().map(|one| one.id).collect();
        io::Error::other(format!("only {there:?}"))
    })
}

/// Wait until this is so.
async fn until(is_so: impl Fn() -> bool + Send + Sync) -> io::Result<()> {
    let wait = async {
        while !is_so() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    Ok(tokio::time::timeout(PATIENCE, wait).await?)
}
