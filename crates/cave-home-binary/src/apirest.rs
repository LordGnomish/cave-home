// SPDX-License-Identifier: Apache-2.0
//! The HTTP ⇄ apiserver glue: maps a parsed [`HttpRequest`] onto the
//! `cave-home-apiserver-rs` [`Registry`] verbs and renders the result.
//!
//! Behavioural reference: the Kubernetes apiserver REST surface
//! (`/api/v1/...`, get/list/create/update/patch/delete). This is the full read
//! *and* write path the unified binary serves — real `kubectl get`, `kubectl
//! apply`, `kubectl delete` hit it. Request bodies are decoded with
//! [`Value::parse`](cave_home_apiserver_rs::json::Value::parse); the API
//! discovery documents (`/api`, `/apis`, `/api/v1`, `/apis/{g}/{v}`) and an
//! `OpenAPI` v3 surface (`/openapi/v3...`) let kubectl map nouns to paths and
//! validate. Health, version and Prometheus `/metrics` round out the surface.
//!
//! [`handle`] is pure (`&mut Registry` in, [`HttpResponse`] out), so the whole
//! routing/serialization contract is unit-testable without a socket.

mod rules;

use cave_home_apiserver_rs::gvk;
use cave_home_apiserver_rs::handler::{check_new_name, check_place};
use cave_home_apiserver_rs::json::{self, ParseError, Value};
use cave_home_apiserver_rs::patch::apply_merge_patch;
use cave_home_apiserver_rs::path;
use cave_home_apiserver_rs::registry::Registry;
use cave_home_apiserver_rs::selector::{FieldSelector, LabelSelector};
use cave_home_apiserver_rs::status::{Status, StatusReason};
use cave_home_apiserver_rs::strategic::apply_strategic_patch;

use crate::http::{HttpRequest, HttpResponse};
use crate::version::BuildInfo;

/// The methods there are (RFC 9110, section 9.3; RFC 5789), whether something
/// here takes them or not.
const METHODS: [&str; 9] = [
    "GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "TRACE", "CONNECT",
];

/// What can be done with something that is only there to be read, with all
/// objects of a kind, and with one of them.
const TO_READ: &str = "GET, HEAD";
const TO_A_COLLECTION: &str = "GET, HEAD, POST";
const TO_AN_OBJECT: &str = "GET, HEAD, PUT, PATCH, DELETE";

/// Route and serve one request against the registry.
///
/// `HEAD` is answered like `GET`. Whoever sends the answer leaves the body out
/// (RFC 9110, section 9.3.2).
#[must_use]
pub fn handle(reg: &mut Registry, req: &HttpRequest) -> HttpResponse {
    handle_within(reg, req, usize::MAX)
}

/// [`handle`] with an answer of `most` bytes at most, if it is a list.
pub(crate) fn handle_within(reg: &mut Registry, req: &HttpRequest, most: usize) -> HttpResponse {
    let method = req.method.as_str();
    if !METHODS.contains(&method) {
        return refusal(501, "your home does not know this method");
    }
    if let Some(document) = document(reg, &req.path) {
        return match method {
            "GET" | "HEAD" => document,
            _ => not_allowed(req, TO_READ),
        };
    }

    // Everything else is a resource path, dispatched by verb.
    let rp = match path::parse(&req.path) {
        Ok(rp) => rp,
        Err(s) => return status_response(&s),
    };
    let gvr = rp.gvr();
    match (&*rp.resource, &*rp.subresource) {
        (_, "") => {}
        ("pods", "log") => {
            return match method {
                "GET" | "HEAD" => pod_log_response(reg, &rp, &gvr),
                _ => not_allowed(req, TO_READ),
            };
        }
        (resource, part) => {
            let why = format!("your home has no \"{part}\" of {resource}");
            return status_response(&Status::not_found(why));
        }
    }

    // Whoever only wants to try something would have it done otherwise, however
    // that is written.
    if !matches!(method, "GET" | "HEAD") {
        match req.query_text("dryRun") {
            Ok(None) => {}
            Ok(Some(_)) => return status_response(&Status::bad_request(NO_TRIAL)),
            Err(s) => return status_response(&s),
        }
    }

    match (method, rp.is_named()) {
        ("GET" | "HEAD", _) => get_or_list(reg, &rp, &gvr, req, most),
        ("POST", false) => create(reg, &rp, &gvr, req),
        ("PUT", true) => replace(reg, &rp, &gvr, req),
        ("PATCH", true) => patch(reg, &rp, &gvr, req),
        ("DELETE", true) => remove(reg, &rp, &gvr, req),
        (_, true) => not_allowed(req, TO_AN_OBJECT),
        (_, false) => not_allowed(req, TO_A_COLLECTION),
    }
}

/// How much memory the objects take that are there and that `req` is about: one,
/// or all of a kind.
pub(crate) fn weight_of_objects(reg: &Registry, req: &HttpRequest) -> usize {
    path::parse(&req.path).map_or(0, |rp| {
        if rp.is_named() {
            reg.weight_of(&rp.gvr(), &rp.namespace, &rp.name)
        } else {
            reg.weight_of_kind(&rp.gvr())
        }
    })
}

const NO_TRIAL: &str = "your home cannot only try something (`dryRun`), and nothing was done";

/// What is at `path` besides the objects: how the home is, its version, and
/// what there is to ask for.
fn document(reg: &Registry, path: &str) -> Option<HttpResponse> {
    // Non-resource endpoints (liveness/readiness/version/metrics/discovery).
    match path {
        "/healthz" | "/readyz" | "/livez" => return Some(HttpResponse::text(200, "ok")),
        "/version" => return Some(version_response()),
        "/metrics" => return Some(metrics_response(reg)),
        "/api" => return Some(api_versions_response()),
        "/apis" => return Some(api_groups_response()),
        "/api/v1" => return Some(resource_list_response("", "v1")),
        _ => {}
    }
    // Grouped discovery: GET /apis/{group}/{version} → its APIResourceList.
    if let Some(rest) = path.strip_prefix("/apis/") {
        let segs: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
        if segs.len() == 2 {
            return Some(resource_list_response(segs[0], segs[1]));
        }
    }
    // OpenAPI v3 discovery: kubectl downloads the root then each group/version's
    // schema document before `apply`, and resolves the object's kind through the
    // x-kubernetes-group-version-kind extension. We serve real (permissive)
    // schemas so the GVK resolves and client-side validation passes; the legacy
    // v2 swagger stays absent.
    if path == "/openapi/v3" {
        return Some(openapi_v3_root_response());
    }
    if let Some(rest) = path.strip_prefix("/openapi/v3/") {
        return Some(openapi_v3_gv_response(rest));
    }
    path.starts_with("/openapi")
        .then(|| status_response(&Status::not_found("openapi schema is not served")))
}

/// The answer to a method that is not for this path. It says which ones are
/// (RFC 9110, section 15.5.6).
fn not_allowed(req: &HttpRequest, allowed: &str) -> HttpResponse {
    let status = Status::new(
        StatusReason::MethodNotAllowed,
        format!("{} is not supported on {}", req.method, req.path),
    );
    status_response(&status).with("Allow", allowed)
}

/// GET: a single named object, or a (optionally namespace-scoped) collection.
///
/// When the client's `Accept` header requests `as=Table` (what `kubectl get`
/// sends), the result is rendered as a `meta.k8s.io/v1` Table so kubectl prints
/// the kind's native columns; otherwise the raw object / `{Kind}List` is returned.
fn get_or_list(
    reg: &Registry,
    rp: &path::ResourcePath,
    gvr: &gvk::GroupVersionResource,
    req: &HttpRequest,
    most: usize,
) -> HttpResponse {
    let as_table = crate::table::wants_table(req.header("accept"));
    if rp.is_named() {
        return match reg.get(gvr, &rp.namespace, &rp.name) {
            Ok(obj) if as_table => HttpResponse::json(
                200,
                crate::table::to_table(gvr, &[obj], crate::table::now_epoch()).to_json_string(),
            ),
            Ok(obj) => HttpResponse::json(200, obj.to_json_string()),
            Err(s) => status_response(&s),
        };
    }
    list(reg, rp, gvr, req, most).unwrap_or_else(|s| status_response(&s))
}

/// Which objects a request selects, by their labels and by their fields
/// (Kubernetes, "Labels and Selectors", "Field Selectors").
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Selection {
    labels: LabelSelector,
    fields: FieldSelector,
}

impl Selection {
    /// What `req` selects: everything if it does not say.
    pub(crate) fn of(req: &HttpRequest, gvr: &gvk::GroupVersionResource) -> Result<Self, Status> {
        let text = |key| Ok::<_, Status>(req.query_text(key)?.unwrap_or_default());
        Ok(Self {
            labels: LabelSelector::parse(&text("labelSelector")?)?,
            fields: FieldSelector::parse_for(gvr, &text("fieldSelector")?)?,
        })
    }

    pub(crate) fn selects(&self, object: &Value) -> bool {
        if *self == Self::default() {
            return true;
        }
        let labels = object.pointer("metadata.labels").and_then(Value::as_object);
        let labels = labels.into_iter().flatten();
        let labels = labels.filter_map(|(key, value)| Some((key.clone(), value.as_str()?.into())));
        self.labels.matches(&labels.collect()) && self.fields.matches(object)
    }
}

/// Where a list goes on that is had in pieces.
struct Piece {
    /// The version of the first piece. A watch after the last one begins there,
    /// so it misses nothing.
    version: u64,
    /// The namespace and the name of the last object before this piece.
    after: Option<(String, String)>,
}

impl Piece {
    /// What `continue` in the query says, or the beginning.
    fn of(reg: &Registry, req: &HttpRequest) -> Result<Self, Status> {
        let token = req.query_text("continue")?.unwrap_or_default();
        if token.is_empty() {
            return Ok(Self {
                version: reg.resource_version(),
                after: None,
            });
        }
        let mut parts = token.split('~');
        let version = parts.next().and_then(|version| version.parse().ok());
        match (version, parts.next(), parts.next(), parts.next()) {
            (Some(version), Some(namespace), Some(name), None) => Ok(Self {
                version,
                after: Some((namespace.to_owned(), name.to_owned())),
            }),
            _ => Err(Status::bad_request("this `continue` is none of your home")),
        }
    }

    /// What `continue` says behind `object`. A `~` is in no name and needs no
    /// percent sign (RFC 3986, section 2.3).
    fn behind(&self, object: &Value) -> String {
        let text = |path| object.pointer(path).and_then(Value::as_str);
        let namespace = text("metadata.namespace").unwrap_or_default();
        let name = text("metadata.name").unwrap_or_default();
        format!("{}~{namespace}~{name}", self.version)
    }
}

/// The objects of a kind, or of a namespace, as a list or as a table: those that
/// are selected, at most `limit` of them, and at most `most` bytes. Each is
/// written on its own, so that there is no copy of all of them.
fn list(
    reg: &Registry,
    rp: &path::ResourcePath,
    gvr: &gvk::GroupVersionResource,
    req: &HttpRequest,
    most: usize,
) -> Result<HttpResponse, Status> {
    if req.query_text("sendInitialEvents")?.is_some() {
        return Err(Status::invalid("`sendInitialEvents` is only for a watch"));
    }
    let selection = Selection::of(req, gvr)?;
    let piece = Piece::of(reg, req)?;
    let limit = req.query_text("limit")?.unwrap_or_default();
    let limit: usize = match &*limit {
        "" => 0,
        limit => limit
            .parse()
            .map_err(|_| Status::bad_request("`limit` is a number"))?,
    };
    let now = crate::table::wants_table(req.header("accept")).then(crate::table::now_epoch);
    let mut body = now.map_or_else(
        || {
            let version = Value::from(api_version_of(gvr)).to_json_string();
            format!(r#"{{"apiVersion":{version},"items":["#)
        },
        |now| {
            let columns = crate::table::to_table(gvr, &[], now);
            let columns = columns.get("columnDefinitions").map(Value::to_json_string);
            let columns = columns.unwrap_or_else(|| "[]".to_owned());
            format!(
                r#"{{"apiVersion":"meta.k8s.io/v1","columnDefinitions":{columns},"kind":"Table","rows":["#
            )
        },
    );
    let end = |goes_on: Option<String>| {
        let mut metadata = json::obj([("resourceVersion", piece.version.to_string().into())]);
        if let Some(goes_on) = goes_on {
            metadata.insert("continue", goes_on.into());
        }
        let metadata = metadata.to_json_string();
        if now.is_some() {
            return format!(r#"],"metadata":{metadata}}}"#);
        }
        let kind =
            gvk::kind_for(gvr).map_or_else(|| "List".into(), |it| format!("{}List", it.kind));
        format!(r#"],"kind":"{kind}","metadata":{metadata}}}"#)
    };
    let after = piece.after.as_ref();
    let there = reg.objects_after(gvr, after.map(|(namespace, name)| (&**namespace, &**name)));
    let is_here = |object: &&Value| {
        let namespace = object.pointer("metadata.namespace").and_then(Value::as_str);
        (rp.namespace.is_empty() || namespace == Some(&rp.namespace)) && selection.selects(object)
    };
    let mut last: Option<&Value> = None;
    let mut goes_on = None;
    for (count, object) in there.filter(is_here).enumerate() {
        if limit > 0 && count == limit {
            goes_on = last.map(|last| piece.behind(last));
            break;
        }
        let item = now.map_or_else(
            || object.to_json_string(),
            |now| crate::table::row_of(gvr, object, now).to_json_string(),
        );
        let ends = end((limit > 0).then(|| piece.behind(object))).len();
        if body.len() + usize::from(count > 0) + item.len() + ends > most {
            if limit > 0 && count > 0 {
                goes_on = last.map(|last| piece.behind(last));
                break;
            }
            return Err(Status::new(
                StatusReason::InsufficientStorage,
                "this is too large for one answer: ask for it in pieces with `limit`",
            ));
        }
        if count > 0 {
            body.push(',');
        }
        body.push_str(&item);
        last = Some(object);
    }
    body.push_str(&end(goes_on));
    Ok(HttpResponse::json(200, body))
}

/// POST: create an object from the request body on a collection path.
fn create(
    reg: &mut Registry,
    rp: &path::ResourcePath,
    gvr: &gvk::GroupVersionResource,
    req: &HttpRequest,
) -> HttpResponse {
    let mut object = match parse_object_body(reg, req) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    // The path namespace is authoritative for namespaced resources.
    if !rp.namespace.is_empty() {
        inject_namespace(&mut object, &rp.namespace);
    }
    let can_be = check_new_name(&object, gvr)
        .and_then(|()| rules::check_metadata(&object, StatusReason::BadRequest));
    if let Err(s) = can_be {
        return status_response(&s);
    }
    // The home says how an object is, and a copy of another one brings along how
    // that was. Only a node says it itself when it joins.
    if gvr.resource != "nodes" {
        if let Some(object) = object.as_object_mut() {
            object.remove("status");
        }
    }
    // Stamp a server-side creation time so the Age column is real (the registry,
    // being clock-free, preserves but never sets this).
    stamp_creation_timestamp(&mut object);
    match reg.create(gvr, object) {
        Ok(obj) => HttpResponse::json(201, obj.to_json_string()),
        Err(s) => status_response(&s),
    }
}

/// PUT: replace an existing object with the request body, which has to be the
/// object of the path.
fn replace(
    reg: &mut Registry,
    rp: &path::ResourcePath,
    gvr: &gvk::GroupVersionResource,
    req: &HttpRequest,
) -> HttpResponse {
    let mut object = match parse_object_body(reg, req) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let own = object.pointer("metadata.namespace").and_then(Value::as_str);
    if !rp.namespace.is_empty() && own.is_none_or(str::is_empty) {
        inject_namespace(&mut object, &rp.namespace);
    }
    let there = reg.object(gvr, &rp.namespace, &rp.name);
    let can_be = check_place(&object, gvr, rp)
        .and_then(|()| rules::check_metadata(&object, StatusReason::BadRequest))
        .and_then(|()| there.map_or(Ok(()), |there| rules::check_change(gvr, there, &object)));
    let changed = can_be.and_then(|()| reg.update(gvr, object));
    changed.map_or_else(
        |s| status_response(&s),
        |object| goes_if_it_can(reg, gvr, rp, &object),
    )
}

/// An object that was waiting for its last finalizer is deleted when that is
/// gone. The answer is the object as it was changed.
fn goes_if_it_can(
    reg: &mut Registry,
    gvr: &gvk::GroupVersionResource,
    rp: &path::ResourcePath,
    object: &Value,
) -> HttpResponse {
    let metadata = cave_home_apiserver_rs::meta::read_meta(object);
    if metadata.is_being_deleted() && !metadata.has_finalizers() {
        if let Err(s) = reg.delete(gvr, &rp.namespace, &rp.name) {
            return status_response(&s);
        }
    }
    HttpResponse::json(200, object.to_json_string())
}

/// The patches there are here (RFC 5789, section 3.1).
const PATCHES: &str = "application/merge-patch+json, application/strategic-merge-patch+json";

/// PATCH: apply a merge patch (RFC 7396) or a strategic merge patch to a named
/// object. A JSON patch and a server-side apply are something else, and as one of
/// these they would do something else than was meant.
fn patch(
    reg: &mut Registry,
    rp: &path::ResourcePath,
    gvr: &gvk::GroupVersionResource,
    req: &HttpRequest,
) -> HttpResponse {
    let kind = req.header("content-type").unwrap_or_default();
    let kind = kind.split(';').next().unwrap_or_default().trim();
    let is_strategic = match &*kind.to_ascii_lowercase() {
        "application/merge-patch+json" => false,
        "application/strategic-merge-patch+json" => true,
        _ => {
            let why = "your home takes a merge patch or a strategic merge patch, and nothing was \
                       done: `kubectl apply` works without `--server-side`";
            return refusal(415, why).with("Accept-Patch", PATCHES);
        }
    };
    let patch_doc = match parse_object_body(reg, req) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let is_the_same =
        check_place(&patch_doc, gvr, rp).and_then(|()| keeps_its_name(&patch_doc, rp));
    if let Err(s) = is_the_same {
        return status_response(&s);
    }
    let change = |object: &Value| {
        if is_strategic {
            apply_strategic_patch(&gvr.resource, object, &patch_doc)
        } else {
            Ok(apply_merge_patch(object, &patch_doc))
        }
    };
    let check = |old: &Value, new: &Value| {
        rules::check_metadata(new, StatusReason::Invalid)?;
        rules::check_change(gvr, old, new)
    };
    let changed = reg.patch_checked(gvr, &rp.namespace, &rp.name, change, check);
    changed.map_or_else(
        |s| status_response(&s),
        |object| goes_if_it_can(reg, gvr, rp, &object),
    )
}

/// Whether an object is still that of the path after `patch`, which takes away
/// what it has a `null` for (RFC 7396).
fn keeps_its_name(patch: &Value, rp: &path::ResourcePath) -> Result<(), Status> {
    let Some(metadata) = patch.get("metadata") else {
        return Ok(());
    };
    let keeps = |key: &str, own: &str| metadata.get(key).is_none_or(|it| it.as_str() == Some(own));
    let is_kept = keeps("name", &rp.name) && keeps("namespace", &rp.namespace);
    if metadata.as_object().is_some() && is_kept {
        return Ok(());
    }
    let why = "an object keeps its metadata, its name and its namespace";
    Err(Status::bad_request(why))
}

/// DELETE: remove a named object, returning the deleted object.
fn remove(
    reg: &mut Registry,
    rp: &path::ResourcePath,
    gvr: &gvk::GroupVersionResource,
    req: &HttpRequest,
) -> HttpResponse {
    let options = match options_of(reg, req) {
        Ok(options) => options,
        Err(response) => return response,
    };
    let there = reg.object(gvr, &rp.namespace, &rp.name);
    let can_go = rules::check_deletion(gvr, &rp.name).and_then(|()| {
        options
            .iter()
            .try_for_each(|it| rules::check_options(there, it))
    });
    if let Err(s) = can_go {
        return status_response(&s);
    }
    match reg.delete_at(gvr, &rp.namespace, &rp.name, crate::table::now_rfc3339()) {
        Ok((obj, _removed)) => HttpResponse::json(200, obj.to_json_string()),
        Err(s) => status_response(&s),
    }
}

/// The `DeleteOptions` in the body of a request, and those in its query.
fn options_of(reg: &Registry, req: &HttpRequest) -> Result<Vec<Value>, HttpResponse> {
    let text = |key: &str| {
        let text = req.query_text(key).map_err(|s| status_response(&s))?;
        Ok::<_, HttpResponse>(text.map(Value::from))
    };
    let mut in_query = Value::object();
    let mut preconditions = Value::object();
    for key in ["uid", "resourceVersion"] {
        if let Some(value) = text(key)? {
            preconditions.insert(key, value);
        }
    }
    in_query.insert("preconditions", preconditions);
    if let Some(policy) = text("propagationPolicy")? {
        in_query.insert("propagationPolicy", policy);
    }
    // These two are no texts, and are read like the values of a body.
    for key in ["gracePeriodSeconds", "orphanDependents"] {
        if let Some(value) = req.query_text(key).map_err(|s| status_response(&s))? {
            let value = Value::parse(&value).unwrap_or_else(|_| Value::from(value));
            in_query.insert(key, value);
        }
    }
    let mut options = vec![in_query];
    if !req.body.is_empty() {
        options.push(parse_object_body(reg, req)?);
    }
    Ok(options)
}

/// `GET .../pods/{name}/log` → the container logs. The in-process mock CRI does
/// not capture container stdout, so we emit honest, deterministic synthetic
/// lines describing what the mock runtime ran (one block per container) rather
/// than fabricating application output.
fn pod_log_response(
    reg: &Registry,
    rp: &path::ResourcePath,
    gvr: &gvk::GroupVersionResource,
) -> HttpResponse {
    use std::fmt::Write as _;
    let pod = match reg.get(gvr, &rp.namespace, &rp.name) {
        Ok(p) => p,
        Err(s) => return status_response(&s),
    };
    let mut out = String::new();
    let containers = pod
        .pointer("spec.containers")
        .and_then(Value::as_array)
        .unwrap_or(&[]);
    if containers.is_empty() {
        out.push_str("[cave-home mock-cri] pod has no containers\n");
    }
    for c in containers {
        let name = c.get("name").and_then(Value::as_str).unwrap_or("?");
        let image = c.get("image").and_then(Value::as_str).unwrap_or("?");
        let _ = writeln!(
            out,
            "[cave-home mock-cri] container {name:?} (image {image}) started"
        );
        let _ = writeln!(
            out,
            "[cave-home mock-cri] the in-process mock runtime does not capture application stdout"
        );
    }
    HttpResponse::text(200, out)
}

/// Parse a request body into a JSON object `Value`, mapping failures onto the
/// HTTP responses a client expects (`400` for bad bytes/JSON, `400` for a
/// non-object top-level value, `413` for one that takes more memory than an
/// object can have).
fn parse_object_body(reg: &Registry, req: &HttpRequest) -> Result<Value, HttpResponse> {
    let text = std::str::from_utf8(&req.body).map_err(|_| {
        HttpResponse::json(400, bad_request_body("request body is not valid UTF-8"))
    })?;
    let most = reg.limits().object;
    let value = Value::parse_within(text, most).map_err(|e| {
        if e == ParseError::TooLarge {
            let most = most / 1024;
            let why = format!("this object is too large: one can have {most} KiB of memory");
            return refusal(413, &why);
        }
        HttpResponse::json(400, bad_request_body(&format!("malformed JSON body: {e}")))
    })?;
    if value.as_object().is_none() {
        return Err(HttpResponse::json(
            400,
            bad_request_body("request body must be a JSON object"),
        ));
    }
    Ok(value)
}

/// Render a `BadRequest` Status body (used for transport-level parse failures
/// before a `Registry` verb is ever reached).
fn bad_request_body(message: &str) -> String {
    status_body(&Status::bad_request(message))
}

/// Force `metadata.namespace` to the path-derived namespace, creating the
/// `metadata` object if the body omitted it.
fn inject_namespace(object: &mut Value, namespace: &str) {
    if let Value::Object(map) = object {
        let meta = map
            .entry("metadata".to_string())
            .or_insert_with(Value::object);
        if let Value::Object(m) = meta {
            m.insert("namespace".to_string(), Value::from(namespace));
        }
    }
}

/// Set `metadata.creationTimestamp` to now if the body did not carry one.
fn stamp_creation_timestamp(object: &mut Value) {
    if let Value::Object(map) = object {
        let meta = map
            .entry("metadata".to_string())
            .or_insert_with(Value::object);
        if let Value::Object(m) = meta {
            m.entry("creationTimestamp".to_string())
                .or_insert_with(|| Value::from(crate::table::now_rfc3339()));
        }
    }
}

/// `GET /api` → the core `APIVersions` document.
fn api_versions_response() -> HttpResponse {
    let body = json::obj([
        ("kind", Value::from("APIVersions")),
        ("versions", Value::Array(vec![Value::from("v1")])),
    ]);
    HttpResponse::json(200, body.to_json_string())
}

/// `GET /apis` → the `APIGroupList` of every non-core group the core serves.
fn api_groups_response() -> HttpResponse {
    let mut groups: Vec<Value> = Vec::new();
    for (group, version) in gvk::registered_group_versions() {
        if group.is_empty() {
            continue; // the core group is discovered via /api, not /apis
        }
        let gv = format!("{group}/{version}");
        let version_entry = json::obj([
            ("groupVersion", Value::from(gv.as_str())),
            ("version", Value::from(version)),
        ]);
        groups.push(json::obj([
            ("name", Value::from(group)),
            ("versions", Value::Array(vec![version_entry.clone()])),
            ("preferredVersion", version_entry),
        ]));
    }
    let body = json::obj([
        ("kind", Value::from("APIGroupList")),
        ("apiVersion", Value::from("v1")),
        ("groups", Value::Array(groups)),
    ]);
    HttpResponse::json(200, body.to_json_string())
}

/// `GET /api/v1` or `GET /apis/{group}/{version}` → the `APIResourceList`
/// `kubectl` reads to map a CLI noun (`pods`) onto its REST path + scope.
fn resource_list_response(group: &str, version: &str) -> HttpResponse {
    let gv = if group.is_empty() {
        version.to_string()
    } else {
        format!("{group}/{version}")
    };
    let resources: Vec<Value> = gvk::registered_resources()
        .into_iter()
        .filter(|r| r.group == group && r.version == version)
        .map(|r| {
            json::obj([
                ("name", Value::from(r.resource)),
                (
                    "singularName",
                    Value::from(r.kind.to_ascii_lowercase().as_str()),
                ),
                ("namespaced", Value::from(r.namespaced)),
                ("kind", Value::from(r.kind)),
                (
                    "verbs",
                    Value::Array(VERBS.iter().map(|v| Value::from(*v)).collect()),
                ),
            ])
        })
        .collect();
    if resources.is_empty() {
        return status_response(&Status::not_found(format!(
            "no resources for group/version {gv}"
        )));
    }
    let body = json::obj([
        ("kind", Value::from("APIResourceList")),
        ("apiVersion", Value::from("v1")),
        ("groupVersion", Value::from(gv.as_str())),
        ("resources", Value::Array(resources)),
    ]);
    HttpResponse::json(200, body.to_json_string())
}

/// The verbs every served resource supports (used in discovery).
const VERBS: &[&str] = &[
    "get", "list", "create", "update", "patch", "delete", "watch",
];

/// `GET /openapi/v3` → the discovery root mapping each served group/version to
/// its schema document URL (`api/v1`, `apis/{group}/{version}`).
fn openapi_v3_root_response() -> HttpResponse {
    let mut paths = std::collections::BTreeMap::new();
    for (group, version) in gvk::registered_group_versions() {
        let (key, url) = if group.is_empty() {
            (
                format!("api/{version}"),
                format!("/openapi/v3/api/{version}"),
            )
        } else {
            (
                format!("apis/{group}/{version}"),
                format!("/openapi/v3/apis/{group}/{version}"),
            )
        };
        paths.insert(
            key,
            json::obj([("serverRelativeURL", Value::from(url.as_str()))]),
        );
    }
    let body = json::obj([("paths", Value::Object(paths))]);
    HttpResponse::json(200, body.to_json_string())
}

/// `GET /openapi/v3/{api/v1|apis/group/version}` → an `OpenAPI` 3.0 document for
/// that group/version. It carries, per kind:
///
/// * a permissive object schema (we model no field rules, so any object is
///   valid) tagged with `x-kubernetes-group-version-kind`; and
/// * `paths` entries whose `post`/`put`/`patch` operations advertise the
///   `fieldValidation` query parameter and the operation's GVK extension.
///
/// The `paths` section is what kubectl's query-param verifier requires — without
/// it the document is rejected as "Invalid `OpenAPI` V3 document" and `apply`
/// fails. With it, kubectl uses server-side field validation (which this surface
/// accepts) and proceeds to create/patch the object.
fn openapi_v3_gv_response(rest: &str) -> HttpResponse {
    let segs: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
    let (group, version) = match segs.as_slice() {
        ["api", v] => ("", *v),
        ["apis", g, v] => (*g, *v),
        _ => return status_response(&Status::not_found("unknown openapi group/version")),
    };
    let resources = gvk::registered_resources();
    let in_gv: Vec<_> = resources
        .iter()
        .filter(|r| r.group == group && r.version == version)
        .collect();
    if in_gv.is_empty() {
        return status_response(&Status::not_found("no schemas for that group/version"));
    }

    let base = if group.is_empty() {
        format!("/api/{version}")
    } else {
        format!("/apis/{group}/{version}")
    };
    let mut schemas = std::collections::BTreeMap::new();
    let mut paths = std::collections::BTreeMap::new();
    for r in &in_gv {
        let gvk_tag = json::obj([
            ("group", Value::from(r.group)),
            ("version", Value::from(r.version)),
            ("kind", Value::from(r.kind)),
        ]);
        let dns = if r.group.is_empty() {
            "core".to_string()
        } else {
            r.group.replace('.', "_")
        };
        let schema_key = format!("cave.home.{dns}.{}.{}", r.version, r.kind);
        schemas.insert(
            schema_key.clone(),
            json::obj([
                ("type", Value::from("object")),
                (
                    "x-kubernetes-group-version-kind",
                    Value::Array(vec![gvk_tag.clone()]),
                ),
            ]),
        );

        let op = openapi_operation(&schema_key, &gvk_tag);
        let (collection, item) = if r.namespaced {
            (
                format!("{base}/namespaces/{{namespace}}/{}", r.resource),
                format!("{base}/namespaces/{{namespace}}/{}/{{name}}", r.resource),
            )
        } else {
            (
                format!("{base}/{}", r.resource),
                format!("{base}/{}/{{name}}", r.resource),
            )
        };
        paths.insert(collection, json::obj([("post", op.clone())]));
        paths.insert(item, json::obj([("put", op.clone()), ("patch", op)]));
    }

    let body = json::obj([
        ("openapi", Value::from("3.0.0")),
        (
            "info",
            json::obj([
                ("title", Value::from("cave-home")),
                ("version", Value::from("v1")),
            ]),
        ),
        ("paths", Value::Object(paths)),
        (
            "components",
            json::obj([("schemas", Value::Object(schemas))]),
        ),
    ]);
    HttpResponse::json(200, body.to_json_string())
}

/// One `OpenAPI` operation advertising the `fieldValidation` query parameter, a
/// JSON request body referencing the kind's schema, and the operation's GVK
/// extension — the shape kubectl's query-param verifier matches against.
fn openapi_operation(schema_key: &str, gvk_tag: &Value) -> Value {
    let field_validation = json::obj([
        ("name", Value::from("fieldValidation")),
        ("in", Value::from("query")),
        ("schema", json::obj([("type", Value::from("string"))])),
    ]);
    let body_schema = json::obj([(
        "$ref",
        Value::from(format!("#/components/schemas/{schema_key}").as_str()),
    )]);
    let request_body = json::obj([(
        "content",
        json::obj([("application/json", json::obj([("schema", body_schema)]))]),
    )]);
    json::obj([
        ("parameters", Value::Array(vec![field_validation])),
        ("requestBody", request_body),
        (
            "responses",
            json::obj([("200", json::obj([("description", Value::from("OK"))]))]),
        ),
        ("x-kubernetes-group-version-kind", gvk_tag.clone()),
    ])
}

/// The `apiVersion` string for a GVR (`v1`, or `group/version`).
fn api_version_of(gvr: &gvk::GroupVersionResource) -> String {
    if gvr.group.is_empty() {
        gvr.version.clone()
    } else {
        format!("{}/{}", gvr.group, gvr.version)
    }
}

/// The K3s-style `/version` payload.
fn version_response() -> HttpResponse {
    let info = BuildInfo::current();
    let body = json::obj([
        ("major", Value::from("1")),
        ("minor", Value::from("0")),
        (
            "gitVersion",
            Value::from(format!("v{}+{}", info.version, info.git_sha).as_str()),
        ),
        ("platform", Value::from(std::env::consts::OS)),
    ]);
    HttpResponse::json(200, body.to_json_string())
}

/// Prometheus text exposition of the apiserver's stored-object counts — the
/// observability track for the control plane.
fn metrics_response(reg: &Registry) -> HttpResponse {
    use cave_home_apiserver_rs::gvk::GroupVersionResource;
    use std::fmt::Write as _;
    let mut out = String::new();
    out.push_str("# HELP cave_home_apiserver_objects Stored objects by resource.\n");
    out.push_str("# TYPE cave_home_apiserver_objects gauge\n");
    for resource in ["nodes", "pods", "namespaces"] {
        let gvr = GroupVersionResource::new("", "v1", resource);
        let count = reg.objects(&gvr).count();
        let _ = writeln!(
            out,
            "cave_home_apiserver_objects{{resource=\"{resource}\"}} {count}"
        );
    }
    out.push_str("# HELP cave_home_apiserver_resource_version Current global resourceVersion.\n");
    out.push_str("# TYPE cave_home_apiserver_resource_version counter\n");
    let _ = writeln!(
        out,
        "cave_home_apiserver_resource_version {}",
        reg.resource_version()
    );
    HttpResponse::text(200, out)
}

/// Render a `Status` failure object as its canonical JSON string.
pub(crate) fn status_body(status: &Status) -> String {
    failure(status.code, status.reason.as_str(), &status.message)
}

/// A `Status` object about a request that failed. `kubectl` shows its message.
fn failure(code: u16, reason: &str, message: &str) -> String {
    json::obj([
        ("apiVersion", Value::from("v1")),
        ("kind", Value::from("Status")),
        ("status", Value::from("Failure")),
        ("reason", Value::from(reason)),
        ("code", Value::from(i64::from(code))),
        ("message", Value::from(message)),
    ])
    .to_json_string()
}

/// The answer to a request that is not looked at any further, and in one
/// sentence why.
pub(crate) fn refusal(code: u16, why: &str) -> HttpResponse {
    // The reasons Kubernetes has for these codes, as far as it has some.
    let reason = match code {
        400 => "BadRequest",
        403 => "Forbidden",
        408 => "Timeout",
        413 => "RequestEntityTooLarge",
        415 => "UnsupportedMediaType",
        429 => "TooManyRequests",
        _ => "",
    };
    HttpResponse::json(code, failure(code, reason, why))
}

/// Render a `Status` failure object as its HTTP response.
pub(crate) fn status_response(status: &Status) -> HttpResponse {
    HttpResponse::json(status.code, status_body(status))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::LocalNode;
    use cave_home_apiserver_rs::gvk::GroupVersionResource;

    type TestError = Box<dyn std::error::Error>;
    type TestResult = Result<(), TestError>;

    fn get(path: &str) -> Result<HttpRequest, Box<dyn std::error::Error>> {
        request("GET", path)
    }

    /// `method` for `path`, without a body.
    fn request(method: &str, path: &str) -> Result<HttpRequest, Box<dyn std::error::Error>> {
        req_body(method, path, "application/json", "")
    }

    fn seed_node(reg: &mut Registry, name: &str) -> TestResult {
        let nodes = GroupVersionResource::new("", "v1", "nodes");
        reg.create(&nodes, LocalNode::new(name, "10.0.0.5").to_object())?;
        Ok(())
    }

    #[test]
    fn healthz_is_ok() -> TestResult {
        let mut reg = Registry::new();
        let resp = handle(&mut reg, &get("/healthz")?);
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, b"ok");
        Ok(())
    }

    #[test]
    fn list_nodes_empty_returns_nodelist() -> TestResult {
        let mut reg = Registry::new();
        let resp = handle(&mut reg, &get("/api/v1/nodes")?);
        assert_eq!(resp.status, 200);
        let body = String::from_utf8(resp.body)?;
        assert!(body.contains("\"kind\":\"NodeList\""), "{body}");
        assert!(body.contains("\"items\":[]"), "{body}");
        Ok(())
    }

    #[test]
    fn list_nodes_after_seed_includes_it() -> TestResult {
        let mut reg = Registry::new();
        seed_node(&mut reg, "hub-01")?;
        let resp = handle(&mut reg, &get("/api/v1/nodes")?);
        assert_eq!(resp.status, 200);
        let body = String::from_utf8(resp.body)?;
        assert!(body.contains("\"kind\":\"NodeList\""), "{body}");
        assert!(body.contains("hub-01"), "{body}");
        Ok(())
    }

    #[test]
    fn get_named_node_returns_it() -> TestResult {
        let mut reg = Registry::new();
        seed_node(&mut reg, "hub-01")?;
        let resp = handle(&mut reg, &get("/api/v1/nodes/hub-01")?);
        assert_eq!(resp.status, 200);
        let body = String::from_utf8(resp.body)?;
        assert!(body.contains("\"kind\":\"Node\""), "{body}");
        assert!(body.contains("hub-01"), "{body}");
        Ok(())
    }

    #[test]
    fn get_missing_node_is_404_status() -> TestResult {
        let mut reg = Registry::new();
        let resp = handle(&mut reg, &get("/api/v1/nodes/ghost")?);
        assert_eq!(resp.status, 404);
        let body = String::from_utf8(resp.body)?;
        assert!(body.contains("\"kind\":\"Status\""), "{body}");
        assert!(body.contains("\"reason\":\"NotFound\""), "{body}");
        Ok(())
    }

    #[test]
    fn list_pods_empty_returns_podlist() -> TestResult {
        let mut reg = Registry::new();
        let resp = handle(&mut reg, &get("/api/v1/pods")?);
        assert_eq!(resp.status, 200);
        let body = String::from_utf8(resp.body)?;
        assert!(body.contains("\"kind\":\"PodList\""), "{body}");
        assert!(body.contains("\"items\":[]"), "{body}");
        Ok(())
    }

    /// Build a request with a method, path and JSON body.
    fn req_body(
        method: &str,
        path: &str,
        ctype: &str,
        body: &str,
    ) -> Result<HttpRequest, Box<dyn std::error::Error>> {
        let request = hyper::Request::builder().method(method).uri(path);
        let (head, ()) = request.header("Content-Type", ctype).body(())?.into_parts();
        Ok(HttpRequest::new(&head, body.into()).ok_or("no path")?)
    }

    const POD_JSON: &str = r#"{"apiVersion":"v1","kind":"Pod","metadata":{"name":"nginx"},"spec":{"containers":[{"name":"web","image":"nginx:1.27"}]}}"#;

    #[test]
    fn post_creates_a_pod_and_returns_201() -> TestResult {
        let mut reg = Registry::new();
        let resp = handle(
            &mut reg,
            &req_body(
                "POST",
                "/api/v1/namespaces/default/pods",
                "application/json",
                POD_JSON,
            )?,
        );
        assert_eq!(resp.status, 201, "{}", String::from_utf8_lossy(&resp.body));
        let body = String::from_utf8(resp.body)?;
        assert!(body.contains("\"name\":\"nginx\""), "{body}");
        // namespace from the path was injected, server stamped uid + rv.
        assert!(body.contains("\"namespace\":\"default\""), "{body}");
        assert!(body.contains("\"uid\":\"uid-"), "{body}");
        // and it is now retrievable.
        let got = handle(&mut reg, &get("/api/v1/namespaces/default/pods/nginx")?);
        assert_eq!(got.status, 200);
        Ok(())
    }

    #[test]
    fn post_duplicate_is_409() -> TestResult {
        let mut reg = Registry::new();
        let make = || {
            req_body(
                "POST",
                "/api/v1/namespaces/default/pods",
                "application/json",
                POD_JSON,
            )
        };
        assert_eq!(handle(&mut reg, &make()?).status, 201);
        assert_eq!(handle(&mut reg, &make()?).status, 409);
        Ok(())
    }

    #[test]
    fn post_malformed_json_is_400() -> TestResult {
        let mut reg = Registry::new();
        let resp = handle(
            &mut reg,
            &req_body(
                "POST",
                "/api/v1/namespaces/default/pods",
                "application/json",
                "{not json",
            )?,
        );
        assert_eq!(resp.status, 400);
        Ok(())
    }

    #[test]
    fn delete_removes_the_pod() -> TestResult {
        let mut reg = Registry::new();
        let _ = handle(
            &mut reg,
            &req_body(
                "POST",
                "/api/v1/namespaces/default/pods",
                "application/json",
                POD_JSON,
            )?,
        );
        let del = request("DELETE", "/api/v1/namespaces/default/pods/nginx")?;
        let resp = handle(&mut reg, &del);
        assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(&resp.body));
        assert_eq!(
            handle(&mut reg, &get("/api/v1/namespaces/default/pods/nginx")?).status,
            404
        );
        Ok(())
    }

    #[test]
    fn patch_merge_updates_a_field() -> TestResult {
        let mut reg = Registry::new();
        let _ = handle(
            &mut reg,
            &req_body(
                "POST",
                "/api/v1/namespaces/default/pods",
                "application/json",
                POD_JSON,
            )?,
        );
        let patch = r#"{"metadata":{"labels":{"tier":"frontend"}}}"#;
        let resp = handle(
            &mut reg,
            &req_body(
                "PATCH",
                "/api/v1/namespaces/default/pods/nginx",
                "application/merge-patch+json",
                patch,
            )?,
        );
        assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(&resp.body));
        let body = String::from_utf8(resp.body)?;
        assert!(body.contains("\"tier\":\"frontend\""), "{body}");
        Ok(())
    }

    #[test]
    fn discovery_api_lists_v1() -> TestResult {
        let mut reg = Registry::new();
        let resp = handle(&mut reg, &get("/api")?);
        assert_eq!(resp.status, 200);
        let body = String::from_utf8(resp.body)?;
        assert!(body.contains("\"kind\":\"APIVersions\""), "{body}");
        assert!(body.contains("\"v1\""), "{body}");
        Ok(())
    }

    #[test]
    fn discovery_apis_lists_groups() -> TestResult {
        let mut reg = Registry::new();
        let resp = handle(&mut reg, &get("/apis")?);
        assert_eq!(resp.status, 200);
        let body = String::from_utf8(resp.body)?;
        assert!(body.contains("\"kind\":\"APIGroupList\""), "{body}");
        assert!(body.contains("apps/v1"), "{body}");
        assert!(body.contains("batch/v1"), "{body}");
        Ok(())
    }

    #[test]
    fn discovery_core_resourcelist_maps_pods() -> TestResult {
        let mut reg = Registry::new();
        let resp = handle(&mut reg, &get("/api/v1")?);
        assert_eq!(resp.status, 200);
        let body = String::from_utf8(resp.body)?;
        assert!(body.contains("\"kind\":\"APIResourceList\""), "{body}");
        assert!(body.contains("\"groupVersion\":\"v1\""), "{body}");
        assert!(body.contains("\"name\":\"pods\""), "{body}");
        assert!(body.contains("\"kind\":\"Pod\""), "{body}");
        assert!(body.contains("\"namespaced\":true"), "{body}");
        Ok(())
    }

    #[test]
    fn discovery_grouped_resourcelist() -> TestResult {
        let mut reg = Registry::new();
        let resp = handle(&mut reg, &get("/apis/apps/v1")?);
        assert_eq!(resp.status, 200);
        let body = String::from_utf8(resp.body)?;
        assert!(body.contains("\"groupVersion\":\"apps/v1\""), "{body}");
        assert!(body.contains("\"name\":\"deployments\""), "{body}");
        Ok(())
    }

    #[test]
    fn openapi_v3_root_lists_every_group_version() -> TestResult {
        // kubectl downloads the OpenAPI v3 root before `apply`; each served
        // group/version must point at its schema document.
        let mut reg = Registry::new();
        let resp = handle(&mut reg, &get("/openapi/v3")?);
        assert_eq!(resp.status, 200);
        let body = String::from_utf8(resp.body)?;
        assert!(body.contains("\"api/v1\""), "{body}");
        assert!(body.contains("\"apis/apps/v1\""), "{body}");
        assert!(body.contains("serverRelativeURL"), "{body}");
        assert!(body.contains("/openapi/v3/api/v1"), "{body}");
        Ok(())
    }

    #[test]
    fn openapi_v3_gv_doc_tags_each_kind_with_its_gvk() -> TestResult {
        // The per-GV document resolves a kind by its x-kubernetes-group-version-kind
        // extension; the schema itself is permissive (we model no field rules),
        // so client-side validation passes for any well-formed object.
        let mut reg = Registry::new();
        // kubectl appends a ?hash= query — the codec strips it to the bare path.
        let resp = handle(&mut reg, &get("/openapi/v3/api/v1")?);
        assert_eq!(resp.status, 200);
        let body = String::from_utf8(resp.body)?;
        assert!(body.contains("\"openapi\":\"3.0.0\""), "{body}");
        assert!(body.contains("x-kubernetes-group-version-kind"), "{body}");
        assert!(body.contains("\"kind\":\"Pod\""), "{body}");
        // paths + fieldValidation make the doc valid to kubectl's verifier.
        assert!(
            body.contains("/api/v1/namespaces/{namespace}/pods"),
            "{body}"
        );
        assert!(body.contains("fieldValidation"), "{body}");
        // grouped GV resolves too
        let g = handle(&mut reg, &get("/openapi/v3/apis/apps/v1")?);
        assert_eq!(g.status, 200);
        assert!(String::from_utf8(g.body)?.contains("\"kind\":\"Deployment\""));
        Ok(())
    }

    #[test]
    fn openapi_v2_swagger_stays_absent() -> TestResult {
        let mut reg = Registry::new();
        assert_eq!(handle(&mut reg, &get("/openapi/v2")?).status, 404);
        Ok(())
    }

    #[test]
    fn pod_log_returns_text_for_an_existing_pod() -> TestResult {
        let mut reg = Registry::new();
        let _ = handle(
            &mut reg,
            &req_body(
                "POST",
                "/api/v1/namespaces/default/pods",
                "application/json",
                POD_JSON,
            )?,
        );
        let resp = handle(&mut reg, &get("/api/v1/namespaces/default/pods/nginx/log")?);
        assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(&resp.body));
        assert!(
            resp.headers
                .iter()
                .any(|(k, v)| k == "Content-Type" && v.starts_with("text/plain"))
        );
        let body = String::from_utf8(resp.body)?;
        assert!(body.contains("web"), "{body}");
        assert!(body.contains("mock-cri"), "{body}");
        Ok(())
    }

    #[test]
    fn pod_log_for_missing_pod_is_404() -> TestResult {
        let mut reg = Registry::new();
        let resp = handle(&mut reg, &get("/api/v1/namespaces/default/pods/ghost/log")?);
        assert_eq!(resp.status, 404);
        Ok(())
    }

    #[test]
    fn post_on_named_path_is_405() -> TestResult {
        let mut reg = Registry::new();
        let req = req_body(
            "POST",
            "/api/v1/namespaces/default/pods/nginx",
            "application/json",
            POD_JSON,
        )?;
        assert_eq!(handle(&mut reg, &req).status, 405);
        Ok(())
    }

    #[test]
    fn unsupported_method_on_resource_is_405() -> TestResult {
        let mut reg = Registry::new();
        let req = request("TRACE", "/api/v1/nodes")?;
        let resp = handle(&mut reg, &req);
        assert_eq!(resp.status, 405);
        Ok(())
    }

    #[test]
    fn unknown_path_is_400() -> TestResult {
        let mut reg = Registry::new();
        let resp = handle(&mut reg, &get("/nonsense")?);
        assert_eq!(resp.status, 400);
        Ok(())
    }

    #[test]
    fn version_endpoint_reports_build() -> TestResult {
        let mut reg = Registry::new();
        let resp = handle(&mut reg, &get("/version")?);
        assert_eq!(resp.status, 200);
        let body = String::from_utf8(resp.body)?;
        assert!(body.contains("gitVersion"), "{body}");
        Ok(())
    }

    #[test]
    fn metrics_endpoint_reports_object_counts() -> TestResult {
        let mut reg = Registry::new();
        seed_node(&mut reg, "hub-01")?;
        let resp = handle(&mut reg, &get("/metrics")?);
        assert_eq!(resp.status, 200);
        let body = String::from_utf8(resp.body)?;
        assert!(body.contains("cave_home_apiserver_objects"), "{body}");
        assert!(body.contains("resource=\"nodes\""), "{body}");
        Ok(())
    }

    // ---- a path means what it says ----------------------------------------------------

    const PODS: &str = "/api/v1/namespaces/default/pods";

    /// The pods `one` and `two`, and what `request` is answered with. If it is
    /// refused, both are as they were.
    fn asked_about_two_pods(request: &HttpRequest) -> Result<HttpResponse, TestError> {
        let mut reg = Registry::new();
        for name in ["one", "two"] {
            let pod = POD_JSON.replacen("nginx", name, 1);
            let made = req_body("POST", PODS, "application/json", &pod)?;
            assert_eq!(handle(&mut reg, &made).status, 201);
        }
        let there = |reg: &mut Registry| Ok::<_, TestError>(handle(reg, &get(PODS)?).body);
        let before = there(&mut reg)?;
        let response = handle(&mut reg, request);
        if response.status >= 400 {
            assert_eq!(there(&mut reg)?, before, "{request:?}");
        }
        Ok(response)
    }

    #[test]
    fn what_a_pod_does_not_have_is_not_the_pod() -> TestResult {
        for method in ["GET", "HEAD", "PUT", "PATCH", "DELETE"] {
            for part in ["status", "anything", "exec", "Log"] {
                let request = req_body(
                    method,
                    &format!("{PODS}/one/{part}"),
                    "application/merge-patch+json",
                    r#"{"metadata":{"labels":{"a":"b"}}}"#,
                )?;
                let response = asked_about_two_pods(&request)?;
                assert_eq!(response.status, 404, "{method} {part}");
            }
        }
        // Only pods have a log.
        let mut reg = Registry::new();
        seed_node(&mut reg, "hub-01")?;
        let log = handle(&mut reg, &get("/api/v1/nodes/hub-01/log")?);
        assert_eq!(log.status, 404);
        Ok(())
    }

    #[test]
    fn the_log_of_a_pod_can_only_be_read() -> TestResult {
        let path = format!("{PODS}/one/log");
        for method in ["PUT", "PATCH", "DELETE", "POST"] {
            let request = req_body(method, &path, "application/json", "{}")?;
            let response = asked_about_two_pods(&request)?;
            assert_eq!(response.status, 405, "{method}");
            let allowed = ("Allow".to_owned(), "GET, HEAD".to_owned());
            assert!(response.headers.contains(&allowed), "{method}");
        }
        for method in ["GET", "HEAD"] {
            let response = asked_about_two_pods(&request(method, &path)?)?;
            assert_eq!(response.status, 200, "{method}");
        }
        Ok(())
    }

    /// The object `name` as it can be sent back, with `from` changed to `to`.
    fn changed(path: &str, from: &str, to: &str) -> Result<HttpRequest, TestError> {
        // The first pod has the version 1, and the second one 2.
        let pod = r#"{"apiVersion":"v1","kind":"Pod","metadata":{"name":"one","namespace":"default","resourceVersion":"1"},"spec":{"x":1}}"#;
        assert!(pod.contains(from), "{from}");
        req_body("PUT", path, "application/json", &pod.replacen(from, to, 1))
    }

    #[test]
    fn an_object_is_put_where_it_belongs_or_nowhere() -> TestResult {
        let one = format!("{PODS}/one");
        let of_two = r#""name":"two","namespace":"default","resourceVersion":"2""#;
        let of_one = r#""name":"one","namespace":"default","resourceVersion":"1""#;
        for (path, from, to, status) in [
            (&*one, "x", "x", 200),
            // It is in the namespace of the path if it does not say so.
            (&*one, r#""namespace":"default","#, "", 200),
            (&*one, of_one, of_two, 400),
            (
                &*one,
                r#""namespace":"default""#,
                r#""namespace":"other""#,
                400,
            ),
            (&*one, r#""kind":"Pod""#, r#""kind":"Service""#, 400),
            (
                &*one,
                r#""apiVersion":"v1""#,
                r#""apiVersion":"apps/v1""#,
                400,
            ),
            // A path without a namespace does not lead to an object in one.
            ("/api/v1/pods/one", "x", "x", 400),
        ] {
            let response = asked_about_two_pods(&changed(path, from, to)?)?;
            let body = String::from_utf8_lossy(&response.body);
            assert_eq!(response.status, status, "{path} {to}: {body}");
        }
        Ok(())
    }

    #[test]
    fn a_patch_does_not_make_another_object_of_one() -> TestResult {
        for (patch, status) in [
            (r#"{"metadata":{"name":"one","namespace":"default"}}"#, 200),
            (r#"{"kind":"Pod","apiVersion":"v1","spec":{"x":2}}"#, 200),
            (r#"{"metadata":{"name":"two"}}"#, 400),
            (r#"{"metadata":{"name":null}}"#, 400),
            (r#"{"metadata":{"name":""}}"#, 400),
            (r#"{"metadata":{"namespace":"other"}}"#, 400),
            (r#"{"metadata":{"namespace":null}}"#, 400),
            (r#"{"metadata":null}"#, 400),
            (r#"{"metadata":"one"}"#, 400),
            (r#"{"kind":"Service"}"#, 400),
        ] {
            let kind = "application/merge-patch+json";
            let request = req_body("PATCH", &format!("{PODS}/one"), kind, patch)?;
            let response = asked_about_two_pods(&request)?;
            assert_eq!(response.status, status, "{patch}");
        }
        Ok(())
    }

    /// A few bytes can stand for many.
    #[test]
    fn an_object_that_takes_too_much_memory_is_refused() -> TestResult {
        let many = |count: usize| {
            let items = vec![r#"{"a":0}"#; count].join(",");
            POD_JSON.replacen("\"spec\":", &format!(r#""many":[{items}],"spec":"#), 1)
        };
        let most = Registry::new().limits().object;
        for (count, status) in [(most / 1024, 201), (most / 512, 413)] {
            let mut reg = Registry::new();
            let request = req_body("POST", PODS, "application/json", &many(count))?;
            let response = handle(&mut reg, &request);
            assert_eq!(response.status, status, "{count}");
        }
        Ok(())
    }

    /// RFC 1123, as Kubernetes has it ("Object Names and IDs").
    #[test]
    fn a_new_object_has_a_name_that_can_be_read() -> TestResult {
        let long = |count: usize| "a".repeat(count);
        for (path, name, status) in [
            (PODS, "web-1.example", 201),
            (PODS, "0", 201),
            (PODS, &long(253), 201),
            (PODS, &long(254), 422),
            (PODS, r"a\u001b[31mb", 422),
            (PODS, r"a\nb", 422),
            (PODS, "Web", 422),
            (PODS, "w\u{fc}b", 422),
            (PODS, "a/b", 422),
            (PODS, "-a", 422),
            (PODS, "a-", 422),
            (PODS, "a..b", 422),
            ("/api/v1/namespaces", &long(63), 201),
            ("/api/v1/namespaces", &long(64), 422),
            ("/api/v1/namespaces", "a.b", 422),
            ("/api/v1/namespaces/Other/pods", "web", 422),
        ] {
            let body = format!(r#"{{"metadata":{{"name":"{name}"}}}}"#);
            let request = req_body("POST", path, "application/json", &body)?;
            let response = handle(&mut Registry::new(), &request);
            assert_eq!(response.status, status, "{path} {name}");
        }
        Ok(())
    }

    // ---- a request means what it says -------------------------------------------------

    /// The names in the list that is the answer to `target`, and what follows it.
    fn listed(reg: &mut Registry, target: &str) -> Result<(Vec<String>, String), TestError> {
        let response = handle(reg, &get(target)?);
        let body = Value::parse(std::str::from_utf8(&response.body)?)?;
        assert_eq!(response.status, 200, "{target}: {body:?}");
        let text = |value: &Value, path: &str| {
            let text = value.pointer(path).and_then(Value::as_str);
            text.unwrap_or_default().to_owned()
        };
        let items = body.get("items").and_then(Value::as_array);
        let items = items.ok_or("no items")?.iter();
        let names = items.map(|item| text(item, "metadata.name")).collect();
        Ok((names, text(&body, "metadata.continue")))
    }

    /// Pods with the names `a` to `e`, of which `a` and `c` are red.
    fn five_pods() -> Result<Registry, TestError> {
        let mut reg = Registry::new();
        for name in ["c", "a", "e", "b", "d"] {
            let color = if ["a", "c"].contains(&name) {
                "red"
            } else {
                "blue"
            };
            let pod = format!(
                r#"{{"metadata":{{"name":"{name}","labels":{{"color":"{color}"}}}},"spec":{{}}}}"#
            );
            let made = req_body("POST", PODS, "application/json", &pod)?;
            assert_eq!(handle(&mut reg, &made).status, 201);
        }
        Ok(reg)
    }

    #[test]
    fn a_list_has_what_was_asked_for() -> TestResult {
        let mut reg = five_pods()?;
        for (query, names) in [
            ("", &["a", "b", "c", "d", "e"][..]),
            ("?labelSelector=color%3Dred", &["a", "c"]),
            ("?labelSelector=color=red", &["a", "c"]),
            ("?labelSelector=color+in+(red,green)", &["a", "c"]),
            ("?labelSelector=color%21%3Dred", &["b", "d", "e"]),
            ("?fieldSelector=metadata.name%3Db", &["b"]),
            (
                "?labelSelector=color%3Dred&fieldSelector=metadata.name%3Db",
                &[],
            ),
        ] {
            assert_eq!(
                listed(&mut reg, &format!("{PODS}{query}"))?.0,
                names,
                "{query}"
            );
        }
        for query in [
            "?labelSelector=color+in+red",
            "?labelSelector=%zz",
            "?fieldSelector=name",
            "?limit=many",
            "?continue=nothing",
        ] {
            let response = handle(&mut reg, &get(&format!("{PODS}{query}"))?);
            assert_eq!(response.status, 400, "{query}");
        }
        Ok(())
    }

    #[test]
    fn a_list_can_be_had_in_pieces() -> TestResult {
        let mut reg = five_pods()?;
        let (first, rest) = listed(&mut reg, &format!("{PODS}?limit=2"))?;
        assert_eq!(first, ["a", "b"]);
        // What comes and goes in between changes nothing about the rest.
        for name in ["b", "d"] {
            reg.delete(
                &GroupVersionResource::new("", "v1", "pods"),
                "default",
                name,
            )?;
        }
        let (second, rest) = listed(&mut reg, &format!("{PODS}?limit=2&continue={rest}"))?;
        assert_eq!((second, &*rest), (vec!["c".to_owned(), "e".to_owned()], ""));
        let query = "?limit=1&labelSelector=color%3Dred";
        let (first, rest) = listed(&mut reg, &format!("{PODS}{query}"))?;
        assert_eq!(first, ["a"]);
        let (last, _) = listed(&mut reg, &format!("{PODS}{query}&continue={rest}"))?;
        assert_eq!(last, ["c"]);
        Ok(())
    }

    /// Whoever watches after the pieces begins where the first one was made.
    #[test]
    fn all_pieces_of_a_list_have_the_version_of_the_first_one() -> TestResult {
        let mut reg = five_pods()?;
        let version = |response: &HttpResponse| -> Result<Option<Value>, TestError> {
            let body = Value::parse(std::str::from_utf8(&response.body)?)?;
            Ok(body.pointer("metadata.resourceVersion").cloned())
        };
        let first = version(&handle(&mut reg, &get(&format!("{PODS}?limit=2"))?))?;
        let (_, rest) = listed(&mut reg, &format!("{PODS}?limit=2"))?;
        reg.delete(&GroupVersionResource::new("", "v1", "pods"), "default", "a")?;
        let last = format!("{PODS}?continue={rest}");
        assert_eq!(version(&handle(&mut reg, &get(&last)?))?, first);
        Ok(())
    }

    #[test]
    fn a_table_is_a_list_as_well() -> TestResult {
        let mut reg = five_pods()?;
        let head = hyper::Request::get(format!("{PODS}?limit=1&labelSelector=color%3Dblue"));
        let head = head.header("Accept", "application/json;as=Table;v=v1;g=meta.k8s.io");
        let request = HttpRequest::new(&head.body(())?.into_parts().0, vec![]).ok_or("no path")?;
        let table = handle(&mut reg, &request).body;
        let table = Value::parse(std::str::from_utf8(&table)?)?;
        assert_eq!(table.get("kind"), Some(&"Table".into()));
        let columns = table.get("columnDefinitions").and_then(Value::as_array);
        assert_eq!(columns.map(<[_]>::len), Some(5));
        let rows = table
            .get("rows")
            .and_then(Value::as_array)
            .ok_or("no rows")?;
        let names: Vec<_> = rows
            .iter()
            .map(|row| row.pointer("object.metadata.name"))
            .collect();
        assert_eq!(names, [Some(&"b".into())]);
        assert!(table.pointer("metadata.resourceVersion").is_some());
        assert!(table.pointer("metadata.continue").is_some());
        Ok(())
    }

    #[test]
    fn an_answer_is_no_larger_than_it_may_be() -> TestResult {
        let mut reg = five_pods()?;
        let whole = handle(&mut reg, &get(PODS)?).body.len();
        let within = |reg: &mut Registry, query: &str, most: usize| {
            let request = get(&format!("{PODS}{query}"))?;
            Ok::<_, TestError>(handle_within(reg, &request, most))
        };
        assert_eq!(within(&mut reg, "", whole)?.status, 200);
        let refused = within(&mut reg, "", whole - 1)?;
        assert_eq!(refused.status, 507);
        let why = String::from_utf8(refused.body)?;
        assert!(why.contains("limit"), "{why}");
        // In pieces there is less in each, and nothing is missing.
        let (mut names, mut rest) = (0, String::new());
        loop {
            let piece = within(&mut reg, &format!("?limit=500{rest}"), whole / 2)?;
            assert!(piece.status == 200 && piece.body.len() <= whole / 2);
            let piece = Value::parse(std::str::from_utf8(&piece.body)?)?;
            names += piece
                .get("items")
                .and_then(Value::as_array)
                .map_or(0, <[_]>::len);
            match piece.pointer("metadata.continue").and_then(Value::as_str) {
                Some(next) => rest = format!("&continue={next}"),
                None => break,
            }
        }
        assert_eq!(names, 5);
        Ok(())
    }

    /// Nothing is tried out here: it would be done.
    #[test]
    fn what_shall_only_be_tried_is_not_done() -> TestResult {
        let one = format!("{PODS}/one");
        let merge = "application/merge-patch+json";
        for (method, path, kind, body) in [
            ("POST", PODS, "application/json", POD_JSON),
            (
                "PATCH",
                &*one,
                merge,
                r#"{"metadata":{"labels":{"a":"b"}}}"#,
            ),
            ("DELETE", &*one, "application/json", ""),
        ] {
            let request = req_body(method, &format!("{path}?dryRun=All"), kind, body)?;
            assert_eq!(asked_about_two_pods(&request)?.status, 400, "{method}");
        }
        for (options, status) in [
            (r#"{"kind":"DeleteOptions","apiVersion":"v1"}"#, 200),
            (
                r#"{"propagationPolicy":"Background","gracePeriodSeconds":0}"#,
                200,
            ),
            (r#"{"dryRun":[]}"#, 200),
            (r#"{"dryRun":["All"]}"#, 400),
            // It is about this one and no other one.
            (r#"{"preconditions":{"uid":"uid-00000001"}}"#, 200),
            (r#"{"preconditions":{"uid":"uid-00000002"}}"#, 409),
            (r#"{"preconditions":{"resourceVersion":"1"}}"#, 200),
            (r#"{"preconditions":{"resourceVersion":"7"}}"#, 409),
            ("[]", 400),
        ] {
            let request = req_body("DELETE", &one, "application/json", options)?;
            let response = asked_about_two_pods(&request)?;
            assert_eq!(response.status, status, "{options}");
        }
        Ok(())
    }

    /// The home says how a pod is, and nobody else.
    #[test]
    fn a_new_object_has_no_status() -> TestResult {
        let mut reg = Registry::new();
        let copy = r#"{"metadata":{"name":"web"},"status":{"phase":"Running"}}"#;
        let request = req_body("POST", PODS, "application/json", copy)?;
        let made = String::from_utf8(handle(&mut reg, &request).body)?;
        assert!(!made.contains("Running"), "{made}");
        // A node says it when it joins, as in Kubernetes.
        let request = req_body("POST", "/api/v1/nodes", "application/json", copy)?;
        let made = String::from_utf8(handle(&mut reg, &request).body)?;
        assert!(made.contains("Running"), "{made}");
        Ok(())
    }

    #[test]
    fn an_object_of_a_kind_without_namespaces_has_none() -> TestResult {
        let mut reg = Registry::new();
        let garden = r#"{"metadata":{"name":"garden","namespace":"default"}}"#;
        let request = req_body("POST", "/api/v1/namespaces", "application/json", garden)?;
        assert_eq!(handle(&mut reg, &request).status, 201);
        let path = "/api/v1/namespaces/garden";
        let there = handle(&mut reg, &get(path)?);
        assert_eq!(there.status, 200);
        let there = String::from_utf8(there.body)?;
        assert!(!there.contains("default"), "{there}");
        let again = there.replacen(r#""name""#, r#""namespace":"default","name""#, 1);
        let request = req_body("PUT", path, "application/json", &again)?;
        assert_eq!(handle(&mut reg, &request).status, 200);
        assert_eq!(
            handle(&mut reg, &req_body("DELETE", path, "", "")?).status,
            200
        );
        Ok(())
    }

    /// Also in a list, and by `serde_json`, which goes less deep than others.
    #[test]
    fn what_can_be_stored_can_be_read_again() -> TestResult {
        let mut reg = Registry::new();
        let nested = |depth: usize| "[".repeat(depth) + &"]".repeat(depth);
        let mut deepest = 0;
        for depth in 80..130 {
            let pod = format!(
                r#"{{"metadata":{{"name":"p{depth}"}},"x":{}}}"#,
                nested(depth)
            );
            let request = req_body("POST", PODS, "application/json", &pod)?;
            if handle(&mut reg, &request).status == 201 {
                deepest = depth;
            }
        }
        assert!((80..129).contains(&deepest));
        let list = handle(&mut reg, &get(PODS)?).body;
        assert!(serde_json::from_slice::<serde_json::Value>(&list).is_ok());
        Ok(())
    }

    // ---- what a kube-apiserver 1.38.0 answers -----------------------------------------

    const TEXTS: &str = "/api/v1/namespaces/default/configmaps";
    const MERGE: &str = "application/merge-patch+json";

    /// Make what `body` is about at `path`, which has to work.
    fn made(reg: &mut Registry, path: &str, body: &str) -> Result<Value, TestError> {
        let response = handle(reg, &req_body("POST", path, "application/json", body)?);
        let text = String::from_utf8(response.body)?;
        assert_eq!(response.status, 201, "{body}: {text}");
        Ok(Value::parse(&text)?)
    }

    /// `kubectl set image`, `edit` and `apply` send such a patch.
    #[test]
    fn a_strategic_patch_leaves_the_other_containers_alone() -> TestResult {
        let mut reg = Registry::new();
        let there = "/apis/apps/v1/namespaces/default/deployments";
        made(
            &mut reg,
            there,
            r#"{"metadata":{"name":"d"},"spec":{"template":{"spec":{"containers":[{"name":"web","image":"w:1","env":[{"name":"A","value":"1"}]},{"name":"side","image":"s"}]}}}}"#,
        )?;
        let patch = r#"{"spec":{"template":{"spec":{"$setElementOrder/containers":[{"name":"web"},{"name":"side"}],"containers":[{"name":"web","image":"w:2"}]}}}}"#;
        let kind = "application/strategic-merge-patch+json; charset=utf-8";
        let request = req_body("PATCH", &format!("{there}/d"), kind, patch)?;
        let response = handle(&mut reg, &request);
        assert_eq!(response.status, 200);
        let changed = Value::parse(std::str::from_utf8(&response.body)?)?;
        let containers = changed.pointer("spec.template.spec.containers");
        let expected = r#"[{"env":[{"name":"A","value":"1"}],"image":"w:2","name":"web"},{"image":"s","name":"side"}]"#;
        assert_eq!(containers, Some(&Value::parse(expected)?));
        assert!(!changed.to_json_string().contains('$'));
        Ok(())
    }

    #[test]
    fn a_patch_of_another_kind_is_not_taken_for_one_of_these() -> TestResult {
        for kind in [
            "application/apply-patch+yaml",
            "application/apply-patch+cbor",
            "application/json-patch+json",
            "application/json",
            "application/yaml",
        ] {
            let request = req_body("PATCH", &format!("{PODS}/one"), kind, r#"{"spec":{}}"#)?;
            let response = asked_about_two_pods(&request)?;
            assert_eq!(response.status, 415, "{kind}");
            let accepted = ("Accept-Patch".to_owned(), PATCHES.to_owned());
            assert!(response.headers.contains(&accepted), "{kind}");
        }
        Ok(())
    }

    #[test]
    fn a_patch_is_for_the_object_it_names() -> TestResult {
        for (patch, status) in [
            (r#"{"metadata":{"resourceVersion":"1"}}"#, 409),
            (r#"{"metadata":{"resourceVersion":null}}"#, 200),
            (r#"{"metadata":{"resourceVersion":""}}"#, 200),
            (r#"{"metadata":{"uid":"x"}}"#, 422),
            (r#"{"metadata":{"uid":null}}"#, 200),
            (r#"{"metadata":{"labels":{"n":5}}}"#, 422),
            (r#"{"metadata":{"labels":{"n":"a b"}}}"#, 422),
            (r#"{"metadata":{"labels":{"a b":"x"}}}"#, 422),
            (r#"{"metadata":{"labels":["x"]}}"#, 422),
            (r#"{"metadata":{"annotations":{"n":5}}}"#, 422),
            (r#"{"metadata":{"annotations":{"a b":"5"}}}"#, 422),
            (
                r#"{"metadata":{"annotations":{"Example.org/A":"a b"}}}"#,
                200,
            ),
            (
                r#"{"metadata":{"deletionTimestamp":"2020-01-01T00:00:00Z"}}"#,
                422,
            ),
            (r#"{"metadata":{"creationTimestamp":null}}"#, 200),
            (r#"{"metadata":{"finalizers":["x"]}}"#, 422),
            (r#"{"metadata":{"finalizers":[5]}}"#, 422),
            (r#"{"metadata":{"finalizers":["example.org/x"]}}"#, 200),
        ] {
            let mut reg = Registry::new();
            made(&mut reg, TEXTS, r#"{"metadata":{"name":"other"}}"#)?;
            let before = made(&mut reg, TEXTS, r#"{"metadata":{"name":"a"}}"#)?;
            let request = req_body("PATCH", &format!("{TEXTS}/a"), MERGE, patch)?;
            assert_eq!(handle(&mut reg, &request).status, status, "{patch}");
            let after = handle(&mut reg, &get(&format!("{TEXTS}/a"))?).body;
            let after = Value::parse(std::str::from_utf8(&after)?)?;
            for path in ["metadata.uid", "metadata.creationTimestamp"] {
                assert_eq!(after.pointer(path), before.pointer(path), "{patch}");
            }
        }
        Ok(())
    }

    #[test]
    fn a_new_object_has_labels_that_are_some() -> TestResult {
        for (metadata, status) in [
            (r#""labels":{"n":5}"#, 400),
            (r#""labels":{"n":"a b"}"#, 422),
            (r#""annotations":{"a b":"x"}"#, 422),
            (r#""finalizers":["x"]"#, 422),
            (r#""labels":{"example.org/a":""},"annotations":null"#, 201),
        ] {
            let body = format!(r#"{{"metadata":{{"name":"a",{metadata}}}}}"#);
            let request = req_body("POST", TEXTS, "application/json", &body)?;
            let response = handle(&mut Registry::new(), &request);
            assert_eq!(response.status, status, "{metadata}");
        }
        Ok(())
    }

    #[test]
    fn a_put_is_for_the_object_it_names() -> TestResult {
        let mut reg = Registry::new();
        let there = made(&mut reg, TEXTS, r#"{"metadata":{"name":"a"}}"#)?.to_json_string();
        let other = there.replacen("uid-00000001", "uid-00000002", 1);
        for (body, status) in [(other, 409), (there, 200)] {
            let request = req_body("PUT", &format!("{TEXTS}/a"), "application/json", &body)?;
            assert_eq!(handle(&mut reg, &request).status, status, "{body}");
        }
        Ok(())
    }

    #[test]
    fn a_delete_is_done_as_it_was_meant_or_not_at_all() -> TestResult {
        let trial = 400;
        for (query, body, status) in [
            ("?uid=x", "", 409),
            ("?uid=uid-00000001", "", 200),
            ("?resourceVersion=7", "", 409),
            ("?resourceVersion=1", "", 200),
            ("?propagationPolicy=x", "", 422),
            ("?propagationPolicy=Background", "", 200),
            ("?gracePeriodSeconds=x", "", 400),
            ("?gracePeriodSeconds=0", "", 200),
            ("?orphanDependents=true&propagationPolicy=Orphan", "", 422),
            ("?preconditions=x", "", 200),
            // Nothing is tried here, however that is written.
            ("?dryRun", "", trial),
            ("?dryRun=", "", trial),
            ("?dryRun=&dryRun=All", "", trial),
            ("?dry%52un=All", "", trial),
            ("?%zz=1&dryRun=All", "", 400),
            ("", r#"{"kind":"Pod","apiVersion":"v1"}"#, 400),
            ("", r#"{"kind":"DeleteOptions"}"#, 200),
            ("", r#"{"dryRun":"All"}"#, 400),
            ("", r#"{"preconditions":"x"}"#, 400),
            ("", r#"{"preconditions":{"uid":5}}"#, 400),
            ("", r#"{"propagationPolicy":"x"}"#, 422),
            ("", r#"{"propagationPolicy":5}"#, 400),
            ("", r#"{"gracePeriodSeconds":"5"}"#, 400),
            ("", r#"{"gracePeriodSeconds":-1}"#, 200),
            ("", r#"{"orphanDependents":"x"}"#, 400),
            (
                "",
                r#"{"propagationPolicy":"Orphan","orphanDependents":true}"#,
                422,
            ),
            ("", r#"{"nonsense":1}"#, 200),
        ] {
            let request = req_body(
                "DELETE",
                &format!("{PODS}/one{query}"),
                "application/json",
                body,
            )?;
            let response = asked_about_two_pods(&request)?;
            assert_eq!(response.status, status, "{query} {body}");
        }
        Ok(())
    }

    /// It says when it was to go, in a form that others can read, and goes with
    /// its last finalizer.
    #[test]
    fn an_object_goes_when_nobody_is_waited_for_any_more() -> TestResult {
        for by_put in [false, true] {
            let mut reg = Registry::new();
            let there = made(
                &mut reg,
                TEXTS,
                r#"{"metadata":{"name":"f","finalizers":["example.org/x"]}}"#,
            )?;
            let path = format!("{TEXTS}/f");
            assert_eq!(handle(&mut reg, &request("DELETE", &path)?).status, 200);
            let going = handle(&mut reg, &get(&path)?).body;
            let going = Value::parse(std::str::from_utf8(&going)?)?;
            let when = going
                .pointer("metadata.deletionTimestamp")
                .and_then(Value::as_str);
            assert!(
                when.is_some_and(|when| when.ends_with('Z') && when.len() == 20),
                "{when:?}"
            );
            for (patch, status) in [
                (r#"{"data":{"a":"b"}}"#, 200),
                (
                    r#"{"metadata":{"finalizers":["example.org/x","example.org/y"]}}"#,
                    422,
                ),
            ] {
                let request = req_body("PATCH", &path, MERGE, patch)?;
                assert_eq!(handle(&mut reg, &request).status, status);
            }
            let last = if by_put {
                let version = reg.resource_version().to_string();
                let mut last = there;
                let metadata = [("name", "f"), ("resourceVersion", &*version)];
                last.insert("metadata", json::obj(metadata.map(|(k, v)| (k, v.into()))));
                req_body("PUT", &path, "application/json", &last.to_json_string())?
            } else {
                req_body("PATCH", &path, MERGE, r#"{"metadata":{"finalizers":null}}"#)?
            };
            assert_eq!(handle(&mut reg, &last).status, 200, "{by_put}");
            assert_eq!(handle(&mut reg, &get(&path)?).status, 404, "{by_put}");
        }
        Ok(())
    }

    #[test]
    fn what_a_home_always_has_cannot_be_deleted() -> TestResult {
        for (name, status) in [
            ("default", 403),
            ("kube-system", 403),
            ("kube-public", 403),
            ("kube-node-lease", 200),
        ] {
            let mut reg = Registry::new();
            made(
                &mut reg,
                "/api/v1/namespaces",
                &format!(r#"{{"metadata":{{"name":"{name}"}}}}"#),
            )?;
            let request = request("DELETE", &format!("/api/v1/namespaces/{name}"))?;
            assert_eq!(handle(&mut reg, &request).status, status, "{name}");
        }
        Ok(())
    }

    #[test]
    fn what_says_that_it_does_not_change_does_not() -> TestResult {
        let mut reg = Registry::new();
        made(
            &mut reg,
            TEXTS,
            r#"{"metadata":{"name":"i"},"immutable":true,"data":{"a":"b"}}"#,
        )?;
        for (patch, status) in [
            (r#"{"data":{"a":"c"}}"#, 422),
            (r#"{"immutable":false}"#, 422),
            (r#"{"immutable":null}"#, 422),
            (r#"{"binaryData":{"a1":"YQ=="}}"#, 422),
            (r#"{"metadata":{"labels":{"x":"y"}}}"#, 200),
            (r#"{"data":{"a":"b"}}"#, 200),
        ] {
            let request = req_body("PATCH", &format!("{TEXTS}/i"), MERGE, patch)?;
            assert_eq!(handle(&mut reg, &request).status, status, "{patch}");
        }
        let there = handle(&mut reg, &get(&format!("{TEXTS}/i"))?).body;
        let there = String::from_utf8(there)?;
        for (data, status) in [(r#"{"a":"c"}"#, 422), (r#"{"a":"b"}"#, 200)] {
            let put = there.replacen(r#"{"a":"b"}"#, data, 1);
            let request = req_body("PUT", &format!("{TEXTS}/i"), "application/json", &put)?;
            assert_eq!(handle(&mut reg, &request).status, status, "{put}");
        }
        made(
            &mut reg,
            PODS,
            r#"{"metadata":{"name":"p"},"spec":{"nodeName":"n1"}}"#,
        )?;
        for (patch, status) in [
            (r#"{"spec":{"nodeName":"n2"}}"#, 422),
            (r#"{"spec":{"nodeName":null}}"#, 422),
            (r#"{"spec":{"x":1}}"#, 200),
        ] {
            let request = req_body("PATCH", &format!("{PODS}/p"), MERGE, patch)?;
            assert_eq!(handle(&mut reg, &request).status, status, "{patch}");
        }
        Ok(())
    }
}
