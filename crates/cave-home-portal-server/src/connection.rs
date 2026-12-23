// SPDX-License-Identifier: Apache-2.0
//! One connection of a browser, from its first request to its last answer.

use crate::limits::{LARGEST_HEAD, TIME_FOR_A_HEAD};
use crate::patience::Patient;
use crate::portal::Ending;
use crate::site::Site;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use std::convert::Infallible;
use std::net::IpAddr;
use std::pin::pin;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite};

/// Answer the requests that come from `address` over `stream` until the
/// browser closes it, takes too long, or the Portal is `closing`. A request
/// that is being answered then is answered to the end.
pub async fn serve<T>(stream: T, address: IpAddr, site: Arc<Site>, mut closing: Ending)
where
    T: AsyncRead + AsyncWrite + Unpin,
{
    let answers = service_fn(move |request| {
        let site = site.clone();
        async move { Ok::<_, Infallible>(site.answer(address, request).await) }
    });
    let connection = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(TIME_FOR_A_HEAD)
        .max_buf_size(LARGEST_HEAD)
        .serve_connection(TokioIo::new(Patient::new(stream)), answers);
    let mut connection = pin!(connection);
    tokio::select! {
        biased;
        () = closing.begins() => {}
        // An error concerns nobody but the browser, and it knows by now.
        _ = connection.as_mut() => return,
    }
    connection.as_mut().graceful_shutdown();
    let _ = connection.await;
}
