// SPDX-License-Identifier: Apache-2.0
//! In-memory REST registry: the verb semantics over a per-resource store.
//!
//! Behavioural reference: Kubernetes API conventions (`api-conventions.md`,
//! verbs: get/list/create/update/patch/delete/watch; "Concurrency Control";
//! "Resource Expiration" / list pagination with `limit` + `continue`). This is
//! a clean-room reimplementation of the documented REST verb contract over an
//! in-memory store — the actual etcd/kine storage backend and the HTTP
//! transport are deferred (see `parity.manifest.toml`).

use std::collections::{BTreeMap, VecDeque};
use std::ops::Bound;

use crate::gvk::{self, GroupVersionResource};
use crate::json::Value;
use crate::meta::{self, ObjectMeta};
use crate::patch::{self, PatchOp};
use crate::selector::{FieldSelector, LabelSelector};
use crate::status::{Result, Status, StatusReason};

/// A watch event emitted after a mutation, replayed to watchers tracking a
/// resourceVersion.
#[derive(Clone, Debug, PartialEq)]
pub struct WatchEvent {
    /// Event kind.
    pub kind: WatchEventKind,
    /// The object at the time of the event.
    pub object: Value,
    /// The resourceVersion at which the event occurred.
    pub resource_version: u64,
}

/// The kind of a watch event.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WatchEventKind {
    /// Object created.
    Added,
    /// Object updated/patched.
    Modified,
    /// Object deleted.
    Deleted,
}

/// Options controlling a list call.
#[derive(Clone, Debug, Default)]
pub struct ListOptions {
    /// Restrict to a namespace; `None` lists across all namespaces.
    pub namespace: Option<String>,
    /// Label selector (everything if default).
    pub label_selector: LabelSelector,
    /// Field selector (everything if default).
    pub field_selector: FieldSelector,
    /// Page size; 0 = unbounded.
    pub limit: usize,
    /// Opaque continue token from a previous page.
    pub continue_token: Option<String>,
}

/// A paginated list result.
#[derive(Clone, Debug, PartialEq)]
pub struct ListResult {
    /// The objects on this page (sorted by namespace then name).
    pub items: Vec<Value>,
    /// Continue token for the next page, if more remain.
    pub continue_token: Option<String>,
    /// The store's resourceVersion at list time.
    pub resource_version: u64,
}

/// A single namespaced+named key into the store.
fn store_key(namespace: &str, name: &str) -> String {
    format!("{namespace}/{name}")
}

/// An object of a kind without namespaces has none, whatever it says: no path
/// would lead to it.
fn take_namespace_away(object: &mut Value) {
    let metadata = object.as_object_mut().and_then(|it| it.get_mut("metadata"));
    if let Some(metadata) = metadata.and_then(Value::as_object_mut) {
        metadata.remove("namespace");
    }
}

/// The time at which an object was made stays what it is.
fn keep_creation(existing: &Value, object: &mut Value) {
    let when = existing.pointer("metadata.creationTimestamp").cloned();
    let metadata = object.as_object_mut().and_then(|it| it.get_mut("metadata"));
    if let (Some(when), Some(metadata)) = (when, metadata) {
        metadata.insert("creationTimestamp", when);
    }
}

/// How much a registry holds. What is counted in bytes is counted as
/// [`Value::weight`] does it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// The bytes of one object. Nothing larger can be made.
    pub object: usize,
    /// The bytes of all objects together. Without room nothing can be made and
    /// nothing can grow; what is there can shrink and be deleted.
    pub objects: usize,
    /// The events in the history of each kind. The oldest ones go first.
    pub events: usize,
    /// The bytes of the history of each kind.
    pub history: usize,
}

const MIB: usize = 1024 * 1024;

impl Default for Limits {
    /// For a hub with 1 GiB of memory, which has a home to run besides.
    ///
    /// A pod of 3 KiB of JSON weighs about 30 KiB. So there is room for about a
    /// thousand of them, nine times as many as Kubernetes has on a node
    /// (`maxPods`, 110). A watch looks for news four times a second and needs
    /// the history for that long, or for as long as a program takes from its
    /// list to its watch. The newest event always finds room in it.
    fn default() -> Self {
        Self {
            object: 8 * MIB,
            objects: 32 * MIB,
            events: 1000,
            history: 8 * MIB,
        }
    }
}

/// An object as it is stored.
#[derive(Debug)]
struct Stored {
    object: Value,
    weight: usize,
    /// Its `resourceVersion`.
    version: u64,
}

/// What has happened with the objects of a kind, as far back as there is room.
#[derive(Debug, Default)]
struct History {
    events: VecDeque<WatchEvent>,
    /// The bytes of the objects in it.
    weight: usize,
    /// The version of the newest event that is not in it any more.
    forgotten: u64,
}

impl History {
    fn add(&mut self, event: WatchEvent, limits: &Limits) {
        self.weight += event.object.weight();
        self.events.push_back(event);
        // The newest one stays in any case.
        while self.events.len() > 1
            && (self.events.len() > limits.events || self.weight > limits.history)
        {
            let Some(oldest) = self.events.pop_front() else {
                return;
            };
            self.weight -= oldest.object.weight();
            self.forgotten = oldest.resource_version;
        }
    }

    /// The events after `version`.
    fn after(&self, version: u64) -> impl Iterator<Item = &WatchEvent> {
        let seen = self
            .events
            .partition_point(|event| event.resource_version <= version);
        self.events.range(seen..)
    }
}

/// How far a watch has come ([`Registry::watch_from`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WatchPosition {
    /// The version of what was looked at last.
    after: u64,
    /// While the objects that are there are told: up to which version.
    objects_until: Option<u64>,
}

/// The registry: holds every registered resource's objects plus the global
/// monotonic resourceVersion counter and a watch-event history. All of it has
/// an end ([`Limits`]).
#[derive(Debug, Default)]
pub struct Registry {
    limits: Limits,
    /// gvr -> (`store_key` -> object)
    stores: BTreeMap<GroupVersionResource, BTreeMap<String, Stored>>,
    /// gvr -> (version -> `store_key`), for a watch that begins with the objects
    /// in the order in which they have changed last
    by_version: BTreeMap<GroupVersionResource, BTreeMap<u64, String>>,
    /// The bytes of all objects together.
    weight: usize,
    /// Monotonic resourceVersion counter (shared across all resources, as in
    /// upstream where it derives from a single etcd revision).
    rv: u64,
    /// The version it began with.
    begin: u64,
    /// Per-gvr ordered event history for watch replay.
    history: BTreeMap<GroupVersionResource, History>,
    /// UID counter for server-assigned UIDs.
    uid_seq: u64,
}

impl Registry {
    /// Construct an empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// An empty registry that holds as much as `limits` say.
    #[must_use]
    pub fn with_limits(limits: Limits) -> Self {
        Self {
            limits,
            ..Self::default()
        }
    }

    /// An empty registry whose versions begin after `version`. If that is later
    /// than any version of a registry before it, nobody takes one of those for
    /// one of these.
    #[must_use]
    pub fn starting_at(version: u64) -> Self {
        Self {
            rv: version,
            begin: version,
            ..Self::default()
        }
    }

    /// How much it holds.
    #[must_use]
    pub const fn limits(&self) -> Limits {
        self.limits
    }

    /// The bytes of all objects together.
    #[must_use]
    pub const fn weight(&self) -> usize {
        self.weight
    }

    /// The bytes of one object, none if it is not there.
    #[must_use]
    pub fn weight_of(&self, gvr: &GroupVersionResource, namespace: &str, name: &str) -> usize {
        self.stored(gvr, &store_key(namespace, name))
            .map_or(0, |stored| stored.weight)
    }

    /// The bytes of all objects of a kind.
    #[must_use]
    pub fn weight_of_kind(&self, gvr: &GroupVersionResource) -> usize {
        let there = self.stores.get(gvr).into_iter().flat_map(BTreeMap::values);
        there.map(|stored| stored.weight).sum()
    }

    /// The bytes of the history of a kind.
    #[must_use]
    pub fn history_weight(&self, gvr: &GroupVersionResource) -> usize {
        self.history.get(gvr).map_or(0, |history| history.weight)
    }

    /// The current global resourceVersion.
    #[must_use]
    pub const fn resource_version(&self) -> u64 {
        self.rv
    }

    /// The uid of the next object. Another registry that begins with another
    /// version has others, so nobody takes an object of one for one of the other.
    /// Together with that version it has the form of a UUID (RFC 9562, section
    /// 5.8).
    fn next_uid(&self) -> String {
        let number = self.uid_seq + 1;
        if self.begin == 0 {
            return format!("uid-{number:08}");
        }
        let begin = format!("{:015x}", self.begin);
        let (first, rest) = begin.split_at(8);
        let (second, third) = rest.split_at(4);
        format!("{first}-{second}-8{third}-8000-{number:012x}")
    }

    fn stored(&self, gvr: &GroupVersionResource, key: &str) -> Option<&Stored> {
        self.stores.get(gvr)?.get(key)
    }

    /// Whether `object` can be stored as `key`, in the place of what is there.
    fn check_room(&self, gvr: &GroupVersionResource, key: &str, object: &Value) -> Result<()> {
        let weight = object.weight();
        let before = self.stored(gvr, key).map_or(0, |stored| stored.weight);
        if weight <= before {
            return Ok(());
        }
        let Limits {
            object, objects, ..
        } = self.limits;
        if weight > object {
            return Err(Status::new(
                StatusReason::RequestEntityTooLarge,
                format!(
                    "this object is too large: it takes {} KiB of memory, and one can have {} KiB",
                    weight.div_ceil(1024),
                    object / 1024
                ),
            ));
        }
        if self.weight - before + weight > objects {
            return Err(Status::new(
                StatusReason::InsufficientStorage,
                format!(
                    "there is no room for this: all objects of your home together can have {} KiB \
                     of memory, so delete some first",
                    objects / 1024
                ),
            ));
        }
        Ok(())
    }

    /// Store `object`, which has the version `rv`, as `key`. That is an event of
    /// this `kind`.
    fn store(
        &mut self,
        gvr: &GroupVersionResource,
        key: String,
        object: Value,
        kind: WatchEventKind,
        rv: u64,
    ) {
        let stored = Stored {
            weight: object.weight(),
            object: object.clone(),
            version: rv,
        };
        self.weight += stored.weight;
        let versions = self.by_version.entry(gvr.clone()).or_default();
        versions.insert(rv, key.clone());
        let store = self.stores.entry(gvr.clone()).or_default();
        if let Some(before) = store.insert(key, stored) {
            self.weight -= before.weight;
            versions.remove(&before.version);
        }
        self.record(gvr, kind, object, rv);
    }

    fn check_known(gvr: &GroupVersionResource) -> Result<bool> {
        gvk::is_namespaced(gvr).ok_or_else(|| {
            Status::new(
                StatusReason::NotFound,
                format!(
                    "the server could not find the requested resource ({})",
                    gvr.resource
                ),
            )
        })
    }

    /// Remember an event, and that `rv` is the version now.
    fn record(&mut self, gvr: &GroupVersionResource, kind: WatchEventKind, object: Value, rv: u64) {
        self.rv = rv;
        let event = WatchEvent {
            kind,
            object,
            resource_version: rv,
        };
        let history = self.history.entry(gvr.clone()).or_default();
        history.add(event, &self.limits);
    }

    /// CREATE: reject a duplicate name (`AlreadyExists` 409). Assigns uid,
    /// resourceVersion, generation=1, and emits an Added event.
    ///
    /// # Errors
    /// `NotFound` for unknown resource, `AlreadyExists` for a name collision,
    /// `RequestEntityTooLarge` and `InsufficientStorage` if there is no room.
    pub fn create(&mut self, gvr: &GroupVersionResource, object: Value) -> Result<Value> {
        self.create_if(gvr, object, Self::check_room)
    }

    /// [`Self::create`] for what the home says about itself, for which there is
    /// always room as in [`Self::patch_by_home`].
    ///
    /// # Errors
    /// `NotFound` for unknown resource, `AlreadyExists` for a name collision.
    pub fn create_by_home(&mut self, gvr: &GroupVersionResource, object: Value) -> Result<Value> {
        self.create_if(gvr, object, |_, _, _, _| Ok(()))
    }

    fn create_if(
        &mut self,
        gvr: &GroupVersionResource,
        mut object: Value,
        has_room: impl Fn(&Self, &GroupVersionResource, &str, &Value) -> Result<()>,
    ) -> Result<Value> {
        let namespaced = Self::check_known(gvr)?;
        if !namespaced {
            take_namespace_away(&mut object);
        }
        let mut m = meta::read_meta(&object);
        if m.name.is_empty() {
            return Err(Status::invalid("metadata.name is required"));
        }
        if namespaced && m.namespace.is_empty() {
            return Err(Status::invalid(format!(
                "namespace is required for {}",
                gvr.resource
            )));
        }
        let key = store_key(&m.namespace, &m.name);
        if self.stored(gvr, &key).is_some() {
            return Err(Status::already_exists(format!(
                "{} \"{}\" already exists",
                gvr.resource, m.name
            )));
        }
        let rv = self.rv + 1;
        m.uid = self.next_uid();
        m.resource_version = rv.to_string();
        m.generation = 1;
        m.deletion_timestamp = None;
        meta::write_meta(&mut object, &m);
        has_room(self, gvr, &key, &object)?;
        self.uid_seq += 1;
        self.store(gvr, key, object.clone(), WatchEventKind::Added, rv);
        Ok(object)
    }

    /// GET a single object (`NotFound` 404 if absent).
    ///
    /// # Errors
    /// `NotFound` for unknown resource or missing object.
    pub fn get(&self, gvr: &GroupVersionResource, namespace: &str, name: &str) -> Result<Value> {
        Self::check_known(gvr)?;
        let key = store_key(namespace, name);
        self.stored(gvr, &key)
            .map(|stored| stored.object.clone())
            .ok_or_else(|| Status::not_found(format!("{} \"{name}\" not found", gvr.resource)))
    }

    /// UPDATE/replace with optimistic concurrency. A stale `resourceVersion`
    /// yields `Conflict` (409). Bumps generation when `.spec` changes.
    ///
    /// # Errors
    /// `NotFound`, `Conflict`, `Invalid`, or that there is no room as in
    /// [`Self::create`].
    pub fn update(&mut self, gvr: &GroupVersionResource, mut object: Value) -> Result<Value> {
        if !Self::check_known(gvr)? {
            take_namespace_away(&mut object);
        }
        let incoming = meta::read_meta(&object);
        if incoming.name.is_empty() {
            return Err(Status::invalid("metadata.name is required"));
        }
        let key = store_key(&incoming.namespace, &incoming.name);
        let existing = self
            .stored(gvr, &key)
            .map(|stored| stored.object.clone())
            .ok_or_else(|| {
                Status::not_found(format!("{} \"{}\" not found", gvr.resource, incoming.name))
            })?;
        let current = meta::read_meta(&existing);

        // Optimistic concurrency: the client must supply the current rv.
        if incoming.resource_version != current.resource_version {
            return Err(Status::conflict(format!(
                "Operation cannot be fulfilled on {} \"{}\": the object has been modified; please apply your changes to the latest version and try again",
                gvr.resource, incoming.name
            )));
        }
        if !incoming.uid.is_empty() && incoming.uid != current.uid {
            return Err(Status::conflict(format!(
                "this is another {} \"{}\" than the one that is there now",
                gvr.resource, incoming.name
            )));
        }
        keep_creation(&existing, &mut object);

        let rv = self.rv + 1;
        let mut new_meta = current.clone();
        new_meta.resource_version = rv.to_string();
        // Carry forward the new mutable metadata the client may have changed
        // (labels/annotations/finalizers), but keep server-owned identity.
        new_meta.finalizers.clone_from(&incoming.finalizers);
        // Generation bumps only on spec change.
        if meta::spec_changed(&existing, &object) {
            new_meta.generation = current.generation + 1;
        }
        meta::write_meta(&mut object, &new_meta);
        self.check_room(gvr, &key, &object)?;
        self.store(gvr, key, object.clone(), WatchEventKind::Modified, rv);
        Ok(object)
    }

    /// UPDATE the `/status` subresource. Per the Kubernetes API conventions, a
    /// write to the status subresource persists **only** `.status`: `.spec`
    /// (and every other field except a freshly-bumped `resourceVersion`) is
    /// taken from the stored object, so a client cannot mutate spec — or any
    /// field outside status — through this path. Because spec never changes
    /// here, `.metadata.generation` is **never** bumped. Optimistic concurrency
    /// applies: a stale `resourceVersion` yields `Conflict` (409). When the
    /// submission omits `.status`, the stored status is cleared.
    ///
    /// # Errors
    /// `NotFound`, `Conflict`, `Invalid`, or that there is no room as in
    /// [`Self::create`].
    pub fn update_status(&mut self, gvr: &GroupVersionResource, object: Value) -> Result<Value> {
        Self::check_known(gvr)?;
        let incoming = meta::read_meta(&object);
        if incoming.name.is_empty() {
            return Err(Status::invalid("metadata.name is required"));
        }
        let key = store_key(&incoming.namespace, &incoming.name);
        let mut stored = self
            .stored(gvr, &key)
            .map(|stored| stored.object.clone())
            .ok_or_else(|| {
                Status::not_found(format!("{} \"{}\" not found", gvr.resource, incoming.name))
            })?;
        let current = meta::read_meta(&stored);

        // Optimistic concurrency: the client must supply the current rv.
        if incoming.resource_version != current.resource_version {
            return Err(Status::conflict(format!(
                "Operation cannot be fulfilled on {} \"{}\": the object has been modified; please apply your changes to the latest version and try again",
                gvr.resource, incoming.name
            )));
        }

        // Persist only `.status`: take it out of the submission and graft it
        // onto the stored object (clearing the stored status if absent). The
        // submission is consumed here — nothing outside `.status` survives.
        let new_status = match object {
            Value::Object(mut m) => m.remove("status"),
            _ => None,
        };
        match new_status {
            Some(status) => stored.insert("status", status),
            None => {
                if let Some(m) = stored.as_object_mut() {
                    m.remove("status");
                }
            }
        }

        // Bump resourceVersion; generation is left untouched (spec unchanged).
        let rv = self.rv + 1;
        let mut new_meta = current;
        new_meta.resource_version = rv.to_string();
        meta::write_meta(&mut stored, &new_meta);
        self.check_room(gvr, &key, &stored)?;
        self.store(gvr, key, stored.clone(), WatchEventKind::Modified, rv);
        Ok(stored)
    }

    /// PATCH: apply a merge or JSON patch to the stored object, then run it
    /// through the same concurrency + generation path as update (the patched
    /// object inherits the stored resourceVersion, so it never self-conflicts).
    ///
    /// # Errors
    /// `NotFound`, `Invalid`, or that there is no room as in [`Self::create`].
    pub fn patch_merge(
        &mut self,
        gvr: &GroupVersionResource,
        namespace: &str,
        name: &str,
        patch_doc: &Value,
    ) -> Result<Value> {
        let existing = self.get(gvr, namespace, name)?;
        let patched = patch::apply_merge_patch(&existing, patch_doc);
        let patched = self.patched(&existing, patched);
        self.check_room(gvr, &store_key(namespace, name), &patched)?;
        Ok(self.store_patched(gvr, namespace, name, patched))
    }

    /// PATCH as somebody outside asks for it: `change` makes the new object of the
    /// one that is there, and `check` says whether it can become that. It has to
    /// be the same object still, and if the new one names a version, the one that
    /// is there has to have it.
    ///
    /// # Errors
    /// `NotFound`, what `change` and `check` say, `BadRequest` for another name or
    /// namespace, `Conflict` for another version, `Invalid` for another uid or a
    /// time of deletion, or that there is no room as in [`Self::create`].
    pub fn patch_checked(
        &mut self,
        gvr: &GroupVersionResource,
        namespace: &str,
        name: &str,
        change: impl FnOnce(&Value) -> Result<Value>,
        check: impl FnOnce(&Value, &Value) -> Result<()>,
    ) -> Result<Value> {
        let existing = self.get(gvr, namespace, name)?;
        let mut patched = change(&existing)?;
        let (is, becomes) = (meta::read_meta(&existing), meta::read_meta(&patched));
        if (&becomes.name, &becomes.namespace) != (&is.name, &is.namespace) {
            return Err(Status::bad_request(
                "an object keeps its metadata, its name and its namespace",
            ));
        }
        let is_other = |now: &str, then: &str| !then.is_empty() && then != now;
        if is_other(&is.resource_version, &becomes.resource_version) {
            return Err(Status::conflict(format!(
                "Operation cannot be fulfilled on {} \"{name}\": the object has been modified; please apply your changes to the latest version and try again",
                gvr.resource
            )));
        }
        let ends = becomes.deletion_timestamp.is_some();
        if is_other(&is.uid, &becomes.uid)
            || (ends && becomes.deletion_timestamp != is.deletion_timestamp)
        {
            return Err(Status::invalid(
                "an object keeps its `uid` and its `deletionTimestamp`",
            ));
        }
        check(&existing, &patched)?;
        let kept = ObjectMeta {
            deletion_timestamp: is.deletion_timestamp,
            ..becomes
        };
        meta::write_meta(&mut patched, &kept);
        keep_creation(&existing, &mut patched);
        let patched = self.patched(&existing, patched);
        self.check_room(gvr, &store_key(namespace, name), &patched)?;
        Ok(self.store_patched(gvr, namespace, name, patched))
    }

    /// PATCH with an RFC 6902 JSON Patch op list.
    ///
    /// # Errors
    /// `NotFound`, `Invalid`, or that there is no room as in [`Self::create`].
    pub fn patch_json(
        &mut self,
        gvr: &GroupVersionResource,
        namespace: &str,
        name: &str,
        ops: &[PatchOp],
    ) -> Result<Value> {
        let existing = self.get(gvr, namespace, name)?;
        let patched = patch::apply_json_patch(&existing, ops)?;
        let patched = self.patched(&existing, patched);
        self.check_room(gvr, &store_key(namespace, name), &patched)?;
        Ok(self.store_patched(gvr, namespace, name, patched))
    }

    /// [`Self::patch_merge`] for what the home itself has to say about an object:
    /// where it runs, and how it is. There is always room for that, or the home
    /// would do the same again and again. It is a few times what the object
    /// itself takes at most, and counts like everything else, so nobody finds
    /// room for a new object before there is some again.
    ///
    /// # Errors
    /// `NotFound`.
    pub fn patch_by_home(
        &mut self,
        gvr: &GroupVersionResource,
        namespace: &str,
        name: &str,
        patch_doc: &Value,
    ) -> Result<Value> {
        let existing = self.get(gvr, namespace, name)?;
        let patched = patch::apply_merge_patch(&existing, patch_doc);
        let patched = self.patched(&existing, patched);
        Ok(self.store_patched(gvr, namespace, name, patched))
    }

    /// `patched` as it takes the place of `existing`: with the stored uid, the
    /// next resourceVersion, and another generation if the spec changed.
    fn patched(&self, existing: &Value, mut patched: Value) -> Value {
        let current = meta::read_meta(existing);
        let mut new_meta = meta::read_meta(&patched);
        new_meta.uid.clone_from(&current.uid);
        new_meta.resource_version = (self.rv + 1).to_string();
        new_meta.generation = if meta::spec_changed(existing, &patched) {
            current.generation + 1
        } else {
            current.generation
        };
        meta::write_meta(&mut patched, &new_meta);
        patched
    }

    /// Store what [`Self::patched`] has made, and record a Modified event.
    fn store_patched(
        &mut self,
        gvr: &GroupVersionResource,
        namespace: &str,
        name: &str,
        patched: Value,
    ) -> Value {
        let (key, rv) = (store_key(namespace, name), self.rv + 1);
        self.store(gvr, key, patched.clone(), WatchEventKind::Modified, rv);
        patched
    }

    /// DELETE: finalizer-aware. If finalizers remain, the object is *not*
    /// removed; instead `deletionTimestamp` is set (if not already) and the
    /// object is returned still present. Once finalizers are cleared, a delete
    /// actually removes it and emits a Deleted event.
    ///
    /// Returns `(object, removed)` where `removed` is true iff the object was
    /// actually deleted from the store.
    ///
    /// # Errors
    /// `NotFound`.
    pub fn delete(
        &mut self,
        gvr: &GroupVersionResource,
        namespace: &str,
        name: &str,
    ) -> Result<(Value, bool)> {
        let when = format!("delete-requested@rv-{}", self.rv + 1);
        self.delete_at(gvr, namespace, name, when)
    }

    /// [`Self::delete`] at the time `when`, which an object says that waits for
    /// its finalizers. The registry has no clock.
    ///
    /// # Errors
    /// `NotFound`.
    pub fn delete_at(
        &mut self,
        gvr: &GroupVersionResource,
        namespace: &str,
        name: &str,
        when: String,
    ) -> Result<(Value, bool)> {
        let existing = self.get(gvr, namespace, name)?;
        let meta_now = meta::read_meta(&existing);
        let key = store_key(namespace, name);

        if meta_now.has_finalizers() {
            // Foreground/graceful deletion: mark deletionTimestamp, keep object.
            let mut object = existing;
            let mut m = meta_now;
            if m.deletion_timestamp.is_none() {
                let rv = self.rv + 1;
                m.deletion_timestamp = Some(when);
                m.resource_version = rv.to_string();
                meta::write_meta(&mut object, &m);
                // It says that it is going, for which there is always room.
                self.store(gvr, key, object.clone(), WatchEventKind::Modified, rv);
            }
            return Ok((object, false));
        }

        // No finalizers: actually remove.
        let rv = self.rv + 1;
        let store = self.stores.get_mut(gvr);
        if let Some(gone) = store.and_then(|store| store.remove(&key)) {
            self.weight -= gone.weight;
            if let Some(versions) = self.by_version.get_mut(gvr) {
                versions.remove(&gone.version);
            }
        }
        self.record(gvr, WatchEventKind::Deleted, existing.clone(), rv);
        Ok((existing, true))
    }

    /// LIST with selectors + pagination. Items are deterministically ordered by
    /// `(namespace, name)`.
    ///
    /// # Errors
    /// `NotFound` for unknown resource, `BadRequest` for a bad continue token.
    pub fn list(&self, gvr: &GroupVersionResource, opts: &ListOptions) -> Result<ListResult> {
        Self::check_known(gvr)?;
        let mut matched: Vec<Value> = self
            .stores
            .get(gvr)
            .map(|s| {
                s.values()
                    .map(|stored| &stored.object)
                    .filter(|o| {
                        let m = meta::read_meta(o);
                        opts.namespace.as_ref().is_none_or(|ns| &m.namespace == ns)
                            && opts.label_selector.matches(&m.labels)
                            && opts.field_selector.matches(o)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();

        matched.sort_by(|a, b| {
            let ma = meta::read_meta(a);
            let mb = meta::read_meta(b);
            (ma.namespace, ma.name).cmp(&(mb.namespace, mb.name))
        });

        // Pagination: the continue token is the index to resume from.
        let start = match &opts.continue_token {
            Some(t) => t
                .parse::<usize>()
                .map_err(|_| Status::bad_request("invalid continue token"))?,
            None => 0,
        };
        if start > matched.len() {
            return Err(Status::bad_request("continue token out of range"));
        }
        let slice = &matched[start..];
        let (items, continue_token) = if opts.limit > 0 && slice.len() > opts.limit {
            let next = start + opts.limit;
            (slice[..opts.limit].to_vec(), Some(next.to_string()))
        } else {
            (slice.to_vec(), None)
        };

        Ok(ListResult {
            items,
            continue_token,
            resource_version: self.rv,
        })
    }

    /// All objects of a kind, by namespace and name, without a copy of them. None
    /// for an unknown resource.
    pub fn objects<'a>(
        &'a self,
        gvr: &GroupVersionResource,
    ) -> impl Iterator<Item = &'a Value> + use<'a> {
        let there = self.stores.get(gvr).into_iter().flat_map(BTreeMap::values);
        there.map(|stored| &stored.object)
    }

    /// [`Self::objects`] after the one called `after` in its namespace, as far as
    /// there is one, in the order of the keys as in Kubernetes.
    pub fn objects_after<'a>(
        &'a self,
        gvr: &GroupVersionResource,
        after: Option<(&str, &str)>,
    ) -> impl Iterator<Item = &'a Value> + use<'a> {
        let after = after.map_or(Bound::Unbounded, |(namespace, name)| {
            Bound::Excluded(store_key(namespace, name))
        });
        let there = self.stores.get(gvr).into_iter();
        let there = there.flat_map(move |store| store.range((after.clone(), Bound::Unbounded)));
        there.map(|(_, stored)| &stored.object)
    }

    /// One object without a copy of it.
    #[must_use]
    pub fn object(
        &self,
        gvr: &GroupVersionResource,
        namespace: &str,
        name: &str,
    ) -> Option<&Value> {
        let stored = self.stored(gvr, &store_key(namespace, name))?;
        Some(&stored.object)
    }

    /// WATCH replay: every event for `gvr` strictly newer than
    /// `after_resource_version`, in order.
    ///
    /// After 0 that is everything there has been. If the history does not go
    /// back to that any more it is what there is now, each object as `Added`.
    ///
    /// # Errors
    /// `NotFound` for unknown resource, and `Expired` if the history does not
    /// know the version, as in [`Self::watch_from`].
    pub fn watch_since(
        &self,
        gvr: &GroupVersionResource,
        after_resource_version: u64,
    ) -> Result<Vec<WatchEvent>> {
        Self::check_known(gvr)?;
        let history = self.history.get(gvr);
        let is_known = self.check_version(gvr, after_resource_version);
        if after_resource_version > 0 {
            is_known?;
        } else if is_known.is_err() {
            let there = self.stores.get(gvr).into_iter().flat_map(BTreeMap::values);
            let mut there: Vec<_> = there
                .map(|stored| WatchEvent {
                    kind: WatchEventKind::Added,
                    object: stored.object.clone(),
                    resource_version: stored.version,
                })
                .collect();
            there.sort_by_key(|event| event.resource_version);
            return Ok(there);
        }
        let events = history.map(|history| history.after(after_resource_version));
        Ok(events.into_iter().flatten().cloned().collect())
    }

    /// Whether everything that has happened after `version` is known.
    fn check_version(&self, gvr: &GroupVersionResource, version: u64) -> Result<()> {
        let forgotten = self.history.get(gvr).map_or(0, |history| history.forgotten);
        // One that is older than the registry, or newer than anything in it, is
        // from another one.
        if (forgotten.max(self.begin)..=self.rv).contains(&version) {
            return Ok(());
        }
        Err(Status::new(
            StatusReason::Expired,
            format!(
                "too much has happened since version {version}: list the {} again",
                gvr.resource
            ),
        ))
    }

    /// Where a watch begins that has seen everything up to `version`. After 0
    /// it begins with the objects that are there, in the order in which they
    /// have changed last, and goes on with what happens (Kubernetes API
    /// Concepts, "Semantics for watch").
    ///
    /// # Errors
    /// `NotFound` for unknown resource, and `Expired` if the history does not go
    /// back to `version`, or the home has started since then.
    pub fn watch_from(&self, gvr: &GroupVersionResource, version: u64) -> Result<WatchPosition> {
        Self::check_known(gvr)?;
        let objects_until = (version == 0).then_some(self.rv);
        if objects_until.is_none() {
            self.check_version(gvr, version)?;
        }
        Ok(WatchPosition {
            after: version,
            objects_until,
        })
    }

    /// What a watch at `position` tells next, if there is something: what has
    /// happened, and the object. The position is behind it then. Objects that
    /// the watch is not `about` are left out.
    ///
    /// # Errors
    /// `Expired` if more has happened than the history holds since somebody
    /// looked last.
    pub fn watch_next(
        &self,
        gvr: &GroupVersionResource,
        position: &mut WatchPosition,
        about: impl Fn(&Value) -> bool,
    ) -> Result<Option<(WatchEventKind, &Value)>> {
        self.watch_next_matching(gvr, position, about, None)
    }

    /// [`Self::watch_next`] for a watch of those objects that it is `about` and
    /// that a selector `matches`, which changes with them. One that begins to
    /// match is `Added` for the watch, and one that does not match any more is
    /// `Deleted`. So is one of which the history does not know any more whether
    /// it did.
    ///
    /// # Errors
    /// As [`Self::watch_next`].
    pub fn watch_next_matching(
        &self,
        gvr: &GroupVersionResource,
        position: &mut WatchPosition,
        about: impl Fn(&Value) -> bool,
        matches: Option<&dyn Fn(&Value) -> bool>,
    ) -> Result<Option<(WatchEventKind, &Value)>> {
        if let Some(until) = position.objects_until {
            let versions = self.by_version.get(gvr).into_iter();
            let next = versions
                .flat_map(|versions| versions.range(position.after..=until))
                .filter(|(version, _)| **version > position.after)
                .filter_map(|(_, key)| self.stored(gvr, key))
                .filter(|stored| about(&stored.object))
                .find(|stored| matches.is_none_or(|matches| matches(&stored.object)));
            if let Some(next) = next {
                position.after = next.version;
                return Ok(Some((WatchEventKind::Added, &next.object)));
            }
            *position = WatchPosition {
                after: until,
                objects_until: None,
            };
        }
        self.check_version(gvr, position.after)?;
        let events = self.history.get(gvr).map(|it| it.after(position.after));
        let mut events = events.into_iter().flatten();
        let next = events.find_map(|event| {
            if !about(&event.object) {
                return None;
            }
            let kind = matches.map_or(Some(event.kind), |it| self.told_as(gvr, event, it));
            kind.map(|kind| (kind, event))
        });
        position.after = next.map_or(self.rv, |(_, event)| event.resource_version);
        Ok(next.map(|(kind, event)| (kind, &event.object)))
    }

    /// What `event` is for a watch of the objects that a selector `matches`,
    /// `None` if it is nothing.
    fn told_as(
        &self,
        gvr: &GroupVersionResource,
        event: &WatchEvent,
        matches: &dyn Fn(&Value) -> bool,
    ) -> Option<WatchEventKind> {
        let does = matches(&event.object);
        if event.kind != WatchEventKind::Modified {
            return does.then_some(event.kind);
        }
        let own = event.object.pointer("metadata.uid");
        let before = || {
            let history = self.history.get(gvr)?.events.iter().rev();
            let mut before = history.skip_while(|it| it.resource_version >= event.resource_version);
            before
                .find(|it| it.object.pointer("metadata.uid") == own)
                .map(|it| matches(&it.object))
        };
        match (does, before()) {
            (true, Some(false)) => Some(WatchEventKind::Added),
            (true, _) => Some(WatchEventKind::Modified),
            (false, Some(false)) => None,
            (false, _) => Some(WatchEventKind::Deleted),
        }
    }

    /// Convenience: read metadata of a stored object (None if absent).
    #[must_use]
    pub fn meta_of(
        &self,
        gvr: &GroupVersionResource,
        namespace: &str,
        name: &str,
    ) -> Option<ObjectMeta> {
        self.stored(gvr, &store_key(namespace, name))
            .map(|stored| meta::read_meta(&stored.object))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::obj;

    type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

    fn pods() -> GroupVersionResource {
        GroupVersionResource::new("", "v1", "pods")
    }

    fn pod(ns: &str, name: &str) -> Value {
        obj([(
            "metadata",
            obj([("name", Value::from(name)), ("namespace", Value::from(ns))]),
        )])
    }

    #[test]
    fn create_assigns_rv_uid_generation() -> TestResult {
        let mut r = Registry::new();
        let created = r.create(&pods(), pod("default", "nginx"))?;
        let m = meta::read_meta(&created);
        assert_eq!(m.resource_version, "1");
        assert_eq!(m.generation, 1);
        assert!(m.uid.starts_with("uid-"));
        Ok(())
    }

    #[test]
    fn create_duplicate_is_already_exists() -> TestResult {
        let mut r = Registry::new();
        r.create(&pods(), pod("default", "nginx"))?;
        let Err(err) = r.create(&pods(), pod("default", "nginx")) else {
            return Err("a second create of the same name succeeded".into());
        };
        assert_eq!(err.reason, StatusReason::AlreadyExists);
        assert_eq!(err.code, 409);
        Ok(())
    }

    #[test]
    fn get_missing_is_not_found() -> TestResult {
        let r = Registry::new();
        let Err(err) = r.get(&pods(), "default", "ghost") else {
            return Err("a missing object was found".into());
        };
        assert_eq!(err.reason, StatusReason::NotFound);
        assert_eq!(err.code, 404);
        Ok(())
    }

    #[test]
    fn unknown_resource_is_not_found() {
        let r = Registry::new();
        let gvr = GroupVersionResource::new("x.io", "v1", "widgets");
        assert_eq!(
            r.get(&gvr, "default", "a").map_err(|e| e.reason),
            Err(StatusReason::NotFound)
        );
    }

    #[test]
    fn update_with_stale_rv_conflicts() -> TestResult {
        let mut r = Registry::new();
        let created = r.create(&pods(), pod("default", "nginx"))?;
        // Stale: pretend client still holds rv "0".
        let mut stale = created;
        meta::write_meta(
            &mut stale,
            &ObjectMeta {
                name: "nginx".into(),
                namespace: "default".into(),
                resource_version: "999".into(),
                ..ObjectMeta::default()
            },
        );
        let Err(err) = r.update(&pods(), stale) else {
            return Err("an update with a stale resourceVersion succeeded".into());
        };
        assert_eq!(err.reason, StatusReason::Conflict);
        assert_eq!(err.code, 409);
        Ok(())
    }

    #[test]
    fn update_with_current_rv_succeeds_and_bumps_rv() -> TestResult {
        let mut r = Registry::new();
        let created = r.create(&pods(), pod("default", "nginx"))?;
        let updated = r.update(&pods(), created)?;
        let m = meta::read_meta(&updated);
        assert_eq!(m.resource_version, "2");
        Ok(())
    }

    #[test]
    fn generation_bumps_only_on_spec_change() -> TestResult {
        let mut r = Registry::new();
        let mut o = pod("default", "d");
        o.insert("spec", obj([("replicas", Value::from(1_i64))]));
        let created = r.create(&pods(), o)?;
        assert_eq!(meta::read_meta(&created).generation, 1);

        // status-only change: no generation bump.
        let mut same_spec = created;
        same_spec.insert("status", obj([("ready", Value::from(true))]));
        let u1 = r.update(&pods(), same_spec)?;
        assert_eq!(meta::read_meta(&u1).generation, 1);

        // spec change: generation bumps.
        let mut new_spec = u1;
        new_spec.insert("spec", obj([("replicas", Value::from(3_i64))]));
        let u2 = r.update(&pods(), new_spec)?;
        assert_eq!(meta::read_meta(&u2).generation, 2);
        Ok(())
    }

    #[test]
    fn delete_with_finalizers_sets_deletion_timestamp_and_keeps_object() -> TestResult {
        let mut r = Registry::new();
        let mut o = pod("default", "p");
        o.insert(
            "metadata",
            obj([
                ("name", Value::from("p")),
                ("namespace", Value::from("default")),
                (
                    "finalizers",
                    Value::Array(vec![Value::from("foregroundDeletion")]),
                ),
            ]),
        );
        r.create(&pods(), o)?;
        let (obj_after, removed) = r.delete(&pods(), "default", "p")?;
        assert!(
            !removed,
            "object must NOT be removed while finalizers present"
        );
        assert!(meta::read_meta(&obj_after).is_being_deleted());
        // Still gettable.
        assert!(r.get(&pods(), "default", "p").is_ok());
        Ok(())
    }

    #[test]
    fn delete_after_finalizers_cleared_removes_object() -> TestResult {
        let mut r = Registry::new();
        let mut o = pod("default", "p");
        o.insert(
            "metadata",
            obj([
                ("name", Value::from("p")),
                ("namespace", Value::from("default")),
                (
                    "finalizers",
                    Value::Array(vec![Value::from("foregroundDeletion")]),
                ),
            ]),
        );
        let created = r.create(&pods(), o)?;
        r.delete(&pods(), "default", "p")?;

        // Controller clears finalizers via update.
        let mut cleared = r.get(&pods(), "default", "p")?;
        let mut m = meta::read_meta(&cleared);
        m.finalizers.clear();
        m.resource_version = meta::read_meta(&r.get(&pods(), "default", "p")?).resource_version;
        let _ = created;
        meta::write_meta(&mut cleared, &m);
        r.update(&pods(), cleared)?;

        let (_, removed) = r.delete(&pods(), "default", "p")?;
        assert!(removed);
        assert!(r.get(&pods(), "default", "p").is_err());
        Ok(())
    }

    #[test]
    fn delete_without_finalizers_removes_immediately() -> TestResult {
        let mut r = Registry::new();
        r.create(&pods(), pod("default", "p"))?;
        let (_, removed) = r.delete(&pods(), "default", "p")?;
        assert!(removed);
        assert!(r.get(&pods(), "default", "p").is_err());
        Ok(())
    }

    #[test]
    fn patch_merge_updates_field() -> TestResult {
        let mut r = Registry::new();
        let mut o = pod("default", "p");
        o.insert("spec", obj([("replicas", Value::from(1_i64))]));
        r.create(&pods(), o)?;
        let patch = obj([("spec", obj([("replicas", Value::from(5_i64))]))]);
        let out = r.patch_merge(&pods(), "default", "p", &patch)?;
        assert_eq!(out.pointer("spec.replicas"), Some(&Value::from(5_i64)));
        assert_eq!(meta::read_meta(&out).generation, 2);
        Ok(())
    }

    #[test]
    fn list_filters_by_label_selector() -> TestResult {
        let mut r = Registry::new();
        let mut a = pod("default", "a");
        a.insert(
            "metadata",
            obj([
                ("name", Value::from("a")),
                ("namespace", Value::from("default")),
                ("labels", obj([("app", Value::from("web"))])),
            ]),
        );
        r.create(&pods(), a)?;
        r.create(&pods(), pod("default", "b"))?;

        let opts = ListOptions {
            label_selector: LabelSelector::parse("app=web")?,
            ..ListOptions::default()
        };
        let res = r.list(&pods(), &opts)?;
        assert_eq!(res.items.len(), 1);
        assert_eq!(meta::read_meta(&res.items[0]).name, "a");
        Ok(())
    }

    #[test]
    fn list_filters_by_field_selector_namespace() -> TestResult {
        let mut r = Registry::new();
        r.create(&pods(), pod("ns1", "a"))?;
        r.create(&pods(), pod("ns2", "b"))?;
        let opts = ListOptions {
            field_selector: FieldSelector::parse("metadata.namespace=ns1")?,
            ..ListOptions::default()
        };
        let res = r.list(&pods(), &opts)?;
        assert_eq!(res.items.len(), 1);
        Ok(())
    }

    #[test]
    fn list_pagination_with_limit_and_continue() -> TestResult {
        let mut r = Registry::new();
        for n in ["a", "b", "c", "d", "e"] {
            r.create(&pods(), pod("default", n))?;
        }
        let mut opts = ListOptions {
            limit: 2,
            ..ListOptions::default()
        };
        let page1 = r.list(&pods(), &opts)?;
        assert_eq!(page1.items.len(), 2);
        assert_eq!(meta::read_meta(&page1.items[0]).name, "a");
        let token = page1
            .continue_token
            .ok_or("the first page has no continue token")?;

        opts.continue_token = Some(token);
        let page2 = r.list(&pods(), &opts)?;
        assert_eq!(page2.items.len(), 2);
        assert_eq!(meta::read_meta(&page2.items[0]).name, "c");

        opts.continue_token = page2.continue_token;
        let page3 = r.list(&pods(), &opts)?;
        assert_eq!(page3.items.len(), 1);
        assert!(page3.continue_token.is_none());
        Ok(())
    }

    #[test]
    fn list_namespace_scoping() -> TestResult {
        let mut r = Registry::new();
        r.create(&pods(), pod("ns1", "a"))?;
        r.create(&pods(), pod("ns2", "b"))?;
        let opts = ListOptions {
            namespace: Some("ns1".into()),
            ..ListOptions::default()
        };
        let res = r.list(&pods(), &opts)?;
        assert_eq!(res.items.len(), 1);
        assert_eq!(meta::read_meta(&res.items[0]).namespace, "ns1");
        Ok(())
    }

    #[test]
    fn watch_replays_events_after_rv() -> TestResult {
        let mut r = Registry::new();
        r.create(&pods(), pod("default", "a"))?; // rv 1
        r.create(&pods(), pod("default", "b"))?; // rv 2
        let events = r.watch_since(&pods(), 1)?;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, WatchEventKind::Added);
        assert_eq!(events[0].resource_version, 2);
        Ok(())
    }

    #[test]
    fn watch_includes_modify_and_delete() -> TestResult {
        let mut r = Registry::new();
        let created = r.create(&pods(), pod("default", "a"))?; // rv1
        r.update(&pods(), created)?; // rv2
        r.delete(&pods(), "default", "a")?; // rv3
        let events = r.watch_since(&pods(), 0)?;
        let kinds: Vec<_> = events.iter().map(|e| e.kind).collect();
        assert_eq!(
            kinds,
            vec![
                WatchEventKind::Added,
                WatchEventKind::Modified,
                WatchEventKind::Deleted
            ]
        );
        Ok(())
    }

    #[test]
    fn create_rejects_missing_name() -> TestResult {
        let mut r = Registry::new();
        let Err(err) = r.create(&pods(), obj([("metadata", Value::object())])) else {
            return Err("a create without a name succeeded".into());
        };
        assert_eq!(err.reason, StatusReason::Invalid);
        Ok(())
    }

    // --- /status subresource semantics (Kubernetes API conventions) ---------

    #[test]
    fn update_status_persists_only_status_and_ignores_spec() -> TestResult {
        let mut r = Registry::new();
        let mut o = pod("default", "web");
        o.insert("spec", obj([("replicas", Value::from(1_i64))]));
        let created = r.create(&pods(), o)?; // rv1, gen1

        // A status write that ALSO tries to change spec: spec must be ignored.
        let mut submit = created;
        submit.insert("spec", obj([("replicas", Value::from(99_i64))]));
        submit.insert("status", obj([("readyReplicas", Value::from(1_i64))]));

        let out = r.update_status(&pods(), submit)?;
        // Spec is preserved from the stored object, not the client's submission.
        assert_eq!(out.pointer("spec.replicas"), Some(&Value::from(1_i64)));
        // Status is taken from the submission.
        assert_eq!(
            out.pointer("status.readyReplicas"),
            Some(&Value::from(1_i64))
        );
        Ok(())
    }

    #[test]
    fn update_status_bumps_rv_but_never_generation() -> TestResult {
        let mut r = Registry::new();
        let mut o = pod("default", "web");
        o.insert("spec", obj([("replicas", Value::from(2_i64))]));
        let created = r.create(&pods(), o)?; // rv1 gen1
        assert_eq!(meta::read_meta(&created).generation, 1);

        let mut submit = created;
        submit.insert("status", obj([("ready", Value::from(true))]));
        let out = r.update_status(&pods(), submit)?;
        let m = meta::read_meta(&out);
        assert_eq!(m.resource_version, "2"); // rv bumped
        assert_eq!(m.generation, 1); // generation NOT bumped by a status write
        Ok(())
    }

    #[test]
    fn update_status_with_stale_rv_conflicts() -> TestResult {
        let mut r = Registry::new();
        let created = r.create(&pods(), pod("default", "web"))?;
        let mut stale = created;
        meta::write_meta(
            &mut stale,
            &ObjectMeta {
                name: "web".into(),
                namespace: "default".into(),
                resource_version: "999".into(),
                ..ObjectMeta::default()
            },
        );
        stale.insert("status", obj([("ready", Value::from(true))]));
        let Err(err) = r.update_status(&pods(), stale) else {
            return Err("a status update with a stale resourceVersion succeeded".into());
        };
        assert_eq!(err.reason, StatusReason::Conflict);
        assert_eq!(err.code, 409);
        Ok(())
    }

    #[test]
    fn update_status_on_missing_object_is_not_found() -> TestResult {
        let mut r = Registry::new();
        let mut o = pod("default", "ghost");
        o.insert("status", obj([("ready", Value::from(true))]));
        let Err(err) = r.update_status(&pods(), o) else {
            return Err("a status update of a missing object succeeded".into());
        };
        assert_eq!(err.reason, StatusReason::NotFound);
        assert_eq!(err.code, 404);
        Ok(())
    }

    #[test]
    fn update_status_emits_modified_watch_event() -> TestResult {
        let mut r = Registry::new();
        let created = r.create(&pods(), pod("default", "web"))?; // rv1 Added
        let mut submit = created;
        submit.insert("status", obj([("ready", Value::from(true))]));
        r.update_status(&pods(), submit)?; // rv2 Modified
        let events = r.watch_since(&pods(), 1)?;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, WatchEventKind::Modified);
        assert_eq!(events[0].resource_version, 2);
        Ok(())
    }

    // --- pinned duplicate detection, list scoping and patch bookkeeping -----

    /// `namespace/name` of every item, in list order.
    fn keys(items: &[Value]) -> Vec<String> {
        items
            .iter()
            .map(|o| {
                let m = meta::read_meta(o);
                format!("{}/{}", m.namespace, m.name)
            })
            .collect()
    }

    #[test]
    fn a_duplicate_is_the_same_name_in_the_same_namespace_and_resource() -> TestResult {
        let mut r = Registry::new();
        let services = GroupVersionResource::new("", "v1", "services");
        r.create(&pods(), pod("default", "nginx"))?;
        // Same name elsewhere is not a duplicate.
        r.create(&pods(), pod("other", "nginx"))?;
        r.create(&services, pod("default", "nginx"))?;
        assert_eq!(
            r.create(&pods(), pod("default", "nginx")),
            Err(Status::already_exists("pods \"nginx\" already exists"))
        );
        assert_eq!(
            r.create(&services, pod("default", "nginx")),
            Err(Status::already_exists("services \"nginx\" already exists"))
        );
        // A rejected create consumes no resourceVersion.
        assert_eq!(r.resource_version(), 3);
        Ok(())
    }

    #[test]
    fn list_scopes_by_namespace_and_orders_by_namespace_then_name() -> TestResult {
        let mut r = Registry::new();
        for (ns, name) in [("b", "z"), ("a", "y"), ("a", "x"), ("b", "w")] {
            r.create(&pods(), pod(ns, name))?;
        }
        let everywhere = r.list(&pods(), &ListOptions::default())?;
        assert_eq!(keys(&everywhere.items), ["a/x", "a/y", "b/w", "b/z"]);
        assert_eq!(everywhere.resource_version, 4);
        assert_eq!(everywhere.continue_token, None);

        let scoped = |namespace: &str| ListOptions {
            namespace: Some(namespace.to_string()),
            ..ListOptions::default()
        };
        assert_eq!(keys(&r.list(&pods(), &scoped("a"))?.items), ["a/x", "a/y"]);
        assert_eq!(keys(&r.list(&pods(), &scoped("b"))?.items), ["b/w", "b/z"]);
        assert_eq!(
            keys(&r.list(&pods(), &scoped("missing"))?.items),
            Vec::<String>::new()
        );
        // A resource nothing was ever stored for lists as empty.
        let services = GroupVersionResource::new("", "v1", "services");
        assert_eq!(r.list(&services, &scoped("a"))?.items, Vec::<Value>::new());
        Ok(())
    }

    #[test]
    fn patch_keeps_the_uid_and_bumps_generation_only_on_a_spec_change() -> TestResult {
        let mut r = Registry::new();
        let mut o = pod("default", "p");
        o.insert("spec", obj([("replicas", Value::from(1_i64))]));
        r.create(&pods(), o)?; // rv 1, generation 1

        // A metadata-only merge patch: the forged uid is discarded.
        let forged = obj([(
            "metadata",
            obj([
                ("uid", Value::from("forged")),
                ("labels", obj([("a", Value::from("b"))])),
            ]),
        )]);
        let merged = r.patch_merge(&pods(), "default", "p", &forged)?;
        assert_eq!(
            merged.to_json_string(),
            r#"{"metadata":{"generation":1,"labels":{"a":"b"},"name":"p","namespace":"default","resourceVersion":"2","uid":"uid-00000001"},"spec":{"replicas":1}}"#
        );

        // A JSON patch that changes the spec bumps the generation.
        let ops = [PatchOp::Replace {
            path: "/spec/replicas".into(),
            value: Value::from(5_i64),
        }];
        let patched = r.patch_json(&pods(), "default", "p", &ops)?;
        assert_eq!(
            patched.to_json_string(),
            r#"{"metadata":{"generation":2,"labels":{"a":"b"},"name":"p","namespace":"default","resourceVersion":"3","uid":"uid-00000001"},"spec":{"replicas":5}}"#
        );

        // Both patches are stored and replayed as Modified events.
        assert_eq!(r.get(&pods(), "default", "p")?, patched);
        assert_eq!(
            r.watch_since(&pods(), 1)?,
            vec![
                WatchEvent {
                    kind: WatchEventKind::Modified,
                    object: merged,
                    resource_version: 2,
                },
                WatchEvent {
                    kind: WatchEventKind::Modified,
                    object: patched,
                    resource_version: 3,
                },
            ]
        );
        Ok(())
    }

    #[test]
    fn patch_of_a_missing_object_or_a_failing_json_patch_changes_nothing() -> TestResult {
        let mut r = Registry::new();
        r.create(&pods(), pod("default", "p"))?;
        assert_eq!(
            r.patch_merge(&pods(), "default", "ghost", &Value::object()),
            Err(Status::not_found("pods \"ghost\" not found"))
        );
        let ops = [PatchOp::Remove {
            path: "/spec".into(),
        }];
        assert_eq!(
            r.patch_json(&pods(), "default", "p", &ops),
            Err(Status::invalid("remove target \"/spec\" does not exist"))
        );
        assert_eq!(r.resource_version(), 1);
        assert_eq!(r.watch_since(&pods(), 1)?, Vec::<WatchEvent>::new());
        Ok(())
    }

    #[test]
    fn a_patch_that_renames_the_object_keeps_its_original_store_key() -> TestResult {
        let mut r = Registry::new();
        r.create(&pods(), pod("default", "p"))?;
        let rename = obj([("metadata", obj([("name", Value::from("q"))]))]);
        let out = r.patch_merge(&pods(), "default", "p", &rename)?;
        assert_eq!(meta::read_meta(&out).name, "q");
        // Still addressed by the name it was created under.
        assert_eq!(r.get(&pods(), "default", "p")?, out);
        assert_eq!(
            r.get(&pods(), "default", "q"),
            Err(Status::not_found("pods \"q\" not found"))
        );
        Ok(())
    }

    // --- the end of the history, and of all objects ---------------------------

    /// A pod called `name` with a note of so many letters.
    fn noted(name: &str, letters: usize) -> Value {
        let mut pod = pod("default", name);
        pod.insert("note", Value::from("x".repeat(letters)));
        pod
    }

    /// Room for three events of each kind, and for a good many bytes.
    fn three_events() -> Registry {
        Registry::with_limits(Limits {
            events: 3,
            ..Limits::default()
        })
    }

    /// What a watch from `after` tells until it has nothing more to tell.
    fn told(r: &Registry, after: u64) -> Result<Vec<(WatchEventKind, String)>> {
        let mut position = r.watch_from(&pods(), after)?;
        let mut told = Vec::new();
        while let Some((kind, object)) = r.watch_next(&pods(), &mut position, |_| true)? {
            told.push((kind, meta::read_meta(object).name));
        }
        Ok(told)
    }

    #[test]
    fn the_history_of_a_kind_has_so_many_events_and_not_one_more() -> TestResult {
        let mut r = three_events();
        let services = GroupVersionResource::new("", "v1", "services");
        r.create(&services, pod("default", "s"))?; // rv 1
        for name in ["a", "b", "c", "d", "e"] {
            r.create(&pods(), pod("default", name))?; // rv 2 to 6
        }
        let expired = |after| match r.watch_since(&pods(), after) {
            Err(status) => Some((status.reason, status.code)),
            Ok(_) => None,
        };
        // The events 4, 5 and 6 are there. Whoever has seen 3 misses nothing.
        for after in [1, 2] {
            assert_eq!(
                expired(after),
                Some((StatusReason::Expired, 410)),
                "{after}"
            );
            assert_eq!(told(&r, after).map_err(|s| s.code), Err(410), "{after}");
        }
        for (after, events) in [(3, 3), (4, 2), (6, 0)] {
            assert_eq!(r.watch_since(&pods(), after)?.len(), events, "{after}");
            assert_eq!(told(&r, after)?.len(), events, "{after}");
        }
        // Each kind has a history of its own.
        assert_eq!(r.watch_since(&services, 1)?.len(), 0);
        assert_eq!(r.watch_since(&services, 0)?.len(), 1);
        Ok(())
    }

    #[test]
    fn the_history_of_a_kind_has_so_many_bytes_and_not_one_more() -> TestResult {
        let weight = Registry::new().create(&pods(), noted("a", 1000))?.weight();
        for (history, events) in [(3 * weight, 3), (3 * weight - 1, 2)] {
            let mut r = Registry::with_limits(Limits {
                history,
                ..Limits::default()
            });
            for name in ["a", "b", "c", "d", "e"] {
                r.create(&pods(), noted(name, 1000))?;
            }
            assert_eq!(r.history_weight(&pods()), events * weight);
            assert_eq!(r.watch_since(&pods(), 5 - events as u64)?.len(), events);
            assert!(r.watch_since(&pods(), 4 - events as u64).is_err());
        }
        Ok(())
    }

    /// What is made and deleted again leaves nothing behind but that.
    #[test]
    fn what_was_deleted_does_not_stay() -> TestResult {
        let mut r = Registry::new();
        let limits = Limits::default();
        for number in 0..60 {
            let name = format!("pod-{number}");
            r.create(&pods(), noted(&name, 3_000_000))?;
            r.delete(&pods(), "default", &name)?;
        }
        assert_eq!(r.weight(), 0);
        assert!(r.by_version.values().all(BTreeMap::is_empty));
        let history = r.history_weight(&pods());
        assert!(history <= limits.history, "{history}");
        Ok(())
    }

    /// Whoever does not say from when hears what is there, as in Kubernetes
    /// ("Get State and Start at Any"), however much has happened before.
    #[test]
    fn a_watch_from_the_beginning_tells_what_is_there() -> TestResult {
        use WatchEventKind::{Added, Deleted, Modified};
        let mut r = three_events();
        for name in ["d", "c", "b", "a"] {
            r.create(&pods(), pod("default", name))?;
        }
        r.delete(&pods(), "default", "c")?;
        r.patch_merge(&pods(), "default", "d", &Value::object())?;
        // In the order in which they have changed last.
        let names: Vec<_> = r.watch_since(&pods(), 0)?;
        let names: Vec<_> = names
            .iter()
            .map(|event| (event.kind, meta::read_meta(&event.object).name))
            .collect();
        let there = ["b", "a", "d"].map(|name| (Added, name.to_owned()));
        assert_eq!(names, there);
        assert_eq!(told(&r, 0)?, there);

        // And then what happens, also in between.
        let mut position = r.watch_from(&pods(), 0)?;
        let next = |r: &Registry, position: &mut WatchPosition| {
            let next = r.watch_next(&pods(), position, |_| true)?;
            Ok::<_, Status>(next.map(|(kind, object)| (kind, meta::read_meta(object).name)))
        };
        assert_eq!(next(&r, &mut position)?, Some((Added, "b".into())));
        r.delete(&pods(), "default", "a")?;
        r.patch_merge(&pods(), "default", "d", &Value::object())?;
        assert_eq!(next(&r, &mut position)?, Some((Deleted, "a".into())));
        assert_eq!(next(&r, &mut position)?, Some((Modified, "d".into())));
        assert_eq!(next(&r, &mut position)?, None);
        Ok(())
    }

    #[test]
    fn a_watch_that_was_left_behind_hears_that() -> TestResult {
        let mut r = three_events();
        r.create(&pods(), pod("default", "a"))?;
        let mut left_behind = r.watch_from(&pods(), 1)?;
        let mut goes_along = left_behind;
        let mut is_about_others = left_behind;
        for number in 0..10 {
            r.create(&pods(), pod("default", &format!("pod-{number}")))?;
            let next = r.watch_next(&pods(), &mut goes_along, |_| true)?;
            assert!(next.is_some(), "{number}");
            // What is about something else has been looked at as well.
            let next = r.watch_next(&pods(), &mut is_about_others, |_| false)?;
            assert_eq!(next, None);
        }
        let next = r.watch_next(&pods(), &mut left_behind, |_| true);
        assert_eq!(next.map_err(|s| s.reason), Err(StatusReason::Expired));
        Ok(())
    }

    /// The versions begin anew with every start of the home.
    #[test]
    fn a_version_from_before_the_start_is_not_known() -> TestResult {
        let mut r = Registry::new();
        r.create(&pods(), pod("default", "a"))?;
        assert!(r.watch_from(&pods(), 1).is_ok());
        for known in [
            r.watch_from(&pods(), 2).err(),
            r.watch_since(&pods(), 2).err(),
        ] {
            assert_eq!(known.map(|s| s.code), Some(410));
        }
        Ok(())
    }

    #[test]
    fn all_objects_together_have_so_many_bytes_and_not_one_more() -> TestResult {
        let weight = Registry::new().create(&pods(), noted("a", 1000))?.weight();
        for (objects, fits) in [(3 * weight, true), (3 * weight - 1, false)] {
            let mut r = Registry::with_limits(Limits {
                objects,
                ..Limits::default()
            });
            let services = GroupVersionResource::new("", "v1", "services");
            r.create(&pods(), noted("a", 1000))?;
            r.create(&services, noted("b", 1000))?;
            let version = r.resource_version();
            let third = r.create(&pods(), noted("c", 1000));
            assert_eq!(third.is_ok(), fits);
            if let Err(status) = third {
                assert_eq!(status.reason, StatusReason::InsufficientStorage);
                assert_eq!(status.code, 507);
                assert_eq!(r.resource_version(), version);
                assert!(r.get(&pods(), "default", "c").is_err());
                // There is room again when something is gone.
                r.delete(&services, "default", "b")?;
                r.create(&pods(), noted("c", 1000))?;
            }
            // What does not grow can change, and what grows cannot.
            let longer = obj([("note", Value::from("x".repeat(3 * weight)))]);
            let shorter = obj([("note", Value::from("x"))]);
            let grown = r.patch_merge(&pods(), "default", "a", &longer);
            assert_eq!(grown.map_err(|s| s.code), Err(507));
            let mut grown = r.get(&pods(), "default", "a")?;
            grown.insert("note", Value::from("x".repeat(3 * weight)));
            assert_eq!(
                r.update(&pods(), grown.clone()).map_err(|s| s.code),
                Err(507)
            );
            grown.insert("status", Value::from("x".repeat(3 * weight)));
            let status = r.update_status(&pods(), grown);
            assert_eq!(status.map_err(|s| s.code), Err(507));
            r.patch_merge(&pods(), "default", "a", &shorter)?;
        }
        Ok(())
    }

    #[test]
    fn the_bytes_of_all_objects_are_counted_as_they_come_and_go() -> TestResult {
        let mut r = Registry::new();
        let sum = |r: &Registry| {
            let there = r.list(&pods(), &ListOptions::default())?.items;
            Ok::<usize, Status>(there.iter().map(Value::weight).sum())
        };
        r.create(&pods(), noted("a", 10))?;
        r.create(&pods(), noted("b", 1000))?;
        assert_eq!(r.weight(), sum(&r)?);
        let long = obj([("note", Value::from("x".repeat(5000)))]);
        r.patch_merge(&pods(), "default", "a", &long)?;
        assert_eq!(r.weight(), sum(&r)?);
        let mut b = r.get(&pods(), "default", "b")?;
        b.insert("status", Value::from("fine"));
        b.insert("metadata", {
            let mut meta = b.get("metadata").cloned().ok_or("no metadata")?;
            meta.insert("finalizers", Value::Array(vec![Value::from("wait")]));
            meta
        });
        let b = r.update(&pods(), b)?;
        assert_eq!(r.weight(), sum(&r)?);
        r.update_status(&pods(), b)?;
        assert_eq!(r.weight(), sum(&r)?);
        // It waits for somebody, and is still there.
        r.delete(&pods(), "default", "b")?;
        assert_eq!(r.weight(), sum(&r)?);
        r.delete(&pods(), "default", "a")?;
        assert_eq!(r.weight(), sum(&r)?);
        assert_eq!(r.weight_of(&pods(), "default", "b"), r.weight());
        assert_eq!(r.weight_of(&pods(), "default", "a"), 0);
        assert_eq!(r.weight_of_kind(&pods()), r.weight());
        let services = GroupVersionResource::new("", "v1", "services");
        assert_eq!(r.weight_of_kind(&services), 0);
        Ok(())
    }

    /// An object that is going says so, and can be a little more than there is
    /// room for. Whoever is waited for can still let it go.
    #[test]
    fn an_object_that_is_going_can_change_without_room() -> TestResult {
        let mut waited_for = noted("a", 1000);
        let finalizers = obj([
            ("name", Value::from("a")),
            ("namespace", Value::from("default")),
            ("finalizers", Value::Array(vec![Value::from("wait")])),
        ]);
        waited_for.insert("metadata", finalizers);
        let made = Registry::new().create(&pods(), waited_for.clone())?;
        let mut r = Registry::with_limits(Limits {
            objects: made.weight(),
            ..Limits::default()
        });
        r.create(&pods(), waited_for)?;
        let (mut object, is_gone) = r.delete(&pods(), "default", "a")?;
        assert!(!is_gone && r.weight() > r.limits().objects);
        object.insert("note", Value::from("x".repeat(999)));
        r.update(&pods(), object)?;
        assert!(r.weight() > r.limits().objects);
        Ok(())
    }

    #[test]
    fn one_object_has_so_many_bytes_and_not_one_more() -> TestResult {
        let weight = Registry::new().create(&pods(), noted("a", 1000))?.weight();
        for (object, code) in [(weight, None), (weight - 1, Some(413))] {
            let mut r = Registry::with_limits(Limits {
                object,
                ..Limits::default()
            });
            let made = r.create(&pods(), noted("a", 1000));
            assert_eq!(made.err().map(|s| s.code), code);
            r.create(&pods(), noted("b", 0))?;
            let long = obj([("note", Value::from("x".repeat(weight)))]);
            let grown = r.patch_merge(&pods(), "default", "b", &long);
            assert_eq!(
                grown.map_err(|s| s.reason),
                Err(StatusReason::RequestEntityTooLarge)
            );
        }
        Ok(())
    }

    /// The home says how an object is, also when nobody else finds room.
    #[test]
    fn what_the_home_says_about_an_object_always_finds_room() -> TestResult {
        let weight = Registry::new().create(&pods(), noted("a", 0))?.weight();
        let mut r = Registry::with_limits(Limits {
            objects: weight,
            ..Limits::default()
        });
        r.create(&pods(), noted("a", 0))?;
        let status = obj([("status", obj([("phase", Value::from("Running"))]))]);
        let refused = r.patch_merge(&pods(), "default", "a", &status);
        assert_eq!(refused.map_err(|s| s.code), Err(507));
        let told = r.patch_by_home(&pods(), "default", "a", &status)?;
        assert_eq!(told.pointer("status.phase"), Some(&Value::from("Running")));
        assert_eq!(r.weight(), told.weight());
        // It counts, so there is no more room for others than before.
        let more = r.create(&pods(), noted("b", 0));
        assert_eq!(more.map_err(|s| s.code), Err(507));
        Ok(())
    }

    /// Each step looks at one object, however many there are.
    #[test]
    fn a_watch_of_many_objects_begins_quickly() -> TestResult {
        let mut r = Registry::new();
        for number in 0..5000 {
            r.create(&pods(), pod("default", &format!("pod-{number}")))?;
        }
        let looked_at = std::cell::Cell::new(0);
        let mut position = r.watch_from(&pods(), 0)?;
        let about = |_: &Value| {
            looked_at.set(looked_at.get() + 1);
            true
        };
        for number in 0..5000 {
            let next = r.watch_next(&pods(), &mut position, about)?;
            let (_, object) = next.ok_or("it is over")?;
            assert_eq!(meta::read_meta(object).name, format!("pod-{number}"));
        }
        assert_eq!(looked_at.get(), 5000);
        Ok(())
    }

    /// The newest event is always there.
    #[test]
    fn the_newest_event_finds_room_whatever_it_takes() -> TestResult {
        let mut r = Registry::with_limits(Limits {
            history: 1,
            ..Limits::default()
        });
        for version in 1..4 {
            r.create(&pods(), noted(&format!("pod-{version}"), 1000))?;
            assert_eq!(r.watch_since(&pods(), version - 1)?.len(), 1);
        }
        Ok(())
    }

    #[test]
    fn versions_begin_where_the_home_says() -> TestResult {
        let mut r = Registry::starting_at(100);
        assert_eq!(r.resource_version(), 100);
        assert_eq!(
            meta::read_meta(&r.create(&pods(), pod("default", "a"))?).resource_version,
            "101"
        );
        for (version, is_known) in [(99, false), (100, true), (101, true), (102, false)] {
            assert_eq!(
                r.watch_from(&pods(), version).is_ok(),
                is_known,
                "{version}"
            );
        }
        assert_eq!(told(&r, 0)?, [(WatchEventKind::Added, "a".to_owned())]);
        assert_eq!(told(&r, 100)?.len(), 1);
        Ok(())
    }

    #[test]
    fn what_the_home_says_it_is_always_finds_room() -> TestResult {
        let mut r = Registry::with_limits(Limits {
            objects: 0,
            ..Limits::default()
        });
        let node = pod("default", "hub");
        assert!(r.create(&pods(), node.clone()).is_err());
        r.create_by_home(&pods(), node.clone())?;
        assert_eq!(
            r.create_by_home(&pods(), node).map_err(|s| s.code),
            Err(409)
        );
        Ok(())
    }

    /// Whoever watches some of the objects hears when one becomes one of them,
    /// and when it is none any more (Kubernetes API Concepts, "Efficient
    /// detection of changes", with a selector).
    #[test]
    fn a_watch_of_some_objects_hears_who_comes_and_goes() -> TestResult {
        use WatchEventKind::{Added, Deleted, Modified};
        let mut r = Registry::new();
        r.create(&pods(), pod("default", "a"))?;
        r.create(&pods(), pod("default", "b"))?;
        let color = |color: &str| {
            obj([(
                "metadata",
                obj([("labels", obj([("color", color.into())]))]),
            )])
        };
        for (name, is) in [
            ("a", "red"),
            ("b", "blue"),
            ("a", "red"),
            ("a", "blue"),
            ("a", "blue"),
        ] {
            r.patch_merge(&pods(), "default", name, &color(is))?;
        }
        r.delete(&pods(), "default", "b")?;
        let is_red = |object: &Value| {
            object
                .pointer("metadata.labels.color")
                .and_then(Value::as_str)
                == Some("red")
        };
        let mut position = r.watch_from(&pods(), 1)?;
        let mut told = Vec::new();
        while let Some((kind, object)) =
            r.watch_next_matching(&pods(), &mut position, |_| true, Some(&is_red))?
        {
            told.push((kind, meta::read_meta(object).name));
        }
        let expected = [Added, Modified, Deleted].map(|kind| (kind, "a".to_owned()));
        assert_eq!(told, expected);
        Ok(())
    }

    /// So nobody takes an object from before a start for one of these.
    #[test]
    fn another_registry_has_other_uids() -> TestResult {
        let mut uids = std::collections::HashSet::new();
        for begin in [1_798_086_066_651_619, 1_798_086_066_651_620] {
            let mut r = Registry::starting_at(begin);
            for name in ["a", "b"] {
                let uid = meta::read_meta(&r.create(&pods(), pod("default", name))?).uid;
                let lengths: Vec<_> = uid.split('-').map(str::len).collect();
                assert_eq!(lengths, [8, 4, 4, 4, 12], "{uid}");
                assert!(uids.insert(uid));
            }
        }
        Ok(())
    }
}
