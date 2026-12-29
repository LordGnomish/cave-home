// SPDX-License-Identifier: Apache-2.0
//! A home that only watches: no service is carried out, and the event of
//! every refused call says `only_watched`.

use crate::support::{Scratch, TestError, TestResult, call, entity, next_step, notes, within};
use cave_home_automation::service::{ServiceSchema, service_handler};
use cave_home_hub::service::{Asked, EntityService, Whom};
use cave_home_hub::{
    Attributes, AutomationConfig, Command, Context, Event, EventOrigin, HassError, Home,
    SupportsResponse,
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

/// A service of the home, `light.turn_on` say, does not reach its Control.
#[tokio::test]
async fn a_service_of_the_home_does_not_reach_its_control() -> TestResult {
    let (_scratch, home, id, mut asked) = watching("light")?;
    let data = json!({ "entity_id": id });
    for service in ["light.turn_on", "homeassistant.turn_on"] {
        let refused = call(&home, service, data.clone()).await;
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
/// `only_watched`, and the Control is not asked.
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
    // Wait for the event of the refused call, not for the run of the rule: a
    // refused step ends the run without counting it.
    let event = within(heard.recv())
        .await?
        .ok_or("no call_service event with only_watched")?;
    assert_eq!(event["domain"], json!("light"));
    assert_eq!(event["service"], json!("turn_on"));
    assert_eq!(event["only_watched"], json!(true));
    // Let the home come to its end, then look whether the Control was asked.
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
