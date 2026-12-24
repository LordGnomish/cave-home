// SPDX-License-Identifier: Apache-2.0
//! Commands to the bridge: one after the other, and not more of them than it
//! can pass on to the lamps.
//!
//! The bridge talks to the lamps by radio, and the documentation of Hue
//! advises ten commands a second for lamps and one for groups
//! (<https://developers.meethue.com/develop/application-design-guidance/hue-system-performance/>).

use super::light::{Abilities, Now, turn_off};
use super::view::Switched;
use crate::errors::HueError;
use crate::v2::controllers::base::V2Request;
use crate::v2::transport::{ANSWER_LIMIT, ReqwestTransport};
use cave_home_hub::command::Flash;
use cave_home_hub::{BoxFuture, Command, Control, ControlError};
use parking_lot::Mutex as Lock;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::{Mutex, Notify};
use tokio::time::{Instant, sleep, sleep_until};

/// What a bridge that has too much to do is given before the next attempt,
/// and as much more before each one after it. aiohue does the same.
const BUSY_PAUSE: Duration = Duration::from_millis(250);

/// An attempt that fails sooner than this was on a connection that the bridge
/// had closed, so it is made once more.
const AT_ONCE: Duration = Duration::from_secs(1);

/// The type of the lamps of a room or a zone together.
const GROUP: &str = "grouped_light";

/// The way of all commands to one bridge.
pub struct Link {
    /// It changes when the bridge gets another address.
    transport: Lock<ReqwestTransport>,
    /// Whether the bridge was there when somebody looked last.
    is_up: AtomicBool,
    /// How many commands have found no bridge.
    failures: AtomicU64,
    /// Told when a command has found no bridge.
    pub troubled: Notify,
    /// Told when somebody has chosen a scene.
    pub chosen: Notify,
    lamps: Lane,
    groups: Lane,
    /// Held while a command is on its way.
    wire: Mutex<()>,
}

/// Commands of one kind, in the order in which they were asked for.
struct Lane {
    /// When the next one may go.
    next: Mutex<Instant>,
    gap: Duration,
}

impl Lane {
    fn new(gap: Duration) -> Self {
        Self {
            next: Mutex::new(Instant::now()),
            gap,
        }
    }
}

impl Link {
    pub fn new(transport: ReqwestTransport, light_gap: Duration, group_gap: Duration) -> Self {
        Self {
            transport: Lock::new(transport),
            is_up: AtomicBool::new(false),
            failures: AtomicU64::new(0),
            troubled: Notify::new(),
            chosen: Notify::new(),
            lamps: Lane::new(light_gap),
            groups: Lane::new(group_gap),
            wire: Mutex::new(()),
        }
    }

    pub fn transport(&self) -> ReqwestTransport {
        self.transport.lock().clone()
    }

    /// Reach the bridge by `transport` from now on.
    pub fn go_by(&self, transport: ReqwestTransport) {
        *self.transport.lock() = transport;
    }

    /// Say whether the bridge is there. While it is not, no command waits for
    /// it.
    pub fn is_up(&self, is_up: bool) {
        self.is_up.store(is_up, Ordering::SeqCst);
    }

    /// Ask for `body` at the resource `id` of the type `kind`. It is done when
    /// the bridge has taken it.
    pub async fn send(&self, kind: &str, id: &str, body: Value) -> Result<(), ControlError> {
        let failures = self.failures.load(Ordering::SeqCst);
        // A scene is for several lamps at once as well. To change something
        // about it is for none.
        let is_scene = ["scene", "smart_scene"].contains(&kind) && body.get("recall").is_some();
        let lane = if kind == GROUP || is_scene {
            &self.groups
        } else {
            &self.lamps
        };
        let mut next = lane.next.lock().await;
        sleep_until(*next).await;
        let _on_the_way = self.wire.lock().await;
        // Somebody has waited in vain in the meantime. The others need not.
        let is_there =
            self.is_up.load(Ordering::SeqCst) && self.failures.load(Ordering::SeqCst) == failures;
        if !is_there {
            return Err(gone());
        }
        *next = Instant::now() + lane.gap;
        drop(next);

        let path = format!("resource/{kind}/{id}");
        let started = Instant::now();
        let mut pause = BUSY_PAUSE;
        let mut again = true;
        loop {
            match self.transport().put(&path, body.clone()).await {
                Ok(answer) => {
                    let mut errors = answer.errors.into_iter().map(|error| error.description);
                    // The lamp may be off at the wall. Home Assistant takes
                    // that for done as well (`async_request_call`).
                    let refused = errors.find(|error| !error.contains("may not have effect"));
                    return refused.map_or(Ok(()), |error| Err(refusal(&error)));
                }
                Err(HueError::BridgeBusy(_)) if started.elapsed() + pause < ANSWER_LIMIT => {
                    sleep(pause).await;
                    pause += BUSY_PAUSE;
                }
                Err(HueError::Transport(_)) if again && started.elapsed() < AT_ONCE => {
                    again = false;
                }
                Err(HueError::Transport(error)) => {
                    tracing::warn!(
                        target: "cave_home_hue",
                        "a command did not reach the Hue bridge: {error} — your home looks \
                         whether it is there"
                    );
                    self.failures.fetch_add(1, Ordering::SeqCst);
                    self.troubled.notify_one();
                    return Err(gone());
                }
                Err(error) => {
                    if matches!(error, HueError::Unauthorized(_)) {
                        self.troubled.notify_one();
                    }
                    return Err(refusal(&error.to_string()));
                }
            }
        }
    }
}

fn gone() -> ControlError {
    ControlError::Unreachable("the Hue bridge does not answer".to_owned())
}

fn refusal(error: &str) -> ControlError {
    ControlError::Unreachable(format!("the Hue bridge has refused: {error}"))
}

/// What a command goes to: a lamp, or the lamps of a room or a zone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub is_group: bool,
    /// The id of the `light` or the `grouped_light`.
    pub id: String,
    pub can: Abilities,
    /// The devices of its lamps. One of them shows which it is by itself.
    pub devices: Vec<String>,
}

/// The switch for something of the bridge that is no lamp.
pub struct Switch {
    pub link: Arc<Link>,
    pub switched: Switched,
    /// The id of its resource.
    pub id: String,
}

impl Control for Switch {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let is_on = match command {
                Command::TurnOn(_) => true,
                Command::TurnOff(_) => false,
                _ => return Err(ControlError::NotSupported),
            };
            let body = self.switched.body(is_on);
            self.link.send(self.switched.kind, &self.id, body).await
        })
    }
}

/// The way from the home to a [`Target`].
pub struct Way {
    pub link: Arc<Link>,
    pub target: Target,
    /// How it is at the moment.
    pub now: Arc<Lock<Now>>,
    /// The same of each lamp in it, for a room or a zone.
    pub lamps: Vec<Arc<Lock<Now>>>,
}

impl Way {
    async fn send(&self, body: Value) -> Result<(), ControlError> {
        let kind = if self.target.is_group { GROUP } else { "light" };
        self.link.send(kind, &self.target.id, body).await
    }

    /// Short is one time, after which the lamp is as before. Long is for some
    /// seconds, and the lamp is on then.
    async fn flash(&self, flash: Flash) -> Result<(), ControlError> {
        if flash == Flash::Long {
            return self.send(json!({"alert": {"action": "breathe"}})).await;
        }
        let mut answer = Ok(());
        for device in &self.target.devices {
            let body = json!({"identify": {"action": "identify"}});
            answer = answer.and(self.link.send("device", device, body).await);
        }
        answer
    }
}

impl Control for Way {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            match command {
                Command::TurnOn(wanted) => {
                    // The bridge does one or the other well, and not both.
                    if let Some(flash) = wanted.flash {
                        return self.flash(flash).await;
                    }
                    let now = self.now.lock().clone();
                    self.send(self.target.can.turn_on(&wanted, &now)?).await
                }
                Command::TurnOff(wanted) => {
                    if let Some(flash) = wanted.flash {
                        return self.flash(flash).await;
                    }
                    // Somebody may switch on only one of the lamps then.
                    let all = std::iter::once(&self.now).chain(&self.lamps);
                    let before: Vec<Option<f64>> = all
                        .clone()
                        .map(|now| now.lock().to_come_back_to())
                        .collect();
                    self.send(turn_off(wanted.transition)).await?;
                    if wanted.transition.is_some() {
                        for (now, before) in all.zip(before) {
                            now.lock().goes_off_slowly(before);
                        }
                    }
                    Ok(())
                }
                _ => Err(ControlError::NotSupported),
            }
        })
    }
}
