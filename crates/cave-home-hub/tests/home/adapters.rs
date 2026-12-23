// SPDX-License-Identifier: Apache-2.0
//! What the code of an adapter may do, and what a mistake in it does not do to
//! the rest of the home.

use crate::support::{Scratch, TestError, TestResult, WAIT, entity, notes};
use cave_home_hub::service::{EntityService, Whom};
use cave_home_hub::{
    Attributes, BoxFuture, Command, Control, ControlError, Event, FILE_NAME, Home,
};
use serde_json::{Value, json};
use std::fs;
use std::future::ready;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

/// Do `what` on a thread of its own, or fail the test when it is not done within
/// [`WAIT`].
fn in_time<T: Send + 'static>(what: impl FnOnce() -> T + Send + 'static) -> Result<T, TestError> {
    let (sender, done) = channel();
    thread::spawn(move || sender.send(what()));
    let done = done.recv_timeout(WAIT);
    done.map_err(|_| "the home stands still".into())
}

/// The way to a pump that is on a cable. A thread listens there, and whoever
/// lets the way go ends the thread and waits until it has let the cable go, for
/// the next one to have it. The last thing the thread does is `last`.
struct Cable {
    is_over: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Cable {
    fn new(last: impl FnOnce() + Send + 'static) -> Self {
        let (is_over, ends) = channel::<()>();
        let thread = thread::spawn(move || {
            // Until the other end is dropped.
            let _ = ends.recv();
            last();
        });
        Self {
            is_over: Some(is_over),
            thread: Some(thread),
        }
    }
}

impl Drop for Cable {
    fn drop(&mut self) {
        drop(self.is_over.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Control for Cable {
    fn command(&self, _: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(ready(Ok(())))
    }
}

/// A home with a pump and its meter, and what the thread of a cable says last.
struct Cellar {
    home: Home,
    _scratch: Scratch,
    said: Sender<&'static str>,
    heard: Receiver<&'static str>,
}

impl Cellar {
    fn new() -> Result<Self, TestError> {
        let scratch = Scratch::new()?;
        let home = scratch.home()?;
        home.add_entity(entity("sensor", "1", "Meter"), None)?;
        let (said, heard) = channel();
        Ok(Self {
            home,
            _scratch: scratch,
            said,
            heard,
        })
    }

    /// A cable whose thread reports that the meter says `last` at the end.
    fn cable(&self, last: &'static str) -> Cable {
        let (home, said) = (self.home.clone(), self.said.clone());
        Cable::new(move || {
            let _ = home.report("sensor.meter", last, Attributes::new());
            let _ = said.send(last);
        })
    }

    /// Wait until the thread of a cable has said its last word, `last`, and see
    /// that the home has taken it.
    fn expect(&self, last: &str) -> TestResult {
        assert_eq!(self.heard.recv_timeout(WAIT)?, last);
        assert!(self.home.states().is_state("sensor.meter", last));
        Ok(())
    }
}

/// A pump is taken away, or gets a new cable, or its adapter takes its service
/// back. All of that is a change of the home, and what the thread of the old
/// cable has to report is one as well.
#[test]
fn an_adapter_may_wait_for_its_own_thread_when_it_goes() -> TestResult {
    let cellar = Cellar::new()?;
    let pump = || entity("switch", "1", "Pump");
    let own = cellar.home.add(pump(), Some(Arc::new(cellar.cable("1"))))?;

    let (home, next) = (cellar.home.clone(), Arc::new(cellar.cable("2")));
    in_time(move || home.add(pump(), Some(next)))??;
    cellar.expect("1")?;
    in_time(move || own.remove())??;
    cellar.expect("2")?;

    let own = cellar.home.add(pump(), Some(Arc::new(cellar.cable("3"))))?;
    let (home, id) = (cellar.home.clone(), own.id().ok_or("no id")?);
    in_time(move || home.remove_entity(&id))??;
    cellar.expect("3")?;

    let pumps = Whom::Domain("switch");
    let prime = EntityService::new("pump", "prime", pumps, |_| Ok(()));
    let cable = cellar.cable("4");
    let handle = cellar.home.add_service(prime, move |_, ()| {
        let _ = &cable;
        ready(Ok(None))
    })?;
    in_time(move || drop(handle))?;
    cellar.expect("4")
}

/// The way to a device that is not let go before somebody says so.
struct Slow {
    begins: Sender<()>,
    /// Under a lock, so that the way can be shared.
    goes_on: Mutex<Receiver<()>>,
}

impl Drop for Slow {
    fn drop(&mut self) {
        let _ = self.begins.send(());
        if let Ok(goes_on) = self.goes_on.get_mut() {
            let _ = goes_on.recv();
        }
    }
}

impl Control for Slow {
    fn command(&self, _: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(ready(Ok(())))
    }
}

/// Whatever an adapter still has to do at the end, what a person has changed last
/// is saved by then.
#[test]
fn a_stop_saves_before_it_lets_the_devices_go() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let (begins, has_begun) = channel();
    let (go_on, goes_on) = channel();
    let goes_on = Mutex::new(goes_on);
    let way = Slow { begins, goes_on };
    home.add_entity(entity("switch", "1", "Pump"), Some(Arc::new(way)))?;
    home.areas().create("Cellar")?;
    let (sender, stopped) = channel();
    thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new();
        let _ = sender.send(runtime.map(|runtime| runtime.block_on(home.stop())));
    });
    has_begun.recv_timeout(WAIT)?;
    let saved = fs::read_to_string(scratch.path().join(FILE_NAME))?;
    assert!(saved.contains("Cellar"), "{saved}");
    go_on.send(())?;
    stopped.recv_timeout(WAIT)???;
    Ok(())
}

/// A device whose adapter has a mistake in it.
struct Mistaken;

impl Control for Mistaken {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        assert_ne!(command, Command::OFF, "a mistake on the way to the device");
        Box::pin(async move {
            assert_ne!(command, Command::ON, "a mistake while it is asked");
            Ok(())
        })
    }
}

/// Everything goes off for the night, and one of the lamps has an adapter with a
/// mistake. The others go off (`asyncio.gather` with `return_exceptions` in
/// `entity_service_call`, `helpers/service.py`).
#[tokio::test]
async fn a_mistake_in_one_adapter_is_an_error_of_its_device_alone() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    home.add_entity(entity("light", "1", "Attic"), Some(Arc::new(Mistaken)))?;
    let (control, mut asked) = notes();
    home.add_entity(entity("light", "2", "Bath"), control)?;
    for (service, command) in [("turn_on", Command::ON), ("turn_off", Command::OFF)] {
        let all = Some(json!({ "entity_id": "all" }));
        let called = home.services().call("light", service, all, None, false);
        let error = called.await.err().ok_or("it is no error")?;
        assert_eq!(
            error.to_string(),
            "light.attic: the device cannot be reached: the part of your home that speaks with it \
             has failed"
        );
        assert_eq!(asked.try_recv()?, command);
    }
    Ok(())
}

/// Whoever listens and makes a mistake does not end the adapter that has
/// reported, and the others hear of it (`async_fire_internal`, `core.py`).
#[test]
fn a_mistake_in_a_listener_is_nobody_elses() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let lamp = home.add(entity("light", "1", "Lamp"), None)?;
    let is_on = |event: &Event| event.data["new_state"]["state"] == "on";
    let fails = Arc::new(move |event: &Event| assert!(!is_on(event), "a mistake"));
    let fails_to_choose = Arc::new(move |event: &Event| {
        assert!(!is_on(event), "a mistake");
        true
    });
    let (sender, heard) = channel();
    let listener = Arc::new(move |event: &Event| {
        let _ = sender.send(event.data["new_state"]["state"].clone());
    });
    let bus = home.bus();
    let _listening = [
        bus.async_listen_dyn("state_changed", fails.clone()),
        bus.async_listen_filtered("state_changed", Arc::new(|_| ()), fails_to_choose),
        bus.async_listen_dyn("state_changed", listener),
    ];
    for state in ["on", "off"] {
        lamp.report(state, Attributes::new())?;
    }
    let _once = bus.async_listen_once_dyn("state_changed", fails);
    for state in ["on", "off"] {
        lamp.report(state, Attributes::new())?;
    }
    let heard: Vec<Value> = heard.try_iter().collect();
    assert_eq!(heard, ["on", "off", "on", "off"]);
    Ok(())
}
