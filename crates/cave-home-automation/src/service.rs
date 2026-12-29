// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
//! Service registry — port of `homeassistant/core.py::ServiceRegistry`.
//!
//! # Upstream: `homeassistant/core.py::ServiceRegistry`

use std::collections::HashMap;
use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures::future::BoxFuture;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::context::Context;
use crate::error::{HassError, HassResult};
use crate::event_bus::{
    EVENT_CALL_SERVICE, EVENT_SERVICE_REGISTERED, EVENT_SERVICE_REMOVED, EventBus, EventOrigin,
};

/// Whether and how a service returns response data.
///
/// # Upstream: `homeassistant/core.py::SupportsResponse`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SupportsResponse {
    /// The service does not support responses (the default).
    #[default]
    None,
    /// The service optionally returns response data when asked.
    Optional,
    /// The service is read-only and the caller must always ask.
    Only,
}

/// Response value from a service handler.
pub type ServiceResponse = Option<Value>;

/// Boxed future returned by a service handler.
pub type ServiceFuture = BoxFuture<'static, HassResult<ServiceResponse>>;

/// Service handler — closure taking a [`ServiceCall`] and returning a
/// future of `Option<Value>`.
pub type ServiceHandler = Arc<dyn Fn(ServiceCall) -> ServiceFuture + Send + Sync + 'static>;

/// Optional service-call data schema. Called to coerce/validate the
/// payload before the handler runs.
pub type ServiceSchema = Arc<dyn Fn(&Value) -> HassResult<Value> + Send + Sync + 'static>;

/// Representation of a callable service.
///
/// # Upstream: `homeassistant/core.py::Service`
#[derive(Clone)]
pub struct Service {
    pub domain: String,
    pub name: String,
    pub handler: ServiceHandler,
    pub schema: Option<ServiceSchema>,
    pub supports_response: SupportsResponse,
    /// Another service had this name when this one came.
    takes_over: bool,
}

impl fmt::Debug for Service {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Service")
            .field("domain", &self.domain)
            .field("name", &self.name)
            .field("supports_response", &self.supports_response)
            .field("has_schema", &self.schema.is_some())
            .finish_non_exhaustive()
    }
}

/// Representation of a call to a service.
///
/// # Upstream: `homeassistant/core.py::ServiceCall`
#[derive(Debug, Clone, Serialize)]
pub struct ServiceCall {
    pub domain: String,
    pub service: String,
    pub data: Value,
    pub context: Context,
    pub return_response: bool,
}

/// The services that a home that only watches carries out.
///
/// Somebody has read their handlers: they answer, and change nothing. That a
/// service says of itself that it only answers is not enough. A new one is
/// refused until it stands here.
pub const ONLY_READS: [(&str, &str); 4] = [
    ("calendar", "get_events"),
    ("schedule", "get_schedule"),
    ("todo", "get_items"),
    ("weather", "get_forecasts"),
];

/// What the registry has done with a call, see [`ServiceRegistry::called`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Called {
    /// The handler was called, and this is its answer.
    Answered(ServiceResponse),
    /// The home only watches, so the handler was not called. Only the
    /// registry says this. A handler cannot, whatever error it gives.
    OnlyWatched,
}

/// Service registry — offers services over the event bus.
///
/// # Upstream: `homeassistant/core.py::ServiceRegistry`
#[derive(Debug)]
pub struct ServiceRegistry {
    services: RwLock<HashMap<String, HashMap<String, Service>>>,
    bus: Arc<dyn EventBus>,
    /// The switch of a home that only watches. Once it is set, no function
    /// takes it back.
    only_watching: AtomicBool,
}

impl ServiceRegistry {
    #[must_use]
    pub fn new(bus: Arc<dyn EventBus>) -> Self {
        Self {
            services: RwLock::new(HashMap::new()),
            bus,
            only_watching: AtomicBool::new(false),
        }
    }

    /// Set the switch of a home that only watches: from now on,
    /// [`call`](Self::call) refuses every service that is not in
    /// [`ONLY_READS`] with [`HassError::OnlyWatches`], and sends only the
    /// event of the call. There is no function that takes the switch back.
    pub fn watch_only(&self) {
        self.only_watching.store(true, Ordering::SeqCst);
    }

    /// Whether the switch is set: [`call`](Self::call) refuses every service
    /// that is not in [`ONLY_READS`].
    #[must_use]
    pub fn only_watching(&self) -> bool {
        self.only_watching.load(Ordering::SeqCst)
    }

    /// Test if `domain.service` is registered.
    ///
    /// # Upstream: `homeassistant/core.py::ServiceRegistry.has_service`
    pub fn has_service(&self, domain: &str, service: &str) -> bool {
        let services = self.services.read();
        services
            .get(&domain.to_ascii_lowercase())
            .is_some_and(|m| m.contains_key(&service.to_ascii_lowercase()))
    }

    /// Register a new service.
    ///
    /// # Upstream: `homeassistant/core.py::ServiceRegistry.async_register`
    pub fn register(
        &self,
        domain: &str,
        service: &str,
        handler: ServiceHandler,
        schema: Option<ServiceSchema>,
        supports_response: SupportsResponse,
    ) {
        let domain = domain.to_ascii_lowercase();
        let service = service.to_ascii_lowercase();
        let mut services = self.services.write();
        let offered = services.entry(domain.clone()).or_default();
        let svc = Service {
            domain: domain.clone(),
            name: service.clone(),
            handler,
            schema,
            supports_response,
            takes_over: offered.contains_key(&service),
        };
        let replaced = offered.insert(service.clone(), svc);
        // Not under the lock: what a handler owns goes with it, and may ask
        // for a service while it does.
        drop(services);
        drop(replaced);
        self.bus.fire_parts(
            EVENT_SERVICE_REGISTERED,
            serde_json::json!({"domain": domain, "service": service}),
            EventOrigin::Local,
            Context::new(),
        );
    }

    /// Remove a registered service.
    ///
    /// # Upstream: `homeassistant/core.py::ServiceRegistry.async_remove`
    pub fn remove(&self, domain: &str, service: &str) {
        let domain = domain.to_ascii_lowercase();
        let service = service.to_ascii_lowercase();
        let removed = {
            let mut services = self.services.write();
            let removed = services.get_mut(&domain).and_then(|m| m.remove(&service));
            if let Some(m) = services.get(&domain) {
                if m.is_empty() {
                    services.remove(&domain);
                }
            }
            removed
        };
        // The handler goes at the end of this function, without the lock.
        if removed.is_some() {
            self.bus.fire_parts(
                EVENT_SERVICE_REMOVED,
                serde_json::json!({"domain": domain, "service": service}),
                EventOrigin::Local,
                Context::new(),
            );
        }
    }

    /// Return a snapshot of all registered services.
    ///
    /// # Upstream: `homeassistant/core.py::ServiceRegistry.async_services`
    pub fn services(&self) -> HashMap<String, HashMap<String, Service>> {
        self.services.read().clone()
    }

    /// Async-call a service.
    ///
    /// In a registry that only watches the refusal of a call is
    /// [`HassError::OnlyWatches`], with the name of the service. Whoever has
    /// to tell it from an error of the handler asks [`called`](Self::called).
    ///
    /// # Upstream: `homeassistant/core.py::ServiceRegistry.async_call`
    pub async fn call(
        &self,
        domain: &str,
        service: &str,
        data: Option<Value>,
        context: Option<Context>,
        return_response: bool,
    ) -> HassResult<ServiceResponse> {
        let called = self.called(domain, service, data, context, return_response);
        match called.await? {
            Called::Answered(answer) => Ok(answer),
            Called::OnlyWatched => Err(HassError::OnlyWatches {
                domain: domain.to_ascii_lowercase(),
                service: service.to_ascii_lowercase(),
            }),
        }
    }

    /// Call a service, and say whether its handler was called.
    ///
    /// A registry that only watches (see [`watch_only`](Self::watch_only))
    /// calls only the handlers of [`ONLY_READS`], as long as they say of
    /// themselves that they only answer, and none that has taken the name of
    /// another one. For every other service the one event of the call is still
    /// sent, with `only_watched` and the data the schema has made, and this
    /// gives [`Called::OnlyWatched`].
    pub async fn called(
        &self,
        domain: &str,
        service: &str,
        data: Option<Value>,
        context: Option<Context>,
        return_response: bool,
    ) -> HassResult<Called> {
        let domain_l = domain.to_ascii_lowercase();
        let service_l = service.to_ascii_lowercase();
        let handler = {
            let services = self.services.read();
            services
                .get(&domain_l)
                .and_then(|m| m.get(&service_l))
                .cloned()
        }
        .ok_or_else(|| HassError::ServiceNotFound {
            domain: domain_l.clone(),
            service: service_l.clone(),
        })?;

        if return_response && handler.supports_response == SupportsResponse::None {
            return Err(HassError::ServiceValidationError(format!(
                "{domain_l}.{service_l} does not support return_response=true"
            )));
        }
        if !return_response && handler.supports_response == SupportsResponse::Only {
            return Err(HassError::ServiceValidationError(format!(
                "{domain_l}.{service_l} only returns responses; pass return_response=true"
            )));
        }

        let raw = data.unwrap_or_else(|| Value::Object(serde_json::Map::new()));
        let validated = if let Some(schema) = handler.schema.as_ref() {
            schema(&raw)?
        } else {
            raw
        };
        let ctx = context.unwrap_or_default();

        // Unlike in Home Assistant the event does not say what somebody has typed
        // for a lock or an alarm: that is for the handler alone.
        let mut said = validated.clone();
        if let Some(code) = said.get_mut("code") {
            *code = "***".into();
        }

        // The switch of a home that only watches stands where the handler is
        // called: everything that is not known to do nothing but answer is
        // refused there. The one event of the call says `only_watched` all
        // the same, with the data the schema has made, so that everybody can
        // see what the home would have done.
        let only_reads = handler.supports_response == SupportsResponse::Only
            && !handler.takes_over
            && ONLY_READS.contains(&(domain_l.as_str(), service_l.as_str()));
        let only_watched = self.only_watching() && !only_reads;
        let mut event = serde_json::json!({
            "domain": domain_l.clone(),
            "service": service_l.clone(),
            "service_data": said,
        });
        if only_watched {
            event["only_watched"] = Value::Bool(true);
        }
        self.bus
            .fire_parts(EVENT_CALL_SERVICE, event, EventOrigin::Local, ctx.clone());

        if only_watched {
            return Ok(Called::OnlyWatched);
        }

        let call = ServiceCall {
            domain: domain_l,
            service: service_l,
            data: validated,
            context: ctx,
            return_response,
        };

        (handler.handler)(call).await.map(Called::Answered)
    }
}

/// Tiny helper for wrapping an async closure as a [`ServiceHandler`].
///
/// # Examples
/// ```
/// use cave_home_automation::service::{service_handler, ServiceCall};
/// use cave_home_automation::error::HassResult;
/// let h = service_handler(|_call: ServiceCall| async move {
///     Ok::<_, cave_home_automation::error::HassError>(None)
/// });
/// # let _ = h;
/// ```
#[allow(clippy::type_complexity)]
pub fn service_handler<F, Fut>(f: F) -> ServiceHandler
where
    F: Fn(ServiceCall) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = HassResult<ServiceResponse>> + Send + 'static,
{
    Arc::new(move |call: ServiceCall| -> ServiceFuture {
        let fut = f(call);
        Box::pin(fut) as Pin<Box<_>>
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_bus::InMemoryEventBus;
    use std::sync::atomic::{AtomicUsize, Ordering};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn make() -> Arc<ServiceRegistry> {
        Arc::new(ServiceRegistry::new(Arc::new(InMemoryEventBus::new())))
    }

    /// Upstream-test: `tests/test_core.py::test_service_registry_register_call`
    #[tokio::test]
    async fn register_and_call_runs_handler() -> TestResult {
        let reg = make();
        let counter = Arc::new(AtomicUsize::new(0));
        let c = counter.clone();
        let handler = service_handler(move |_call| {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(None)
            }
        });
        reg.register("light", "turn_on", handler, None, SupportsResponse::None);
        assert!(reg.has_service("light", "turn_on"));
        reg.call("light", "turn_on", None, None, false).await?;
        reg.call("LIGHT", "TURN_ON", None, None, false).await?;
        assert_eq!(counter.load(Ordering::SeqCst), 2);
        Ok(())
    }

    /// What somebody types for a lock is for the lock. Its handler gets it with
    /// the call, and whoever listens hears that there was a code.
    #[tokio::test]
    async fn the_event_of_a_call_does_not_say_the_code() -> TestResult {
        let bus = Arc::new(InMemoryEventBus::new());
        let (sender, heard) = std::sync::mpsc::channel();
        let _listening = bus.async_listen_dyn(
            EVENT_CALL_SERVICE,
            Arc::new(move |event: &crate::event_bus::Event| {
                let _ = sender.send(event.data.clone());
            }),
        );
        let registry = ServiceRegistry::new(bus);
        let handler = service_handler(|call| async move { Ok(Some(call.data)) });
        registry.register("lock", "unlock", handler, None, SupportsResponse::Optional);
        let with = |code: Value| serde_json::json!({ "entity_id": "lock.door", "code": code });
        let without = serde_json::json!({ "entity_id": "lock.door" });
        for (data, said) in [
            (with("2580".into()), with("***".into())),
            (with(2580.into()), with("***".into())),
            (without.clone(), without),
        ] {
            let call = registry.call("lock", "unlock", Some(data.clone()), None, true);
            assert_eq!(call.await?, Some(data));
            let expected = serde_json::json!({
                "domain": "lock",
                "service": "unlock",
                "service_data": said,
            });
            assert_eq!(heard.try_recv(), Ok(expected));
        }
        Ok(())
    }

    /// In a home that only watches, a service that does more than answer is
    /// refused with `HassError::OnlyWatches` and the name of the service, and
    /// the event of the call still says `only_watched`.
    #[tokio::test]
    async fn a_watched_home_refuses_with_only_watches_and_the_name_of_the_service() -> TestResult {
        let bus = Arc::new(InMemoryEventBus::new());
        let (sender, heard) = std::sync::mpsc::channel();
        let _listening = bus.async_listen_dyn(
            EVENT_CALL_SERVICE,
            Arc::new(move |event: &crate::event_bus::Event| {
                let _ = sender.send(event.data.clone());
            }),
        );
        let registry = ServiceRegistry::new(bus);
        registry.register(
            "light",
            "turn_on",
            service_handler(|_call| async move { Ok(None) }),
            None,
            SupportsResponse::None,
        );
        registry.watch_only();
        assert!(registry.only_watching());
        let refused = registry
            .call("light", "turn_on", None, None, false)
            .await
            .err()
            .ok_or("a home that only watches refuses light.turn_on")?;
        assert!(matches!(
            refused,
            HassError::OnlyWatches { domain, service } if domain == "light" && service == "turn_on"
        ));
        assert_eq!(
            heard.try_recv(),
            Ok(serde_json::json!({
                "domain": "light",
                "service": "turn_on",
                "service_data": {},
                "only_watched": true,
            }))
        );
        Ok(())
    }

    /// Something a handler owns, which asks for a service when it goes.
    struct Owned(Arc<ServiceRegistry>, std::sync::mpsc::Sender<bool>);

    impl Drop for Owned {
        fn drop(&mut self) {
            let _ = self.1.send(self.0.has_service("light", "toggle"));
        }
    }

    /// A handler that is replaced or removed may use the registry while it
    /// goes. A thread that waited for a lock it holds itself would wait for
    /// ever, so the test looks at it from another one.
    #[test]
    fn what_a_handler_owns_may_use_the_registry_when_it_goes() {
        let (answer, answers) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let registry = make();
            let handler = || {
                let owned = Arc::new(Owned(registry.clone(), answer.clone()));
                service_handler(move |_call| {
                    let owned = owned.clone();
                    async move {
                        drop(owned);
                        Ok(None)
                    }
                })
            };
            let none = SupportsResponse::None;
            registry.register("light", "toggle", handler(), None, none);
            registry.register("light", "toggle", handler(), None, none);
            registry.remove("light", "toggle");
        });
        let next = || answers.recv_timeout(std::time::Duration::from_secs(10));
        assert_eq!(next(), Ok(true), "replaced: the new one is there already");
        assert_eq!(next(), Ok(false), "removed");
    }

    /// Upstream-test: `tests/test_core.py::test_service_registry_not_found`
    #[tokio::test]
    async fn call_unknown_service_errors() -> TestResult {
        let reg = make();
        let err = reg
            .call("ghost", "noop", None, None, false)
            .await
            .err()
            .ok_or("calling the unregistered ghost.noop should fail")?;
        assert!(matches!(err, HassError::ServiceNotFound { .. }));
        Ok(())
    }

    /// Upstream-test: `tests/test_core.py::test_service_call_blocks_until_handler_returns`
    #[tokio::test]
    async fn blocking_call_waits_for_handler() -> TestResult {
        let reg = make();
        let handler = service_handler(|_call| async move {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            Ok(Some(Value::from(42)))
        });
        reg.register("test", "echo", handler, None, SupportsResponse::Only);
        let response = reg.call("test", "echo", None, None, true).await?;
        assert_eq!(response, Some(Value::from(42)));
        Ok(())
    }

    #[tokio::test]
    async fn schema_runs_before_handler() -> TestResult {
        let reg = make();
        let schema: ServiceSchema = Arc::new(|data: &Value| {
            if data.get("brightness").is_none() {
                return Err(HassError::ServiceValidationError(
                    "missing brightness".into(),
                ));
            }
            Ok(data.clone())
        });
        let handler = service_handler(|call| async move {
            Ok(Some(
                call.data.get("brightness").cloned().unwrap_or(Value::Null),
            ))
        });
        reg.register(
            "light",
            "turn_on",
            handler,
            Some(schema),
            SupportsResponse::Optional,
        );
        let r = reg
            .call(
                "light",
                "turn_on",
                Some(serde_json::json!({"brightness": 100})),
                None,
                true,
            )
            .await?;
        assert_eq!(r, Some(Value::from(100)));
        let err = reg
            .call("light", "turn_on", Some(serde_json::json!({})), None, true)
            .await
            .err()
            .ok_or("light.turn_on without brightness should fail the schema")?;
        assert!(matches!(err, HassError::ServiceValidationError(_)));
        Ok(())
    }

    #[tokio::test]
    async fn return_response_only_requires_request() -> TestResult {
        let reg = make();
        let handler = service_handler(|_call| async move { Ok(Some(Value::from(1))) });
        reg.register("test", "ro", handler, None, SupportsResponse::Only);
        let err = reg
            .call("test", "ro", None, None, false)
            .await
            .err()
            .ok_or("test.ro without return_response should be rejected")?;
        assert!(matches!(err, HassError::ServiceValidationError(_)));
        Ok(())
    }

    #[tokio::test]
    async fn remove_service_unregisters() {
        let reg = make();
        let handler = service_handler(|_call| async move { Ok(None) });
        reg.register("light", "turn_on", handler, None, SupportsResponse::None);
        assert!(reg.has_service("light", "turn_on"));
        reg.remove("light", "turn_on");
        assert!(!reg.has_service("light", "turn_on"));
    }
}
