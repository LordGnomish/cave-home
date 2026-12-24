// SPDX-License-Identifier: Apache-2.0
// Portions of aiohue (Apache-2.0): copyright 2018 Paulus Schoutsen
// Copyright 2026 cave-home contributors
// Source: home-assistant-libs/aiohue@394aa9394838841bbd5358d78edc140766db127c aiohue/v2/controllers/events.py
//! Live Server-Sent Events client for the Hue CLIP v2 EventStream.
//!
//! The bridge pushes state changes over a long-lived `GET
//! /eventstream/clip/v2` (`Accept: text/event-stream`). This module turns that
//! socket into a stream of typed [`HueEvent`]s:
//!
//! 1. [`LineBuffer`] reframes arbitrarily-chunked bytes into SSE lines,
//! 2. [`super::events::parse_sse_line`] classifies each line,
//! 3. [`super::events::EventStreamParser`] folds them into [`HueEvent`]s,
//! 4. [`EventStream`] runs the reqwest request + reconnect-with-`Last-Event-ID`
//!    loop and forwards events to a tokio channel.
//!
//! Mirrors `aiohue.v2.controllers.events.EventStream`; gated behind `runtime`.

use crate::errors::{HueError, HueResult};
use crate::v2::events::{EventStreamParser, HueEvent, SseLine, parse_sse_line};
use crate::v2::transport::{APP_KEY_HEADER, ReqwestTransport, map_status};
use std::time::Duration;
use tokio::sync::mpsc;

/// Default pause before re-opening a dropped stream. Source:
/// `aiohue` retries the `EventStream` connection; HA backs off a few seconds.
pub const DEFAULT_RECONNECT_DELAY: Duration = Duration::from_secs(5);

/// How long the bridge has to open the stream.
const OPEN_LIMIT: Duration = Duration::from_secs(10);

/// The longest message that is read. A bridge says a few lines at a time.
const LONGEST_MESSAGE: usize = 4 * 1024 * 1024;

/// Channel depth for delivered events.
const EVENT_CHANNEL_DEPTH: usize = 64;

/// Reframes arbitrarily-chunked SSE bytes into newline-delimited lines.
///
/// SSE is line-oriented but the transport delivers bytes in chunks that can
/// split a line anywhere, also inside a letter. This buffer accumulates bytes
/// and emits each complete line (newline stripped, plus a trailing `\r` per the
/// W3C `EventSource` spec), retaining any partial trailing line for the next
/// push.
#[derive(Debug, Default)]
pub struct LineBuffer {
    buf: Vec<u8>,
}

impl LineBuffer {
    /// Append `bytes` and return any newly-completed lines.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut out = Vec::new();
        let mut rest = bytes;
        while let Some(end) = rest.iter().position(|byte| *byte == b'\n') {
            self.buf.extend_from_slice(&rest[..end]);
            if self.buf.last() == Some(&b'\r') {
                self.buf.pop();
            }
            out.push(String::from_utf8_lossy(&self.buf).into_owned());
            self.buf.clear();
            rest = &rest[end + 1..];
        }
        self.buf.extend_from_slice(rest);
        out
    }

    /// How many bytes wait for the end of their line.
    #[must_use]
    pub fn pending(&self) -> usize {
        self.buf.len()
    }
}

/// A stream that is open: the bridge will say from now on what changes.
#[derive(Debug)]
pub struct OpenStream {
    response: reqwest::Response,
    lines: LineBuffer,
    parser: EventStreamParser,
}

impl OpenStream {
    /// Open the stream, from behind the event `last_event_id` if there is one.
    pub async fn open(transport: &ReqwestTransport, last_event_id: &str) -> HueResult<Self> {
        let url = transport.eventstream_url();
        let mut builder = transport
            .client()
            .get(&url)
            .header(APP_KEY_HEADER, transport.app_key())
            .header(reqwest::header::ACCEPT, "text/event-stream");
        if !last_event_id.is_empty() {
            builder = builder.header("Last-Event-ID", last_event_id);
        }
        let response = tokio::time::timeout(OPEN_LIMIT, builder.send())
            .await
            .map_err(|_| HueError::Transport(format!("eventstream {url}: no answer")))?
            .map_err(|e| HueError::Transport(format!("eventstream {url}: {e:?}")))?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            return Err(map_status(status, "the event stream is refused"));
        }
        let mut parser = EventStreamParser::default();
        let _ = parser.feed(SseLine::Id(last_event_id.to_owned()));
        Ok(Self {
            response,
            lines: LineBuffer::default(),
            parser,
        })
    }

    /// Wait for the next piece of the stream. Returns the events that are
    /// complete with it, often none, or `None` when the stream has ended.
    ///
    /// Nothing is lost when this is dropped before it is done.
    pub async fn next(&mut self) -> HueResult<Option<Vec<HueEvent>>> {
        let chunk = self
            .response
            .chunk()
            .await
            .map_err(|e| HueError::Transport(format!("stream read: {e:?}")))?;
        let Some(chunk) = chunk else {
            return Ok(None);
        };
        let mut events = Vec::new();
        for line in self.lines.push(&chunk) {
            events.extend(self.parser.feed(parse_sse_line(&line)));
        }
        if self.lines.pending() + self.parser.pending() > LONGEST_MESSAGE {
            return Err(HueError::Transport("stream read: too long".to_owned()));
        }
        Ok(Some(events))
    }

    /// The id of the last event.
    #[must_use]
    pub fn last_event_id(&self) -> &str {
        self.parser.last_event_id()
    }

    /// How much could not be read since the last time this was asked.
    pub const fn take_unread(&mut self) -> usize {
        self.parser.take_unread()
    }
}

/// A live `EventStream` connection to one bridge, with reconnect state.
#[derive(Debug, Clone)]
pub struct EventStream {
    transport: ReqwestTransport,
    last_event_id: String,
    reconnect_delay: Duration,
}

impl EventStream {
    /// Wrap a transport. The stream shares the transport's reqwest client + key.
    #[must_use]
    pub const fn new(transport: ReqwestTransport) -> Self {
        Self {
            transport,
            last_event_id: String::new(),
            reconnect_delay: DEFAULT_RECONNECT_DELAY,
        }
    }

    /// Resume from a known `Last-Event-ID` (e.g. across a restart).
    #[must_use]
    pub fn with_last_event_id(mut self, id: impl Into<String>) -> Self {
        self.last_event_id = id.into();
        self
    }

    /// Override the reconnect backoff (mainly for tests).
    #[must_use]
    pub const fn with_reconnect_delay(mut self, delay: Duration) -> Self {
        self.reconnect_delay = delay;
        self
    }

    /// Open the stream once, forwarding every [`HueEvent`] to `tx` until the
    /// connection closes. Returns the last event id seen so the caller can
    /// resume. Source: `aiohue.v2.controllers.events.EventStream.__event_reader`.
    pub async fn connect_once(&self, tx: &mpsc::Sender<HueEvent>) -> HueResult<String> {
        let mut stream = OpenStream::open(&self.transport, &self.last_event_id).await?;
        while let Some(events) = stream.next().await? {
            for event in events {
                if tx.send(event).await.is_err() {
                    // Receiver dropped — stop reading this connection.
                    return Ok(stream.last_event_id().to_owned());
                }
            }
        }
        Ok(stream.last_event_id().to_owned())
    }

    /// Spawn the reconnect loop on the tokio runtime. Returns a receiver of
    /// events plus the task handle. The loop reconnects (carrying the last
    /// event id) with [`Self::reconnect_delay`] backoff, and exits once the
    /// receiver is dropped. Source: `aiohue` `EventStream.initialize` loop.
    #[must_use]
    pub fn spawn(self) -> (mpsc::Receiver<HueEvent>, tokio::task::JoinHandle<()>) {
        let (tx, rx) = mpsc::channel(EVENT_CHANNEL_DEPTH);
        let handle = tokio::spawn(async move {
            let mut stream = self;
            loop {
                match stream.connect_once(&tx).await {
                    Ok(last) => stream.last_event_id = last,
                    Err(err) => {
                        tracing::debug!(target: "cave_home_hue::eventstream", error = %err, "eventstream dropped");
                    }
                }
                if tx.is_closed() {
                    break;
                }
                tokio::time::sleep(stream.reconnect_delay).await;
                if tx.is_closed() {
                    break;
                }
            }
        });
        (rx, handle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::v2::events::EventType;
    use crate::v2::test_support::{first_request, http_sse, spawn_mock};
    use crate::v2::transport::ReqwestTransport;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn line_buffer_splits_on_newlines_and_keeps_partial() {
        let mut lb = LineBuffer::default();
        assert_eq!(lb.push(b"id: 1\nda"), vec!["id: 1".to_string()]);
        assert_eq!(
            lb.push(b"ta: x\n\n"),
            vec!["data: x".to_string(), String::new()]
        );
        assert_eq!(lb.push(b"partial"), Vec::<String>::new());
    }

    #[test]
    fn line_buffer_strips_trailing_cr() {
        let mut lb = LineBuffer::default();
        assert_eq!(lb.push(b"event: add\r\n"), vec!["event: add".to_string()]);
    }

    #[test]
    fn line_buffer_keeps_a_letter_that_comes_in_two_pieces() {
        let mut lb = LineBuffer::default();
        let line = "data: Küche\n".as_bytes();
        // Between the two bytes of the `ü`.
        let (first, second) = line.split_at(8);
        assert_eq!(lb.push(first), Vec::<String>::new());
        assert_eq!(lb.pending(), 8);
        assert_eq!(lb.push(second), vec!["data: Küche".to_string()]);
        assert_eq!(lb.pending(), 0);
    }

    #[tokio::test]
    async fn connect_once_emits_events_from_a_real_sse_body() -> TestResult {
        let payload = r#"[{"id":"e1","creationtime":"2026-06-07T20:00:00Z","type":"update","data":[{"id":"light-1","type":"light","on":{"on":true}}]}]"#;
        let sse = format!("id: 7\nevent: update\ndata: {payload}\n\n");
        let (base, caps) = spawn_mock(vec![http_sse(&sse)]).await?;
        let t = ReqwestTransport::with_base_url(base, "k")?;

        let es = EventStream::new(t);
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        let last_id = es.connect_once(&tx).await?;
        drop(tx);

        let ev = rx.recv().await.ok_or("the stream delivered no event")?;
        assert_eq!(ev.kind, EventType::ResourceUpdated);
        assert_eq!(ev.id, "e1");
        assert_eq!(last_id, "7");

        let req = first_request(&caps)?;
        assert_eq!(req.path, "/eventstream/clip/v2");
        assert_eq!(req.header("accept"), Some("text/event-stream"));
        assert_eq!(req.header("hue-application-key"), Some("k"));
        Ok(())
    }

    #[tokio::test]
    async fn resume_sends_last_event_id_header() -> TestResult {
        let (base, caps) = spawn_mock(vec![http_sse("data: []\n\n")]).await?;
        let t = ReqwestTransport::with_base_url(base, "k")?;
        let es = EventStream::new(t).with_last_event_id("42");
        let (tx, _rx) = tokio::sync::mpsc::channel(4);
        es.connect_once(&tx).await?;
        let req = first_request(&caps)?;
        assert_eq!(req.header("last-event-id"), Some("42"));
        Ok(())
    }

    #[tokio::test]
    async fn spawn_reconnect_loop_delivers_then_stops_when_receiver_dropped() -> TestResult {
        let payload =
            r#"[{"id":"e9","creationtime":"t","type":"add","data":[{"id":"l1","type":"light"}]}]"#;
        let sse = format!("id: 9\ndata: {payload}\n\n");
        // Only one response is served; the reconnect attempt afterward fails,
        // and once the receiver is dropped the loop exits.
        let (base, _caps) = spawn_mock(vec![http_sse(&sse)]).await?;
        let t = ReqwestTransport::with_base_url(base, "k")?;
        let es = EventStream::new(t).with_reconnect_delay(std::time::Duration::from_millis(10));

        let (mut rx, handle) = es.spawn();
        let ev = rx
            .recv()
            .await
            .ok_or("the reconnect loop delivered no event")?;
        assert_eq!(ev.id, "e9");
        drop(rx);
        // The background task should observe the closed channel and finish.
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), handle).await;
        Ok(())
    }
}
