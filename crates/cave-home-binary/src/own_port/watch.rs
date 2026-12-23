// SPDX-License-Identifier: Apache-2.0
//! `GET …?watch=true`: an answer that goes on, with an event for every change
//! of the objects it is about.
//!
//! Behavioural reference: the watch of the Kubernetes API ("Efficient detection
//! of changes"). An event is one line, `{"type":…,"object":…}`. The registry
//! keeps what has happened, and what comes after the `resourceVersion` of the
//! request is told.

use super::answer::{Answer, Content};
use crate::http::HttpRequest;
use crate::server::SharedRegistry;
use cave_home_apiserver_rs::json::{Value, obj};
use cave_home_apiserver_rs::path::{self, ResourcePath};
use cave_home_apiserver_rs::registry::{WatchEvent, WatchEventKind};
use hyper::Response;
use hyper::body::Bytes;
use hyper::header::{CACHE_CONTROL, CONTENT_TYPE, HeaderValue};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use std::time::Duration;
use tokio::sync::watch as flag;
use tokio::time::sleep;

/// How often a watch looks for changes.
const EVERY: Duration = Duration::from_millis(250);

/// The next event with what comes after it, `None` at the end.
type Next = Pin<Box<dyn Future<Output = Option<(Bytes, Changes)>> + Send>>;

/// An open watch.
pub struct Watch(Option<Next>);

impl Watch {
    /// The watch `request` asks for, `None` if it asks for something else. It
    /// is about objects, so a path to anything else has none.
    pub fn asked_for(
        request: &HttpRequest,
        registry: &SharedRegistry,
        shutdown: &flag::Receiver<bool>,
    ) -> Option<Self> {
        let is_one = matches!(request.query_value("watch"), Some("true" | "1"));
        if !is_one || request.method != "GET" {
            return None;
        }
        let after = request.query_value("resourceVersion");
        let changes = Changes {
            registry: registry.clone(),
            of: path::parse(&request.path).ok()?,
            after: after.and_then(|after| after.parse().ok()).unwrap_or(0),
            known: Vec::new().into_iter(),
            shutdown: shutdown.clone(),
        };
        Some(Self(Some(Box::pin(changes.next()))))
    }

    /// The next event, `None` when the home stops.
    pub fn poll_next(&mut self, context: &mut Context<'_>) -> Poll<Option<Bytes>> {
        let Some(next) = &mut self.0 else {
            return Poll::Ready(None);
        };
        let next = ready!(next.as_mut().poll(context));
        let (event, rest) = next.unzip();
        self.0 = rest.map(|rest| Box::pin(rest.next()) as Next);
        Poll::Ready(event)
    }
}

impl From<Watch> for Answer {
    fn from(watch: Watch) -> Self {
        let mut answer = Response::new(Content::Watch(watch));
        let headers = answer.headers_mut();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        answer
    }
}

/// What has changed since somebody looked last.
struct Changes {
    registry: SharedRegistry,
    /// What it is about: one object, those of a namespace, or all of a kind.
    of: ResourcePath,
    /// The `resourceVersion` of the last change that was looked at.
    after: u64,
    /// Changes nobody has been told of yet.
    known: std::vec::IntoIter<WatchEvent>,
    shutdown: flag::Receiver<bool>,
}

impl Changes {
    async fn next(mut self) -> Option<(Bytes, Self)> {
        loop {
            // The flag has flipped, or nobody is left who could flip it.
            if *self.shutdown.borrow() || self.shutdown.has_changed().is_err() {
                return None;
            }
            while let Some(event) = self.known.next() {
                self.after = self.after.max(event.resource_version);
                if self.is_about(&event) {
                    return Some((line(&event), self));
                }
            }
            let registry = self.registry.lock().await;
            let changes = registry.watch_since(&self.of.gvr(), self.after);
            drop(registry);
            let changes = changes.unwrap_or_default();
            if changes.is_empty() {
                tokio::select! {
                    _ = self.shutdown.wait_for(|stop| *stop) => {}
                    () = sleep(EVERY) => {}
                }
            }
            self.known = changes.into_iter();
        }
    }

    /// Whether `event` is about what is watched.
    fn is_about(&self, event: &WatchEvent) -> bool {
        let is = |path: &str, expected: &str| {
            let value = event.object.pointer(path).and_then(Value::as_str);
            expected.is_empty() || value == Some(expected)
        };
        is("metadata.namespace", &self.of.namespace) && is("metadata.name", &self.of.name)
    }
}

/// `event` as a line.
fn line(event: &WatchEvent) -> Bytes {
    let kind = match event.kind {
        WatchEventKind::Added => "ADDED",
        WatchEventKind::Modified => "MODIFIED",
        WatchEventKind::Deleted => "DELETED",
    };
    let event = obj([
        ("type", Value::from(kind)),
        ("object", event.object.clone()),
    ]);
    (event.to_json_string() + "\n").into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::LocalNode;
    use crate::server::seeded_registry;
    use hyper::Request;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Whether `method` for `target` opens a watch.
    fn is_a_watch(method: &str, target: &str) -> Result<bool, Box<dyn std::error::Error>> {
        let request = Request::builder().method(method).uri(target).body(())?;
        let request = HttpRequest::new(&request.into_parts().0, Vec::new()).ok_or("no path")?;
        let registry = seeded_registry(&LocalNode::new("hub-01", "127.0.0.1"));
        let (_stop, shutdown) = flag::channel(false);
        Ok(Watch::asked_for(&request, &registry, &shutdown).is_some())
    }

    #[test]
    fn a_watch_is_a_get_of_objects_that_says_so() -> TestResult {
        assert!(is_a_watch("GET", "/api/v1/pods?watch=true")?);
        assert!(is_a_watch("GET", "/api/v1/pods?resourceVersion=8&watch=1")?);
        assert!(!is_a_watch("GET", "/api/v1/pods")?);
        assert!(!is_a_watch("GET", "/api/v1/pods?watch=false")?);
        assert!(!is_a_watch("HEAD", "/api/v1/pods?watch=true")?);
        assert!(!is_a_watch("DELETE", "/api/v1/pods?watch=true")?);
        assert!(!is_a_watch("GET", "/healthz?watch=true")?);
        assert!(!is_a_watch("GET", "/api/v1/unknown?watch=true")?);
        Ok(())
    }
}
