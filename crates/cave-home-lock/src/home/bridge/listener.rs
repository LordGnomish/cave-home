// SPDX-License-Identifier: Apache-2.0
//! Where bridges call when something has changed.
//!
//! A call is a hint and nothing more. Whoever is in the network can call, and
//! two calls can arrive in the wrong order. So what is in it is not looked at:
//! the home asks the bridge how things are, and believes only that.

use crate::home::LOG;
use http_body_util::Empty;
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, Semaphore, watch};
use tokio::time::{sleep, timeout};

/// How long a call may take.
const CALL: Duration = Duration::from_secs(5);

/// How many calls there can be at once.
const CALLS: usize = 16;

/// The pause after a connection that could not be taken: the computer has no
/// room for another one at the moment.
const NO_ROOM: Duration = Duration::from_millis(500);

/// What is at the beginning of the paths that bridges call.
const PATH: &str = "/nuki/";

/// Whom to tell of a call, by the key in its path.
pub type Bells = BTreeMap<String, Arc<Notify>>;

/// The address a bridge is to call, for the bridge with this `key`, if it
/// reaches this computer at `ip`. The last part of the path says once more
/// where that is, in letters that no bridge changes.
pub fn url(key: &str, ip: IpAddr, port: u16) -> String {
    let place = SocketAddr::new(ip, port);
    format!("http://{place}{PATH}{key}/{}", place_of(ip, port))
}

/// The last part of the path.
pub fn place_of(ip: IpAddr, port: u16) -> String {
    let ip = ip.to_string().replace(['.', ':'], "-");
    format!("{ip}-{port}")
}

/// Take calls on `listener` until `stopped` says so.
pub async fn run(listener: TcpListener, bells: Arc<Bells>, mut stopped: watch::Receiver<()>) {
    let places = Arc::new(Semaphore::new(CALLS));
    let serve = async {
        loop {
            let Ok(place) = places.clone().acquire_owned().await else {
                return;
            };
            match listener.accept().await {
                Ok((stream, _)) => {
                    let (bells, stopped) = (bells.clone(), stopped.clone());
                    tokio::spawn(async move {
                        take(stream, &bells, stopped).await;
                        drop(place);
                    });
                }
                Err(error) => {
                    tracing::debug!(target: LOG, "a call of a bridge was not taken: {error}");
                    sleep(NO_ROOM).await;
                }
            }
        }
    };
    let mut until = stopped.clone();
    tokio::select! {
        () = serve => {}
        _ = until.changed() => {}
    }
    let _ = stopped.borrow_and_update();
}

async fn take(stream: TcpStream, bells: &Bells, mut stopped: watch::Receiver<()>) {
    let service =
        service_fn(|request| std::future::ready(Ok::<_, Infallible>(answer(&request, bells))));
    let call = http1::Builder::new()
        .keep_alive(false)
        .serve_connection(TokioIo::new(stream), service);
    // Whatever goes wrong with a call, the home asks the bridge by itself too.
    tokio::select! {
        _ = timeout(CALL, call) => {}
        _ = stopped.changed() => {}
    }
}

fn answer(request: &Request<Incoming>, bells: &Bells) -> Response<Empty<Bytes>> {
    let path = request.uri().path().strip_prefix(PATH);
    let key = path.map(|path| path.split_once('/').map_or(path, |(key, _)| key));
    let bell = key.and_then(|key| bells.get(key));
    let status = match bell {
        Some(bell) if request.method() == Method::POST => {
            bell.notify_one();
            StatusCode::OK
        }
        Some(_) => StatusCode::METHOD_NOT_ALLOWED,
        None => StatusCode::NOT_FOUND,
    };
    let mut response = Response::new(Empty::new());
    *response.status_mut() = status;
    response
}

/// Listen at `address`.
pub async fn open(address: SocketAddr) -> io::Result<(TcpListener, SocketAddr)> {
    let listener = TcpListener::bind(address).await?;
    let address = listener.local_addr()?;
    Ok((listener, address))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bridge_is_told_where_to_call() -> Result<(), std::net::AddrParseError> {
        assert_eq!(
            url("0a1b", "192.0.2.5".parse()?, 8123),
            "http://192.0.2.5:8123/nuki/0a1b/192-0-2-5-8123"
        );
        let long = url(
            &"0".repeat(32),
            "fd00:1111:2222:3333:4444:5555:6666:7777".parse()?,
            65535,
        );
        assert!(
            long.len() <= 254,
            "a bridge takes no longer one: {}",
            long.len()
        );
        Ok(())
    }
}
