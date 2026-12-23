// SPDX-License-Identifier: Apache-2.0
//! Fetching a description: one request, without following a redirection, with
//! an end for its time and its size.

use super::{Description, Job};
use http_body_util::{BodyExt as _, Empty, Limited};
use hyper::body::Bytes;
use hyper::client::conn::http1;
use hyper::header::{CONNECTION, HOST};
use hyper::{Request, StatusCode};
use hyper_util::rt::TokioIo;
use std::time::Duration;
use tokio::net::TcpStream;

/// Large ones, those of routers, have 30 KiB.
const LARGEST: usize = 256 * 1024;
const LARGEST_HEAD: usize = 16 * 1024;
/// For all of it, from the connection to the last byte.
const TIME: Duration = Duration::from_secs(5);

/// The description, or why there is none.
pub async fn description(job: &Job) -> Result<Description, String> {
    tokio::time::timeout(TIME, get(job))
        .await
        .map_err(|_| "it takes too long".to_owned())?
}

async fn get(job: &Job) -> Result<Description, String> {
    let error = |error: &dyn std::fmt::Display| error.to_string();
    let stream = TcpStream::connect(job.place).await.map_err(|e| error(&e))?;
    let (mut sender, connection) = http1::Builder::new()
        .max_buf_size(LARGEST_HEAD)
        .handshake::<_, Empty<Bytes>>(TokioIo::new(stream))
        .await
        .map_err(|e| error(&e))?;
    let request = Request::get(&job.path)
        .header(HOST, job.place.to_string())
        .header(CONNECTION, "close")
        .body(Empty::new())
        .map_err(|e| error(&e))?;
    let answer = async move {
        let answer = sender.send_request(request).await.map_err(|e| error(&e))?;
        if answer.status() != StatusCode::OK {
            return Err(format!("the answer is {}", answer.status().as_u16()));
        }
        let body = Limited::new(answer.into_body(), LARGEST).collect().await;
        let body = body.map_err(|e| error(&e))?.to_bytes();
        Description::read(&body).ok_or_else(|| "it is not a description".to_owned())
    };
    // The connection does its work as long as somebody waits for the answer,
    // and ends with it.
    let mut answer = std::pin::pin!(answer);
    tokio::select! {
        answer = &mut answer => answer,
        result = connection => match result {
            Ok(()) => answer.await,
            Err(e) => Err(error(&e)),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestResult;
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    const GOOD: &str = "<root><device><friendlyName>Hall</friendlyName></device></root>";

    /// A device that sends `answer`, again and again if `is_endless`, and
    /// counts who connects.
    async fn device(
        answer: Vec<u8>,
        is_endless: bool,
    ) -> std::io::Result<(SocketAddr, Arc<AtomicUsize>)> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let place = listener.local_addr()?;
        let visits = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&visits);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                count.fetch_add(1, Ordering::SeqCst);
                let answer = answer.clone();
                tokio::spawn(async move {
                    let mut request = [0; 1024];
                    let _ = stream.read(&mut request).await;
                    while stream.write_all(&answer).await.is_ok() && is_endless {}
                });
            }
        });
        Ok((place, visits))
    }

    fn job(place: SocketAddr) -> Job {
        Job {
            uuid: "1".to_owned(),
            place,
            path: "/d.xml?x=1".to_owned(),
        }
    }

    fn answer(head: &str, body: &str) -> Vec<u8> {
        format!("HTTP/1.1 {head}\r\n\r\n{body}").into_bytes()
    }

    #[tokio::test]
    async fn a_description_is_fetched_with_a_length_in_pieces_and_until_the_end() -> TestResult {
        let length = format!("200 OK\r\nContent-Length: {}", GOOD.len());
        let pieces = format!("{:x}\r\n{GOOD}\r\n0\r\n\r\n", GOOD.len());
        for answer in [
            answer(&length, GOOD),
            answer("200 OK\r\nTransfer-Encoding: chunked", &pieces),
            answer("200 OK\r\nConnection: close", GOOD),
        ] {
            let (place, _) = device(answer, false).await?;
            let about = description(&job(place)).await?;
            assert_eq!(about.name.as_deref(), Some("Hall"));
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_redirection_is_not_followed() -> TestResult {
        let (target, visits) = device(answer("200 OK", GOOD), false).await?;
        let head = format!("302 Found\r\nLocation: http://{target}/\r\nContent-Length: 0");
        let (place, _) = device(answer(&head, ""), false).await?;
        let result = description(&job(place)).await;
        assert_eq!(result, Err("the answer is 302".to_owned()));
        assert_eq!(visits.load(Ordering::SeqCst), 0);
        Ok(())
    }

    #[tokio::test]
    async fn an_answer_without_an_end_is_given_up() -> TestResult {
        let piece = format!("{:x}\r\n{}\r\n", 60_000, "x".repeat(60_000));
        let begin = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let place = listener.local_addr()?;
        let sent = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&sent);
        let device = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await?;
            stream.write_all(begin.as_bytes()).await?;
            while count.load(Ordering::SeqCst) < 100_000_000 {
                stream.write_all(piece.as_bytes()).await?;
                count.fetch_add(piece.len(), Ordering::SeqCst);
            }
            std::io::Result::Ok(())
        });
        assert!(description(&job(place)).await.is_err());
        // It hears that nobody is there any more.
        assert!(device.await?.is_err());
        assert!(sent.load(Ordering::SeqCst) < 20_000_000);
        Ok(())
    }

    #[tokio::test]
    async fn what_is_no_answer_is_an_error() -> TestResult {
        for bytes in [
            b"SSH-2.0-example\r\n".to_vec(),
            Vec::new(),
            answer("200 OK", "hello"),
            answer("404 Not Found\r\nContent-Length: 0", ""),
            answer(&format!("200 OK\r\nX: {}", "x".repeat(40_000)), GOOD),
        ] {
            let (place, _) = device(bytes, false).await?;
            assert!(description(&job(place)).await.is_err());
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_device_that_does_not_answer_is_given_up_after_five_seconds() -> TestResult {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let begin = tokio::time::Instant::now();
        let result = description(&job(listener.local_addr()?)).await;
        assert_eq!(result, Err("it takes too long".to_owned()));
        assert_eq!(begin.elapsed().as_secs(), 5);
        Ok(())
    }
}
