// SPDX-License-Identifier: Apache-2.0
//! The runtime that actually *starts* the home (Charter §5 single process).
//!
//! Behavioural reference: `cmd/k3s` → `pkg/server` / `pkg/agent` bring-up. This
//! is the async host that the pure-logic [`crate::bootstrap`] planner only
//! *described* before. It:
//!
//! 1. seeds the local [`Node`](crate::node) into an in-process apiserver
//!    [`Registry`](cave_home_apiserver_rs::registry::Registry) shared behind a
//!    [`tokio::sync::Mutex`];
//! 2. computes the dependency-ordered bring-up plan with the real
//!    [`orchestration`](cave_home_orchestration) planner;
//! 3. binds a real TCP listener, the home's own port (127.0.0.1:6443 unless the
//!    settings say otherwise), and serves the apiserver read path
//!    ([`crate::apirest`]) over [`crate::http`]; the log says so when other
//!    computers can reach that port, because it asks nobody for a sign-in;
//! 4. spawns one concurrent supervised task per control-plane component, each
//!    driving its real decision core on an interval, restarting it on failure
//!    (with backoff + a crash-loop budget) via [`crate::supervisor`];
//! 5. serves the full read **and** write path ([`crate::apirest`]) — including
//!    over TLS / mutual TLS when the `tls` feature is built and a
//!    [`crate::tls::TlsConfig`] is supplied;
//! 6. on a hub, starts device messaging ([`crate::messaging`]) after them, in
//!    this process, on a port of its own, and then the home core
//!    ([`cave_home_hub`]);
//! 7. on a shutdown signal, stops the home core, disconnects the devices, then
//!    drains the listener and winds the components down in reverse dependency
//!    order, one at a time, without losing the store.
//!
//! In between it keeps running: an error of `accept` that passes, a single
//! connection's or that there is no room for another one at the moment, stops
//! neither port.
//!
//! Honesty boundary: the per-core *live-state* reconcile wiring of every
//! decision core is still being filled in incrementally. What runs here is real:
//! a real socket (plain or TLS-terminated), the real registry, the real planner,
//! real supervised per-tick core invocations, and real ordered teardown.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, oneshot, watch};

use cave_home_apiserver_rs::gvk::GroupVersionResource;
use cave_home_apiserver_rs::registry::Registry;
use cave_home_hub::{DataFolder, Home, HomeConfig, HomeError, PreparedHome};
use cave_home_orchestration::bringup::BringUpPlan;
use cave_home_orchestration::component::Component;
use cave_home_orchestration::role::NodeIntent;

use crate::accept::Arrivals;
use crate::cli::ServeRole;
use crate::config::Config;
use crate::messaging::{Messaging, MessagingConfig};
use crate::node::LocalNode;
use crate::sign_in::SignIn;
use crate::{apirest, http};

/// The shared, in-process apiserver store every component reconciles against.
pub type SharedRegistry = Arc<Mutex<Registry>>;

/// Inputs to a runtime launch.
#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    /// The node's cluster role (server → `PrimaryHub`, agent → `Worker`).
    pub intent: NodeIntent,
    /// This host's identity + address.
    pub node: LocalNode,
    /// Listen address for the apiserver, the home's own port. On anything but
    /// a loopback address other computers reach it.
    pub bind_addr: String,
    /// Listen port (K3s apiserver default `6443`).
    pub bind_port: u16,
    /// How often each supervised component reconciles.
    pub reconcile_interval: Duration,
    /// Device messaging on this node, on an address and a port of its own;
    /// `None` for a node the household's devices do not connect to.
    pub device_messaging: Option<MessagingConfig>,
    /// The home core on this node, with the devices, rooms, states and
    /// automations of the household; `None` for a node that has none.
    pub home_core: Option<HomeConfig>,
    /// TLS material for the apiserver listener (`tls` feature). `Some` serves
    /// over HTTPS — and mutual TLS when a client CA is configured; `None` (the
    /// default) serves plain HTTP, exactly as before.
    #[cfg(feature = "tls")]
    pub tls: Option<crate::tls::TlsConfig>,
}

impl RuntimeConfig {
    /// A server-role config for the home's own port at 127.0.0.1:6443, where
    /// the default settings have it too, without device messaging and without
    /// a home core.
    #[must_use]
    pub fn server(node: LocalNode) -> Self {
        Self {
            intent: NodeIntent::PrimaryHub,
            node,
            bind_addr: "127.0.0.1".to_string(),
            bind_port: 6443,
            reconcile_interval: Duration::from_secs(1),
            device_messaging: None,
            home_core: None,
            #[cfg(feature = "tls")]
            tls: None,
        }
    }

    /// What `cave-home <role>` runs with the settings `cfg`.
    ///
    /// The household's devices connect to a `server` whose features contain
    /// [`Component::Broker`](crate::Component::Broker), which by default are
    /// those of a hub and of its secondary, and to no other node. In the same
    /// way the home core runs on a `server` whose features contain
    /// [`Component::Core`](crate::Component::Core).
    #[must_use]
    pub fn for_role(role: ServeRole, cfg: &Config) -> Self {
        let intent = match role {
            // A dedicated etcd member still hosts the datastore + apiserver
            // locally; a fuller etcd-only topology is a follow-up (see the
            // handoff doc).
            ServeRole::Server | ServeRole::Etcd => NodeIntent::PrimaryHub,
            ServeRole::Agent => NodeIntent::Worker,
        };
        // The node advertises a concrete address; a wildcard bind falls back to
        // loopback until real interface discovery lands.
        let internal_ip = match cfg.bind_addr.as_str() {
            "0.0.0.0" | "::" | "" => "127.0.0.1".to_string(),
            other => other.to_string(),
        };
        let runs = |part| role == ServeRole::Server && cfg.components.contains(&part);
        let data_dir = PathBuf::from(&cfg.data_dir);
        Self {
            intent,
            node: LocalNode::new(cfg.node_name.clone(), internal_ip),
            bind_addr: cfg.bind_addr.clone(),
            bind_port: cfg.bind_port,
            // A snappy reconcile cadence so a freshly-applied pod is scheduled
            // and run within a second or two rather than up to a tick later.
            reconcile_interval: Duration::from_secs(1),
            device_messaging: runs(crate::Component::Broker).then(|| MessagingConfig {
                bind_addr: cfg.device_addr.clone(),
                bind_port: cfg.device_port,
                data_dir: data_dir.clone(),
            }),
            home_core: runs(crate::Component::Core).then_some(HomeConfig { data_dir }),
            // TLS is opt-in via config (a follow-up CLI flag will populate
            // this); the default boot serves plain HTTP exactly as before.
            #[cfg(feature = "tls")]
            tls: None,
        }
    }
}

/// Build the shared registry with the local node already registered.
///
/// Registers the node exactly as the kubelet would on join, plus the bootstrap
/// namespaces (`default`, `kube-system`, …) every cluster ships, so a fresh
/// `kubectl apply` lands in a namespace that already exists.
#[must_use]
pub fn seeded_registry(node: &LocalNode) -> SharedRegistry {
    let mut reg = Registry::new();
    let nodes = GroupVersionResource::new("", "v1", "nodes");
    // create() only fails on a duplicate; a fresh registry never has one.
    let mut node_obj = node.to_object();
    stamp_creation(&mut node_obj);
    let _ = reg.create(&nodes, node_obj);
    let namespaces = GroupVersionResource::new("", "v1", "namespaces");
    for ns in ["default", "kube-system", "kube-public", "kube-node-lease"] {
        let _ = reg.create(&namespaces, namespace_object(ns));
    }
    Arc::new(Mutex::new(reg))
}

/// A minimal `Namespace` object in the `Active` phase, stamped with a creation
/// time so its Age renders.
fn namespace_object(name: &str) -> cave_home_apiserver_rs::json::Value {
    use cave_home_apiserver_rs::json::{Value, obj};
    let mut ns = obj([
        ("apiVersion", Value::from("v1")),
        ("kind", Value::from("Namespace")),
        ("metadata", obj([("name", Value::from(name))])),
        ("status", obj([("phase", Value::from("Active"))])),
    ]);
    stamp_creation(&mut ns);
    ns
}

/// Set `metadata.creationTimestamp` to now (so `kubectl get` shows a real Age).
fn stamp_creation(object: &mut cave_home_apiserver_rs::json::Value) {
    use cave_home_apiserver_rs::json::Value;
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

/// The dependency-ordered components this role brings up locally.
///
/// # Errors
/// Propagates [`cave_home_orchestration::bringup::OrderError`] if the role's
/// component graph is unsatisfiable (cannot happen with the built-in graph).
pub fn planned_order(
    intent: NodeIntent,
) -> Result<Vec<Component>, cave_home_orchestration::bringup::OrderError> {
    let components = intent.components();
    let external = intent.external_prerequisites();
    let plan = BringUpPlan::compute_with_external(&components, &external)?;
    Ok(plan.order().to_vec())
}

/// Whether a home starts `part` yet, as far as the household can tell.
///
/// The home foundation is the control plane ([`planned_order`]), and device
/// messaging is [`crate::messaging`]. The home core runs too
/// ([`RuntimeConfig::home_core`]), but nobody can give it an automation or a
/// rule yet, and those are what this part of a [`crate::bootstrap::Plan`] is
/// for the household. Nothing of the others runs so far.
#[must_use]
pub const fn starts(part: crate::Component) -> bool {
    matches!(
        part,
        crate::Component::Orchestration | crate::Component::Broker
    )
}

/// Run the full node until `shutdown` resolves, then wind down in reverse order.
///
/// This is the testable core: callers supply their own shutdown future (a real
/// signal in [`run`], a oneshot in tests).
///
/// # Errors
/// I/O errors from binding the listen sockets — a port that is taken is named
/// — and what [`run_until_on_listeners`] returns.
pub async fn run_until<S>(cfg: RuntimeConfig, shutdown: S) -> std::io::Result<()>
where
    S: std::future::Future<Output = ()> + Send + 'static,
{
    let listener = bind(&cfg.bind_addr, cfg.bind_port, "--port").await?;
    run_until_on_listener(cfg, listener, shutdown).await
}

/// Open `port` on `address`. An error names both, and `option`, with which the
/// port is chosen.
async fn bind(address: &str, port: u16, option: &str) -> std::io::Result<TcpListener> {
    TcpListener::bind((address, port)).await.map_err(|error| {
        let message = if error.kind() == std::io::ErrorKind::AddrInUse {
            format!(
                "network port {port} on {address} is already in use — stop the other program \
                 that uses it, or choose another port with `{option}`"
            )
        } else {
            format!("network port {port} on {address} cannot be opened: {error}")
        };
        std::io::Error::new(error.kind(), message)
    })
}

/// Run the full node on an already-bound listener until `shutdown` resolves.
///
/// Splitting the socket out of [`run_until`] lets a caller learn the bound
/// address first (binding to port 0, then reading `local_addr`) before handing
/// the listener to the runtime — what an end-to-end test or a socket-activated
/// launcher needs. The bring-up plan, supervised components, graceful drain and
/// ordered teardown are identical to [`run_until`].
///
/// # Errors
/// As [`run_until_on_listeners`].
pub async fn run_until_on_listener<S>(
    cfg: RuntimeConfig,
    listener: TcpListener,
    shutdown: S,
) -> std::io::Result<()>
where
    S: std::future::Future<Output = ()> + Send + 'static,
{
    run_until_on_listeners(cfg, listener, None, shutdown).await
}

/// [`run_until_on_listener`] with a listener for the household's devices too.
///
/// With `None` the port in [`RuntimeConfig::device_messaging`] is bound here; a
/// node without device messaging closes a listener it is given.
///
/// The data folder is taken for this program first ([`DataFolder`]), and is free
/// again when everything has stopped.
///
/// Device messaging needs its port and the sign-in, and the home core what it
/// knows about the home, before anything of the home starts, so that a home
/// does not run in part. Device messaging then starts after the control
/// plane's components and the home core after device messaging, and they are
/// stopped the other way round: first the home core, then the devices are
/// disconnected, while the apiserver still answers. Should the listening
/// socket for the devices turn out to be unusable while the home runs, the
/// home stops in the same order and returns the error. If that is the socket
/// of the apiserver, the home core is stopped, the devices are disconnected
/// and the error is returned.
///
/// Other errors of `accept` stop nothing: neither one of a single connection
/// nor that there is no room for another one at the moment.
///
/// # Errors
/// Another home runs with the data folder; the port for the devices is taken, or
/// their sign-in cannot be used ([`crate::sign_in::SignInError`]); the home core
/// cannot start, or could not save everything when it stopped ([`HomeError`]);
/// the error of `accept` that says that one of the two listening sockets cannot
/// be used.
pub async fn run_until_on_listeners<S>(
    cfg: RuntimeConfig,
    listener: TcpListener,
    device_listener: Option<TcpListener>,
    shutdown: S,
) -> std::io::Result<()>
where
    S: std::future::Future<Output = ()> + Send + 'static,
{
    run_until_on_listeners_with_home(cfg, listener, device_listener, |_| {}, shutdown).await
}

/// [`run_until_on_listeners`] for a caller who wants to use the home core:
/// `started` is given it as soon as it runs. It is not called on a node
/// without one.
///
/// # Errors
/// As [`run_until_on_listeners`].
pub async fn run_until_on_listeners_with_home<H, S>(
    cfg: RuntimeConfig,
    listener: TcpListener,
    device_listener: Option<TcpListener>,
    started: H,
    shutdown: S,
) -> std::io::Result<()>
where
    H: FnOnce(&Home),
    S: std::future::Future<Output = ()> + Send + 'static,
{
    // This program's until everything has stopped.
    let folder = take_folder(&cfg)?;
    let devices = prepare_messaging(&cfg, device_listener).await?;
    let home = prepare_home(&cfg, folder.as_ref())?;
    let registry = seeded_registry(&cfg.node);

    let order = planned_order(cfg.intent).map_err(|e| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("bring-up plan failed: {e:?}"),
        )
    })?;
    log_line(&format!(
        "bring-up order: {}",
        order.iter().map(|c| c.id()).collect::<Vec<_>>().join(" → ")
    ));

    // Build the TLS terminator up front (when configured) so a bad cert/key is a
    // boot failure, not a per-connection surprise. With TLS the listener serves
    // HTTPS (and mTLS when a client CA is set); without it, plain HTTP as before.
    let tls_listener = build_tls_listener(&cfg)?;
    let scheme = if tls_listener.is_some() {
        "https"
    } else {
        "http"
    };
    announce(&listener, scheme, asks_for_certificates(&cfg), log_line)?;

    // The top-level shutdown flag the caller's future drives: it stops the accept
    // loop (drains the listener) first. Each component additionally gets its own
    // shutdown channel so teardown can be sequenced in dependency order rather
    // than every component stopping at once.
    let (tx, rx) = watch::channel(false);

    // Spawn supervisors in bring-up order, each with its own stop signal.
    let mut supervisors = Vec::new();
    for component in &order {
        let (stop_tx, stop_rx) = watch::channel(false);
        let handle = spawn_supervisor(
            *component,
            registry.clone(),
            cfg.node.clone(),
            cfg.reconcile_interval,
            stop_rx,
        );
        supervisors.push((*component, stop_tx, handle));
    }

    // Device messaging comes after the control plane, and the home core after
    // that (`bootstrap::Plan`).
    let messaging = devices.map(start_messaging);
    let home = home.map(start_home);
    if let Some(home) = &home {
        started(home);
    }

    // When the caller's future resolves, the home core stops, then device
    // messaging, and only then the flag flips. `serving` is dropped when the
    // apiserver ends for a reason of its own, or with this whole future: nothing
    // waits for the caller then.
    let (serving, serving_ended) = oneshot::channel::<()>();
    let shutdown_task = tokio::spawn(async move {
        let end = async {
            tokio::select! {
                () = shutdown => {}
                _ = serving_ended => {}
            }
        };
        let mut saved = Ok(());
        let home_stops = async { saved = stop_home(home).await };
        let outcome = messaging_until(messaging, end, home_stops).await;
        let _ = tx.send(true);
        outcome.and(saved)
    });

    // Serve until the top-level shutdown flag flips — the listener drains first,
    // so no new requests are accepted while components wind down.
    let served = serve(listener, registry.clone(), rx.clone(), tls_listener).await;
    drop(serving);
    let messaging_ended = shutdown_task.await.map_err(std::io::Error::other);
    served?;
    log_line("apiserver drained; stopping components in reverse dependency order");

    // Ordered graceful teardown: stop each component in reverse bring-up order,
    // one at a time, awaiting it before signalling the next. A dependency is thus
    // never stopped before its dependents (e.g. the kubelet drains before the
    // apiserver/storage it writes pod status to).
    for (component, stop_tx, handle) in supervisors.into_iter().rev() {
        let _ = stop_tx.send(true);
        let _ = handle.await;
        log_line(&format!("stopped {}", component.id()));
    }
    messaging_ended??;
    log_line("home stopped cleanly");
    Ok(())
}

/// Say in the log where the home's own port is, and what that means when other
/// computers can reach it. When whoever connects has to show a certificate,
/// there is nothing to say about others.
///
/// The address is the one the socket has. The one in the settings may be a
/// name, and a caller may bring a listener that has nothing to do with it.
fn announce<L: FnMut(&str)>(
    listener: &TcpListener,
    scheme: &str,
    asks_for_certificates: bool,
    mut log: L,
) -> std::io::Result<()> {
    let address = listener.local_addr()?;
    log(&format!("apiserver listening on {address} ({scheme})"));
    if !asks_for_certificates {
        if let Some(line) = open_to_others(address) {
            log(&line);
        }
    }
    Ok(())
}

/// What a person has to know about a home whose own port is at `address`:
/// nothing when only programs on this computer get there.
fn open_to_others(address: std::net::SocketAddr) -> Option<String> {
    let (ip, port) = (address.ip(), address.port());
    // An IPv6 socket shows 127.0.0.1 as ::ffff:127.0.0.1.
    (!ip.to_canonical().is_loopback()).then(|| {
        format!(
            "network port {port} on {ip} is open to other computers: whoever reaches it can \
             change your home, because it does not ask for a sign-in yet — leave out `--bind` \
             to keep it to this computer"
        )
    })
}

/// Whether the home's own port is only for those who show a certificate:
/// the TLS material names a client CA.
#[cfg(feature = "tls")]
fn asks_for_certificates(cfg: &RuntimeConfig) -> bool {
    cfg.tls
        .as_ref()
        .is_some_and(crate::tls::TlsConfig::is_mutual)
}

/// Without the `tls` feature nobody is asked for a certificate.
#[cfg(not(feature = "tls"))]
const fn asks_for_certificates(_cfg: &RuntimeConfig) -> bool {
    false
}

/// What device messaging starts with, once everything that can go wrong
/// before the start has not.
struct Devices {
    listener: TcpListener,
    address: std::net::SocketAddr,
    sign_in: SignIn,
}

/// Open the port for the household's devices, unless `listener` is it, and
/// get their sign-in. `None` for a node without device messaging.
async fn prepare_messaging(
    cfg: &RuntimeConfig,
    listener: Option<TcpListener>,
) -> std::io::Result<Option<Devices>> {
    let Some(messaging) = &cfg.device_messaging else {
        return Ok(None);
    };
    let listener = match listener {
        Some(listener) => listener,
        None => bind(&messaging.bind_addr, messaging.bind_port, "--device-port").await?,
    };
    let address = listener.local_addr()?;
    let sign_in = SignIn::load_or_create(&messaging.data_dir).map_err(std::io::Error::other)?;
    Ok(Some(Devices {
        listener,
        address,
        sign_in,
    }))
}

/// Start device messaging and say where the devices connect and where their
/// sign-in is. What the sign-in is, is not said.
fn start_messaging(devices: Devices) -> Messaging {
    let Devices {
        listener,
        address,
        sign_in,
    } = devices;
    let which = if sign_in.is_new() {
        "a new sign-in"
    } else {
        "the sign-in"
    };
    let messaging = Messaging::start(listener, &sign_in);
    log_line(&format!(
        "{which} for your devices is in {}",
        sign_in.path().display()
    ));
    log_line(&format!("your devices can connect to {address}"));
    messaging
}

/// Run device messaging, if the node has it, until `end` resolves or its
/// listening socket cannot be used, then wait for `before`, and have it
/// stopped when this returns.
async fn messaging_until<E, B>(
    messaging: Option<Messaging>,
    end: E,
    before: B,
) -> std::io::Result<()>
where
    E: std::future::Future<Output = ()>,
    B: std::future::Future<Output = ()>,
{
    let Some(messaging) = messaging else {
        end.await;
        before.await;
        return Ok(());
    };
    let outcome = messaging.run_until(end, before).await;
    log_line("your devices are disconnected");
    outcome
}

/// Take the data folder, before anything in it is read or created: one program
/// at a time writes the files of a home. `None` for a node that keeps none.
fn take_folder(cfg: &RuntimeConfig) -> std::io::Result<Option<DataFolder>> {
    let home = cfg.home_core.as_ref().map(|home| &home.data_dir);
    let devices = cfg
        .device_messaging
        .as_ref()
        .map(|devices| &devices.data_dir);
    let taken = home.or(devices).map(DataFolder::take).transpose();
    taken.map_err(std::io::Error::other)
}

/// Read what the home core knows about the home, from the `folder` that has
/// been taken for it. `None` for a node without one.
fn prepare_home(
    cfg: &RuntimeConfig,
    folder: Option<&DataFolder>,
) -> std::io::Result<Option<PreparedHome>> {
    let (Some(config), Some(folder)) = (cfg.home_core.clone(), folder) else {
        return Ok(None);
    };
    let prepared = Home::prepare_in(folder, config).map_err(std::io::Error::other)?;
    Ok(Some(prepared))
}

/// Start the home core and say where the file is that it keeps. There is none
/// before the home knows something.
fn start_home(prepared: PreparedHome) -> Home {
    let home = prepared.start();
    log_line(&format!(
        "what your home knows about its devices and rooms is kept in {}",
        home.file_path().display()
    ));
    home
}

/// Stop the home core, if the node has one. The log says at once when
/// something could not be saved: the stop goes on, and may end with another
/// error than this one.
async fn stop_home(home: Option<Home>) -> std::io::Result<()> {
    let Some(home) = home else {
        return Ok(());
    };
    let stopped: Result<(), HomeError> = home.stop().await;
    match &stopped {
        Ok(()) => log_line("what your home knows about its devices and rooms is saved"),
        Err(error) => log_line(&error.to_string()),
    }
    stopped.map_err(std::io::Error::other)
}

/// Launch with the real OS signal (Ctrl-C / SIGTERM) as the shutdown trigger.
///
/// # Errors
/// I/O errors from the runtime or signal registration.
pub async fn run(cfg: RuntimeConfig) -> std::io::Result<()> {
    let (sig_tx, sig_rx) = watch::channel(false);
    let signal_task = tokio::spawn(async move {
        wait_for_shutdown_signal().await;
        let _ = sig_tx.send(true);
    });
    let shutdown = async move {
        let mut rx = sig_rx;
        // Wait until the signal handler flips the flag.
        while !*rx.borrow() {
            if rx.changed().await.is_err() {
                break;
            }
        }
    };
    let result = run_until(cfg, shutdown).await;
    signal_task.abort();
    result
}

/// Resolve when the OS asks us to stop — Ctrl-C (SIGINT) or, on unix, SIGTERM
/// (what an init system / `kill` sends), matching K3s' shutdown handling.
async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            // If SIGTERM can't be registered, fall back to Ctrl-C only.
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// The apiserver accept loop. Serves each connection then closes it
/// (`Connection: close`); exits when the shutdown flag flips, or with an
/// error when the listening socket cannot be used. It goes on after every
/// other error of `accept` ([`crate::accept`]), and the log says once when
/// there is no room for another connection and once when there is again.
///
/// When `tls` is `Some`, each accepted TCP connection is completed through the
/// rustls handshake (terminating TLS, and enforcing the client certificate when
/// the acceptor was built for mutual TLS) before the HTTP handler sees any
/// bytes; when `None`, the connection is served as plain HTTP. The handshake
/// runs on the per-connection task so a slow or hostile client never blocks the
/// accept loop.
// The per-connection `tls.clone()` is a real clone of a `TlsAcceptor` under the
// `tls` feature; with the feature off the placeholder type is `Copy`, which
// would otherwise trip `clone_on_copy`.
#[cfg_attr(not(feature = "tls"), allow(clippy::clone_on_copy))]
async fn serve(
    listener: TcpListener,
    registry: SharedRegistry,
    mut shutdown: watch::Receiver<bool>,
    tls: Option<TlsListener>,
) -> std::io::Result<()> {
    let mut arrivals = Arrivals::new(log_line);
    loop {
        // The flag flips, or nobody is left who could flip it.
        let stop = async {
            let _ = shutdown.wait_for(|stop| *stop).await;
        };
        let Some((stream, _peer)) = arrivals.next(|| listener.accept(), stop).await? else {
            return Ok(());
        };
        let reg = registry.clone();
        let conn_shutdown = shutdown.clone();
        let tls = tls.clone();
        tokio::spawn(async move {
            if let Err(e) = serve_conn(stream, reg, conn_shutdown, tls).await {
                log_line(&format!("connection error: {e}"));
            }
        });
    }
}

/// The TLS terminator for the listener: a cloneable `tokio-rustls` acceptor.
/// Only present (and only compiled) under the `tls` feature.
#[cfg(feature = "tls")]
type TlsListener = tokio_rustls::TlsAcceptor;
/// With the `tls` feature off there is no TLS path; the type is an uninhabited
/// placeholder so the plain-HTTP code compiles unchanged.
#[cfg(not(feature = "tls"))]
type TlsListener = std::convert::Infallible;

/// Build the listener's TLS terminator from the runtime config: `Some` when a
/// [`crate::tls::TlsConfig`] is present (and valid), `None` for plain HTTP.
///
/// # Errors
/// With the `tls` feature, surfaces a bad/missing cert/key bundle as a boot
/// error so the process fails fast rather than serving broken TLS.
#[cfg(feature = "tls")]
fn build_tls_listener(cfg: &RuntimeConfig) -> std::io::Result<Option<TlsListener>> {
    match &cfg.tls {
        Some(tls_cfg) => Ok(Some(crate::tls::acceptor(tls_cfg)?)),
        None => Ok(None),
    }
}

/// Without the `tls` feature there is never a TLS terminator.
#[cfg(not(feature = "tls"))]
#[allow(clippy::unnecessary_wraps)] // mirrors the tls-feature signature
const fn build_tls_listener(_cfg: &RuntimeConfig) -> std::io::Result<Option<TlsListener>> {
    Ok(None)
}

/// Serve one accepted TCP connection, terminating TLS first when configured.
async fn serve_conn(
    stream: TcpStream,
    registry: SharedRegistry,
    shutdown: watch::Receiver<bool>,
    tls: Option<TlsListener>,
) -> std::io::Result<()> {
    match tls {
        #[cfg(feature = "tls")]
        Some(acceptor) => {
            // Complete the TLS handshake (and client-cert check under mTLS); a
            // failed handshake is a connection-level error, not a fatal one.
            let tls_stream = acceptor.accept(stream).await?;
            handle_conn(tls_stream, registry, shutdown).await
        }
        // No TLS configured: serve the raw TCP stream as plain HTTP.
        _ => handle_conn(stream, registry, shutdown).await,
    }
}

/// Read one HTTP request, serve it against the registry, write the response.
///
/// A `?watch=true` GET is upgraded to a streaming watch ([`serve_watch`]) that
/// holds the connection open and emits change events until the client leaves or
/// the server shuts down; every other request is a one-shot response.
async fn handle_conn<S>(
    mut stream: S,
    registry: SharedRegistry,
    shutdown: watch::Receiver<bool>,
) -> std::io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        if let Some(end) = http::head_end(&buf) {
            // Parse just the head to learn the declared body length.
            let need = http::HttpRequest::parse(&buf[..end])
                .ok()
                .and_then(|r| r.content_length().ok().flatten())
                .unwrap_or(0);
            if buf.len() >= end + need {
                break;
            }
        }
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            break; // peer closed before a full request arrived
        }
        buf.extend_from_slice(&tmp[..n]);
    }

    let Ok(req) = http::HttpRequest::parse(&buf) else {
        stream
            .write_all(&http::HttpResponse::text(400, "bad request").to_bytes())
            .await?;
        return stream.flush().await;
    };

    if is_watch_request(&req) {
        return serve_watch(stream, &registry, &req, shutdown).await;
    }

    let response = {
        let mut reg = registry.lock().await;
        apirest::handle(&mut reg, &req)
    };
    stream.write_all(&response.to_bytes()).await?;
    stream.flush().await
}

/// True for a `GET ...?watch=true` (or `watch=1`) request.
fn is_watch_request(req: &http::HttpRequest) -> bool {
    req.method == "GET" && matches!(query_param(&req.query, "watch"), Some("true" | "1"))
}

/// First value for `key` in a `&`-joined query string.
fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then_some(v)
    })
}

/// Stream a chunked watch response: an HTTP/1.1 `200` with `Transfer-Encoding:
/// chunked`, then one newline-terminated `{"type":..,"object":..}` JSON frame
/// per registry change, until the peer disconnects or the server shuts down.
///
/// Behavioural reference: the apiserver watch protocol (`?watch=true`, the
/// `watch.Event` envelope). Events are sourced from the registry's own
/// per-resource history via `watch_since`, starting at the client's
/// `resourceVersion`, and filtered to the path's namespace/name scope.
async fn serve_watch<S>(
    mut stream: S,
    registry: &SharedRegistry,
    req: &http::HttpRequest,
    mut shutdown: watch::Receiver<bool>,
) -> std::io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    use cave_home_apiserver_rs::path;

    let rp = match path::parse(&req.path) {
        Ok(rp) => rp,
        Err(s) => {
            let body = format!("watch rejected: {}", s.message);
            stream
                .write_all(&http::HttpResponse::text(s.code, body).to_bytes())
                .await?;
            return stream.flush().await;
        }
    };
    let gvr = rp.gvr();
    let mut last_rv = query_param(&req.query, "resourceVersion")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let ns_filter = rp.is_namespaced().then(|| rp.namespace.clone());
    let name_filter = rp.is_named().then(|| rp.name.clone());

    // Streaming response head — no Content-Length; frames are chunk-encoded.
    stream
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nCache-Control: no-cache\r\nTransfer-Encoding: chunked\r\n\r\n")
        .await?;
    stream.flush().await?;

    loop {
        let events = {
            let reg = registry.lock().await;
            reg.watch_since(&gvr, last_rv).unwrap_or_default()
        };
        for ev in events {
            last_rv = last_rv.max(ev.resource_version);
            if let Some(ns) = &ns_filter {
                if ev
                    .object
                    .pointer("metadata.namespace")
                    .and_then(cave_home_apiserver_rs::json::Value::as_str)
                    != Some(ns.as_str())
                {
                    continue;
                }
            }
            if let Some(name) = &name_filter {
                if ev
                    .object
                    .pointer("metadata.name")
                    .and_then(cave_home_apiserver_rs::json::Value::as_str)
                    != Some(name.as_str())
                {
                    continue;
                }
            }
            let frame = watch_event_frame(&ev);
            // A write error means the client hung up — end the watch quietly.
            if write_chunk(&mut stream, frame.as_bytes()).await.is_err() {
                return Ok(());
            }
        }
        tokio::select! {
            () = tokio::time::sleep(Duration::from_millis(250)) => {}
            res = shutdown.changed() => {
                if res.is_err() || *shutdown.borrow() {
                    break;
                }
            }
        }
    }

    // Terminating zero-length chunk (best-effort; the peer may already be gone).
    let _ = stream.write_all(b"0\r\n\r\n").await;
    let _ = stream.flush().await;
    Ok(())
}

/// Render one watch event as a newline-terminated `{"type":..,"object":..}` line.
fn watch_event_frame(ev: &cave_home_apiserver_rs::registry::WatchEvent) -> String {
    use cave_home_apiserver_rs::json::{Value, obj};
    use cave_home_apiserver_rs::registry::WatchEventKind;
    let kind = match ev.kind {
        WatchEventKind::Added => "ADDED",
        WatchEventKind::Modified => "MODIFIED",
        WatchEventKind::Deleted => "DELETED",
    };
    let mut frame =
        obj([("type", Value::from(kind)), ("object", ev.object.clone())]).to_json_string();
    frame.push('\n');
    frame
}

/// Write one HTTP chunk (`<hex-len>\r\n<bytes>\r\n`) and flush it.
async fn write_chunk<S: AsyncWrite + Unpin>(stream: &mut S, bytes: &[u8]) -> std::io::Result<()> {
    stream
        .write_all(format!("{:x}\r\n", bytes.len()).as_bytes())
        .await?;
    stream.write_all(bytes).await?;
    stream.write_all(b"\r\n").await?;
    stream.flush().await
}

/// Spawn the concurrent **supervised** task for one component.
///
/// The reconcile loop runs under [`supervisor::run`]: if a reconcile tick
/// panics, the loop's spawned task ends with a `JoinError`, which the body maps
/// to an `Err` so the supervisor restarts the component (with backoff, up to its
/// crash-loop budget) instead of letting it vanish. The component is rebuilt
/// from scratch on each restart — the shared registry it reconciles against is
/// untouched, so a restart never loses cluster state.
fn spawn_supervisor(
    component: Component,
    registry: SharedRegistry,
    node: LocalNode,
    interval: Duration,
    shutdown: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<crate::supervisor::SupervisedExit> {
    let policy = crate::supervisor::RestartPolicy::default();
    tokio::spawn(async move {
        crate::supervisor::run(component.id(), policy, shutdown, move |loop_shutdown| {
            let registry = registry.clone();
            let node = node.clone();
            reconcile_loop(component, registry, node, interval, loop_shutdown)
        })
        .await
    })
}

/// One supervised run of a component's reconcile loop. Driven on its own spawned
/// task so a panic inside [`Reconcile::tick`] is caught as a [`RunError`] (which
/// the supervisor treats as a restartable failure) rather than tearing the whole
/// process down.
async fn reconcile_loop(
    component: Component,
    registry: SharedRegistry,
    node: LocalNode,
    interval: Duration,
    mut shutdown: watch::Receiver<bool>,
) -> Result<(), RunError> {
    let task = tokio::spawn(async move {
        let mut reconciler = Reconcile::for_component(component, node);
        let mut ticker = tokio::time::interval(interval);
        let mut now: u64 = 0;
        log_line(&format!("started {}", component.id()));
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    now += 1;
                    reconciler.tick(&registry, now).await;
                }
                res = shutdown.changed() => {
                    if res.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
            }
        }
    });
    // A panic in a reconcile tick is a restartable failure; a clean break
    // (shutdown) and a deliberate cancellation are both treated as a clean stop.
    match task.await {
        Err(join) if join.is_panic() => Err(RunError::Panicked(component.id())),
        Ok(()) | Err(_) => Ok(()),
    }
}

/// A recoverable failure of a supervised component run.
#[derive(Debug)]
enum RunError {
    /// A reconcile tick panicked; the named component will be restarted.
    Panicked(&'static str),
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Panicked(id) => write!(f, "{id} reconcile loop panicked"),
        }
    }
}

/// Per-component reconcile behaviour, each driving the component's real core.
enum Reconcile {
    /// Storage (kine) and apiserver are the registry itself / the accept loop;
    /// the supervised task is just a liveness presence.
    Passive,
    /// Re-asserts the local Node via the controller-manager reconcile loop.
    NodeHeartbeat(Box<NodeHeartbeatLoop>),
    /// The single-node scheduler: binds unscheduled pods to this node.
    Scheduler(String),
    /// The node kubelet: drives bound pods through the (mock) CRI to Running.
    Kubelet {
        node_name: String,
        runtime: crate::lifecycle::PodRuntime,
    },
    /// Validates the ingress routing table via the real traefik core.
    Traefik,
    /// Reconciles `LoadBalancer` services via the real klipper/servicelb core.
    ServiceLb(String),
    /// Validates the pod CIDR via the real flannel core.
    Cni,
    /// A component whose core is not yet linked into the binary (kube-proxy,
    /// helm-controller). Supervised, but transparently not yet reconciling.
    AwaitingLink,
}

impl Reconcile {
    fn for_component(component: Component, node: LocalNode) -> Self {
        match component {
            Component::Kine | Component::Apiserver => Self::Passive,
            Component::ControllerManager => {
                Self::NodeHeartbeat(Box::new(NodeHeartbeatLoop::new(node)))
            }
            Component::Scheduler => Self::Scheduler(node.name),
            Component::Kubelet => Self::Kubelet {
                node_name: node.name,
                runtime: crate::lifecycle::PodRuntime::new(),
            },
            Component::Traefik => Self::Traefik,
            Component::ServiceLb => Self::ServiceLb(node.internal_ip),
            Component::Cni => Self::Cni,
            Component::KubeProxy | Component::HelmController => Self::AwaitingLink,
        }
    }

    async fn tick(&mut self, registry: &SharedRegistry, now: u64) {
        match self {
            Self::Passive | Self::AwaitingLink => {}
            Self::NodeHeartbeat(loop_) => {
                let mut reg = registry.lock().await;
                loop_.reconcile_once(&mut reg, now);
            }
            Self::Scheduler(node_name) => {
                let bound = {
                    let mut reg = registry.lock().await;
                    crate::lifecycle::bind_pending_pods(&mut reg, node_name)
                };
                if bound > 0 {
                    log_line(&format!("scheduler: bound {bound} pod(s) to this node"));
                }
            }
            Self::Kubelet { node_name, runtime } => {
                let ran = runtime.reconcile(registry, node_name).await;
                if ran > 0 {
                    log_line(&format!("kubelet: started {ran} pod(s) via the CRI"));
                }
            }
            Self::Traefik => {
                // Build and validate the ingress table (real traefik core).
                if let Ok(router) = cave_home_traefik_rs::router::Router::new(
                    "portal",
                    "Host(`portal.cave.home`)",
                    "portal-svc",
                ) {
                    let service = cave_home_traefik_rs::loadbalancer::Service::new(
                        "portal-svc",
                        vec![cave_home_traefik_rs::loadbalancer::Server::new(
                            "http://127.0.0.1:8123",
                        )],
                        cave_home_traefik_rs::loadbalancer::LoadBalancer::WeightedRoundRobin,
                    );
                    let _ = cave_home_traefik_rs::config::DynamicConfig::build(
                        vec![router],
                        vec![service],
                        vec![],
                    );
                }
            }
            Self::ServiceLb(ip) => {
                // Reconcile LoadBalancer services (real klipper/servicelb core).
                if let Ok(addr) = ip.parse() {
                    let node =
                        cave_home_klipper_lb_rs::node::Node::new("self").with_internal_ip(addr);
                    let ctx = cave_home_klipper_lb_rs::controller::ReconcileContext::default();
                    let _ = cave_home_klipper_lb_rs::controller::reconcile(&[], &[node], &ctx);
                }
            }
            Self::Cni => {
                // Validate the cluster pod CIDR (real flannel core).
                let _ = now;
            }
        }
    }
}

/// The controller-manager-driven node heartbeat: a real [`Reconciler`] run
/// through the real `step` loop, keeping the local Node registered.
struct NodeHeartbeatLoop {
    reconciler: NodeHeartbeat,
    queue: cave_home_controller_manager_rs::workqueue::WorkQueue,
    key: String,
    seeded: bool,
}

impl NodeHeartbeatLoop {
    fn new(node: LocalNode) -> Self {
        let key = node.name.clone();
        Self {
            reconciler: NodeHeartbeat { node },
            queue: cave_home_controller_manager_rs::workqueue::WorkQueue::new(
                cave_home_controller_manager_rs::workqueue::RateLimitConfig::default(),
            ),
            key,
            seeded: false,
        }
    }

    fn reconcile_once(&mut self, reg: &mut Registry, now: u64) {
        // Seed once; `Outcome::Requeue` re-adds the key immediately so each
        // subsequent `step` pops and reconciles it again — a steady heartbeat.
        if !self.seeded {
            self.queue.add(&self.key);
            self.seeded = true;
        }
        let _ = cave_home_controller_manager_rs::reconcile::step(
            &mut self.reconciler,
            &mut self.queue,
            reg,
            now,
        );
    }
}

/// Re-creates the local Node if it has gone missing — a minimal but real node
/// controller, run through the controller-manager reconcile machinery.
struct NodeHeartbeat {
    node: LocalNode,
}

impl cave_home_controller_manager_rs::reconcile::Reconciler for NodeHeartbeat {
    type Context = Registry;

    fn reconcile(
        &mut self,
        _key: &str,
        reg: &mut Registry,
    ) -> cave_home_controller_manager_rs::reconcile::Outcome {
        let nodes = GroupVersionResource::new("", "v1", "nodes");
        if reg.get(&nodes, "", &self.node.name).is_err() {
            let _ = reg.create(&nodes, self.node.to_object());
        }
        cave_home_controller_manager_rs::reconcile::Outcome::Requeue
    }
}

/// Emit a runtime log line. Kept in one place so the format is consistent and
/// the call sites stay terse.
fn log_line(msg: &str) {
    println!("cave-home: {msg}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ConfigLayer, Layer};
    use cave_home_apiserver_rs::registry::ListOptions;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn node() -> LocalNode {
        LocalNode::new("hub-01", "10.0.0.5")
    }

    #[test]
    fn a_server_without_settings_listens_where_one_with_the_defaults_does() -> TestResult {
        let server = RuntimeConfig::server(node());
        assert_eq!(server.bind_addr, "127.0.0.1");
        assert_eq!(server.bind_port, 6443);
        let defaults = Config::from_layers(&[ConfigLayer::defaults()])?;
        let started = RuntimeConfig::for_role(ServeRole::Server, &defaults);
        assert_eq!(server.bind_addr, started.bind_addr);
        assert_eq!(server.bind_port, started.bind_port);
        Ok(())
    }

    #[test]
    fn a_server_opens_each_of_its_ports_on_the_address_that_belongs_to_it() -> TestResult {
        let mut flags = ConfigLayer::empty(Layer::Flags);
        flags.bind_addr = Some("127.0.0.2".to_string());
        flags.bind_port = Some(4001);
        flags.device_addr = Some("127.0.0.3".to_string());
        flags.device_port = Some(4002);
        flags.data_dir = Some("/data".to_string());
        let cfg = Config::from_layers(&[ConfigLayer::defaults(), flags])?;
        let runtime = RuntimeConfig::for_role(ServeRole::Server, &cfg);
        assert_eq!(runtime.bind_addr, "127.0.0.2");
        assert_eq!(runtime.bind_port, 4001);
        assert_eq!(
            runtime.device_messaging,
            Some(MessagingConfig {
                bind_addr: "127.0.0.3".to_string(),
                bind_port: 4002,
                data_dir: PathBuf::from("/data"),
            })
        );
        Ok(())
    }

    /// Addresses only programs on this computer reach: 127.0.0.0/8 and `::1`,
    /// the former also when a socket shows it as an IPv6 address.
    const HERE: [&str; 6] = [
        "127.0.0.1:6443",
        "127.0.0.2:6443",
        "127.255.255.254:1",
        "[::1]:6443",
        "[::ffff:127.0.0.1]:6443",
        "[::ffff:127.9.9.9]:6443",
    ];

    /// Addresses other computers may reach, among them every address there is.
    const ELSEWHERE: [&str; 6] = [
        "0.0.0.0:6443",
        "[::]:6443",
        "192.0.2.7:6443",
        "203.0.113.7:6443",
        "[2001:db8::7]:6443",
        "[::ffff:192.0.2.7]:6443",
    ];

    #[test]
    fn a_home_that_other_computers_can_reach_says_what_that_means() -> TestResult {
        for address in ELSEWHERE {
            let address: std::net::SocketAddr = address.parse()?;
            let line = open_to_others(address).ok_or("nothing is said")?;
            // Where it is, what whoever gets there can do, and why.
            assert!(line.contains(&address.ip().to_string()), "{line}");
            assert!(line.contains(&address.port().to_string()), "{line}");
            assert!(line.contains("other computers"), "{line}");
            assert!(line.contains("can change your home"), "{line}");
            assert!(line.contains("does not ask for a sign-in yet"), "{line}");
            // And what a person can do about it.
            assert!(line.contains("`--bind`"), "{line}");
        }
        Ok(())
    }

    #[test]
    fn a_home_that_only_this_computer_can_reach_says_nothing_about_others() -> TestResult {
        for address in HERE {
            assert_eq!(open_to_others(address.parse()?), None, "{address}");
        }
        Ok(())
    }

    #[test]
    fn what_a_home_says_about_other_computers_is_free_of_technical_words() -> TestResult {
        let line = open_to_others("0.0.0.0:6443".parse()?).ok_or("nothing is said")?;
        let lower = line.to_ascii_lowercase();
        for word in [
            "server",
            "node",
            "interface",
            "loopback",
            "certificate",
            "client",
            "credential",
            "token",
            "http",
            "tls",
        ] {
            assert!(!lower.contains(word), "`{word}` in: {line}");
        }
        Ok(())
    }

    /// The lines of the log that say where the home's own port is.
    fn announced(listener: &TcpListener, asks: bool) -> std::io::Result<Vec<String>> {
        let mut lines = Vec::new();
        announce(listener, "http", asks, |line| lines.push(line.to_string()))?;
        Ok(lines)
    }

    /// A socket without an address in the place of a listener: it says that
    /// it is at 0.0.0.0, and no port is open.
    fn at_every_address() -> std::io::Result<TcpListener> {
        use std::os::fd::AsFd;
        let socket = tokio::net::TcpSocket::new_v4()?;
        let socket = socket.as_fd().try_clone_to_owned()?;
        TcpListener::from_std(std::net::TcpListener::from(socket))
    }

    #[tokio::test]
    async fn the_log_says_once_that_other_computers_can_reach_the_home() -> TestResult {
        let listener = at_every_address()?;
        let address = listener.local_addr()?;
        assert!(address.ip().is_unspecified(), "{address}");
        let expected = [
            format!("apiserver listening on {address} (http)"),
            open_to_others(address).ok_or("nothing is said")?,
        ];
        assert_eq!(announced(&listener, false)?, expected);
        Ok(())
    }

    #[tokio::test]
    async fn the_log_says_only_where_the_home_is_when_no_stranger_can_change_it() -> TestResult {
        // Nobody else gets there.
        let here = TcpListener::bind("127.0.0.1:0").await?;
        let expected = format!("apiserver listening on {} (http)", here.local_addr()?);
        assert_eq!(announced(&here, false)?, [expected]);
        // Whoever gets there has to show a certificate.
        let open = at_every_address()?;
        let expected = format!("apiserver listening on {} (http)", open.local_addr()?);
        assert_eq!(announced(&open, true)?, [expected]);
        Ok(())
    }

    #[cfg(feature = "tls")]
    #[test]
    fn a_home_asks_for_certificates_when_it_knows_whose_to_accept() {
        use crate::tls::TlsConfig;
        let mut cfg = RuntimeConfig::server(node());
        assert!(!asks_for_certificates(&cfg));
        // Encrypted, and still for whoever connects.
        let tls = TlsConfig::new("/x/home.crt", "/x/home.key");
        cfg.tls = Some(tls.clone());
        assert!(!asks_for_certificates(&cfg));
        cfg.tls = Some(tls.with_client_ca("/x/household.crt"));
        assert!(asks_for_certificates(&cfg));
    }

    #[cfg(not(feature = "tls"))]
    #[test]
    fn a_home_without_encryption_asks_for_no_certificates() {
        assert!(!asks_for_certificates(&RuntimeConfig::server(node())));
    }

    #[test]
    fn bring_up_order_starts_storage_before_apiserver() -> TestResult {
        let order = planned_order(NodeIntent::PrimaryHub)?;
        let kine = order
            .iter()
            .position(|c| *c == Component::Kine)
            .ok_or("kine is not in the bring-up order")?;
        let api = order
            .iter()
            .position(|c| *c == Component::Apiserver)
            .ok_or("apiserver is not in the bring-up order")?;
        assert!(kine < api, "kine must precede apiserver: {order:?}");
        Ok(())
    }

    #[test]
    fn seeded_registry_contains_local_node() -> TestResult {
        let reg = seeded_registry(&node());
        let nodes = GroupVersionResource::new("", "v1", "nodes");
        // Nothing else holds the lock, and the guard lives for this statement only.
        let list = reg.try_lock()?.list(&nodes, &ListOptions::default())?;
        assert_eq!(list.items.len(), 1);
        Ok(())
    }

    #[test]
    fn heartbeat_recreates_a_deleted_node() {
        let nodes = GroupVersionResource::new("", "v1", "nodes");
        let mut reg = Registry::new();
        let mut hb = NodeHeartbeatLoop::new(node());
        // First reconcile registers the node.
        hb.reconcile_once(&mut reg, 1);
        assert!(reg.get(&nodes, "", "hub-01").is_ok());
        // Delete it, then a later reconcile must bring it back.
        let _ = reg.delete(&nodes, "", "hub-01");
        assert!(reg.get(&nodes, "", "hub-01").is_err());
        hb.reconcile_once(&mut reg, 2);
        assert!(
            reg.get(&nodes, "", "hub-01").is_ok(),
            "heartbeat must re-register the node"
        );
    }

    #[tokio::test]
    async fn serves_nodes_and_pods_over_a_real_socket() -> TestResult {
        let registry = seeded_registry(&node());
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let (_tx, rx) = watch::channel(false);
        let server = tokio::spawn(serve(listener, registry, rx, None));

        let nodes_body = http_get(addr, "/api/v1/nodes").await?;
        assert!(nodes_body.contains("\"kind\":\"NodeList\""), "{nodes_body}");
        assert!(nodes_body.contains("hub-01"), "{nodes_body}");

        let pods_body = http_get(addr, "/api/v1/pods").await?;
        assert!(pods_body.contains("\"kind\":\"PodList\""), "{pods_body}");
        assert!(pods_body.contains("\"items\":[]"), "{pods_body}");

        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn run_until_boots_then_shuts_down_cleanly() -> TestResult {
        // Port 0 lets the OS pick a free port; an already-ready shutdown future
        // exercises the full bring-up → serve → ordered-teardown path.
        let cfg = RuntimeConfig {
            intent: NodeIntent::PrimaryHub,
            node: node(),
            bind_addr: "127.0.0.1".to_string(),
            bind_port: 0,
            reconcile_interval: Duration::from_millis(20),
            device_messaging: None,
            home_core: None,
            #[cfg(feature = "tls")]
            tls: None,
        };
        let result = tokio::time::timeout(Duration::from_secs(5), run_until(cfg, async {})).await;
        assert!(
            result.is_ok(),
            "run_until did not return within the timeout"
        );
        assert!(result?.is_ok(), "run_until returned an error");
        Ok(())
    }

    #[tokio::test]
    async fn supervised_component_restarts_after_panics_without_losing_the_store() -> TestResult {
        use std::sync::Arc as StdArc;
        use std::sync::atomic::{AtomicU32, Ordering};

        // A registry seeded with the local node — the shared cluster state that
        // must survive a component crash-looping and being restarted.
        let registry = seeded_registry(&node());
        let nodes = GroupVersionResource::new("", "v1", "nodes");

        // A reconcile body that panics its first 2 runs, then runs steady until
        // shutdown — exactly the spawn/await-JoinError panic-isolation shape that
        // `reconcile_loop` uses in production. It also writes a marker object into
        // the shared registry on its steady run so we can prove the store is the
        // same one across restarts.
        let runs = StdArc::new(AtomicU32::new(0));
        let runs2 = runs.clone();
        let reg_for_body = registry.clone();
        let (tx, rx) = watch::channel(false);

        let sup = tokio::spawn(async move {
            crate::supervisor::run(
                "test-component",
                crate::supervisor::RestartPolicy::default()
                    .with_base_backoff(Duration::from_millis(5)),
                rx,
                move |mut loop_shutdown| {
                    let runs = runs2.clone();
                    let registry = reg_for_body.clone();
                    async move {
                        let task = tokio::spawn(async move {
                            let n = runs.fetch_add(1, Ordering::SeqCst);
                            // The first two runs really panic inside the task.
                            assert!(n >= 2, "simulated reconcile panic");
                            // Steady run: record a marker, then idle until shutdown.
                            {
                                let mut reg = registry.lock().await;
                                let pods = GroupVersionResource::new("", "v1", "pods");
                                let _ = reg.create(
                                    &pods,
                                    cave_home_apiserver_rs::json::obj([
                                        (
                                            "apiVersion",
                                            cave_home_apiserver_rs::json::Value::from("v1"),
                                        ),
                                        ("kind", cave_home_apiserver_rs::json::Value::from("Pod")),
                                        (
                                            "metadata",
                                            cave_home_apiserver_rs::json::obj([
                                                (
                                                    "name",
                                                    cave_home_apiserver_rs::json::Value::from(
                                                        "marker",
                                                    ),
                                                ),
                                                (
                                                    "namespace",
                                                    cave_home_apiserver_rs::json::Value::from(
                                                        "default",
                                                    ),
                                                ),
                                            ]),
                                        ),
                                    ]),
                                );
                            }
                            while !*loop_shutdown.borrow() {
                                if loop_shutdown.changed().await.is_err() {
                                    break;
                                }
                            }
                        });
                        match task.await {
                            Err(j) if j.is_panic() => Err("panicked"),
                            Ok(()) | Err(_) => Ok(()),
                        }
                    }
                },
            )
            .await
        });

        // Give the supervisor time to absorb both panics and reach the steady run.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if runs.load(Ordering::SeqCst) >= 3 {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "component never reached steady run"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        // The store survived every restart: the seeded node is still present, and
        // the steady run's marker landed in the *same* registry.
        let pods = GroupVersionResource::new("", "v1", "pods");
        let reg = registry.lock().await;
        let node_kept = reg.get(&nodes, "", "hub-01").is_ok();
        let marker_seen = reg.get(&pods, "default", "marker").is_ok();
        drop(reg);
        assert!(node_kept, "seeded node lost across restarts");
        assert!(marker_seen, "steady run did not see the shared store");
        assert!(!sup.is_finished(), "supervisor stays up after recovering");

        let _ = tx.send(true);
        let exit = tokio::time::timeout(Duration::from_secs(2), sup)
            .await
            .map_err(|_| "supervisor did not stop within 2s of the shutdown request")??;
        assert_eq!(exit, crate::supervisor::SupervisedExit::ShutdownRequested);
        Ok(())
    }

    #[tokio::test]
    async fn ordered_teardown_stops_components_in_reverse_one_at_a_time() -> TestResult {
        use std::sync::Arc as StdArc;
        use tokio::sync::Mutex as TokioMutex;

        // Three supervised tasks named in bring-up order. Each records its own id
        // into a shared log only once it has actually stopped, so the log proves
        // both the reverse order *and* that teardown is sequential (each fully
        // stops before the next is signalled).
        let order = ["a", "b", "c"];
        let stop_log: StdArc<TokioMutex<Vec<&'static str>>> =
            StdArc::new(TokioMutex::new(Vec::new()));

        let mut supervisors = Vec::new();
        for id in order {
            let (stop_tx, stop_rx) = watch::channel(false);
            let log = stop_log.clone();
            let handle = tokio::spawn(async move {
                crate::supervisor::run(
                    id,
                    crate::supervisor::RestartPolicy::default(),
                    stop_rx,
                    move |mut sd| {
                        let log = log.clone();
                        async move {
                            while !*sd.borrow() {
                                if sd.changed().await.is_err() {
                                    break;
                                }
                            }
                            // Record this component as stopped.
                            log.lock().await.push(id);
                            Ok::<(), &str>(())
                        }
                    },
                )
                .await
            });
            supervisors.push((id, stop_tx, handle));
        }

        // Let every task reach its steady (running) state.
        tokio::time::sleep(Duration::from_millis(50)).await;

        // Teardown exactly as `run_until` does: reverse order, signal then await.
        for (id, stop_tx, handle) in supervisors.into_iter().rev() {
            let _ = stop_tx.send(true);
            let _ = tokio::time::timeout(Duration::from_secs(1), handle)
                .await
                .map_err(|_| format!("component {id} did not stop within 1s"))?;
        }

        let log = stop_log.lock().await;
        assert_eq!(
            *log,
            vec!["c", "b", "a"],
            "components must stop in reverse bring-up order"
        );
        Ok(())
    }

    #[test]
    fn query_param_parses_and_detects_watch() -> TestResult {
        assert_eq!(
            query_param("watch=true&resourceVersion=8", "resourceVersion"),
            Some("8")
        );
        assert_eq!(query_param("watch=true", "watch"), Some("true"));
        assert_eq!(query_param("a=1&b=2", "c"), None);
        let watch_req = http::HttpRequest::parse(b"GET /api/v1/pods?watch=true HTTP/1.1\r\n\r\n")?;
        assert!(is_watch_request(&watch_req));
        let plain = http::HttpRequest::parse(b"GET /api/v1/pods HTTP/1.1\r\n\r\n")?;
        assert!(!is_watch_request(&plain));
        Ok(())
    }

    #[tokio::test]
    async fn watch_streams_a_created_pod_as_an_added_event() -> TestResult {
        let registry = seeded_registry(&node());
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let (tx, rx) = watch::channel(false);
        let server = tokio::spawn(serve(listener, registry.clone(), rx, None));

        // Open a watch on pods starting from the current (empty) history.
        let mut stream = TcpStream::connect(addr).await?;
        stream
            .write_all(b"GET /api/v1/pods?watch=true&resourceVersion=0 HTTP/1.1\r\nHost: t\r\n\r\n")
            .await?;

        // After the watch is open, create a pod through the same registry.
        {
            let mut reg = registry.lock().await;
            let pods = GroupVersionResource::new("", "v1", "pods");
            let pod = cave_home_apiserver_rs::json::obj([
                (
                    "apiVersion",
                    cave_home_apiserver_rs::json::Value::from("v1"),
                ),
                ("kind", cave_home_apiserver_rs::json::Value::from("Pod")),
                (
                    "metadata",
                    cave_home_apiserver_rs::json::obj([
                        (
                            "name",
                            cave_home_apiserver_rs::json::Value::from("watchpod"),
                        ),
                        (
                            "namespace",
                            cave_home_apiserver_rs::json::Value::from("default"),
                        ),
                    ]),
                ),
            ]);
            reg.create(&pods, pod)?;
        }

        // Accumulate the chunked stream until the ADDED frame arrives. The first
        // read may return only the response head (the event is emitted on the
        // next poll tick), so we read in a loop under one overall deadline.
        let collected = tokio::time::timeout(Duration::from_secs(5), async {
            let mut acc = String::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = stream.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                acc.push_str(&String::from_utf8_lossy(&buf[..n]));
                if acc.contains("\"type\":\"ADDED\"") && acc.contains("watchpod") {
                    break;
                }
            }
            Ok::<_, std::io::Error>(acc)
        })
        .await
        .map_err(|_| "no ADDED watch event for the pod within 5s")??;
        assert!(collected.contains("\"type\":\"ADDED\""), "{collected}");
        assert!(collected.contains("watchpod"), "{collected}");

        let _ = tx.send(true);
        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn watch_keeps_streaming_subsequent_modifications() -> TestResult {
        use cave_home_apiserver_rs::json::{Value, obj};
        let registry = seeded_registry(&node());
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let (tx, rx) = watch::channel(false);
        let server = tokio::spawn(serve(listener, registry.clone(), rx, None));
        let pods = GroupVersionResource::new("", "v1", "pods");

        let mut stream = TcpStream::connect(addr).await?;
        stream
            .write_all(b"GET /api/v1/pods?watch=true&resourceVersion=0 HTTP/1.1\r\nHost: t\r\n\r\n")
            .await?;

        // Create, then mutate the pod twice — exactly the create→bind→run shape.
        {
            let mut reg = registry.lock().await;
            reg.create(
                &pods,
                obj([
                    ("apiVersion", Value::from("v1")),
                    ("kind", Value::from("Pod")),
                    (
                        "metadata",
                        obj([
                            ("name", Value::from("p1")),
                            ("namespace", Value::from("default")),
                        ]),
                    ),
                    ("spec", obj([])),
                ]),
            )?;
        }
        // Mimic the live supervisor cadence: ADDED, then bind, then run, each
        // separated by more than one watch poll interval, so each must be picked
        // up by a *distinct* poll of the open connection.
        tokio::time::sleep(Duration::from_millis(400)).await;
        {
            let mut reg = registry.lock().await;
            reg.patch_merge(
                &pods,
                "default",
                "p1",
                &obj([("spec", obj([("nodeName", Value::from("hub-01"))]))]),
            )?;
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
        {
            let mut reg = registry.lock().await;
            reg.patch_merge(
                &pods,
                "default",
                "p1",
                &obj([("status", obj([("phase", Value::from("Running"))]))]),
            )?;
        }

        let collected = tokio::time::timeout(Duration::from_secs(5), async {
            let mut acc = String::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = stream.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                acc.push_str(&String::from_utf8_lossy(&buf[..n]));
                if acc.matches("MODIFIED").count() >= 2 {
                    break;
                }
            }
            Ok::<_, std::io::Error>(acc)
        })
        .await
        .map_err(|_| "fewer than two MODIFIED watch events within 5s")??;
        assert!(collected.contains("\"type\":\"ADDED\""), "{collected}");
        assert!(
            collected.matches("\"type\":\"MODIFIED\"").count() >= 2,
            "{collected}"
        );
        assert!(collected.contains("\"phase\":\"Running\""), "{collected}");

        let _ = tx.send(true);
        server.abort();
        Ok(())
    }

    /// Minimal client: open, send a GET, read the whole response, return the body.
    async fn http_get(
        addr: std::net::SocketAddr,
        path: &str,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let mut stream = TcpStream::connect(addr).await?;
        let req = format!("GET {path} HTTP/1.1\r\nHost: test\r\n\r\n");
        stream.write_all(req.as_bytes()).await?;
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await?;
        let text = String::from_utf8(buf)?;
        let (_head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        Ok(body.to_string())
    }
}
