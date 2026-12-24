// SPDX-License-Identifier: Apache-2.0
//! cave-home-apiserver-rs — the Kubernetes API-server *decision core*.
//!
//! INFRASTRUCTURE (ADR-004 orchestration layer). This crate is **hidden from
//! end users** (Charter §6.3): it produces no user-facing strings, carries no
//! i18n, and has no Portal/mobile UI. Correctness is the only product.
//!
//! ## What this is
//!
//! A std-only, dependency-free reimplementation of the REST resource-handling
//! semantics of a Kubernetes API server — the *brain* that decides what a verb
//! does, not the wire plumbing:
//!
//! - [`gvk`]      — `GroupVersionKind` / `GroupVersionResource` + `RESTMapper`.
//! - [`path`]     — the REST URL grammar (parse + build, namespaced/cluster).
//! - [`meta`]     — `ObjectMeta`: resourceVersion, generation, finalizers,
//!   `deletionTimestamp`, ownerReferences.
//! - [`selector`] — label + field selector parsing and matching.
//! - [`patch`]    — JSON Merge Patch (RFC 7396) + JSON Patch (RFC 6902).
//! - [`registry`] — the in-memory store with full verb semantics: create
//!   (`AlreadyExists`), get (`NotFound`), list (selectors + pagination),
//!   update/patch (optimistic concurrency → Conflict), finalizer-aware delete,
//!   watch replay.
//! - [`admission`]— two-phase (mutating → validating) admission pipeline with a
//!   couple of built-in rules.
//! - [`rbac`]     — the additive RBAC authorizer: Role/ClusterRole +
//!   RoleBinding/ClusterRoleBinding rule matching → Allow / `NoOpinion`.
//! - [`discovery`]— the discovery surface: served groups/versions/resources
//!   (`APIVersions` / `APIGroupList` / `APIResourceList`) over the kind table.
//! - [`status`]   — the `metav1.Status` error model (code / reason / message).
//! - [`json`]     — a small std-only JSON value tree the above operate on.
//!
//! ## Transport layer
//!
//! On top of the decision core sits the **HTTP transport** (this layer was the
//! audit's Crit blocker):
//!
//! - [`http`]    — std-only HTTP/1.1 message codec (parse, serialize, chunked).
//! - [`json::parse`] — std-only JSON request-body decoder.
//! - [`authn`]   — authentication chain (bearer-token + anonymous → identity).
//! - [`handler`] — [`ApiServer`]: the request pipeline
//!   authentication → authorization → admission → storage → audit, the REST
//!   verb surface (`get`/`list`/`create`/`update`/`patch`/`delete`/`watch`,
//!   `/status` subresource), the discovery surface (`/api`, `/apis`,
//!   `/api/{v}`, `/apis/{g}/{v}`), `/version`, `/openapi/v2`, the health probes
//!   (`/healthz`, `/livez`, `/readyz`) and `/metrics`.
//! - [`audit`]   — `audit.k8s.io/v1` event records + pluggable sink.
//! - [`metrics`] — Prometheus exposition (`apiserver_request_total`, …).
//! - [`storage`] — the etcd/kine KV seam ([`Backend`] + [`KineBackend`]).
//! - [`server`]  — the std `TcpListener` socket loop ([`Server`]).
//! - [`tls`]     — *(feature `tls`)* rustls TLS + mTLS termination
//!   ([`tls::TlsServer`]) reusing the same handler flow over a rustls stream.
//! - [`x509`]    — std-only X.509 Subject parser (CN → user, O → groups) feeding
//!   [`authn::RequestHeaderAuthenticator`] from a verified client cert.
//! - [`webhook`] — dynamic `admission.k8s.io/v1` mutating/validating webhook
//!   plugins ([`webhook::WebhookValidatingPlugin`] /
//!   [`webhook::WebhookMutatingPlugin`]) over a [`webhook::WebhookClient`] seam.
//!
//! ## Honest port method
//!
//! This is a **behavioural reimplementation of the documented Kubernetes REST
//! semantics** (the public API conventions, label/field selector docs, RFC
//! 7396 / RFC 6902, the admission-controller phase contract, RFC 9112 HTTP/1.1,
//! RFC 5280 X.509 subjects, `admission.k8s.io/v1`). It is **not** a verbatim
//! line-by-line transcription of any pinned `kubernetes/kubernetes` revision.
//! TLS + mTLS termination, x509 client-cert authn, and the admission-webhook
//! call mechanism are now implemented (the latter two std-only; TLS behind the
//! off-by-default `tls` feature). Still deferred and enumerated in
//! `parity.manifest.toml`: HTTP/2, HTTP keep-alive, OIDC / service-account-JWT
//! authenticators, the Node authorizer / `SubjectAccessReview`, the
//! `*WebhookConfiguration` registration objects, CRDs, API aggregation, and
//! wiring [`Backend`] in as the registry's persistence layer.
//!
//! ## Example
//!
//! ```
//! use cave_home_apiserver_rs::gvk::GroupVersionResource;
//! use cave_home_apiserver_rs::json::{obj, Value};
//! use cave_home_apiserver_rs::registry::Registry;
//! use cave_home_apiserver_rs::status::StatusReason;
//!
//! let pods = GroupVersionResource::new("", "v1", "pods");
//! let mut reg = Registry::new();
//!
//! let pod = obj([(
//!     "metadata",
//!     obj([("name", Value::from("nginx")), ("namespace", Value::from("default"))]),
//! )]);
//! let created = reg.create(&pods, pod).expect("create");
//! assert_eq!(created.pointer("metadata.resourceVersion"), Some(&Value::from("1")));
//!
//! // A second create with the same name is rejected AlreadyExists (409).
//! let dup = obj([(
//!     "metadata",
//!     obj([("name", Value::from("nginx")), ("namespace", Value::from("default"))]),
//! )]);
//! let err = reg.create(&pods, dup).unwrap_err();
//! assert_eq!(err.reason, StatusReason::AlreadyExists);
//! assert_eq!(err.code, 409);
//! ```

pub mod admission;
pub mod audit;
pub mod authn;
pub mod discovery;
pub mod gvk;
pub mod handler;
pub mod http;
pub mod json;
pub mod meta;
pub mod metrics;
mod num;
pub mod patch;
pub mod path;
pub mod rbac;
pub mod registry;
pub mod selector;
pub mod server;
pub mod status;
pub mod storage;
pub mod strategic;
#[cfg(feature = "tls")]
pub mod tls;
pub mod webhook;
pub mod x509;

pub use admission::{
    AdmissionChain, AdmissionRequest, DefaultFields, MutatingPlugin, NamespaceExists, Operation,
    RequireName, ValidatingPlugin,
};
pub use audit::{AuditEvent, AuditSink, MemoryAuditSink, NoopAuditSink};
pub use authn::{
    AnonymousAuthenticator, Authenticator, AuthenticatorChain, RequestHeaderAuthenticator,
    TokenAuthenticator,
};
pub use discovery::{ApiGroup, ApiResource, GroupVersionEntry};
pub use gvk::{GroupVersionKind, GroupVersionResource, RegisteredKind};
pub use handler::{ApiServer, Authorization};
pub use http::{Headers, Method, Request, Response};
pub use json::Value;
pub use meta::{ObjectMeta, OwnerReference};
pub use metrics::Metrics;
pub use patch::PatchOp;
pub use path::{ResourcePath, parse as parse_path};
pub use rbac::{
    Attributes, ClusterRole, ClusterRoleBinding, Decision, PolicyRule, RbacAuthorizer, Role,
    RoleBinding, RoleRef, RoleRefKind, Subject, SubjectKind, UserInfo,
};
pub use registry::{ListOptions, ListResult, Registry, WatchEvent, WatchEventKind};
pub use selector::{FieldSelector, LabelSelector, Requirement};
pub use server::{Server, read_request, serve_stream};
pub use status::{Status, StatusReason};
pub use storage::{Backend, KineBackend, registry_key};
#[cfg(feature = "tls")]
pub use tls::{TlsServer, serve_tls_stream, server_config, server_config_mtls};
pub use webhook::{
    AdmissionResponse, FailurePolicy, HttpWebhookClient, MockWebhookClient, RuleWithOperations,
    WebhookClient, WebhookError, WebhookMutatingPlugin, WebhookRules, WebhookValidatingPlugin,
};
pub use x509::subject_identity;
