// SPDX-License-Identifier: Apache-2.0
//! One connection, which has one request and its answer.
//!
//! hyper reads the request as RFC 9112 says, and refuses what is none. The
//! connection ends with the answer: so there is never a second request whose
//! beginning somebody else could see in another place.

use super::Port;
use super::answer::{Answer, answer};
use super::watch::Watch;
use super::who::{Here, Refusal};
use crate::apirest;
use crate::http::HttpRequest;
use hyper::body::{Body, Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::convert::Infallible;
use std::future::poll_fn;
use std::pin::Pin;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

impl Port {
    /// Talk to whoever has connected.
    pub(super) async fn talk_to(&self, stream: TcpStream) {
        // Without an address nobody is there any more.
        let Ok(address) = stream.local_addr() else {
            return;
        };
        let here = Here {
            address,
            names: &self.names,
            is_encrypted: self.tls.is_some(),
        };
        match &self.tls {
            #[cfg(feature = "tls")]
            Some(encryption) => {
                if let Ok(stream) = encryption.accept(stream).await {
                    self.answer_over(stream, &here).await;
                }
            }
            _ => self.answer_over(stream, &here).await,
        }
    }

    /// Answer the request that comes over `stream`, which has arrived `here`.
    async fn answer_over(&self, stream: impl AsyncRead + AsyncWrite + Unpin, here: &Here<'_>) {
        let answers =
            service_fn(|request| async { Ok::<_, Infallible>(self.answer(request, here).await) });
        // An error concerns nobody but the other side, which knows by now.
        let _ = http1::Builder::new()
            .timer(TokioTimer::new())
            .keep_alive(false)
            // Whoever is done with sending may still want to hear the answer.
            .half_close(true)
            .title_case_headers(true)
            .serve_connection(TokioIo::new(stream), answers)
            .await;
    }

    /// The answer to `request`. Nobody waits for the registry while anything is
    /// on its way.
    async fn answer(&self, request: Request<Incoming>, here: &Here<'_>) -> Answer {
        let request = match arrived(request, here).await {
            Ok(request) => request,
            Err(refusal) => return refusal.into(),
        };
        if let Some(watch) = Watch::asked_for(&request, &self.registry, &self.shutdown) {
            return Answer::from(watch);
        }
        let mut registry = self.registry.lock().await;
        let response = apirest::handle(&mut registry, &request);
        drop(registry);
        answer(response)
    }
}

/// `request` when all of it is there, if it can be carried out `here`.
async fn arrived(request: Request<Incoming>, here: &Here<'_>) -> Result<HttpRequest, Refusal> {
    let (head, body) = request.into_parts();
    here.check(&head, !body.is_end_stream())?;
    let refused = |why: &str| Refusal::new(StatusCode::BAD_REQUEST, why);
    let request = HttpRequest::new(&head, Vec::new());
    let request = request.ok_or_else(|| refused("nothing here has a path like that"))?;
    let body = whole(body).await;
    let body = body.ok_or_else(|| refused("the end of this request is missing"))?;
    Ok(HttpRequest { body, ..request })
}

/// All of `body`, `None` if it ends too early.
async fn whole<B>(mut body: B) -> Option<Vec<u8>>
where
    B: Body<Data = Bytes> + Unpin,
{
    let mut whole = Vec::new();
    while let Some(frame) = poll_fn(|context| Pin::new(&mut body).poll_frame(context)).await {
        if let Ok(data) = frame.ok()?.into_data() {
            whole.extend_from_slice(&data);
        }
    }
    Some(whole)
}
