// SPDX-License-Identifier: Apache-2.0
//! `GET …?watch=true`: an answer that goes on, with an event for every change
//! of the objects it is about.
//!
//! Behavioural reference: the watch of the Kubernetes API ("Efficient detection
//! of changes"). An event is one line, `{"type":…,"object":…}`. The registry
//! keeps what has happened for a while, and what comes after the
//! `resourceVersion` of the request is told. Without one, or with 0, it begins
//! with what is there.
//!
//! Whoever asks for what is not kept any more hears `410 Gone`. If that happens
//! while a watch goes on, because its reader was too slow, it ends with an event
//! of the type `ERROR` that says the same. Then the objects have to be listed
//! again.

use super::answer::counted;
use super::guests::{Guest, Guests};
use super::limits::SMALL;
use super::{flips, has_flipped};
use crate::apirest::{Selection, status_body};
use crate::http::HttpRequest;
use crate::server::SharedRegistry;
use cave_home_apiserver_rs::gvk::GroupVersionResource;
use cave_home_apiserver_rs::json::Value;
use cave_home_apiserver_rs::path::{self, ResourcePath};
use cave_home_apiserver_rs::registry::{WatchEventKind, WatchPosition};
use cave_home_apiserver_rs::status::Status;
use hyper::body::Bytes;
use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::sync::watch as flag;
use tokio::time::sleep;

/// How often a watch looks for changes.
const EVERY: Duration = Duration::from_millis(250);

/// The next event with what comes after it, `None` at the end.
type Next = Pin<Box<dyn Future<Output = Option<(Bytes, Changes)>> + Send>>;

/// An open watch.
pub struct Watch {
    goes_on: GoesOn,
    /// It is free for somebody else when this is dropped.
    place: Option<Guest>,
}

/// The `resourceVersion` that a watch begins with, and which objects it is about.
fn beginning(
    request: &HttpRequest,
    gvr: &GroupVersionResource,
) -> Result<(u64, Selection), Status> {
    if request.query_text("sendInitialEvents")?.is_some() {
        // Whoever hears that lists the objects first, and watches then.
        let why = "your home does not know `sendInitialEvents`: list the objects first";
        return Err(Status::invalid(why));
    }
    let after = request.query_text("resourceVersion")?.unwrap_or_default();
    let why = |_| Status::bad_request("this `resourceVersion` is none of your home");
    let after = if after.is_empty() {
        0
    } else {
        after.parse().map_err(why)?
    };
    Ok((after, Selection::of(request, gvr)?))
}

/// What comes next in a watch.
enum GoesOn {
    With(Box<Changes>),
    Looks(Next),
    Ended,
}

/// Whose bytes the events of a watch are, while nobody has read them.
pub struct Reader {
    pub from: IpAddr,
    pub answers: Guests,
}

impl Watch {
    /// The watch `request` asks for, `None` if it asks for something else. It
    /// is about objects, so a path to anything else has none.
    pub fn asked_for(
        request: &HttpRequest,
        registry: &SharedRegistry,
        closing: &flag::Receiver<bool>,
    ) -> Option<Self> {
        // Everything but these two is yes, also the name alone, as in Kubernetes.
        let says = request.query_text("watch").ok()??.to_lowercase();
        let is_one = !["false", "0"].contains(&&*says);
        if !is_one || request.method != "GET" {
            return None;
        }
        let of = path::parse(&request.path).ok()?;
        if !of.subresource.is_empty() {
            return None;
        }
        let gvr = of.gvr();
        let changes = Changes {
            registry: registry.clone(),
            of,
            begins: beginning(request, &gvr),
            selection: Selection::default(),
            position: None,
            reader: None,
            is_over: false,
            closing: closing.clone(),
        };
        Some(Self {
            goes_on: GoesOn::With(Box::new(changes)),
            place: None,
        })
    }

    /// The same watch, which has `place` until it ends, for `reader`.
    ///
    /// # Errors
    /// Nobody knows any more what has happened since the version it is to begin
    /// with, or the request cannot be read.
    pub async fn begins(mut self, place: Guest, reader: Reader) -> Result<Self, Status> {
        if let GoesOn::With(changes) = &mut self.goes_on {
            changes.find_the_beginning().await?;
            changes.reader = Some(reader);
        }
        self.place = Some(place);
        Ok(self)
    }

    /// The next event, `None` when the port closes, and after an error.
    pub fn poll_next(&mut self, context: &mut Context<'_>) -> Poll<Option<Bytes>> {
        let mut next = match std::mem::replace(&mut self.goes_on, GoesOn::Ended) {
            GoesOn::With(changes) => Box::pin(changes.next()),
            GoesOn::Looks(next) => next,
            GoesOn::Ended => return Poll::Ready(None),
        };
        let Poll::Ready(found) = next.as_mut().poll(context) else {
            self.goes_on = GoesOn::Looks(next);
            return Poll::Pending;
        };
        let (event, rest) = found.unzip();
        if let Some(rest) = rest {
            self.goes_on = GoesOn::With(Box::new(rest));
        } else {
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
    /// The `resourceVersion` of the request, and which objects it selects.
    begins: Result<(u64, Selection), Status>,
    selection: Selection,
    /// What has been told, `None` before the beginning.
    position: Option<WatchPosition>,
    reader: Option<Reader>,
    /// Something was lost, and that has been told.
    is_over: bool,
    closing: flag::Receiver<bool>,
}

impl Changes {
    async fn find_the_beginning(&mut self) -> Result<WatchPosition, Status> {
        let (after, selection) = self.begins.clone()?;
        self.selection = selection;
        let registry = self.registry.lock().await;
        let position = registry.watch_from(&self.of.gvr(), after)?;
        drop(registry);
        self.position = Some(position);
        Ok(position)
    }

    async fn next(mut self) -> Option<(Bytes, Self)> {
        while !self.is_over && !has_flipped(&self.closing) {
            match self.look().await {
                Ok(Some(event)) => return Some((event, self)),
                Ok(None) => tokio::select! {
                    () = flips(&self.closing) => {}
                    () = sleep(EVERY) => {}
                },
                Err(status) => {
                    self.is_over = true;
                    return Some((line("ERROR", &status_body(&status)).into(), self));
                }
            }
        }
        None
    }

    /// The next event, if there is one and there is room for it. It is made
    /// while nobody else has the registry, so there is one at a time that is not
    /// counted yet.
    async fn look(&mut self) -> Result<Option<Bytes>, Status> {
        let mut position = match self.position {
            Some(position) => position,
            None => self.find_the_beginning().await?,
        };
        let registry = self.registry.lock().await;
        let is_about = |object: &Value| self.is_about(object);
        let selects = |object: &Value| self.selection.selects(object);
        let selects: Option<&dyn Fn(&Value) -> bool> = if self.selection == Selection::default() {
            None
        } else {
            Some(&selects)
        };
        let next =
            registry.watch_next_matching(&self.of.gvr(), &mut position, is_about, selects)?;
        // Without room it is not written out, nor is it the next time.
        if let (Some((_, object)), Some(reader)) = (next, &self.reader) {
            let weight = object.weight();
            if weight > SMALL && !reader.answers.have(reader.from, weight) {
                return Ok(None);
            }
        }
        let event = next.map(|(kind, object)| line(name_of(kind), &object.to_json_string()));
        let guest = match (&event, &self.reader) {
            (Some(event), Some(reader)) if event.len() > SMALL => {
                let Some(guest) = reader.answers.take(reader.from, event.len()) else {
                    // It is told when somebody has read something else.
                    return Ok(None);
                };
                Some(guest)
            }
            _ => None,
        };
        drop(registry);
        self.position = Some(position);
        Ok(event.map(|event| counted(event, guest)))
    }

    /// Whether `object` is what is watched.
    fn is_about(&self, object: &Value) -> bool {
        let is = |path: &str, expected: &str| {
            let value = object.pointer(path).and_then(Value::as_str);
            expected.is_empty() || value == Some(expected)
        };
        is("metadata.namespace", &self.of.namespace) && is("metadata.name", &self.of.name)
    }
}

const fn name_of(kind: WatchEventKind) -> &'static str {
    match kind {
        WatchEventKind::Added => "ADDED",
        WatchEventKind::Modified => "MODIFIED",
        WatchEventKind::Deleted => "DELETED",
    }
}

/// An event of this `kind` as a line. `object` is JSON.
fn line(kind: &str, object: &str) -> Vec<u8> {
    format!("{{\"object\":{object},\"type\":\"{kind}\"}}\n").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::LocalNode;
    use crate::server::seeded_registry;
    use cave_home_apiserver_rs::json::obj;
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
        for yes in ["watch", "watch=", "watch=TRUE", "watch=yes", "w%61tch=1"] {
            assert!(is_a_watch("GET", &format!("/api/v1/pods?{yes}"))?, "{yes}");
        }
        for no in ["watch=0", "watch=False", "x=watch"] {
            assert!(!is_a_watch("GET", &format!("/api/v1/pods?{no}"))?, "{no}");
        }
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

    /// What `watch` tells next, or that it tells nothing for a while.
    async fn next(watch: &mut Watch) -> Result<String, TestError> {
        let event = timeout(10 * EVERY, poll_fn(|context| watch.poll_next(context))).await?;
        let event = event.ok_or("the watch is over")?;
        Ok(String::from_utf8(event.to_vec())?)
    }

    #[tokio::test(start_paused = true)]
    async fn a_watch_tells_of_the_objects_it_selects() -> TestResult {
        let registry = registry();
        let (_close, closing) = flag::channel(false);
        for (query, expected) in [
            (
                "fieldSelector=metadata.name%3Dkube-public",
                &["kube-public"][..],
            ),
            ("labelSelector=color%3Dred", &[]),
        ] {
            let target = format!("/api/v1/namespaces?watch=true&{query}");
            let watch = watch("GET", &target, &registry, &closing)?;
            let mut watch = watch.ok_or("no watch")?;
            let mut told = Vec::new();
            while let Ok(event) = next(&mut watch).await {
                let event = Value::parse(&event)?;
                let name = event
                    .pointer("object.metadata.name")
                    .and_then(Value::as_str);
                told.push(name.ok_or("no name")?.to_owned());
            }
            assert_eq!(told, expected, "{query}");
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_watch_that_was_left_behind_says_so_and_ends() -> TestResult {
        let registry = registry();
        let (_close, closing) = flag::channel(false);
        let watch = watch("GET", "/api/v1/nodes?watch=true", &registry, &closing)?;
        let mut watch = watch.ok_or("no watch")?;
        assert!(next(&mut watch).await?.contains("hub-01"));
        let mut registry = registry.lock().await;
        let nodes = GroupVersionResource::new("", "v1", "nodes");
        for _ in 0..=registry.limits().events {
            registry.patch_merge(&nodes, "", "hub-01", &Value::object())?;
        }
        drop(registry);
        let error = Value::parse(&next(&mut watch).await?)?;
        let says = |path: &str| error.pointer(path).cloned();
        assert_eq!(says("type"), Some("ERROR".into()));
        assert_eq!(says("object.kind"), Some("Status".into()));
        assert_eq!(says("object.reason"), Some("Expired".into()));
        assert_eq!(says("object.code"), Some(Value::Number(410.0)));
        assert!(poll_fn(|context| watch.poll_next(context)).await.is_none());
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_large_event_waits_until_there_is_room_for_it() -> TestResult {
        let registry = registry();
        let note = obj([("note", "x".repeat(SMALL).into())]);
        let nodes = GroupVersionResource::new("", "v1", "nodes");
        let mut objects = registry.lock().await;
        objects.patch_merge(&nodes, "", "hub-01", &note)?;
        drop(objects);
        let (_close, closing) = flag::channel(false);
        let watch = watch("GET", "/api/v1/nodes?watch=true", &registry, &closing)?;
        let from: IpAddr = "127.0.0.1".parse()?;
        let answers = Guests::of(2 * SMALL, from);
        let reader = Reader {
            from,
            answers: answers.clone(),
        };
        let place = Guests::of(1, from).welcome(from).ok_or("no place")?;
        let watch = watch.ok_or("no watch")?.begins(place, reader).await;
        let mut watch = watch?;
        let unread = answers.take(from, 2 * SMALL).ok_or("no room")?;
        assert!(next(&mut watch).await.is_err(), "there is no room");
        drop(unread);
        let event = poll_fn(|context| watch.poll_next(context)).await;
        assert!(event.as_ref().is_some_and(|event| event.len() > SMALL));
        // It counts for as long as it is there.
        assert!(answers.take(from, SMALL).is_none());
        drop(event);
        assert!(answers.take(from, 2 * SMALL).is_some());
        Ok(())
    }
}
