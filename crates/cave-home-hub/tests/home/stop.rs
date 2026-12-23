// SPDX-License-Identifier: Apache-2.0
//! The stop: everything the home has started ends, and nothing changes any
//! more.

use crate::support::{Scratch, TestError, TestResult, entity, notes, within};
use cave_home_hub::{
    Attributes, AutomationConfig, BoxFuture, Command, Control, ControlError, FILE_NAME, HassError,
    Home, Refused,
};
use serde_json::{Value, json};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// When the entity `binary_sensor.motion` becomes `on`, the home does
/// `actions` one after the other.
fn rule(actions: &Value) -> Result<AutomationConfig, serde_json::Error> {
    let motion = "binary_sensor.motion";
    serde_json::from_value(json!({
        "id": "hall",
        "triggers": [{ "platform": "state", "entity_id": motion, "to": "on" }],
        "actions": actions,
    }))
}

/// The action that switches the lamp on.
fn lamp_on() -> Value {
    let data = json!({ "entity_id": "light.lamp" });
    json!({ "action": "service", "domain": "light", "service": "turn_on", "data": data })
}

/// A home with a sensor `Motion` and a lamp behind `control`, in which
/// somebody passes the sensor and `actions` begin.
fn somebody_passes(
    scratch: &Scratch,
    control: Option<Arc<dyn Control>>,
    actions: &Value,
) -> Result<Home, TestError> {
    let home = scratch.home()?;
    let motion = home.add_entity(entity("binary_sensor", "1", "Motion"), None)?;
    home.add_entity(entity("light", "2", "Lamp"), control)?;
    home.automations().add(rule(actions)?)?;
    home.report(&motion, "on", Attributes::new())?;
    Ok(home)
}

/// A device that never answers, and says when it is asked and when nobody
/// waits for its answer any more.
struct Silent(UnboundedSender<&'static str>);

/// Says that nobody waits any more when it is dropped.
struct Waiting(UnboundedSender<&'static str>);

impl Drop for Waiting {
    fn drop(&mut self) {
        let _ = self.0.send("left");
    }
}

impl Control for Silent {
    fn command(&self, _command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async {
            let _waiting = Waiting(self.0.clone());
            let _ = self.0.send("asked");
            std::future::pending().await
        })
    }
}

fn silent() -> (Option<Arc<dyn Control>>, UnboundedReceiver<&'static str>) {
    let (sender, said) = unbounded_channel();
    (Some(Arc::new(Silent(sender))), said)
}

#[tokio::test]
async fn a_stop_ends_what_waits_for_a_device() -> TestResult {
    let scratch = Scratch::new()?;
    let (control, mut said) = silent();
    let home = somebody_passes(&scratch, control, &json!([lamp_on()]))?;
    assert_eq!(within(said.recv()).await?, Some("asked"));
    within(home.stop()).await??;
    // When the stop is over, not some time later.
    assert_eq!(said.try_recv(), Ok("left"));
    Ok(())
}

/// A device whose adapter holds the home, to report to it.
struct Reports {
    home: Home,
    notes: Arc<dyn Control>,
}

impl Control for Reports {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let reported = self.home.report("light.lamp", "on", Attributes::new());
        Box::pin(async move {
            reported.map_err(|error| ControlError::Unreachable(error.to_string()))?;
            self.notes.command(command).await
        })
    }
}

#[tokio::test]
async fn nothing_of_a_home_is_left_after_its_stop() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let motion = home.add_entity(entity("binary_sensor", "1", "Motion"), None)?;
    let (control, mut asked) = notes();
    let reports = Reports {
        home: home.clone(),
        notes: control.ok_or("no control")?,
    };
    home.add_entity(entity("light", "2", "Lamp"), Some(Arc::new(reports)))?;
    let hour = json!({ "action": "delay", "milliseconds": 3_600_000 });
    home.automations()
        .add(rule(&json!([lamp_on(), hour, lamp_on()]))?)?;
    home.report(&motion, "on", Attributes::new())?;
    let on = Command::TurnOn { brightness: None };
    assert_eq!(within(asked.recv()).await?, Some(on));
    // From here on it waits for an hour, with the bus, the states and the
    // services at hand.
    let bus = Arc::downgrade(home.bus());
    let services = Arc::downgrade(home.services());
    home.stop().await?;
    assert_eq!(within(asked.recv()).await?, None);
    // No trigger listens any more.
    assert_eq!(home.bus().async_listeners(), []);
    drop(home);
    assert!(bus.upgrade().is_none(), "something still holds the bus");
    assert!(
        services.upgrade().is_none(),
        "something still holds the services"
    );
    Ok(())
}

#[tokio::test]
async fn after_the_stop_nothing_changes_any_more() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let kitchen = home.areas().create("Kitchen")?;
    let (control, mut asked) = notes();
    let lamp = home.add_entity(entity("light", "1", "Lamp"), control)?;
    home.report(&lamp, "on", Attributes::new())?;
    home.stop().await?;
    let path = scratch.path().join(FILE_NAME);
    let written = std::fs::read(&path)?;

    let stopped = || Refused::Stopped;
    let again = home.add_entity(entity("light", "2", "Other"), None);
    assert_eq!(again, Err(stopped()));
    assert_eq!(home.report(&lamp, "off", Attributes::new()), Err(stopped()));
    assert_eq!(home.set_available(&lamp, false), Err(stopped()));
    assert_eq!(home.remove_entity(&lamp), Err(stopped()));
    assert_eq!(home.entities().rename(&lamp, Some("Other")), Err(stopped()));
    assert_eq!(home.entities().set_area(&lamp, None), Err(stopped()));
    assert_eq!(home.devices().rename("1", None), Err(stopped()));
    assert_eq!(home.devices().set_area("1", None), Err(stopped()));
    assert_eq!(home.areas().create("Hall"), Err(stopped()));
    assert_eq!(home.areas().rename(&kitchen.id, "Hall"), Err(stopped()));
    assert_eq!(home.areas().remove(&kitchen.id), Err(stopped()));
    assert_eq!(home.automations().add(rule(&json!([]))?), Err(stopped()));
    let data = json!({ "entity_id": "light.lamp" });
    for service in ["light", "homeassistant"] {
        let called = home
            .services()
            .call(service, "turn_on", Some(data.clone()), None, false);
        let error = called.await.err().ok_or("it was called")?;
        assert!(
            matches!(&error, HassError::Other(why) if *why == stopped().to_string()),
            "{error}"
        );
    }
    assert_eq!(within(asked.recv()).await?, None);

    // What it knew can still be read.
    assert!(home.states().is_state(&lamp, "on"));
    assert_eq!(home.areas().list(), [kitchen]);
    // And a second stop does nothing.
    home.stop().await?;
    assert_eq!(std::fs::read(&path)?, written);
    Ok(())
}

#[tokio::test]
async fn whoever_stops_the_home_waits_until_it_has_stopped() -> TestResult {
    let scratch = Scratch::new()?;
    let (control, mut said) = silent();
    let home = somebody_passes(&scratch, control, &json!([lamp_on()]))?;
    assert_eq!(within(said.recv()).await?, Some("asked"));
    let path = scratch.path().join(FILE_NAME);
    let stop = || async {
        home.stop().await?;
        // The last thing it does.
        Ok::<bool, TestError>(path.exists())
    };
    let (one, other, third) = within(async { tokio::join!(stop(), stop(), stop()) }).await?;
    assert!(one? && other? && third?);
    Ok(())
}

/// The program is to stop it. If it does not, tasks do not go on without a
/// home, and dropping it is allowed anywhere.
#[tokio::test]
async fn a_home_that_nobody_holds_ends_by_itself() -> TestResult {
    let scratch = Scratch::new()?;
    let (control, mut said) = silent();
    let home = somebody_passes(&scratch, control, &json!([lamp_on()]))?;
    assert_eq!(within(said.recv()).await?, Some("asked"));
    drop(home);
    assert_eq!(within(said.recv()).await?, Some("left"));
    assert_eq!(within(said.recv()).await?, None);
    // One that has never been started as well.
    drop(Home::prepare(scratch.config())?);
    Ok(())
}

/// A device whose adapter does what it must not: it keeps the thread.
struct Blocking {
    asked: UnboundedSender<Command>,
    released: Mutex<Receiver<()>>,
}

impl Control for Blocking {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let _ = self.asked.send(command);
            if let Ok(released) = self.released.lock() {
                let _ = released.recv();
            }
            Ok(())
        })
    }
}

#[tokio::test]
async fn a_stop_does_not_wait_for_ever_for_an_adapter_that_does_not_let_go() -> TestResult {
    let scratch = Scratch::new()?;
    let (sender, mut asked) = unbounded_channel();
    let (release, released) = channel();
    let control = Blocking {
        asked: sender,
        released: Mutex::new(released),
    };
    let home = somebody_passes(&scratch, Some(Arc::new(control)), &json!([lamp_on()]))?;
    assert!(within(asked.recv()).await?.is_some());
    within(home.stop()).await??;
    // What the home knows is saved all the same.
    assert!(scratch.path().join(FILE_NAME).exists());
    drop(release);
    Ok(())
}
