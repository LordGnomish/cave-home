// SPDX-License-Identifier: Apache-2.0
//! The services of `lock` (`components/lock/services.py` of Home Assistant).

use crate::support::{OneDevice, TestResult};
use cave_home_hub::command::{Code, Command, Lock};
use cave_home_hub::feature::lock::OPEN;
use cave_home_hub::{Context, Event, EventOrigin};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::mpsc::channel;

fn code(code: &str) -> Code {
    Code::new(code.to_owned())
}

#[tokio::test]
async fn a_door_is_locked_unlocked_and_opened() -> TestResult {
    let mut door = OneDevice::new("lock")?;
    door.says("locked", &json!({ "supported_features": OPEN }))?;
    for (service, lock) in [
        ("lock", Lock::Lock),
        ("unlock", Lock::Unlock),
        ("open", Lock::Open),
    ] {
        for (data, code) in [
            (json!({}), None),
            // A code that nobody wants is handed on.
            (json!({ "code": "abc" }), Some(code("abc"))),
            // A number is text as well, and no text is no code.
            (json!({ "code": 1234 }), Some(code("1234"))),
            (json!({ "code": "" }), None),
        ] {
            let command = door.asks(service, &data).await?;
            assert_eq!(command, Command::Lock(lock, code), "{service} {data}");
        }
    }
    assert!(door.home.states().is_state(&door.id, "locked"));
    // Not every lock can pull the latch, and all can do the rest.
    for looks in [json!({}), json!({ "supported_features": 0 })] {
        door.says("locked", &looks)?;
        let said = door.refuses("open", &json!({})).await?;
        assert!(said.contains("the device cannot do that"), "{said}");
        door.asks("lock", &json!({})).await?;
        door.asks("unlock", &json!({})).await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_lock_that_wants_a_code_gets_one_of_the_right_kind() -> TestResult {
    let mut door = OneDevice::new("lock")?;
    let wants = |format: Value| json!({ "supported_features": OPEN, "code_format": format });
    for (format, good, bad) in [
        (r"^\d{4}$", vec!["1234"], vec!["", "123", "12345", "abcd"]),
        // From the beginning on, and not necessarily to the end.
        (r"\d{4}", vec!["1234", "12345"], vec!["x1234", ""]),
        (r"[a-f]+|7", vec!["cafe", "7", "7x"], vec!["x7", ""]),
        // It is there, and says nothing.
        ("", vec!["1", ""], vec![]),
    ] {
        door.says("locked", &wants(json!(format)))?;
        for service in ["lock", "unlock", "open"] {
            for typed in &good {
                let command = door.asks(service, &json!({ "code": typed })).await?;
                let Command::Lock(_, handed_on) = command else {
                    return Err(format!("{command:?}").into());
                };
                let expected = (!typed.is_empty()).then(|| code(typed));
                assert_eq!(handed_on, expected);
            }
            for typed in &bad {
                let said = door.refuses(service, &json!({ "code": typed })).await?;
                assert!(said.contains(Code::UNSUITABLE), "{format} {typed}: {said}");
                assert!(said.contains("needs a `code`"), "{format} {typed}: {said}");
                // Whoever reads the log is told neither what was typed nor what
                // the lock takes.
                assert!(typed.is_empty() || !said.contains(typed), "{said}");
                assert!(!said.contains(format), "{said}");
            }
        }
    }
    door.says("locked", &wants(json!(r"^\d{4}$")))?;
    door.refuses("unlock", &json!({})).await?;
    // Nobody can read this one, so nobody can say that the code fits.
    door.says("locked", &wants(json!("([0-9]")))?;
    let said = door.refuses("unlock", &json!({ "code": "1234" })).await?;
    assert!(said.contains(Code::UNREADABLE_FORMAT), "{said}");
    door.says("locked", &wants(json!(null)))?;
    door.asks("unlock", &json!({})).await?;
    let said = door.refuses("unlock", &json!({ "code": ["1"] })).await?;
    assert!(said.contains("a text for `code`"), "{said}");
    Ok(())
}

/// Whoever has a field for the code knows before whether it can stay empty.
#[test]
fn a_format_says_which_codes_suit() {
    for (format, code, suits) in [
        (r"^\d{4}$", "1234", Some(true)),
        (r"^\d{4}$", "", Some(false)),
        (r"^(?:[0-9]{4,12})?$", "", Some(true)),
        (r"^(?:[0-9]{4,12})?$", "123", Some(false)),
        // From the beginning on, and not necessarily to the end.
        (r"\d{4}", "12345", Some(true)),
        ("([0-9]", "1", None),
    ] {
        assert_eq!(Code::suits(format, code), suits, "{format} {code}");
    }
}

/// A rule, a page and whatever writes down what has happened can listen to the
/// calls. They hear that somebody opens the door, and not with what.
#[tokio::test]
async fn nobody_hears_the_code_of_a_call() -> TestResult {
    let mut door = OneDevice::new("lock")?;
    door.says("locked", &json!({}))?;
    let (sender, heard) = channel();
    let listen = |kind: &str| {
        let sender = sender.clone();
        let listener = move |event: &Event| {
            let _ = sender.send(event.data["service_data"].clone());
        };
        door.home.bus().async_listen_dyn(kind, Arc::new(listener))
    };
    let _listening = [listen("call_service"), listen("*")];
    let typed = || Some(code("2580"));
    for (mut data, hidden, expected) in [
        (json!({ "code": "2580" }), Some("***"), typed()),
        (json!({ "code": 2580 }), Some("***"), typed()),
        (json!({}), None, None),
    ] {
        let command = door.asks("unlock", &data).await?;
        assert_eq!(command, Command::Lock(Lock::Unlock, expected), "{data}");
        data["entity_id"] = json!([door.id]);
        if let Some(hidden) = hidden {
            data["code"] = json!(hidden);
        }
        let said: Vec<Value> = heard.try_iter().collect();
        assert_eq!(said, [data.clone(), data]);
    }
    // An event of another kind is for whoever listens to it, as it is.
    let bell = json!({ "service_data": { "code": 7 } });
    let (origin, context) = (EventOrigin::Local, Context::new());
    let bell = Event::new("bell".to_owned(), bell, origin, context);
    door.home.bus().fire(bell);
    let said: Vec<Value> = heard.try_iter().collect();
    assert_eq!(said, [json!({ "code": 7 })]);
    Ok(())
}

#[test]
fn a_code_is_not_printed_with_its_command() {
    let command = Command::Lock(Lock::Unlock, Some(code("2580")));
    assert_eq!(format!("{command:?}"), "Lock(Unlock, Some(Code(..)))");
}
