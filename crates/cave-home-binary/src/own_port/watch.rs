// SPDX-License-Identifier: Apache-2.0
//! `GET …?watch=true`: an answer that goes on, with an event for every change
//! of the objects it is about.
//!
//! Behavioural reference: the watch of the Kubernetes API ("Efficient detection
//! of changes"). An event is one line, `{"type":…,"object":…}`. The registry
//! keeps what has happened, and what comes after the `resourceVersion` of the
//! request is told.

use super::{flips, has_flipped};
use crate::http::HttpRequest;
use crate::server::SharedRegistry;
use cave_home_apiserver_rs::json::{Value, obj};
use cave_home_apiserver_rs::path::{self, ResourcePath};
use cave_home_apiserver_rs::registry::{WatchEvent, WatchEventKind};
use hyper::body::Bytes;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, watch as flag};
use tokio::time::sleep;

/// How often a watch looks for changes.
const EVERY: Duration = Duration::from_millis(250);

/// The next event with what comes after it, `None` at the end.
type Next = Pin<Box<dyn Future<Output = Option<(Bytes, Changes)>> + Send>>;

/// An open watch.
pub struct Watch {
    next: Option<Next>,
    /// It is free for somebody else when this is dropped.
    place: Option<OwnedSemaphorePermit>,
}

impl Watch {
    /// The watch `request` asks for, `None` if it asks for something else. It
    /// is about objects, so a path to anything else has none.
    pub fn asked_for(
        request: &HttpRequest,
        registry: &SharedRegistry,
        closing: &flag::Receiver<bool>,
    ) -> Option<Self> {
        let is_one = matches!(request.query_value("watch"), Some("true" | "1"));
        if !is_one || request.method != "GET" {
            return None;
        }
        let after = request.query_value("resourceVersion");
        let of = path::parse(&request.path).ok()?;
        if !of.subresource.is_empty() {
            return None;
        }
        let changes = Changes {
            registry: registry.clone(),
            of,
            after: after.and_then(|after| after.parse().ok()).unwrap_or(0),
            known: Vec::new().into_iter(),
            closing: closing.clone(),
        };
        Some(Self {
            next: Some(Box::pin(changes.next())),
            place: None,
        })
    }

    /// The same watch, which has `place` until it ends.
    pub fn at(self, place: OwnedSemaphorePermit) -> Self {
        Self {
            place: Some(place),
            ..self
        }
    }

    /// The next event, `None` when the port closes.
    pub fn poll_next(&mut self, context: &mut Context<'_>) -> Poll<Option<Bytes>> {
        let Some(next) = &mut self.next else {
            return Poll::Ready(None);
        };
        let next = ready!(next.as_mut().poll(context));
        let (event, rest) = next.unzip();
        self.next = rest.map(|rest| Box::pin(rest.next()) as Next);
        if self.next.is_none() {
            self.place = None;
        }
        Poll::Ready(event)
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
    closing: flag::Receiver<bool>,
}

impl Changes {
    async fn next(mut self) -> Option<(Bytes, Self)> {
        loop {
            if has_flipped(&self.closing) {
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
                    () = flips(&self.closing) => {}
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
    use cave_home_apiserver_rs::gvk::GroupVersionResource;
    use hyper::Request;
    use std::future::poll_fn;
    use tokio::time::timeout;

    type TestError = Box<dyn std::error::Error>;
    type TestResult = Result<(), TestError>;

    fn registry() -> SharedRegistry {
        seeded_registry(&LocalNode::new("hub-01", "127.0.0.1"))
    }

    /// The watch that `method` for `target` opens, `None` if it opens none.
    fn watch(
        method: &str,
        target: &str,
        registry: &SharedRegistry,
        closing: &flag::Receiver<bool>,
    ) -> Result<Option<Watch>, TestError> {
        let request = Request::builder().method(method).uri(target).body(())?;
        let request = HttpRequest::new(&request.into_parts().0, Vec::new()).ok_or("no path")?;
        Ok(Watch::asked_for(&request, registry, closing))
    }

    #[test]
    fn a_watch_is_a_get_of_objects_that_says_so() -> TestResult {
        let is_a_watch = |method: &str, target: &str| {
            let (_close, closing) = flag::channel(false);
            Ok::<_, TestError>(watch(method, target, &registry(), &closing)?.is_some())
        };
        assert!(is_a_watch("GET", "/api/v1/pods?watch=true")?);
        assert!(is_a_watch("GET", "/api/v1/pods?resourceVersion=8&watch=1")?);
        assert!(!is_a_watch("GET", "/api/v1/pods")?);
        assert!(!is_a_watch("GET", "/api/v1/pods?watch=false")?);
        assert!(!is_a_watch("HEAD", "/api/v1/pods?watch=true")?);
        assert!(!is_a_watch("DELETE", "/api/v1/pods?watch=true")?);
        assert!(!is_a_watch("GET", "/healthz?watch=true")?);
        assert!(!is_a_watch("GET", "/api/v1/unknown?watch=true")?);
        // A log is no object, and nothing else belongs to one.
        for part in ["log", "status", "anything"] {
            let target = format!("/api/v1/namespaces/default/pods/web/{part}?watch=true");
            assert!(!is_a_watch("GET", &target)?, "{part}");
        }
        Ok(())
    }

    /// All of a kind, what is in a namespace, or one object; and only what has
    /// happened after the version that was said.
    #[tokio::test(start_paused = true)]
    async fn a_watch_tells_of_what_it_is_about_and_of_nothing_else() -> TestResult {
        let registry = registry();
        let pods = GroupVersionResource::new("", "v1", "pods");
        let mut version = String::new();
        for (namespace, name) in [("other", "one"), ("default", "two"), ("default", "three")] {
            version = registry.lock().await.resource_version().to_string();
            let names = [("namespace", namespace), ("name", name)];
            let pod = obj([(
                "metadata",
                obj(names.map(|(key, value)| (key, value.into()))),
            )]);
            registry.lock().await.create(&pods, pod)?;
        }
        let since = format!("/api/v1/pods?watch=true&resourceVersion={version}");
        for (target, expected) in [
            ("/api/v1/pods?watch=true", &["one", "two", "three"][..]),
            (
                "/api/v1/namespaces/default/pods?watch=true",
                &["two", "three"],
            ),
            ("/api/v1/namespaces/default/pods/two?watch=true", &["two"]),
            (&since, &["three"]),
        ] {
            let (_close, closing) = flag::channel(false);
            let mut watch = watch("GET", target, &registry, &closing)?.ok_or("no watch")?;
            let mut told = Vec::new();
            // After that it looks for changes and finds none.
            while let Ok(event) =
                timeout(10 * EVERY, poll_fn(|context| watch.poll_next(context))).await
            {
                let event = event.ok_or("the watch is over")?;
                let event = Value::parse(std::str::from_utf8(&event)?)?;
                let name = event.pointer("object.metadata.name");
                told.push(name.and_then(Value::as_str).ok_or("no name")?.to_owned());
            }
            assert_eq!(told, expected, "{target}");
        }
        Ok(())
    }
}
