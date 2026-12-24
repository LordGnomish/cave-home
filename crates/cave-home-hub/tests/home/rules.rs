// SPDX-License-Identifier: Apache-2.0
//! What rules from `automations.yaml` need of the running home: that it says
//! when it starts and stops, its rooms and devices, and an entity for each
//! rule.

use crate::support::{
    Scratch, TestError, TestResult, attributes, device, entity, has_run, next_step, notes, within,
};
use cave_home_automation::rules;
use cave_home_hub::{
    Attributes, BoxFuture, Command, Control, ControlError, DeviceInfo, Home, NewEntity, Refused,
    TestClock,
};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use time::macros::datetime;
use tokio::sync::mpsc::UnboundedReceiver;

const ON: Command = Command::ON;
const OFF: Command = Command::OFF;

fn follow(home: &Home, text: &str) -> TestResult {
    let file = rules::from_text(text).map_err(|problems| format!("{problems:?}"))?;
    for rule in file.rules {
        home.automations().add(rule.config)?;
    }
    Ok(())
}

/// A home with a lamp and the rules in `text`, by a clock that the test holds.
fn home_with(
    scratch: &Scratch,
    text: &str,
) -> Result<(Home, TestClock, UnboundedReceiver<Command>), TestError> {
    let hands = TestClock::at(datetime!(2021-06-01 21:00 UTC));
    let prepared = Home::prepare(scratch.config())?;
    let home = prepared.with_clock(hands.clock()).start();
    let (control, asked) = notes();
    home.add_entity(entity("light", "1", "Lamp"), control)?;
    follow(&home, text)?;
    Ok((home, hands, asked))
}

fn state(home: &Home, entity_id: &str) -> Option<String> {
    home.states().get(entity_id).map(|state| state.state)
}

/// What a service is called with.
async fn call(home: &Home, name: &str, data: Value) -> TestResult {
    let (domain, service) = name.split_once('.').ok_or("a service has a dot")?;
    let call = home
        .services()
        .call(domain, service, Some(data), None, false);
    within(call).await??;
    Ok(())
}

const STARTS: &str = r"
- id: starts
  triggers:
    - trigger: homeassistant
      event: start
  actions:
    - action: light.turn_on
      target: { entity_id: light.lamp }
";

/// The devices have a moment to come back first.
#[tokio::test]
async fn a_rule_begins_when_the_home_has_started_and_once() -> TestResult {
    let scratch = Scratch::new()?;
    let (home, hands, mut asked) = home_with(&scratch, STARTS)?;
    hands.pass(Duration::from_secs(8));
    next_step(&home).await?;
    assert!(asked.try_recv().is_err());
    hands.pass(Duration::from_secs(3));
    assert_eq!(within(asked.recv()).await?, Some(ON));
    has_run(&home, "starts", 1).await?;
    // One that is added later was not there when the home started.
    follow(&home, &STARTS.replace("starts", "late"))?;
    hands.pass(Duration::from_secs(3600));
    next_step(&home).await?;
    has_run(&home, "starts", 1).await?;
    has_run(&home, "late", 0).await?;
    home.stop().await?;
    Ok(())
}

const STOPS: &str = r"
- id: stops
  triggers:
    - trigger: homeassistant
      event: shutdown
  actions:
    - action: light.turn_off
      target: { entity_id: light.lamp }
    - delay: { milliseconds: 20 }
    - action: light.turn_on
      target: { entity_id: light.lamp }
";

#[tokio::test]
async fn a_rule_for_the_stop_comes_to_its_end_before_the_home_does() -> TestResult {
    let scratch = Scratch::new()?;
    let (home, _hands, mut asked) = home_with(&scratch, STOPS)?;
    within(home.stop()).await??;
    assert_eq!(asked.try_recv(), Ok(OFF));
    assert_eq!(asked.try_recv(), Ok(ON));
    assert!(asked.try_recv().is_err());
    // The second stop finds nothing to do.
    within(home.stop()).await??;
    assert!(asked.try_recv().is_err());
    Ok(())
}

/// A program ends the rules while its devices are still there. They are told
/// once, and nothing starts them afterwards.
#[tokio::test]
async fn the_rules_stop_before_the_devices() -> TestResult {
    let scratch = Scratch::new()?;
    let (home, _hands, mut asked) = home_with(&scratch, STOPS)?;
    let told = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = told.clone();
    let note = move |_: &cave_home_hub::Event| {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    };
    let _listening = home
        .bus()
        .async_listen_dyn("homeassistant_stop", Arc::new(note));
    within(home.stop_automations()).await?;
    assert_eq!(asked.try_recv(), Ok(OFF));
    assert_eq!(asked.try_recv(), Ok(ON));
    assert_eq!(home.automations().list().len(), 0);
    within(home.stop()).await??;
    assert!(asked.try_recv().is_err());
    assert_eq!(told.load(std::sync::atomic::Ordering::SeqCst), 1);
    Ok(())
}

/// A device that never answers.
struct Silent;

impl Control for Silent {
    fn command(&self, _: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(std::future::pending())
    }
}

/// What was going on before ends at once, and a rule that does not come to its
/// end holds the stop for a while and not for ever.
#[tokio::test]
async fn a_rule_for_the_stop_does_not_hold_it_for_ever() -> TestResult {
    let scratch = Scratch::new()?;
    let (home, _hands, mut asked) = home_with(&scratch, STOPS)?;
    home.add_entity(entity("light", "2", "Silent"), Some(Arc::new(Silent)))?;
    follow(
        &home,
        &STOPS
            .replace("stops", "waits")
            .replace("light.lamp", "light.silent"),
    )?;
    let slow = r#"
- id: slow
  triggers: { trigger: event, event_type: go }
  actions:
    - delay: { milliseconds: 1 }
    - repeat:
        while: "{{ true }}"
        sequence:
          - action: light.turn_on
            target: { entity_id: light.lamp }
          - delay: { seconds: 1 }
"#;
    follow(&home, slow)?;
    home.bus().fire_parts(
        "go",
        json!({}),
        cave_home_hub::EventOrigin::Local,
        cave_home_hub::Context::new(),
    );
    assert_eq!(within(asked.recv()).await?, Some(ON));
    let began = std::time::Instant::now();
    within(home.stop()).await??;
    assert!(began.elapsed() >= Duration::from_secs(5));
    // Only the rule for the stop has asked for anything meanwhile.
    assert_eq!(asked.try_recv(), Ok(OFF));
    assert_eq!(asked.try_recv(), Ok(ON));
    assert!(asked.try_recv().is_err());
    Ok(())
}

const TWO: &str = r"
- alias: Hall light
  id: a
  triggers: { trigger: event, event_type: go }
  actions:
    - action: light.turn_on
      target: { entity_id: light.lamp }
- alias: Hall light
  id: b
  triggers: { trigger: event, event_type: never }
  actions:
    - action: light.turn_off
      target: { entity_id: light.lamp }
";

/// Each rule has an entity, and the home the actions for them.
#[tokio::test]
async fn a_rule_is_an_entity_that_is_turned_off_and_started() -> TestResult {
    let scratch = Scratch::new()?;
    let (home, _hands, mut asked) = home_with(&scratch, TWO)?;
    let (first, second) = ("automation.hall_light", "automation.hall_light_2");
    assert_eq!(state(&home, first).as_deref(), Some("on"));
    assert_eq!(state(&home, second).as_deref(), Some("on"));

    call(&home, "automation.trigger", json!({ "entity_id": second })).await?;
    assert_eq!(within(asked.recv()).await?, Some(OFF));
    call(&home, "automation.turn_off", json!({ "entity_id": first })).await?;
    assert_eq!(state(&home, first).as_deref(), Some("off"));
    let rule = home.automations().get("a").ok_or("the rule is there")?;
    assert!(!rule.enabled);
    // The entity and the home say the same.
    assert!(home.automations().set_enabled("a", true));
    assert_eq!(state(&home, first).as_deref(), Some("on"));
    let shown = home.states().get(second).ok_or("the entity is there")?;
    assert_eq!(shown.attributes["mode"], "single");
    assert_eq!(shown.attributes["current"], 0);
    assert!(shown.attributes["last_triggered"].is_string());

    assert!(home.automations().remove("b"));
    assert_eq!(state(&home, second), None);
    home.stop().await?;
    Ok(())
}

/// The lamp `name` of a device by a maker, which is in the room `room`.
fn lamp_in(home: &Home, (id, name): (&str, &str), room: Option<&str>) -> Result<String, Refused> {
    let lamp = NewEntity {
        device: Some(DeviceInfo {
            manufacturer: Some("Example".to_owned()),
            ..device(id)
        }),
        ..entity("light", id, name)
    };
    let id = home.add_entity(lamp, None)?;
    let entry = home.entities().get(&id).and_then(|entry| entry.device_id);
    if let (Some(room), Some(device)) = (room, entry) {
        home.devices().set_area(&device, Some(room))?;
    }
    Ok(id)
}

#[tokio::test]
async fn a_template_knows_the_rooms_and_the_devices() -> TestResult {
    let scratch = Scratch::new()?;
    let text = r#"
- id: rooms
  triggers:
    - trigger: light.turned_on
      target: { area_id: kitchen }
  conditions:
    - "{{ area_name(trigger.entity_id) == 'Kitchen' }}"
    - "{{ area_entities('Kitchen') == ['light.stove', 'light.sink'] }}"
    - "{{ device_attr(trigger.entity_id, 'manufacturer') == 'Example' }}"
    - "{{ areas() == ['kitchen'] and area_devices('kitchen') | count == 1 }}"
  actions:
    - action: light.turn_on
      target: { entity_id: light.lamp }
"#;
    let (home, _hands, mut asked) = home_with(&scratch, text)?;
    let kitchen = home.areas().create("Kitchen")?.id;
    let sink = lamp_in(&home, ("5", "Sink"), Some(&kitchen))?;
    let stove = home.add_entity(entity("light", "6", "Stove"), None)?;
    home.entities().set_area(&stove, Some(&kitchen))?;
    let other = lamp_in(&home, ("7", "Other"), None)?;
    for id in [&other, &sink] {
        home.report(id, "off", Attributes::new())?;
        home.report(id, "on", attributes([("brightness", json!(5))]))?;
    }
    assert_eq!(within(asked.recv()).await?, Some(ON));
    has_run(&home, "rooms", 1).await?;
    assert!(asked.try_recv().is_err(), "not for the lamp in no room");
    home.stop().await?;
    Ok(())
}

/// `automation.reload` brings what the program finds in its file: rules that
/// are the same go on, others begin again, come or go.
#[tokio::test]
async fn rules_are_read_again() -> TestResult {
    let scratch = Scratch::new()?;
    let (home, _hands, _asked) = home_with(&scratch, TWO)?;
    assert!(!home.services().has_service("automation", "reload"));
    let text = Arc::new(std::sync::Mutex::new(TWO.to_owned()));
    let source = text.clone();
    home.reload_automations_from(move || {
        let broken = |_| "nobody can read it".to_owned();
        let text = source.lock().map_err(broken)?.clone();
        let file = rules::from_text(&text).map_err(|problems| problems[0].to_string())?;
        Ok(file.rules.into_iter().map(|rule| rule.config).collect())
    });
    let write = |new: String| match text.lock() {
        Ok(mut text) => *text = new,
        Err(broken) => *broken.into_inner() = new,
    };
    let ids = || -> Vec<String> {
        let list = home.automations().list().into_iter();
        list.map(|rule| rule.config.id).collect()
    };
    let runs = |id: &str| home.automations().get(id).map(|rule| rule.run_count);
    for id in ["automation.hall_light", "automation.hall_light_2"] {
        call(&home, "automation.trigger", json!({ "entity_id": id })).await?;
    }

    // `b` has another action, and `c` is new.
    let new = TWO.replace("turn_off", "toggle") + &STOPS.replace("stops", "c");
    write(new);
    call(&home, "automation.reload", json!({})).await?;
    assert_eq!(ids(), ["a", "b", "c"]);
    assert_eq!((runs("a"), runs("b")), (Some(1), Some(0)));

    // A mistake changes nothing.
    write("- id: a\n".to_owned());
    let wrong = call(&home, "automation.reload", json!({})).await;
    let wrong = wrong.err().ok_or("there is a mistake")?.to_string();
    assert!(wrong.contains("a rule needs `triggers`"), "{wrong}");
    assert_eq!(ids(), ["a", "b", "c"]);
    // Nor does a rule that the home does not take, behind others that are new.
    assert!(home.automations().set_enabled("a", false));
    let never = r#"
- id: d
  triggers: { trigger: time, at: "{{ 'x' }}" }
  actions: [{ delay: 1 }]
"#;
    write(TWO.replace("Hall", "Other") + &STOPS.replace("stops", "aa") + never);
    let refused = call(&home, "automation.reload", json!({})).await;
    assert!(refused.is_err());
    assert_eq!(ids(), ["a", "b", "c"]);
    let hall = state(&home, "automation.hall_light");
    assert_eq!(hall.as_deref(), Some("off"));
    assert_eq!(state(&home, "automation.other_light"), None);

    write("[]".to_owned());
    call(&home, "automation.reload", json!({})).await?;
    assert_eq!(ids(), Vec::<String>::new());
    home.stop().await?;
    Ok(())
}
