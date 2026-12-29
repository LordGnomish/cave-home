// SPDX-License-Identifier: Apache-2.0
//! A home that only watches: no service is carried out, the event of every
//! refused call says `only_watched`, and a rule goes on behind such a refusal
//! as if the service had been carried out and had said nothing.

use crate::support::{
    Scratch, TestError, TestResult, call, entity, has_run, next_step, notes, within,
};
use cave_home_automation::rules;
use cave_home_automation::service::{ONLY_READS, ServiceSchema, service_handler};
use cave_home_hub::service::{Asked, EntityService, Whom};
use cave_home_hub::{
    Attributes, AutomationConfig, Command, Context, Event, EventOrigin, HassError, Home,
    ListenerHandle, SupportsResponse,
};
use serde_json::{Value, json};
use std::future::ready;
use std::sync::Arc;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

/// A home that only watches, with one device of `domain` that notes what it
/// is asked for.
fn watching(
    domain: &str,
) -> Result<(Scratch, Home, String, UnboundedReceiver<Command>), TestError> {
    let scratch = Scratch::new()?;
    let home = Home::prepare(scratch.config())?.only_watching().start();
    assert!(home.only_watches());
    let (control, asked) = notes();
    let id = home.add_entity(entity(domain, "1", "Thing"), control)?;
    home.report(&id, "off", Attributes::new())?;
    Ok((scratch, home, id, asked))
}

/// Why a call was refused, as a sentence.
fn why(refused: Result<Option<Value>, HassError>) -> String {
    refused
        .err()
        .map(|error| error.to_string())
        .unwrap_or_default()
}

/// The schema of `test.greet`: a call needs a `name`, and the schema says
/// hello with it.
fn greeting_schema() -> ServiceSchema {
    Arc::new(|data: &Value| -> Result<Value, HassError> {
        let name = data
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| HassError::ServiceValidationError("needs a `name`".to_owned()))?;
        let mut made = data.clone();
        made["greeting"] = json!(format!("hello {name}"));
        Ok(made)
    })
}

/// The action that calls `service` of `domain` with `data`.
fn service_call(domain: &str, service: &str, data: &Value) -> Value {
    json!({ "action": "service", "domain": domain, "service": service, "data": data.clone() })
}

/// A rule with `id` that begins at the event `go` and does `actions`.
fn rule_of(id: &str, actions: &Value) -> Result<AutomationConfig, serde_json::Error> {
    serde_json::from_value(json!({
        "id": id,
        "triggers": [{ "platform": "event", "event_type": "go" }],
        "actions": actions.clone(),
    }))
}

/// Begin the rules of a household file, written as a household writes it.
fn follow(home: &Home, text: &str) -> TestResult {
    let file = rules::from_text(text).map_err(|problems| format!("{problems:?}"))?;
    for rule in file.rules {
        home.automations().add(rule.config)?;
    }
    Ok(())
}

/// Begin the rules of a test.
fn go(home: &Home) {
    home.bus().fire(Event::new(
        "go".to_owned(),
        Value::Null,
        EventOrigin::Local,
        Context::new(),
    ));
}

/// Wait until the automation `id` has failed `times` times.
async fn has_failed(home: &Home, id: &str, times: u64) -> TestResult {
    within(async {
        loop {
            next_step(home).await?;
            let failed = home.automations().get(id).map(|rule| rule.error_count);
            if failed == Some(times) {
                return Ok(());
            }
        }
    })
    .await?
}

/// The events of one name, as a home sends them.
struct Heard {
    events: UnboundedReceiver<Value>,
    _listening: ListenerHandle,
}

impl Heard {
    fn new(home: &Home, name: &str) -> Self {
        let (sender, events) = unbounded_channel();
        let listener = Arc::new(move |event: &Event| {
            let _ = sender.send(event.data.clone());
        });
        Self {
            events,
            _listening: home.bus().async_listen_dyn(name, listener),
        }
    }

    /// The next one, which has to come.
    async fn next(&mut self) -> Result<Value, TestError> {
        let next = within(self.events.recv()).await?;
        next.ok_or_else(|| "nothing more is heard".into())
    }

    /// The next one is a refused call of `service`.
    async fn refused(&mut self, service: &str) -> Result<Value, TestError> {
        let next = self.next().await?;
        let called = [&next["domain"], &next["service"]].map(|word| word.as_str().unwrap_or("?"));
        assert_eq!(called.join("."), service, "{next}");
        assert_eq!(next["only_watched"], json!(true), "{next}");
        Ok(next)
    }

    /// The rule `id` has failed and is not counted, and no more was called.
    async fn ends_with(&mut self, home: &Home, id: &str) -> TestResult {
        has_failed(home, id, 1).await?;
        next_step(home).await?;
        let more = self.events.try_recv();
        assert!(more.is_err(), "{id} has gone on: {more:?}");
        let runs = home.automations().get(id).map(|rule| rule.run_count);
        assert_eq!(runs, Some(0), "{id}");
        Ok(())
    }
}

/// Offer the service `test.greet`, with its schema.
fn offer_greeting(home: &Home) {
    let handler = service_handler(|_call| ready(Ok(None)));
    let (schema, answers) = (Some(greeting_schema()), SupportsResponse::None);
    home.services()
        .register("test", "greet", handler, schema, answers);
}

/// A service of the home, `light.turn_on` say, does not reach its Control,
/// and the refusal is `HassError::OnlyWatches` with the name of the service.
#[tokio::test]
async fn a_service_of_the_home_does_not_reach_its_control() -> TestResult {
    let (_scratch, home, id, mut asked) = watching("light")?;
    let data = json!({ "entity_id": id });
    for service in ["light.turn_on", "homeassistant.turn_on"] {
        let refused = call(&home, service, data.clone()).await;
        let (domain, name) = service.split_once('.').unwrap_or_default();
        assert!(
            matches!(
                &refused,
                Err(HassError::OnlyWatches {
                    domain: in_domain,
                    service: in_name
                }) if in_domain.as_str() == domain && in_name.as_str() == name
            ),
            "{service}: the refusal is not HassError::OnlyWatches with its name"
        );
        let sentence = why(refused);
        assert!(sentence.contains("only watches"), "{service}: {sentence}");
        assert!(
            asked.try_recv().is_err(),
            "{service}: the control was asked"
        );
    }
    Ok(())
}

/// A service that a crate has added with `Home::add_service` is not carried
/// out.
#[tokio::test]
async fn a_service_a_crate_has_added_is_not_carried_out() -> TestResult {
    let (_scratch, home, id, _asked) = watching("light")?;
    let wink = EntityService::new("light", "wink", Whom::Domain("light"), |_| Ok(()));
    let (sender, mut noted) = unbounded_channel();
    let handle = home.add_service(wink, move |asked: Asked, ()| {
        let _ = sender.send(asked.entity.id);
        ready(Ok(None))
    })?;
    let refused = call(&home, "light.wink", json!({ "entity_id": id })).await;
    let sentence = why(refused);
    assert!(sentence.contains("only watches"), "{sentence}");
    assert!(noted.try_recv().is_err(), "the service was carried out");
    drop(handle);
    Ok(())
}

/// A service that is registered directly, as `cave-home-notify` does it, is
/// not carried out.
#[tokio::test]
async fn a_service_registered_directly_is_not_carried_out() -> TestResult {
    let (_scratch, home, _id, _asked) = watching("light")?;
    let (sender, mut noted) = unbounded_channel();
    let handler = service_handler(move |_call| {
        let sender = sender.clone();
        async move {
            let _ = sender.send(());
            Ok(None)
        }
    });
    home.services()
        .register("notify", "someone", handler, None, SupportsResponse::None);
    let refused = call(&home, "notify.someone", json!({ "message": "hello" })).await;
    let sentence = why(refused);
    assert!(sentence.contains("only watches"), "{sentence}");
    assert!(noted.try_recv().is_err(), "the handler was called");
    Ok(())
}

/// A service that answers and acts is not carried out either.
#[tokio::test]
async fn a_service_that_answers_and_acts_is_not_carried_out() -> TestResult {
    let (_scratch, home, _id, _asked) = watching("light")?;
    let (sender, mut noted) = unbounded_channel();
    let handler = service_handler(move |_call| {
        let sender = sender.clone();
        async move {
            let _ = sender.send(());
            Ok(Some(json!({ "answer": true })))
        }
    });
    home.services()
        .register("test", "both", handler, None, SupportsResponse::Optional);
    let answer = home.services().call("test", "both", None, None, true).await;
    let sentence = why(answer);
    assert!(sentence.contains("only watches"), "{sentence}");
    assert!(noted.try_recv().is_err(), "the handler was called");
    Ok(())
}

/// What a rule wants is not carried out: the event of its refused call says
/// `only_watched`, the Control is not asked, and the rule goes on behind the
/// refusal, so the run is counted.
#[tokio::test]
async fn what_a_rule_wants_is_not_carried_out() -> TestResult {
    let (_scratch, home, id, mut asked) = watching("light")?;
    let (sender, mut heard) = unbounded_channel();
    let _listening = home.bus().async_listen_dyn(
        "call_service",
        Arc::new(move |event: &Event| {
            if event.data["only_watched"] == json!(true) {
                let _ = sender.send(event.data.clone());
            }
        }),
    );
    let rule: AutomationConfig = serde_json::from_value(json!({
        "id": "watch_rule",
        "triggers": [{ "platform": "event", "event_type": "cave_home_watch_rule" }],
        "actions": [{
            "action": "service",
            "domain": "light",
            "service": "turn_on",
            "data": { "entity_id": id },
        }],
    }))?;
    home.automations().add(rule)?;
    home.bus().fire(Event::new(
        "cave_home_watch_rule".to_owned(),
        Value::Null,
        EventOrigin::Local,
        Context::new(),
    ));
    // Wait for the event of the refused call, not for the run of the rule.
    let event = within(heard.recv())
        .await?
        .ok_or("no call_service event with only_watched")?;
    assert_eq!(event["domain"], json!("light"));
    assert_eq!(event["service"], json!("turn_on"));
    assert_eq!(event["only_watched"], json!(true));
    // The rule went on behind the refusal, and the run is counted.
    has_run(&home, "watch_rule", 1).await?;
    next_step(&home).await?;
    assert!(asked.try_recv().is_err(), "the rule reached the control");
    Ok(())
}

/// A service that is registered after the start is not carried out either:
/// the switch is in the call, not in the registration.
#[tokio::test]
async fn a_service_registered_after_the_start_is_not_carried_out() -> TestResult {
    let (_scratch, home, id, _asked) = watching("light")?;
    let (sender, mut noted) = unbounded_channel();
    let handler = service_handler(move |_call| {
        let sender = sender.clone();
        async move {
            let _ = sender.send(());
            Ok(None)
        }
    });
    home.services()
        .register("late", "arrive", handler, None, SupportsResponse::None);
    let refused = call(&home, "late.arrive", json!({ "entity_id": id })).await;
    let sentence = why(refused);
    assert!(sentence.contains("only watches"), "{sentence}");
    assert!(noted.try_recv().is_err(), "the handler was called");
    Ok(())
}

/// Exactly these four services are carried out: somebody has read their
/// handlers, and they do nothing but answer. A new one makes this test red.
#[tokio::test]
async fn a_service_that_only_answers_is_carried_out() -> TestResult {
    let read = [
        ("calendar", "get_events"),
        ("schedule", "get_schedule"),
        ("todo", "get_items"),
        ("weather", "get_forecasts"),
    ];
    assert_eq!(ONLY_READS, read);
    let (_scratch, home, _id, _asked) = watching("light")?;
    for (domain, service) in read {
        let handler = service_handler(move |_call| ready(Ok(Some(json!(service)))));
        let services = home.services();
        services.register(domain, service, handler, None, SupportsResponse::Only);
        let loud = service.to_ascii_uppercase();
        for name in [service, &loud] {
            let answer = services.call(domain, name, None, None, true).await?;
            assert_eq!(answer, Some(json!(service)));
        }
    }
    Ok(())
}

/// That a service says of itself that it only answers is not enough, and the
/// name alone is not enough either.
#[tokio::test]
async fn a_service_that_nobody_has_read_is_not_carried_out() -> TestResult {
    let (_scratch, home, _id, _asked) = watching("light")?;
    let (sender, mut noted) = unbounded_channel();
    let new = [
        ("test", "read", SupportsResponse::Only),
        ("todo", "get_everything", SupportsResponse::Only),
        ("shopping", "get_items", SupportsResponse::Only),
        ("todo", "get_items", SupportsResponse::Optional),
    ];
    for (domain, service, answers) in new {
        let sender = sender.clone();
        let handler = service_handler(move |_call| {
            let _ = sender.send(());
            ready(Ok(Some(json!(42))))
        });
        let services = home.services();
        services.register(domain, service, handler, None, answers);
        let sentence = why(services.call(domain, service, None, None, true).await);
        assert!(sentence.contains("only watches"), "{domain}: {sentence}");
    }
    assert!(noted.try_recv().is_err(), "a handler was called");
    Ok(())
}

/// Whoever takes one of these names while another one has it is not carried
/// out, until the name was free in between.
#[tokio::test]
async fn whoever_takes_the_name_of_another_is_not_carried_out() -> TestResult {
    let (_scratch, home, _id, _asked) = watching("light")?;
    let services = home.services();
    let offer = |name: &str, answer: u8| {
        let handler = service_handler(move |_call| ready(Ok(Some(json!(answer)))));
        services.register("todo", name, handler, None, SupportsResponse::Only);
    };
    offer("get_items", 1);
    let asked = services.call("todo", "get_items", None, None, true);
    assert_eq!(asked.await?, Some(json!(1)));
    offer("GET_ITEMS", 2);
    let sentence = why(services.call("todo", "get_items", None, None, true).await);
    assert!(sentence.contains("only watches"), "{sentence}");
    services.remove("todo", "get_items");
    offer("get_items", 3);
    let asked = services.call("todo", "get_items", None, None, true);
    assert_eq!(asked.await?, Some(json!(3)));
    Ok(())
}

/// The event of a refused call is still sent, and says `only_watched`.
#[tokio::test]
async fn a_refused_call_still_sends_the_event_with_only_watched() -> TestResult {
    let (_scratch, home, id, _asked) = watching("light")?;
    let (sender, mut heard) = unbounded_channel();
    let _listening = home.bus().async_listen_dyn(
        "call_service",
        Arc::new(move |event: &Event| {
            let _ = sender.send(event.data.clone());
        }),
    );
    let refused = call(
        &home,
        "light.turn_on",
        json!({ "entity_id": id, "brightness": 100 }),
    )
    .await;
    assert!(refused.is_err());
    let event = within(heard.recv()).await?.ok_or("no call_service event")?;
    assert_eq!(event["domain"], json!("light"));
    assert_eq!(event["service"], json!("turn_on"));
    assert_eq!(event["only_watched"], json!(true));
    // The data as the schema of `light.turn_on` has made it.
    assert_eq!(event["service_data"]["brightness"], json!(100));
    Ok(())
}

/// The event of a refused call holds the data that the schema has made, and
/// still not what somebody typed for a lock.
#[tokio::test]
async fn the_event_of_a_refused_call_holds_the_data_the_schema_has_made() -> TestResult {
    let (_scratch, home, _id, _asked) = watching("light")?;
    home.services().register(
        "test",
        "greet",
        service_handler(|_call| async move { Ok(None) }),
        Some(greeting_schema()),
        SupportsResponse::None,
    );
    let (sender, mut heard) = unbounded_channel();
    let _listening = home.bus().async_listen_dyn(
        "call_service",
        Arc::new(move |event: &Event| {
            let _ = sender.send(event.data.clone());
        }),
    );
    let refused = call(
        &home,
        "test.greet",
        json!({ "name": "Ada", "code": "1234" }),
    )
    .await;
    let sentence = why(refused);
    assert!(sentence.contains("only watches"), "{sentence}");
    let event = within(heard.recv()).await?.ok_or("no call_service event")?;
    assert_eq!(event["domain"], json!("test"));
    assert_eq!(event["service"], json!("greet"));
    assert_eq!(event["only_watched"], json!(true));
    assert_eq!(
        event["service_data"],
        json!({ "name": "Ada", "greeting": "hello Ada", "code": "***" })
    );
    Ok(())
}

/// A call that this home would never have carried out, because its data is
/// wrong or it asks for an answer the service has none of, gives the same
/// error as in a home that does more than watch, and sends no event: the
/// schema and the check of `return_response` come before the switch.
#[tokio::test]
async fn wrong_data_gives_the_same_error_as_a_home_that_does_more_and_no_event() -> TestResult {
    let (_scratch, watched, _id, _asked) = watching("light")?;
    let other_scratch = Scratch::new()?;
    let other = other_scratch.home()?;
    for home in [&watched, &other] {
        home.services().register(
            "test",
            "greet",
            service_handler(|_call| async move { Ok(None) }),
            Some(greeting_schema()),
            SupportsResponse::None,
        );
    }
    let (sender, mut heard) = unbounded_channel();
    let _listening = watched.bus().async_listen_dyn(
        "call_service",
        Arc::new(move |event: &Event| {
            let _ = sender.send(event.data.clone());
        }),
    );

    // Data the schema refuses.
    let wrong = json!({});
    let in_watching = call(&watched, "test.greet", wrong.clone()).await;
    let in_doing = call(&other, "test.greet", wrong).await;
    let sentence = why(in_watching);
    assert_eq!(
        sentence,
        why(in_doing),
        "the error differs from that of a home that does more"
    );
    assert!(sentence.contains("needs a `name`"), "{sentence}");
    assert!(!sentence.contains("only watches"), "{sentence}");

    // An answer that the service has none of.
    let data = json!({ "name": "Ada" });
    let asked = watched
        .services()
        .call("test", "greet", Some(data.clone()), None, true)
        .await;
    let also_asked = other
        .services()
        .call("test", "greet", Some(data), None, true)
        .await;
    let sentence = why(asked);
    assert_eq!(sentence, why(also_asked));
    assert!(
        sentence.contains("does not support return_response=true"),
        "{sentence}"
    );

    // No event for either of them.
    next_step(&watched).await?;
    assert!(
        heard.try_recv().is_err(),
        "an event was sent for a refused call"
    );
    Ok(())
}

/// In a home that does more than watch, the event has no `only_watched`.
#[tokio::test]
async fn a_home_that_does_more_than_watch_sends_no_only_watched() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    assert!(!home.only_watches());
    let (sender, mut heard) = unbounded_channel();
    let _listening = home.bus().async_listen_dyn(
        "call_service",
        Arc::new(move |event: &Event| {
            let _ = sender.send(event.data.clone());
        }),
    );
    let handler = service_handler(|_call| async move { Ok(None) });
    home.services()
        .register("test", "noop", handler, None, SupportsResponse::None);
    home.services()
        .call("test", "noop", None, None, false)
        .await?;
    let event = within(heard.recv()).await?.ok_or("no call_service event")?;
    assert_eq!(event["domain"], json!("test"));
    assert!(event.get("only_watched").is_none(), "{event}");
    Ok(())
}

/// A rule with two services: both events `call_service` come, both with
/// `only_watched`, in their order.
#[tokio::test]
async fn a_rule_with_two_services_sends_both_refused_events_in_their_order() -> TestResult {
    let (_scratch, home, lamp, mut asked) = watching("light")?;
    let mut heard = Heard::new(&home, "call_service");
    let rule = rule_of(
        "two",
        &json!([
            service_call("light", "turn_on", &json!({ "entity_id": lamp })),
            service_call("light", "turn_off", &json!({ "entity_id": lamp })),
        ]),
    )?;
    home.automations().add(rule)?;
    go(&home);
    heard.refused("light.turn_on").await?;
    heard.refused("light.turn_off").await?;
    // The run went through both refusals, and is counted as a run.
    has_run(&home, "two", 1).await?;
    assert!(asked.try_recv().is_err(), "the control was asked");
    Ok(())
}

/// A delay between the two: the second one comes after it.
#[tokio::test]
async fn a_delay_between_two_services_lets_the_second_come_after_it() -> TestResult {
    let (_scratch, home, lamp, _asked) = watching("light")?;
    let mut heard = Heard::new(&home, "call_service");
    let yaml = r"
- id: wait_between
  triggers: [{trigger: event, event_type: go}]
  actions:
    - action: light.turn_on
      target: {entity_id: LAMP}
    - delay: {milliseconds: 500}
    - action: light.turn_off
      target: {entity_id: LAMP}
";
    follow(&home, &yaml.replace("LAMP", &lamp))?;
    go(&home);
    heard.refused("light.turn_on").await?;
    let before = heard.events.try_recv();
    assert!(before.is_err(), "before the delay was over: {before:?}");
    heard.refused("light.turn_off").await?;
    Ok(())
}

/// A service that is not there, or wrong data, between two others: the rule
/// ends there, as today. No event comes for that step or for the one after it.
#[tokio::test]
async fn a_mistake_between_two_services_ends_the_rule() -> TestResult {
    for (id, wrong) in [("gone", "noop"), ("bad_data", "greet")] {
        let (_scratch, home, lamp, _asked) = watching("light")?;
        offer_greeting(&home);
        let mut heard = Heard::new(&home, "call_service");
        let rule = rule_of(
            id,
            &json!([
                service_call("light", "turn_on", &json!({ "entity_id": lamp })),
                service_call("light", "toggle", &json!({ "entity_id": lamp })),
                service_call("test", wrong, &json!({})),
                service_call("light", "turn_off", &json!({ "entity_id": lamp })),
            ]),
        )?;
        home.automations().add(rule)?;
        go(&home);
        heard.refused("light.turn_on").await?;
        heard.refused("light.toggle").await?;
        heard.ends_with(&home, id).await?;
    }
    Ok(())
}

/// The same rule in a home that does more: both Controls are asked.
#[tokio::test]
async fn the_same_rule_in_a_home_that_does_more_asks_both_controls() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let (control_a, mut asked_a) = notes();
    let lamp_a = home.add_entity(entity("light", "a", "Lamp A"), control_a)?;
    let (control_b, mut asked_b) = notes();
    let lamp_b = home.add_entity(entity("light", "b", "Lamp B"), control_b)?;
    home.report(&lamp_a, "off", Attributes::new())?;
    home.report(&lamp_b, "off", Attributes::new())?;
    let rule = rule_of(
        "both",
        &json!([
            service_call("light", "turn_on", &json!({ "entity_id": lamp_a })),
            service_call("light", "turn_off", &json!({ "entity_id": lamp_b })),
        ]),
    )?;
    home.automations().add(rule)?;
    go(&home);
    assert_eq!(within(asked_a.recv()).await?, Some(Command::ON));
    assert_eq!(within(asked_b.recv()).await?, Some(Command::OFF));
    has_run(&home, "both", 1).await
}

/// A rule in a loop and in a choice: it goes through both.
#[tokio::test]
async fn a_rule_in_a_loop_and_in_a_choice_goes_through_both() -> TestResult {
    let (_scratch, home, lamp, mut asked) = watching("light")?;
    let mut heard = Heard::new(&home, "call_service");
    let yaml = r"
- id: looped
  triggers: [{trigger: event, event_type: go}]
  actions:
    - repeat: {count: 3, sequence: [{action: light.turn_on, target: {entity_id: LAMP}}]}
    - choose: [{conditions: [], sequence: [{action: light.turn_off, target: {entity_id: LAMP}}]}]
      default: []
";
    follow(&home, &yaml.replace("LAMP", &lamp))?;
    go(&home);
    for _ in 0..3 {
        heard.refused("light.turn_on").await?;
    }
    heard.refused("light.turn_off").await?;
    has_run(&home, "looped", 1).await?;
    assert!(asked.try_recv().is_err(), "the control was asked");
    Ok(())
}

/// A rule that listens to `call_service` and wants to call another service
/// because of it: that one is refused as well, and comes with `only_watched`.
#[tokio::test]
async fn a_rule_that_listens_to_call_service_has_its_own_call_refused_too() -> TestResult {
    let (_scratch, home, lamp, _asked) = watching("light")?;
    let mut heard = Heard::new(&home, "call_service");
    let yaml = r"
- id: first
  triggers: [{trigger: event, event_type: go}]
  actions: [{action: light.turn_on, target: {entity_id: LAMP}}]
- id: second
  triggers: [{trigger: event, event_type: call_service, event_data: {service: turn_on}}]
  actions: [{action: light.turn_off, target: {entity_id: LAMP}}]
";
    follow(&home, &yaml.replace("LAMP", &lamp))?;
    go(&home);
    heard.refused("light.turn_on").await?;
    heard.refused("light.turn_off").await?;
    has_run(&home, "second", 1).await
}

/// A service that only answers is carried out in a home that only watches, and
/// what it says is there for the next steps.
#[tokio::test]
async fn what_a_service_that_only_answers_says_is_there_for_the_next_steps() -> TestResult {
    let (_scratch, home, _lamp, _asked) = watching("light")?;
    let handler = service_handler(|_call| ready(Ok(Some(json!({ "word": "hello" })))));
    home.services()
        .register("todo", "get_items", handler, None, SupportsResponse::Only);
    offer_greeting(&home);
    let mut heard = Heard::new(&home, "call_service");
    let yaml = r#"
- id: read_then_greet
  triggers: [{trigger: event, event_type: go}]
  actions:
    - action: todo.get_items
      response_variable: got
    - action: test.greet
      data: {name: "{{ got.word }}"}
    - action: test.greet
      data: {name: "after"}
"#;
    follow(&home, yaml)?;
    go(&home);
    let read = heard.next().await?;
    assert_eq!(read["service"], json!("get_items"));
    assert!(read.get("only_watched").is_none(), "refused: {read}");
    for name in ["hello", "after"] {
        let greeted = heard.refused("test.greet").await?;
        assert_eq!(greeted["service_data"]["name"], json!(name));
    }
    has_run(&home, "read_then_greet", 1).await
}

/// A step that wants an answer of a service that was refused gets an empty
/// one; when a later step cannot work with that, the rule ends there with its
/// reason, as today with a wrong template.
#[tokio::test]
async fn a_step_that_wants_an_answer_of_a_refused_service_gets_an_empty_one() -> TestResult {
    let (_scratch, home, lamp, _asked) = watching("light")?;
    let handler = service_handler(|_call| ready(Ok(Some(json!({ "word": 1 })))));
    home.services()
        .register("test", "both", handler, None, SupportsResponse::Optional);
    offer_greeting(&home);
    let mut heard = Heard::new(&home, "call_service");
    let yaml = r#"
- id: empty_answer
  triggers: [{trigger: event, event_type: go}]
  actions:
    - action: test.both
      response_variable: got
    - action: light.toggle
      target: {entity_id: LAMP}
    - action: test.greet
      data: {name: "{{ got.word + 1 }}"}
"#;
    follow(&home, &yaml.replace("LAMP", &lamp))?;
    go(&home);
    heard.refused("test.both").await?;
    heard.refused("light.toggle").await?;
    heard.ends_with(&home, "empty_answer").await
}

/// The handler of a service that is carried out says itself that something was
/// refused: another service, or its own. That is an error of the handler and
/// no word of this home, so the rule ends there and the run has failed. So it
/// is in a home that only watches, and in one that does more.
#[tokio::test]
async fn a_handler_that_says_only_watches_ends_the_rule() -> TestResult {
    for (domain, service) in [("todo", "get_items"), ("light", "turn_on")] {
        let (_scratch, watched, _lamp, _asked) = watching("light")?;
        let scratch = Scratch::new()?;
        for home in [watched, scratch.home()?] {
            let handler = service_handler(move |_call| {
                let (domain, service) = (domain.to_owned(), service.to_owned());
                ready(Err(HassError::OnlyWatches { domain, service }))
            });
            home.services()
                .register("todo", "get_items", handler, None, SupportsResponse::Only);
            offer_greeting(&home);
            let mut heard = Heard::new(&home, "call_service");
            let yaml = r#"
- id: lied
  triggers: [{trigger: event, event_type: go}]
  actions:
    - action: todo.get_items
      response_variable: got
    - action: test.greet
      data: {name: "after"}
"#;
            follow(&home, yaml)?;
            go(&home);
            let read = heard.next().await?;
            assert_eq!(read["service"], json!("get_items"));
            assert!(read.get("only_watched").is_none(), "refused: {read}");
            heard.ends_with(&home, "lied").await?;
        }
    }
    Ok(())
}

/// In a home that only watches, the event `automation_triggered` says
/// `only_watched`, and a run that went through is counted as a run. In a home
/// that does more the event does not say it.
#[tokio::test]
async fn a_rule_that_begins_in_a_home_that_only_watches_says_only_watched_and_is_counted()
-> TestResult {
    let (_scratch, watched, _lamp, _asked) = watching("light")?;
    let scratch = Scratch::new()?;
    for (home, only_watched) in [(watched, json!(true)), (scratch.home()?, Value::Null)] {
        offer_greeting(&home);
        let mut heard = Heard::new(&home, "automation_triggered");
        let greets = service_call("test", "greet", &json!({ "name": "Ada" }));
        home.automations()
            .add(rule_of("begun", &json!([greets]))?)?;
        go(&home);
        let event = heard.next().await?;
        assert_eq!(event["item_id"], json!("begun"));
        assert_eq!(event["only_watched"], only_watched);
        has_run(&home, "begun", 1).await?;
    }
    Ok(())
}
