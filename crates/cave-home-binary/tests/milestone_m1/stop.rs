// SPDX-License-Identifier: Apache-2.0
//! The stop of a home in which something happens at that moment.
//!
//! The home runs in the process of the test here, so that the test can have a
//! device of its own in it and look at it while it stops. Everybody else talks
//! to it over the same sockets as always.

use crate::address::own_address;
use crate::browser::Phone;
use crate::program::{Access, Program, SignIn};
use crate::scratch::Scratch;
use crate::support::{TestError, TestResult, within};
use crate::tasmota::{reading_lamp, wall_switch};
use cave_home_binary::cli::ServeRole;
use cave_home_binary::config::{Config, ConfigLayer, Layer};
use cave_home_binary::server::{Listeners, RuntimeConfig, run_until_on_listeners_with_home};
use cave_home_hub::{
    Attributes, BoxFuture, Command, Control, ControlError, Event, Home, NewEntity, Refused, State,
};
use serde_json::json;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Semaphore, oneshot};
use tokio::task::JoinHandle;

/// A home that runs, and everything a person knows of it.
pub struct Hub {
    pub home: Home,
    pub page: SocketAddr,
    pub people: SignIn,
    access: Access,
    pub stop: oneshot::Sender<()>,
    pub running: JoinHandle<std::io::Result<()>>,
}

impl Hub {
    async fn start(data_dir: &Path) -> Result<Self, TestError> {
        Self::start_with(data_dir, |_| {}).await
    }

    /// The same, with something that only a test can say in its `settings`.
    pub async fn start_with(
        data_dir: &Path,
        settings: impl FnOnce(&mut RuntimeConfig),
    ) -> Result<Self, TestError> {
        let flags = ConfigLayer {
            data_dir: Some(data_dir.to_string_lossy().into_owned()),
            ..ConfigLayer::empty(Layer::Flags)
        };
        let config = Config::from_layers(&[ConfigLayer::defaults(), flags])?;
        let mut config = RuntimeConfig::for_role(ServeRole::Server, &config);
        settings(&mut config);
        let here = own_address();
        let own = TcpListener::bind((here, 0)).await?;
        let devices = TcpListener::bind((here, 0)).await?;
        let page = TcpListener::bind((here, 0)).await?;
        let (at_devices, at_page) = (devices.local_addr()?, page.local_addr()?);
        let listeners = Listeners {
            own,
            devices: Some(devices),
            page: Some(page),
        };
        let (sender, home) = oneshot::channel();
        let (stop, stopped) = oneshot::channel();
        let running = tokio::spawn(run_until_on_listeners_with_home(
            config,
            listeners,
            |home: &Home| {
                let _ = sender.send(home.clone());
            },
            async {
                let _ = stopped.await;
            },
        ));
        Ok(Self {
            home: within("the start of the home", home).await??,
            page: at_page,
            // Both files are there before anything runs.
            people: SignIn::read(&data_dir.join("portal-sign-in.txt"))?,
            access: Access {
                broker: at_devices,
                sign_in: SignIn::read(&data_dir.join("device-sign-in.txt"))?,
            },
            stop,
            running,
        })
    }

    /// Add a lamp that is called `name`. Returns its id, what it is asked for,
    /// and how often it may do that: the test decides.
    fn add_lamp(
        &self,
        name: &str,
    ) -> Result<(String, UnboundedReceiver<Command>, Arc<Semaphore>), TestError> {
        let (sender, asked) = unbounded_channel();
        let may = Arc::new(Semaphore::new(0));
        let lamp = Lamp {
            asked: sender,
            may: may.clone(),
        };
        let entity = NewEntity {
            platform: "test".to_owned(),
            unique_id: name.to_owned(),
            domain: "light".to_owned(),
            name: name.to_owned(),
            device: None,
        };
        let id = self.home.add_entity(entity, Some(Arc::new(lamp)))?;
        self.home.report(&id, "off", Attributes::new())?;
        Ok((id, asked, may))
    }

    /// Wait until the state of `id` is `state`.
    pub async fn until_it_is(&self, id: &str, state: &str) -> TestResult {
        self.until(id, |now| now.state == state).await?;
        Ok(())
    }

    /// Wait until the state of `id` is as `wanted`, and return it.
    pub async fn until(
        &self,
        id: &str,
        wanted: impl Fn(&State) -> bool,
    ) -> Result<State, TestError> {
        let (sender, mut changes) = unbounded_channel();
        let hear = move |_: &Event| {
            let _ = sender.send(());
        };
        let bus = self.home.bus();
        let _listening = bus.async_listen_dyn("state_changed", Arc::new(hear));
        loop {
            let state = self.home.states().get(id);
            if let Some(state) = state.as_ref().filter(|state| wanted(state)) {
                return Ok(state.clone());
            }
            within(&format!("a change of {id}, {state:?}"), changes.recv()).await?;
        }
    }
}

/// A lamp of the test. Whoever wants something of it waits until it may.
struct Lamp {
    asked: UnboundedSender<Command>,
    may: Arc<Semaphore>,
}

impl Control for Lamp {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let _ = self.asked.send(command);
        Box::pin(async {
            let may = self.may.acquire().await;
            may.map_err(|_| ControlError::NotSupported)?.forget();
            Ok(())
        })
    }
}

/// Wait until nobody can connect to `address` any more.
async fn until_closed(address: SocketAddr) -> TestResult {
    let closed = async {
        while TcpStream::connect(address).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    within("the end of a port", closed).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_button_that_was_pressed_before_the_stop_does_its_work() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (lamp, mut asked, may) = hub.add_lamp("Hall")?;
    let mut phone = Phone::new(hub.page);
    phone.sign_in(&hub.people).await?;
    let press = tokio::spawn(async move { phone.press("Hall").await });
    let command = within("a command for the lamp", asked.recv()).await?;
    assert_eq!(command, Some(Command::ON));

    let _ = hub.stop.send(());
    // Nobody else opens the page. Whoever has pressed a button still waits,
    // and everything the lamp needs for its answer runs.
    until_closed(hub.page).await?;
    assert!(!press.is_finished());
    hub.home.report(&lamp, "on", Attributes::new())?;
    TcpStream::connect(hub.access.broker).await?;
    may.add_permits(1);
    within("the answer to the phone", press).await???;

    within("the stop of the hub", hub.running).await???;
    let late = hub.home.report(&lamp, "off", Attributes::new());
    assert_eq!(late, Err(Refused::Stopped));
    until_closed(hub.access.broker).await
}

/// Whatever the answer is: it was in time, or the device does not listen any
/// more, or the home has stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whoever_wants_something_of_a_device_during_the_stop_gets_an_answer() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let _lamp = reading_lamp().plug_in(&hub.access).await?;
    hub.until_it_is("light.reading_lamp", "off").await?;
    let mut answers = Vec::new();
    let mut stop = Some(hub.stop);
    for number in 0..200 {
        let home = hub.home.clone();
        answers.push(tokio::spawn(async move {
            let data = json!({ "entity_id": "light.reading_lamp" });
            let services = home.services();
            let answer = services.call("light", "toggle", Some(data), None, false);
            answer.await.is_ok()
        }));
        if number == 100 {
            stop.take().map(|stop| stop.send(()));
        }
    }
    let mut in_time = 0;
    for answer in answers {
        in_time += usize::from(within("an answer", answer).await??);
    }
    // Some of them were earlier than the stop.
    assert!(in_time > 0);
    within("the stop of the hub", hub.running).await???;
    Ok(())
}

/// The devices are still there when a rule for the stop has its time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rule_for_the_stop_reaches_its_lamp() -> TestResult {
    let folder = Scratch::new()?;
    let rule = r#"
- alias: "Reading lamp off when the home stops"
  triggers:
    - trigger: homeassistant
      event: shutdown
  actions:
    - action: light.turn_off
      target:
        entity_id: light.reading_lamp
"#;
    std::fs::write(folder.path().join("automations.yaml"), rule)?;
    let hub = Hub::start(folder.path()).await?;
    let mut lamp = reading_lamp();
    lamp.is_on = true;
    let lamp = lamp.plug_in(&hub.access).await?;
    hub.until_it_is("light.reading_lamp", "on").await?;
    let _ = hub.stop.send(());
    within("the stop of the hub", hub.running).await???;
    let lamp = lamp.wait_for_the_end().await?;
    assert!(!lamp.is_on, "nobody has told the lamp to go off");
    Ok(())
}

/// A rule has switched the lamp on, and was to switch it off an hour later. It
/// ends with the home, and whoever reads the log can look after the lamp.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_log_names_a_rule_that_ends_in_the_middle() -> TestResult {
    let folder = Scratch::new()?;
    let rule = r#"
- alias: "Light for whoever comes in"
  triggers:
    - trigger: state
      entity_id: switch.wall_switch
      to: "on"
  actions:
    - action: light.turn_on
      target:
        entity_id: light.reading_lamp
    - delay: "01:00:00"
    - action: light.turn_off
      target:
        entity_id: light.reading_lamp
"#;
    let nobody = rule
        .replace("comes in", "goes out")
        .replace("wall", "other");
    std::fs::write(
        folder.path().join("automations.yaml"),
        rule.to_owned() + &nobody,
    )?;
    let home = Program::run(folder.path(), &[]).await?;
    let mut phone = Phone::new(home.page()?);
    phone.sign_in(&home.for_people()?).await?;
    let mut page = phone.leave_open().await?;
    let access = home.for_devices()?;
    let lamp = reading_lamp().plug_in(&access).await?;
    let wall = wall_switch().plug_in(&access).await?;
    phone.sees(&mut page, "Reading lamp", "Off").await?;
    phone.sees(&mut page, "Wall switch", "Off").await?;
    wall.press()?;
    phone.sees(&mut page, "Reading lamp", "On").await?;
    let printed = home.stop().await?;
    let about: Vec<&String> = printed
        .iter()
        .filter(|line| line.contains("middle"))
        .collect();
    let [line] = about[..] else {
        return Err(format!("{printed:#?}").into());
    };
    assert!(line.contains("\"Light for whoever comes in\""), "{line}");
    assert!(lamp.wait_for_the_end().await?.is_on);
    Ok(())
}

/// When a home stops, its devices go one after the other. That is no reason for
/// a rule to switch anything on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_rule_takes_the_stop_for_something_that_happens_at_home() -> TestResult {
    let folder = Scratch::new()?;
    let rule = r#"
- alias: "Light in the hall when the switch at the wall has no power"
  triggers:
    - trigger: state
      entity_id: switch.wall_switch
      to: unavailable
  actions:
    - action: light.turn_on
      target:
        entity_id: light.hall
"#;
    std::fs::write(folder.path().join("automations.yaml"), rule)?;
    let hub = Hub::start(folder.path()).await?;
    let (_, mut asked, may) = hub.add_lamp("Hall")?;
    may.add_permits(10);
    let wall = wall_switch().plug_in(&hub.access).await?;
    hub.until_it_is("switch.wall_switch", "off").await?;

    // It works.
    let wall = wall.unplug().await?;
    let command = within("the rule", asked.recv()).await?;
    assert_eq!(command, Some(Command::ON));
    let _wall = wall.plug_in(&hub.access).await?;
    hub.until_it_is("switch.wall_switch", "off").await?;
    assert!(asked.try_recv().is_err());

    let _ = hub.stop.send(());
    within("the stop of the hub", hub.running).await???;
    let states = hub.home.states();
    assert!(states.is_state("switch.wall_switch", "unavailable"));
    assert!(
        asked.try_recv().is_err(),
        "the rule has switched the light on"
    );
    Ok(())
}
