// SPDX-License-Identifier: Apache-2.0
//! What helpers do in the home that takes time, and the services of scenes
//! that are for no scene in particular.

use crate::HelpersError;
use crate::config::Thing;
use crate::kinds::{Act, Data, Settings, data};
use crate::reach::{self, Shown};
use crate::running::{Running, Unit};
use crate::scene::{self, DOMAIN, New, Wanted};
use crate::script::{self, Caller, Run};
use cave_home_automation::service::{ServiceCall, ServiceSchema, service_handler};
use cave_home_automation::{HassResult, SupportsResponse};
use cave_home_hub::command::Command;
use cave_home_hub::service::{Asked, EntityService, ServiceHandle, Whom};
use cave_home_hub::{BoxFuture, Context, Control, ControlError, HassError, Refused};
use futures::future::join_all;
use serde_json::{Value, json};
use std::future::ready;
use std::pin::Pin;
use std::sync::{Arc, Weak};
use std::task::{Context as TaskContext, Poll, Waker};
use tokio::sync::watch;

/// What a scene that a service has made is told by, before its id.
const MADE: &str = "made:";

/// The services that are for no scene in particular.
pub const SERVICES: [&str; 2] = ["apply", "create"];

/// The end of something that a call waits for.
pub type Wait = BoxFuture<'static, HassResult<()>>;

tokio::task_local! {
    /// The run whose steps are being done.
    static CALLER: Arc<Caller>;
}

/// The run that this call comes from, if it comes from a script.
pub fn caller() -> Option<Arc<Caller>> {
    CALLER.try_with(Clone::clone).ok()
}

/// Goes on unless the run that this call comes from has ended. Then this is
/// where it stays, until it is dropped.
pub async fn still_wanted() {
    if caller().is_some_and(|caller| caller.is_over()) {
        tokio::task::yield_now().await;
        std::future::pending::<()>().await;
    }
}

/// Wait until all of `runs` are over.
async fn all_over(runs: Vec<watch::Receiver<()>>) {
    for mut run in runs {
        // It is an error that nobody is there any more, and that is what this
        // waits for.
        let _ = run.changed().await;
    }
}

/// The steps of a run. Once it has ended it does no further one.
///
/// The home is not held while the steps are done, because they ask devices. So
/// it is held for a moment before: whoever ends a run while it waits for its
/// turn has ended it. One that is in the middle of its steps at that moment
/// comes to its next wait, and whoever ends it waits for that.
struct Steps {
    /// `None` when they are over.
    left: Option<Wait>,
    running: Weak<Running>,
    itself: Arc<Caller>,
}

impl Future for Steps {
    type Output = HassResult<()>;

    fn poll(mut self: Pin<&mut Self>, context: &mut TaskContext<'_>) -> Poll<Self::Output> {
        let itself = self.itself.clone();
        let running = self.running.upgrade();
        let is_wanted = running.and_then(|running| running.in_turn(|| !itself.is_over()).ok());
        if is_wanted != Some(true) {
            self.left = None;
        }
        let Some(left) = &mut self.left else {
            return Poll::Ready(Ok(()));
        };
        CALLER.sync_scope(itself, || left.as_mut().poll(context))
    }
}

/// Ends a run when nobody waits for it any longer.
struct Waiting {
    running: Weak<Running>,
    unit: Weak<Unit>,
    number: u64,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        run_is_over(&self.running, &self.unit, self.number);
    }
}

/// Tell the script `unit` that its run `number` is over, if it does not know.
fn run_is_over(running: &Weak<Running>, unit: &Weak<Unit>, number: u64) {
    let (Some(running), Some(unit)) = (running.upgrade(), unit.upgrade()) else {
        return;
    };
    // In a home that has stopped there is nobody to tell.
    let _ = running.in_turn(|| {
        let done = unit.helper.lock().ended(number);
        running.tell(&unit, done, &Context::new());
    });
}

/// Tells a script that a run of it is over, however it ends.
struct Over {
    running: Weak<Running>,
    unit: Weak<Unit>,
    number: u64,
    /// For the runs that wait for this one.
    _ends: watch::Sender<()>,
}

impl Drop for Over {
    fn drop(&mut self) {
        run_is_over(&self.running, &self.unit, self.number);
    }
}

/// The way from the home to a scene of a file or of `scene.create`.
struct Activated {
    running: Weak<Running>,
    key: String,
}

impl Control for Activated {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let Command::Activate(transition) = command else {
                return Err(ControlError::NotSupported);
            };
            let running = self.running.upgrade().ok_or(ControlError::NotSupported)?;
            let seconds = transition.map(|time| ("transition", json!(time.as_secs_f64())));
            let data = seconds.map(|seconds| data([seconds])).unwrap_or_default();
            let unit = running.unit(DOMAIN, &self.key)?;
            // The home does not say whose call it is.
            let context = Context::new();
            running.answer(&unit, "turn_on", &data, &context).await?;
            Ok(())
        })
    }
}

impl Running {
    /// Begin `act` of `unit`. Returns what the call waits for, if it does.
    pub fn act(self: &Arc<Self>, unit: &Arc<Unit>, act: Act, context: &Context) -> Option<Wait> {
        match act {
            Act::Reach { wanted, transition } => {
                let (running, context) = (self.clone(), context.clone());
                Some(Box::pin(async move {
                    running.reach(&wanted, transition, &context).await
                }))
            }
            Act::Run(run) => self.run(unit, run, context),
            Act::Wait(runs) => Some(Box::pin(async move {
                all_over(runs).await;
                Ok(())
            })),
        }
    }

    /// Run the steps of a script in a task of their own, so that somebody can
    /// end them.
    fn run(self: &Arc<Self>, unit: &Arc<Unit>, run: Run, context: &Context) -> Option<Wait> {
        let Run {
            number,
            steps,
            before,
            over,
            is_waited_for,
            itself,
        } = run;
        let over = Over {
            running: Arc::downgrade(self),
            unit: Arc::downgrade(unit),
            number,
            _ends: over,
        };
        let (home, context) = (self.home.script_context(), Some(context.clone()));
        let steps: Wait = Box::pin(async move {
            let _over = over;
            all_over(before).await;
            let ran = steps.run(&home, context).await;
            if let (Err(error), false) = (&ran, is_waited_for) {
                let name = &steps.name;
                tracing::error!(
                    target: "cave_home_helpers",
                    "the script `{name}` has ended early: {error} — look at that step"
                );
            }
            ran
        });
        let mut run = Steps {
            left: Some(steps),
            running: Arc::downgrade(self),
            itself,
        };
        // As far as its first wait at once, as in Home Assistant: a script that
        // is turned on listens from that moment on. One that a script begins
        // has its turn after that one, because runs that begin one another
        // would otherwise stand inside one another.
        if caller().is_none() {
            let _entered = self.tasks.enter();
            let mut context = TaskContext::from_waker(Waker::noop());
            if let Poll::Ready(ran) = Pin::new(&mut run).poll(&mut context) {
                return is_waited_for.then(|| -> Wait { Box::pin(ready(ran)) });
            }
        }
        let task = self.tasks.spawn(run);
        if !unit.helper.lock().started(number, task.abort_handle()) {
            // Somebody has ended it already.
            task.abort();
        }
        if !is_waited_for {
            // It goes on by itself.
            return None;
        }
        let waiting = Waiting {
            running: Arc::downgrade(self),
            unit: Arc::downgrade(unit),
            number,
        };
        Some(Box::pin(async move {
            let _waiting = waiting;
            // Somebody may have ended it, and that is no error.
            task.await.unwrap_or(Ok(()))
        }))
    }

    /// Register the service with the name of the script `unit`, which runs it
    /// and waits for its end.
    pub fn offer_script(self: &Arc<Self>, unit: &Arc<Unit>) {
        let key = unit.thing.lock().key.clone();
        let (running, script) = (Arc::downgrade(self), Arc::downgrade(unit));
        let handler = service_handler(move |call: ServiceCall| {
            let (running, script) = (running.upgrade(), script.upgrade());
            async move {
                let (Some(running), Some(script)) = (running, script) else {
                    return Err(HassError::msg(Refused::Stopped));
                };
                still_wanted().await;
                let nothing = Data::new();
                let begin = || running.serve(&script, script::BY_NAME, &nothing, &call.context);
                let served = running.in_turn(begin).map_err(HassError::msg)?;
                let (_, act) = served.map_err(HassError::Other)?;
                let wait = act.and_then(|act| running.act(&script, act, &call.context));
                still_wanted().await;
                if let Some(wait) = wait {
                    wait.await?;
                }
                Ok(None)
            }
        });
        let service = format!("{}.{key}", script::DOMAIN);
        let check: ServiceSchema = Arc::new(move |data| {
            let values = data.as_object().map_or(Ok(()), script::values);
            let values = values.map(|()| data.clone());
            values.map_err(|why| HassError::ServiceValidationError(format!("{service} {why}")))
        });
        let services = self.home.services();
        let none = SupportsResponse::None;
        services.register(script::DOMAIN, &key, handler, Some(check), none);
    }

    /// Bring every entity in `wanted` into its state: all of them at the same
    /// time, and only then the error of one.
    async fn reach(
        &self,
        wanted: &Wanted,
        transition: Option<f64>,
        context: &Context,
    ) -> HassResult<()> {
        let entities = wanted.iter();
        let calls = entities.map(|(id, wanted)| self.reach_one(id, wanted, transition, context));
        let answers = join_all(calls).await.into_iter();
        let failed: Vec<String> = answers
            .filter_map(Result::err)
            .map(|error| error.to_string())
            .collect();
        if failed.is_empty() {
            Ok(())
        } else {
            Err(HassError::Other(failed.join("; ")))
        }
    }

    async fn reach_one(
        &self,
        id: &str,
        wanted: &Shown,
        transition: Option<f64>,
        context: &Context,
    ) -> HassResult<()> {
        let domain = id.split('.').next().unwrap_or_default();
        let calls = match self.home.states().get(id) {
            None => Err(format!(
                "a scene wants something of {id}, which is not there"
            )),
            Some(_) if !reach::DOMAINS.contains(&domain) => Err(format!(
                "a scene leaves {id} as it is: nothing can bring a {domain} into a state yet"
            )),
            Some(is) => {
                let is = Shown {
                    state: is.state,
                    attributes: is.attributes,
                };
                let calls = reach::calls(domain, &is, wanted, transition);
                calls.ok_or_else(|| {
                    let state = &wanted.state;
                    format!("a scene wants {id} to be `{state}`, and it cannot be that")
                })
            }
        };
        let calls = match calls {
            Ok(calls) => calls,
            Err(why) => {
                tracing::warn!(target: "cave_home_helpers", "{why} — look at the scene");
                return Ok(());
            }
        };
        for (service, mut data) in calls {
            data.insert("entity_id".to_owned(), json!(id));
            let (data, context) = (Some(Value::Object(data)), Some(context.clone()));
            let services = self.home.services();
            services.call(domain, service, data, context, false).await?;
        }
        Ok(())
    }

    /// The way from the home to `thing`, if it is a scene: the home itself has
    /// the service that turns scenes on.
    pub fn control(self: &Arc<Self>, thing: &Thing) -> Option<Arc<dyn Control>> {
        (thing.domain == DOMAIN).then(|| -> Arc<dyn Control> {
            Arc::new(Activated {
                running: Arc::downgrade(self),
                key: thing.key.clone(),
            })
        })
    }

    /// Register the services of [`SERVICES`], and offer the one that removes
    /// a scene.
    pub fn offer_scenes(self: &Arc<Self>) -> Result<ServiceHandle, HelpersError> {
        for service in SERVICES {
            let running = Arc::downgrade(self);
            let handler = service_handler(move |call: ServiceCall| {
                let running = running.clone();
                async move {
                    let running = running.upgrade();
                    let running = running.ok_or_else(|| HassError::msg(Refused::Stopped))?;
                    running.serve_scenes(service, &call).await?;
                    Ok(None)
                }
            });
            let invalid = move |why: String| {
                HassError::ServiceValidationError(format!("{DOMAIN}.{service} {why}"))
            };
            let check: ServiceSchema = Arc::new(move |data| {
                match service {
                    "apply" => scene::applied(data).map(drop),
                    _ => scene::created(data).map(drop),
                }
                .map_err(invalid)?;
                Ok(data.clone())
            });
            let services = self.home.services();
            services.register(
                DOMAIN,
                service,
                handler,
                Some(check),
                SupportsResponse::None,
            );
        }
        let delete = EntityService::new(DOMAIN, "delete", Whom::Domain(DOMAIN), |_| Ok(()));
        let running = Arc::downgrade(self);
        let offered = self.home.add_service(delete, move |asked, ()| {
            let deleted = running
                .upgrade()
                .map_or(Ok(()), |running| running.delete(&asked));
            ready(deleted.map(|()| None))
        });
        // The name is none of the home, so this is the only error.
        offered.map_err(|_| HelpersError::Stopped)
    }

    async fn serve_scenes(self: &Arc<Self>, service: &str, call: &ServiceCall) -> HassResult<()> {
        if service == "apply" {
            let (wanted, transition) = scene::applied(&call.data).map_err(HassError::msg)?;
            return self.reach(&wanted, transition, &call.context).await;
        }
        let mut new = Some(scene::created(&call.data).map_err(HassError::msg)?);
        self.in_turn(|| {
            if let Some(new) = new.take() {
                self.create(new);
            }
        })
        .map_err(HassError::msg)
    }

    fn create(self: &Arc<Self>, new: New) {
        let New {
            id,
            mut wanted,
            as_now,
        } = new;
        for entity_id in as_now {
            if let Some(state) = self.home.states().get(&entity_id) {
                let shown = Shown {
                    state: state.state,
                    attributes: state.attributes,
                };
                wanted.insert(entity_id, shown);
            } else {
                tracing::warn!(
                    target: "cave_home_helpers",
                    "{entity_id} is not there and is left out of the scene `{id}`"
                );
            }
        }
        if wanted.is_empty() {
            tracing::warn!(target: "cave_home_helpers", "the scene `{id}` would be empty");
            return;
        }
        let entity_id = format!("{DOMAIN}.{id}");
        if let Some(there) = self.scene(&entity_id) {
            if !there.thing.lock().is_made {
                tracing::warn!(
                    target: "cave_home_helpers",
                    "there is a scene `{id}` in your files, which stays as it is"
                );
                return;
            }
            self.remove(&there);
        }
        let thing = Thing {
            domain: DOMAIN,
            key: format!("{MADE}{id}"),
            object_id: id.clone(),
            name: Some(id),
            icon: None,
            settings: Settings::Scene(scene::Settings { id: None, wanted }),
            is_made: true,
        };
        self.add(thing.id(), thing);
    }

    /// Remove a scene that a service has made.
    fn delete(&self, asked: &Asked) -> Result<(), ControlError> {
        let deleted = self.in_turn(|| {
            let scene = self.scene(&asked.entity.id);
            match scene.filter(|scene| scene.thing.lock().is_made) {
                Some(scene) => {
                    self.remove(&scene);
                    Ok(())
                }
                // Nobody has meant this one.
                None if !asked.is_named => Err(ControlError::NotSupported),
                None => {
                    let what = "no service has made this scene, so none can delete it";
                    Err(ControlError::Unsuitable(what.to_owned()))
                }
            }
        });
        deleted.map_err(|refused| ControlError::Unreachable(refused.to_string()))?
    }

    fn scene(&self, entity_id: &str) -> Option<Arc<Unit>> {
        let is_it = |unit: &Arc<Unit>| unit.entity_id == entity_id && unit.is_of(DOMAIN);
        self.all().into_iter().find(is_it)
    }

    /// Remove the scenes that services had made before this start. In Home
    /// Assistant they are gone then as well.
    pub fn forget_made(&self) {
        for entry in self.home.entities().list() {
            let is_made = entry.platform == DOMAIN && entry.unique_id.starts_with(MADE);
            if is_made && self.scene(&entry.entity_id).is_none() {
                // The only error is that it is gone.
                let _ = self.home.remove_entity(&entry.entity_id);
            }
        }
    }
}
