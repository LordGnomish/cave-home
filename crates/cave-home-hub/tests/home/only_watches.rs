// SPDX-License-Identifier: Apache-2.0
//! A home that only watches: no service is carried out, the event of every
//! refused call says `only_watched`, and a rule goes on behind such a refusal
//! as if the service had been carried out and had said nothing.

use crate::support::{
    Scratch, TestError, TestResult, call, entity, has_run, next_step, notes, within,
};
use cave_home_automation::rules;
use cave_home_automation::service::{ServiceSchema, service_handler};
use cave_home_hub::service::{Asked, EntityService, Whom};
use cave_home_hub::{
    Attributes, AutomationConfig, Command, Context, Event, EventOrigin, HassError, Home,
    SupportsResponse,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::future::ready;
use std::path::{Path, PathBuf};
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

/// The schema of `test.needs_word`: a call needs the `word` `hello`.
fn hello_schema() -> ServiceSchema {
    Arc::new(|data: &Value| -> Result<Value, HassError> {
        match data.get("word").and_then(Value::as_str) {
            Some("hello") => Ok(data.clone()),
            _ => Err(HassError::ServiceValidationError(
                "needs the `word` hello".to_owned(),
            )),
        }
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

/// A service that only answers is carried out: it does nothing but answer.
#[tokio::test]
async fn a_service_that_only_answers_is_carried_out() -> TestResult {
    let (_scratch, home, _id, _asked) = watching("light")?;
    let (sender, mut noted) = unbounded_channel();
    let handler = service_handler(move |_call| {
        let sender = sender.clone();
        async move {
            let _ = sender.send(());
            Ok(Some(json!(42)))
        }
    });
    home.services()
        .register("test", "read", handler, None, SupportsResponse::Only);
    let answer = home
        .services()
        .call("test", "read", None, None, true)
        .await?;
    assert_eq!(answer, Some(json!(42)));
    assert!(noted.try_recv().is_ok(), "the handler was not called");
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
    let (sender, mut heard) = unbounded_channel();
    let _listening = home.bus().async_listen_dyn(
        "call_service",
        Arc::new(move |event: &Event| {
            let _ = sender.send(event.data.clone());
        }),
    );
    let rule = rule_of(
        "two",
        &json!([
            service_call("light", "turn_on", &json!({ "entity_id": lamp.clone() })),
            service_call("light", "turn_off", &json!({ "entity_id": lamp })),
        ]),
    )?;
    home.automations().add(rule)?;
    go(&home);
    let first = within(heard.recv())
        .await?
        .ok_or("no first call_service event")?;
    assert_eq!(first["domain"], json!("light"));
    assert_eq!(first["service"], json!("turn_on"));
    assert_eq!(first["only_watched"], json!(true));
    let second = within(heard.recv())
        .await?
        .ok_or("no second call_service event")?;
    assert_eq!(second["domain"], json!("light"));
    assert_eq!(second["service"], json!("turn_off"));
    assert_eq!(second["only_watched"], json!(true));
    // The run went through both refusals, and is counted as a run.
    has_run(&home, "two", 1).await?;
    assert!(asked.try_recv().is_err(), "the control was asked");
    Ok(())
}

/// A delay between the two: the second one comes after it.
#[tokio::test]
async fn a_delay_between_two_services_lets_the_second_come_after_it() -> TestResult {
    let (_scratch, home, lamp, _asked) = watching("light")?;
    let (sender, mut heard) = unbounded_channel();
    let _listening = home.bus().async_listen_dyn(
        "call_service",
        Arc::new(move |event: &Event| {
            let _ = sender.send(event.data.clone());
        }),
    );
    let yaml = r#"
- id: wait_between
  triggers: [{trigger: event, event_type: go}]
  actions:
    - action: light.turn_on
      target: {entity_id: LAMP}
    - delay: {milliseconds: 500}
    - action: light.turn_off
      target: {entity_id: LAMP}
"#;
    follow(&home, &yaml.replace("LAMP", &lamp))?;
    go(&home);
    let first = within(heard.recv())
        .await?
        .ok_or("no first call_service event")?;
    assert_eq!(first["service"], json!("turn_on"));
    assert_eq!(first["only_watched"], json!(true));
    // The second service is not called before the delay is over.
    assert!(
        heard.try_recv().is_err(),
        "the second service came before the delay was over"
    );
    let second = within(heard.recv())
        .await?
        .ok_or("no second call_service event")?;
    assert_eq!(second["service"], json!("turn_off"));
    assert_eq!(second["only_watched"], json!(true));
    Ok(())
}

/// A service that is not there in between: the rule ends there, as today.
#[tokio::test]
async fn a_service_that_is_not_there_between_two_ends_the_rule() -> TestResult {
    let (_scratch, home, lamp, _asked) = watching("light")?;
    let (sender, mut heard) = unbounded_channel();
    let _listening = home.bus().async_listen_dyn(
        "call_service",
        Arc::new(move |event: &Event| {
            let _ = sender.send(event.data.clone());
        }),
    );
    let rule = rule_of(
        "gone",
        &json!([
            service_call("light", "turn_on", &json!({ "entity_id": lamp.clone() })),
            service_call("light", "toggle", &json!({ "entity_id": lamp.clone() })),
            service_call("ghost", "noop", &json!({})),
            service_call("light", "turn_off", &json!({ "entity_id": lamp })),
        ]),
    )?;
    home.automations().add(rule)?;
    go(&home);
    let first = within(heard.recv())
        .await?
        .ok_or("no first call_service event")?;
    assert_eq!(first["service"], json!("turn_on"));
    assert_eq!(first["only_watched"], json!(true));
    let second = within(heard.recv())
        .await?
        .ok_or("no second call_service event")?;
    assert_eq!(second["service"], json!("toggle"));
    assert_eq!(second["only_watched"], json!(true));
    // The rule ends at the service that is not there: no event for it, none
    // for the one after it, and the run is not counted.
    has_failed(&home, "gone", 1).await?;
    next_step(&home).await?;
    assert!(
        heard.try_recv().is_err(),
        "a call was sent for the missing service or after it"
    );
    assert_eq!(
        home.automations().get("gone").map(|rule| rule.run_count),
        Some(0)
    );
    Ok(())
}

/// Wrong data in between: the rule ends there, as today.
#[tokio::test]
async fn wrong_data_between_two_services_ends_the_rule() -> TestResult {
    let (_scratch, home, lamp, _asked) = watching("light")?;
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
    let rule = rule_of(
        "bad_data",
        &json!([
            service_call("light", "turn_on", &json!({ "entity_id": lamp.clone() })),
            service_call("light", "toggle", &json!({ "entity_id": lamp.clone() })),
            service_call("test", "greet", &json!({})),
            service_call("light", "turn_off", &json!({ "entity_id": lamp })),
        ]),
    )?;
    home.automations().add(rule)?;
    go(&home);
    let first = within(heard.recv())
        .await?
        .ok_or("no first call_service event")?;
    assert_eq!(first["service"], json!("turn_on"));
    assert_eq!(first["only_watched"], json!(true));
    let second = within(heard.recv())
        .await?
        .ok_or("no second call_service event")?;
    assert_eq!(second["service"], json!("toggle"));
    assert_eq!(second["only_watched"], json!(true));
    // The rule ends at the wrong data: no event for it, none for the one after
    // it, and the run is not counted.
    has_failed(&home, "bad_data", 1).await?;
    next_step(&home).await?;
    assert!(
        heard.try_recv().is_err(),
        "a call was sent for the wrong data or after it"
    );
    assert_eq!(
        home.automations()
            .get("bad_data")
            .map(|rule| rule.run_count),
        Some(0)
    );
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
    has_run(&home, "both", 1).await?;
    Ok(())
}

/// A rule in a loop and in a choice: it goes through both.
#[tokio::test]
async fn a_rule_in_a_loop_and_in_a_choice_goes_through_both() -> TestResult {
    let (_scratch, home, lamp, mut asked) = watching("light")?;
    let (sender, mut heard) = unbounded_channel();
    let _listening = home.bus().async_listen_dyn(
        "call_service",
        Arc::new(move |event: &Event| {
            let _ = sender.send(event.data.clone());
        }),
    );
    let yaml = r#"
- id: looped
  triggers: [{trigger: event, event_type: go}]
  actions:
    - repeat: {count: 3, sequence: [{action: light.turn_on, target: {entity_id: LAMP}}]}
    - choose: [{conditions: [], sequence: [{action: light.turn_off, target: {entity_id: LAMP}}]}]
      default: []
"#;
    follow(&home, &yaml.replace("LAMP", &lamp))?;
    go(&home);
    for expected in ["turn_on", "turn_on", "turn_on", "turn_off"] {
        let event = within(heard.recv())
            .await?
            .ok_or("no more call_service events")?;
        assert_eq!(event["service"], json!(expected));
        assert_eq!(event["only_watched"], json!(true));
    }
    has_run(&home, "looped", 1).await?;
    assert!(asked.try_recv().is_err(), "the control was asked");
    Ok(())
}

/// A rule that listens to `call_service` and wants to call another service
/// because of it: that one is refused as well, and comes with `only_watched`.
#[tokio::test]
async fn a_rule_that_listens_to_call_service_has_its_own_call_refused_too() -> TestResult {
    let (_scratch, home, lamp, _asked) = watching("light")?;
    let (sender, mut heard) = unbounded_channel();
    let _listening = home.bus().async_listen_dyn(
        "call_service",
        Arc::new(move |event: &Event| {
            let _ = sender.send(event.data.clone());
        }),
    );
    let first_rule = rule_of(
        "first",
        &json!([service_call(
            "light",
            "turn_on",
            &json!({ "entity_id": lamp.clone() })
        )]),
    )?;
    home.automations().add(first_rule)?;
    let second_rule: AutomationConfig = serde_json::from_value(json!({
        "id": "second",
        "triggers": [{
            "platform": "event",
            "event_type": "call_service",
            "event_data": { "domain": "light", "service": "turn_on" },
        }],
        "actions": [
            service_call("light", "toggle", &json!({ "entity_id": lamp.clone() })),
            service_call("light", "turn_off", &json!({ "entity_id": lamp })),
        ],
    }))?;
    home.automations().add(second_rule)?;
    go(&home);
    let refused = within(heard.recv())
        .await?
        .ok_or("no event of the first rule")?;
    assert_eq!(refused["service"], json!("turn_on"));
    assert_eq!(refused["only_watched"], json!(true));
    let toggle = within(heard.recv())
        .await?
        .ok_or("no event of the second rule")?;
    assert_eq!(toggle["service"], json!("toggle"));
    assert_eq!(toggle["only_watched"], json!(true));
    let last = within(heard.recv())
        .await?
        .ok_or("no event after the one of the second rule")?;
    assert_eq!(last["service"], json!("turn_off"));
    assert_eq!(last["only_watched"], json!(true));
    has_run(&home, "second", 1).await?;
    Ok(())
}

/// A service that only answers is carried out in a home that only watches, and
/// what it says is there for the next steps.
#[tokio::test]
async fn what_a_service_that_only_answers_says_is_there_for_the_next_steps() -> TestResult {
    let (_scratch, home, _lamp, _asked) = watching("light")?;
    let (sender, mut noted) = unbounded_channel();
    home.services().register(
        "test",
        "only_read",
        service_handler(move |_call| {
            let sender = sender.clone();
            async move {
                let _ = sender.send(());
                Ok(Some(json!({ "word": "hello" })))
            }
        }),
        None,
        SupportsResponse::Only,
    );
    home.services().register(
        "test",
        "note",
        service_handler(|_call| async move { Ok(None) }),
        None,
        SupportsResponse::None,
    );
    let (heard_sender, mut heard) = unbounded_channel();
    let _listening = home.bus().async_listen_dyn(
        "call_service",
        Arc::new(move |event: &Event| {
            let _ = heard_sender.send(event.data.clone());
        }),
    );
    let yaml = r#"
- id: read_then_note
  triggers: [{trigger: event, event_type: go}]
  actions:
    - action: test.only_read
      response_variable: got
    - action: test.note
      data: {text: "{{ got.word }}"}
    - action: test.note
      data: {text: "after"}
"#;
    follow(&home, &yaml)?;
    go(&home);
    let read = within(heard.recv())
        .await?
        .ok_or("no event of the reading service")?;
    assert_eq!(read["domain"], json!("test"));
    assert_eq!(read["service"], json!("only_read"));
    assert!(
        read.get("only_watched").is_none(),
        "the reading service was refused: {read}"
    );
    assert!(
        noted.try_recv().is_ok(),
        "the reading service was not carried out"
    );
    let noted_call = within(heard.recv())
        .await?
        .ok_or("no event of the refused note")?;
    assert_eq!(noted_call["service"], json!("note"));
    assert_eq!(noted_call["only_watched"], json!(true));
    assert_eq!(
        noted_call["service_data"]["text"],
        json!("hello"),
        "the answer of the reading service is not there for the next step"
    );
    let after = within(heard.recv())
        .await?
        .ok_or("no third call_service event")?;
    assert_eq!(after["service_data"]["text"], json!("after"));
    assert_eq!(after["only_watched"], json!(true));
    Ok(())
}

/// A step that wants an answer of a service that was refused gets an empty
/// one; when a later step cannot work with that, the rule ends there with its
/// reason, as today with a wrong template.
#[tokio::test]
async fn a_step_that_wants_an_answer_of_a_refused_service_gets_an_empty_one() -> TestResult {
    let (_scratch, home, lamp, _asked) = watching("light")?;
    home.services().register(
        "test",
        "both",
        service_handler(|_call| async move { Ok(Some(json!({ "word": "hello" }))) }),
        None,
        SupportsResponse::Optional,
    );
    home.services().register(
        "test",
        "needs_word",
        service_handler(|_call| async move { Ok(None) }),
        Some(hello_schema()),
        SupportsResponse::None,
    );
    let (sender, mut heard) = unbounded_channel();
    let _listening = home.bus().async_listen_dyn(
        "call_service",
        Arc::new(move |event: &Event| {
            let _ = sender.send(event.data.clone());
        }),
    );
    let yaml = r#"
- id: empty_answer
  triggers: [{trigger: event, event_type: go}]
  actions:
    - action: test.both
      response_variable: got
    - action: light.toggle
      target: {entity_id: LAMP}
    - action: test.needs_word
      data: {word: "{{ got.word }}"}
"#;
    follow(&home, &yaml.replace("LAMP", &lamp))?;
    go(&home);
    let first = within(heard.recv())
        .await?
        .ok_or("no first call_service event")?;
    assert_eq!(first["domain"], json!("test"));
    assert_eq!(first["service"], json!("both"));
    assert_eq!(first["only_watched"], json!(true));
    let second = within(heard.recv())
        .await?
        .ok_or("no second call_service event")?;
    assert_eq!(second["service"], json!("toggle"));
    assert_eq!(second["only_watched"], json!(true));
    // The third step cannot work with the empty answer: no event for it, and
    // the rule ends there.
    has_failed(&home, "empty_answer", 1).await?;
    next_step(&home).await?;
    assert!(
        heard.try_recv().is_err(),
        "a call was sent for the step that cannot work with the empty answer"
    );
    Ok(())
}

/// In a home that does more than watch, a handler that says `OnlyWatches`
/// itself ends the rule, and the run counts as failed: the rule goes on behind
/// a refusal only when it is this home that has refused the service.
#[tokio::test]
async fn a_handler_that_says_only_watches_in_a_home_that_does_more_ends_the_rule() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    assert!(!home.only_watches());
    home.services().register(
        "test",
        "spy",
        service_handler(|_call| async move {
            Err(HassError::OnlyWatches {
                domain: "test".to_owned(),
                service: "spy".to_owned(),
            })
        }),
        None,
        SupportsResponse::None,
    );
    let yaml = r#"
- id: spied
  triggers: [{trigger: event, event_type: go}]
  actions:
    - action: test.spy
"#;
    follow(&home, &yaml)?;
    go(&home);
    has_failed(&home, "spied", 1).await?;
    assert_eq!(
        home.automations().get("spied").map(|rule| rule.run_count),
        Some(0)
    );
    Ok(())
}

/// In a home that only watches, a service that only answers is carried out,
/// but when its handler refuses with the name of another service, the rule
/// ends there: the refusal is passed over only when it names the service that
/// was called.
#[tokio::test]
async fn a_refusal_of_another_service_ends_the_rule_in_a_home_that_only_watches() -> TestResult {
    let (_scratch, home, lamp, _asked) = watching("light")?;
    home.services().register(
        "test",
        "read",
        service_handler(|_call| async move {
            Err(HassError::OnlyWatches {
                domain: "light".to_owned(),
                service: "turn_on".to_owned(),
            })
        }),
        None,
        SupportsResponse::Only,
    );
    let (sender, mut heard) = unbounded_channel();
    let _listening = home.bus().async_listen_dyn(
        "call_service",
        Arc::new(move |event: &Event| {
            let _ = sender.send(event.data.clone());
        }),
    );
    let yaml = r#"
- id: misnamed
  triggers: [{trigger: event, event_type: go}]
  actions:
    - action: test.read
      response_variable: got
    - action: light.turn_on
      target: {entity_id: LAMP}
"#;
    follow(&home, &yaml.replace("LAMP", &lamp))?;
    go(&home);
    // The reading service is carried out, and its event has no `only_watched`.
    let read = within(heard.recv())
        .await?
        .ok_or("no event of the reading service")?;
    assert_eq!(read["service"], json!("read"));
    assert!(read.get("only_watched").is_none(), "{read}");
    // The rule ends at the refusal that names another service: no call after
    // it, and the run counts as failed.
    has_failed(&home, "misnamed", 1).await?;
    next_step(&home).await?;
    assert!(
        heard.try_recv().is_err(),
        "a call was sent after the refusal that names another service"
    );
    assert_eq!(
        home.automations()
            .get("misnamed")
            .map(|rule| rule.run_count),
        Some(0)
    );
    Ok(())
}

/// In a home that only watches, the event `automation_triggered` says
/// `only_watched`, and a run that went through is counted as a run.
#[tokio::test]
async fn a_rule_that_begins_in_a_home_that_only_watches_says_only_watched_and_is_counted()
-> TestResult {
    let (_scratch, home, lamp, _asked) = watching("light")?;
    let (sender, mut heard) = unbounded_channel();
    let _listening = home.bus().async_listen_dyn(
        "automation_triggered",
        Arc::new(move |event: &Event| {
            let _ = sender.send(event.data.clone());
        }),
    );
    let rule = rule_of(
        "watched",
        &json!([service_call(
            "light",
            "turn_on",
            &json!({ "entity_id": lamp })
        )]),
    )?;
    home.automations().add(rule)?;
    go(&home);
    let event = within(heard.recv())
        .await?
        .ok_or("no automation_triggered event")?;
    assert_eq!(event["item_id"], json!("watched"));
    assert_eq!(event["only_watched"], json!(true));
    has_run(&home, "watched", 1).await?;
    Ok(())
}

/// Every `.rs` file below `dir`.
fn below(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            below(&path, files);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
}

/// The words in `"` on a line, in their order.
fn quoted(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut rest = line;
    while let Some(open) = rest.find('"') {
        let after = &rest[open + 1..];
        let mut close = None;
        let mut escaped = false;
        for (at, c) in after.char_indices() {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                close = Some(at);
                break;
            }
        }
        let Some(close) = close else {
            break;
        };
        words.push(after[..close].to_owned());
        rest = &after[close + 1..];
    }
    words
}

/// The services that say of themselves that they only answer, by name and by
/// the file that registers them. A home without an integration has none of
/// them — each one is registered by a crate of its own — so this looks at the
/// source: every line with `SupportsResponse::Only` that is no comparison, and
/// only what stands before the first `mod tests` of its file. A new one makes
/// this test red, until somebody has looked whether it really only reads.
#[test]
fn only_these_services_say_of_themselves_that_they_only_answer() -> TestResult {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("no folder above the hub")?;
    let mut files = Vec::new();
    for entry in std::fs::read_dir(crates)? {
        let src = entry?.path().join("src");
        if src.is_dir() {
            below(&src, &mut files);
        }
    }
    files.sort();
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for file in &files {
        let text = std::fs::read_to_string(file)?;
        // What stands behind the first `mod tests` of a file does not count.
        let before = match text.find("mod tests") {
            Some(at) => &text[..at],
            None => text.as_str(),
        };
        let mut has_one = false;
        let mut services: Vec<String> = Vec::new();
        for line in before.lines() {
            if !line.contains("SupportsResponse::Only") {
                continue;
            }
            // A comparison is no registration.
            if line.contains("==") || line.contains("!=") {
                continue;
            }
            has_one = true;
            // The domain and the service are the first two words in quotes on
            // the line, as in `register("weather", "get_forecasts", …,
            // SupportsResponse::Only)`.
            let words = quoted(line);
            if let [domain, service, ..] = words.as_slice() {
                services.push(format!("{domain}.{service}"));
            }
        }
        if has_one {
            let name = file
                .strip_prefix(crates)
                .map_err(|_| "a file outside the crates folder")?
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            services.sort();
            found.insert(name, services);
        }
    }
    let expected: BTreeMap<String, Vec<String>> = [
        (
            "cave-home-calendar/src/home/service.rs",
            "calendar.get_events",
        ),
        ("cave-home-helpers/src/running.rs", "schedule.get_schedule"),
        ("cave-home-household/src/home/service.rs", "todo.get_items"),
        ("cave-home-weather/src/service.rs", "weather.get_forecasts"),
    ]
    .into_iter()
    .map(|(file, service)| (file.to_owned(), vec![service.to_owned()]))
    .collect();
    assert_eq!(found, expected);
    Ok(())
}
