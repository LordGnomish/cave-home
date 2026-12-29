// SPDX-License-Identifier: Apache-2.0
//! The services of the home that write to phones, and the answers.

use crate::others::log;
use crate::support::{
    HOUSEHOLD, Hub, TestError, TestResult, at_most, refused, send, texts, wide, within,
};
use cave_home_automation::rules;
use cave_home_hub::{
    Attributes, BoxFuture, Command, Context, Control, ControlError, Event, EventOrigin, HassError,
    NewEntity,
};
use cave_home_notify::Limits;
use reqwest::Method;
use serde_json::{Value, json};
use std::sync::Arc;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

const PRESSED: &str = "mobile_app_notification_action";

impl Hub {
    async fn call(&self, service: &str, data: Value) -> Result<(), HassError> {
        let call = self
            .home
            .services()
            .call("notify", service, Some(data), None, false);
        call.await.map(|_| ())
    }

    /// What is said about a call that is none.
    async fn wrong(&self, service: &str, data: Value) -> String {
        let answer = self.call(service, data).await;
        answer
            .err()
            .map_or_else(String::new, |error| error.to_string())
    }

    /// Everything on the topic of `name`.
    async fn all(&self, name: &str) -> Result<Vec<Value>, TestError> {
        self.poll(name, &format!("/{name}/json?poll=1")).await
    }

    /// Press the button `button`, as the app does.
    async fn press(&self, button: &Value) -> Result<reqwest::Response, TestError> {
        assert_eq!(button["action"], "http");
        let method: Method = button["method"].as_str().unwrap_or("POST").parse()?;
        let url = button["url"].as_str().ok_or("no address")?;
        let body = button["body"].as_str().unwrap_or_default().to_owned();
        send(self.http.request(method, url).body(body)).await
    }

    /// What the home hears from now on when a button is pressed.
    fn answers(&self) -> (cave_home_hub::ListenerHandle, UnboundedReceiver<Value>) {
        let (sender, heard) = unbounded_channel();
        let listener = move |event: &Event| {
            let _ = sender.send(event.data.clone());
        };
        (
            self.home
                .bus()
                .async_listen_dyn(PRESSED, Arc::new(listener)),
            heard,
        )
    }
}

#[tokio::test]
async fn a_person_gets_a_message() -> TestResult {
    let hub = Hub::new().await?;
    let mut phone = hub.stream("anna", "/anna/json").await?;
    let data = json!({
        "title": "Laundry",
        "message": "The washing machine is done",
        "data": { "priority": "high", "tags": ["tshirt"], "url": "https://example.org" },
    });
    hub.call("anna", data).await?;
    let message = phone.message().await?;
    assert_eq!(message["title"], "Laundry");
    assert_eq!(message["message"], "The washing machine is done");
    assert_eq!(message["priority"], 4);
    assert_eq!(message["tags"], json!(["tshirt"]));
    assert_eq!(message["click"], "https://example.org");
    assert_eq!(hub.all("ben").await?.len(), 0);
    // A number is a text as well.
    hub.call("anna", json!({ "message": 21.5, "title": "" }))
        .await?;
    let message = phone.message().await?;
    assert_eq!(message["message"], "21.5");
    assert!(message["title"].is_null());
    Ok(())
}

#[tokio::test]
async fn the_family_gets_a_message() -> TestResult {
    let hub = Hub::new().await?;
    hub.call("family", json!({ "message": "one" })).await?;
    hub.call("notify", json!({ "message": "two" })).await?;
    hub.call("family", json!({ "message": "three", "target": "ben" }))
        .await?;
    hub.call(
        "family",
        json!({ "message": "four", "target": ["ben", "anna"] }),
    )
    .await?;
    assert_eq!(texts(&hub.all("anna").await?), ["one", "two", "four"]);
    assert_eq!(
        texts(&hub.all("ben").await?),
        ["one", "two", "three", "four"]
    );
    let wrong = hub
        .wrong("family", json!({ "message": "a", "target": "eve" }))
        .await;
    assert!(wrong.contains("`eve`"), "{wrong}");
    // A program has no phone.
    assert!(!hub.home.services().has_service("notify", "gate"));
    Ok(())
}

#[tokio::test]
async fn an_entity_gets_a_message() -> TestResult {
    let hub = Hub::new().await?;
    let states = hub.home.states();
    assert!(states.is_state("notify.anna", "unknown"));
    let before = OffsetDateTime::now_utc();
    let data = json!({ "entity_id": ["notify.anna"], "message": "a", "title": "b" });
    hub.call("send_message", data).await?;
    assert_eq!(hub.all("anna").await?[0]["title"], "b");
    let state = states.get("notify.anna").ok_or("no state")?;
    let sent = OffsetDateTime::parse(&state.state, &Rfc3339)?;
    assert!(
        sent >= before - time::Duration::seconds(1),
        "{}",
        state.state
    );
    assert!(states.is_state("notify.ben", "unknown"));

    let data = json!({ "entity_id": "notify.ben, notify.eve", "message": "c" });
    hub.call("send_message", data).await?;
    assert_eq!(texts(&hub.all("ben").await?), ["c"]);
    for entity in ["all", "notify.family"] {
        hub.call(
            "send_message",
            json!({ "entity_id": entity, "message": "d" }),
        )
        .await?;
    }
    assert_eq!(texts(&hub.all("ben").await?), ["c", "d", "d"]);
    assert_eq!(texts(&hub.all("anna").await?), ["a", "d", "d"]);
    hub.call(
        "send_message",
        json!({ "entity_id": "none", "message": "e" }),
    )
    .await?;
    assert_eq!(hub.all("ben").await?.len(), 3);
    Ok(())
}

#[tokio::test]
async fn what_is_no_call_is_said() -> TestResult {
    let hub = Hub::new().await?;
    for (service, data, expected) in [
        ("anna", json!({}), "needs a `message`"),
        ("anna", json!({ "message": ["a"] }), "text for `message`"),
        (
            "anna",
            json!({ "message": "a", "titel": "b" }),
            "does not take `titel`",
        ),
        (
            "anna",
            json!({ "message": "a", "data": "b" }),
            "names with values for `data`",
        ),
        ("anna", json!("a"), "takes names with values"),
        (
            "send_message",
            json!({ "message": "a" }),
            "needs an `entity_id`",
        ),
        (
            "send_message",
            json!({ "message": "a", "entity_id": "notify.anna", "data": {} }),
            "does not take `data`",
        ),
    ] {
        let wrong = hub.wrong(service, data.clone()).await;
        assert!(wrong.contains(expected), "{data}: {wrong}");
    }
    assert_eq!(hub.all("anna").await?.len(), 0);
    Ok(())
}

/// A phone cannot show everything that Home Assistant has a word for. What it
/// can show it gets all the same: the cellar is wet.
#[tokio::test]
async fn a_message_goes_out_without_what_a_phone_cannot_show() -> TestResult {
    let hub = Hub::new().await?;
    let odd = json!({
        "ttl": 0, "priority": "hgih", "color": "#ff0000", "tags": 5, "url": "/lovelace/0",
        "actions": [
            { "action": "A", "title": "a" }, { "title": "without a name" }, { "action": "REPLY",
              "title": "b" }, { "action": "C", "title": "c" }, { "action": "D", "title": "d" },
        ],
    });
    hub.call("anna", json!({ "message": "wet", "data": odd }))
        .await?;
    let message = &hub.all("anna").await?[0];
    assert_eq!(message["message"], "wet");
    assert!(message["priority"].is_null());
    assert!(message["click"].is_null());
    let labels: Vec<_> = message["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|button| button["label"].clone())
        .collect();
    assert_eq!(labels, ["a", "b", "c"]);
    // As long as a phone can show.
    let long = json!({ "message": "ü".repeat(3000), "title": "ü".repeat(600) });
    hub.call("anna", long).await?;
    let message = &hub.all("anna").await?[1];
    let text = message["message"].as_str().unwrap_or_default();
    assert!(text.len() <= 4096 && text.ends_with('…'), "{}", text.len());
    assert!(
        message["title"]
            .as_str()
            .is_some_and(|title| title.len() <= 1024)
    );
    Ok(())
}

/// A rule that runs every minute does not fill the log.
#[tokio::test]
async fn what_is_left_out_is_said_once() -> TestResult {
    log();
    let hub = Hub::new().await?;
    for _ in 0..3 {
        let data = json!({ "message": "a", "data": { "led_pattern": "x" } });
        hub.call("anna", data).await?;
    }
    let lines = log().about("`led_pattern`");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("`anna`"), "{lines:?}");
    Ok(())
}

/// A person is shown with their name, whatever the service is called.
#[tokio::test]
async fn an_entity_has_the_name_of_its_person() -> TestResult {
    let settings = "people:\n  - name: Anna\n  - name: Zoë Çelik\n    id: zoe\n";
    let hub = Hub::with(settings, wide()).await?;
    let hub = Hub::start(hub.stop().await?, settings, wide()).await?;
    for (id, name) in [("notify.zoe", "Zoë Çelik"), ("notify.anna", "Anna")] {
        let state = hub.home.states().get(id).ok_or("no entity")?;
        assert_eq!(state.name(), name);
    }
    hub.call("zoe", json!({ "message": "a" })).await?;
    let data = json!({ "entity_id": "notify.zoe", "message": "b" });
    hub.call("send_message", data).await?;
    assert_eq!(texts(&hub.all("zoe").await?), ["a", "b"]);
    Ok(())
}

/// The words for how urgent it is, those of both phones and those of ntfy.
#[tokio::test]
async fn every_word_for_a_priority() -> TestResult {
    let hub = Hub::new().await?;
    for (data, level) in [
        (json!({ "priority": 5 }), json!(5)),
        (json!({ "priority": "urgent" }), json!(5)),
        (json!({ "priority": "high", "ttl": 0 }), json!(4)),
        (json!({ "priority": "normal" }), json!(3)),
        (json!({ "importance": "low" }), json!(2)),
        (
            json!({ "push": { "interruption-level": "critical" } }),
            json!(5),
        ),
        (
            json!({ "push": { "interruption-level": "time-sensitive" } }),
            json!(4),
        ),
        (
            json!({ "push": { "interruption-level": "passive" } }),
            json!(2),
        ),
        // What comes through the quiet hours of an Android phone, and of an iPhone.
        (
            json!({ "ttl": 0, "priority": "high", "channel": "alarm_stream" }),
            json!(5),
        ),
        (json!({ "channel": "alarm_stream_max" }), json!(5)),
        (json!({ "channel": "Laundry" }), Value::Null),
        (
            json!({ "push": { "sound": { "name": "default", "critical": 1, "volume": 1.0 } } }),
            json!(5),
        ),
        (
            json!({ "priority": "high", "push": { "interruption-level": "critical" } }),
            json!(5),
        ),
        (
            json!({ "priority": 2, "push": { "sound": { "critical": 0 } } }),
            json!(2),
        ),
        (json!({ "push": { "sound": "none" } }), Value::Null),
        (Value::Null, Value::Null),
    ] {
        hub.call("anna", json!({ "message": "a", "data": data }))
            .await?;
        let last = hub.poll("anna", "/anna/json?poll=1&since=latest").await?;
        assert_eq!(last[0]["priority"], level, "{data}");
    }
    Ok(())
}

#[tokio::test]
async fn a_message_with_a_tag_takes_the_place_of_the_last_one() -> TestResult {
    let hub = Hub::new().await?;
    let mut names = Vec::new();
    for tag in ["laundry", "laundry", "the laundry"] {
        hub.call("anna", json!({ "message": "a", "data": { "tag": tag } }))
            .await?;
    }
    for message in hub.all("anna").await? {
        names.push(
            message["sequence_id"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        );
    }
    assert_eq!(names[..2], ["laundry", "laundry"]);
    // A tag that cannot stand in an address has a name that can.
    assert_eq!(names[2].len(), 32);
    let clear = |tag| json!({ "message": "clear_notification", "data": { "tag": tag } });
    hub.call("anna", clear("the laundry")).await?;
    let last = &hub.poll("anna", "/anna/json?poll=1&since=latest").await?[0];
    assert_eq!(last["event"], "message_clear");
    assert_eq!(last["sequence_id"], names[2]);
    Ok(())
}

fn question() -> Value {
    json!({
        "message": "Somebody is at the gate",
        "data": {
            "tag": "gate",
            "action_data": { "gate": 1 },
            "actions": [
                { "action": "OPEN", "title": "Open" },
                { "action": "URI", "title": "Look", "uri": "https://example.org/camera" },
            ],
        },
    })
}

#[tokio::test]
async fn a_button_that_is_pressed_is_an_event() -> TestResult {
    let hub = Hub::new().await?;
    let (_listening, mut heard) = hub.answers();
    hub.call("family", question()).await?;
    let mut pressed = Vec::new();
    for name in ["anna", "ben"] {
        let message = hub.all(name).await?.remove(0);
        let buttons = &message["actions"];
        assert_eq!(buttons[0]["label"], "Open");
        // The message goes when the hub has heard it.
        assert_eq!(buttons[0]["clear"], true);
        assert_eq!(buttons[1]["action"], "view");
        assert_eq!(buttons[1]["url"], "https://example.org/camera");
        assert_eq!(hub.press(&buttons[0]).await?.status(), 200);
        pressed.push(within(heard.recv()).await?.ok_or("nothing")?);
    }
    let expected = |person| json!({ "action": "OPEN", "tag": "gate", "action_data": { "gate": 1 }, "person": person });
    assert_eq!(pressed, [expected("anna"), expected("ben")]);
    Ok(())
}

/// The secret of a button stands for the sign-in, so nothing else does.
#[tokio::test]
async fn only_who_has_the_message_can_answer() -> TestResult {
    let hub = Hub::new().await?;
    let (_listening, mut heard) = hub.answers();
    hub.call("anna", question()).await?;
    for body in ["", "OPEN", "anna"] {
        let request = hub.post("ben", "/v1/answer")?.body(body);
        assert_eq!(refused(request).await?, (404, 40401), "{body}");
    }
    assert!(heard.try_recv().is_err());
    // Guessing has a pace, the same as with passwords.
    let limits = Limits {
        wrong_sign_ins: 2,
        ..wide()
    };
    let hub = Hub::with(HOUSEHOLD, limits).await?;
    for expected in [(404, 40401), (404, 40401), (429, 42909)] {
        let request = hub.http.post(hub.url("/v1/answer")).body("a guess");
        assert_eq!(refused(request).await?, expected);
    }
    Ok(())
}

#[tokio::test]
async fn a_button_works_after_a_restart() -> TestResult {
    let hub = Hub::new().await?;
    hub.call("anna", question()).await?;
    let button = hub.all("anna").await?.remove(0)["actions"][0].take();
    let hub = Hub::start(hub.stop().await?, HOUSEHOLD, wide()).await?;
    let (_listening, mut heard) = hub.answers();
    // The hub of a test has another address each time.
    let body = button["body"].as_str().unwrap_or_default().to_owned();
    let answer = send(hub.http.post(hub.url("/v1/answer")).body(body)).await?;
    assert_eq!(answer.status(), 200);
    assert_eq!(
        within(heard.recv()).await?.ok_or("nothing")?["action"],
        "OPEN"
    );
    // When the home has stopped nobody hears it, and the phone is told.
    let Hub {
        home,
        http,
        notifications,
        scratch,
        address,
    } = hub;
    home.stop().await?;
    let body = button["body"].as_str().unwrap_or_default().to_owned();
    let answer = send(http.post(format!("http://{address}/v1/answer")).body(body)).await?;
    assert_eq!(answer.status(), 503);
    within(notifications.stop()).await?;
    drop(scratch);
    Ok(())
}

/// Tells what a lamp is asked for.
struct Lamp(UnboundedSender<Command>);

impl Control for Lamp {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let _ = self.0.send(command);
        Box::pin(async { Ok(()) })
    }
}

fn entity(domain: &str, name: &str) -> NewEntity {
    NewEntity {
        platform: "test".to_owned(),
        unique_id: name.to_owned(),
        domain: domain.to_owned(),
        name: name.to_owned(),
        device: None,
    }
}

/// As a family writes it down: somebody rings, the phones ask, and with the
/// right answer the light goes on.
#[tokio::test]
async fn a_rule_asks_and_waits_for_the_answer() -> TestResult {
    const RULES: &str = r#"
- id: gate
  alias: "Somebody is at the gate"
  triggers:
    - trigger: state
      entity_id: binary_sensor.bell
      to: "on"
  actions:
    - action: notify.family
      data:
        title: "Gate"
        message: "Somebody rang. Light?"
        data:
          priority: high
          tag: gate
          actions:
            - action: LIGHT_ON
              title: "Yes"
            - action: LIGHT_OFF
              title: "No"
    - wait_for_trigger:
        - trigger: event
          event_type: mobile_app_notification_action
          event_data:
            action: LIGHT_ON
    - action: light.turn_on
      target:
        entity_id: light.path
"#;
    let hub = Hub::new().await?;
    let bell = hub.home.add_entity(entity("binary_sensor", "Bell"), None)?;
    let (sender, mut asked) = unbounded_channel();
    hub.home
        .add_entity(entity("light", "Path"), Some(Arc::new(Lamp(sender))))?;
    let file = rules::from_text(RULES).map_err(|problems| format!("{problems:?}"))?;
    assert!(file.notes.is_empty(), "{:?}", file.notes);
    for rule in file.rules {
        hub.home.automations().add(rule.config)?;
    }
    let mut phone = hub.stream("ben", "/ben/json").await?;
    hub.home.report(&bell, "off", Attributes::new())?;
    hub.home.report(&bell, "on", Attributes::new())?;
    let message = phone.message().await?;
    assert_eq!(message["title"], "Gate");
    assert_eq!(message["priority"], 4);
    let buttons = message["actions"].clone();
    assert_eq!(buttons[0]["label"], "Yes");
    // A person is slower than the rule, which waits by now. The engine listens
    // to every event for it.
    let waits = || {
        let listeners = hub.home.bus().async_listeners();
        listeners
            .iter()
            .any(|(event, count)| event == "*" && *count > 0)
    };
    within(async {
        while !waits() {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    // No is no answer that this rule waits for.
    assert_eq!(hub.press(&buttons[1]).await?.status(), 200);
    assert!(waits());
    assert!(asked.try_recv().is_err());
    assert_eq!(hub.press(&buttons[0]).await?.status(), 200);
    let expected = Command::ON;
    assert_eq!(within(asked.recv()).await?, Some(expected));
    Ok(())
}

/// Somebody who does not want to hear the same twice says so in the file.
#[tokio::test]
async fn the_same_again_is_left_out_if_somebody_wants_that() -> TestResult {
    let hub = Hub::with(&format!("no_repeats_within: 1h\n{HOUSEHOLD}"), wide()).await?;
    for message in ["a", "a", "b", "a"] {
        hub.call("family", json!({ "message": message })).await?;
    }
    hub.call("anna", json!({ "message": "a", "title": "t" }))
        .await?;
    assert_eq!(texts(&hub.all("anna").await?), ["a", "b", "a"]);
    assert_eq!(texts(&hub.all("ben").await?), ["a", "b"]);
    let hub = Hub::new().await?;
    for _ in 0..2 {
        hub.call("anna", json!({ "message": "a" })).await?;
    }
    assert_eq!(hub.all("anna").await?.len(), 2);
    Ok(())
}

/// It is the same only if all of it is, and what takes a message away is always
/// done.
#[tokio::test]
async fn the_same_words_can_be_another_message() -> TestResult {
    let hub = Hub::with(&format!("no_repeats_within: 1h\n{HOUSEHOLD}"), wide()).await?;
    for priority in [2, 5, 5] {
        let data = json!({ "message": "smoke", "data": { "priority": priority } });
        hub.call("anna", data).await?;
    }
    for tag in ["w", "d", "d"] {
        let data = json!({ "message": "clear_notification", "data": { "tag": tag } });
        hub.call("anna", data).await?;
    }
    let all = hub.all("anna").await?;
    let said: Vec<_> = all
        .iter()
        .map(|it| (&it["priority"], &it["sequence_id"]))
        .collect();
    let nothing = Value::Null;
    assert_eq!(
        said,
        [
            (&json!(2), &nothing),
            (&json!(5), &nothing),
            (&nothing, &json!("w")),
            (&nothing, &json!("d")),
            (&nothing, &json!("d")),
        ]
    );
    Ok(())
}

#[tokio::test]
async fn somebody_who_is_named_twice_gets_it_once() -> TestResult {
    let hub = Hub::new().await?;
    let data = json!({ "message": "a", "target": ["anna", "anna"] });
    hub.call("family", data).await?;
    assert_eq!(hub.all("anna").await?.len(), 1);
    Ok(())
}

/// What is not said does not count, and what is refused has not been said.
#[tokio::test]
async fn what_is_held_back_costs_nothing() -> TestResult {
    let hub = Hub::with(&format!("no_repeats_within: 1h\n{HOUSEHOLD}"), wide()).await?;
    for _ in 0..80 {
        hub.call("anna", json!({ "message": "The door is open" }))
            .await?;
    }
    // The first one that is too many. There is a new one every five seconds, so on
    // a busy computer it is a later one.
    let mut told = 0;
    let smoke = loop {
        let smoke = json!({ "message": format!("Smoke {told}"), "data": { "priority": 5 } });
        match hub.call("anna", smoke.clone()).await {
            Ok(()) => told += 1,
            Err(refused) => {
                let refused = refused.to_string();
                assert!(refused.contains("too many messages"), "{refused}");
                break smoke;
            }
        }
        assert!(told < 100);
    };
    assert!(told >= 59, "{told}");
    let limit = std::time::Duration::from_secs(6);
    at_most(limit, async {
        while hub.call("anna", smoke.clone()).await.is_err() {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    })
    .await?;
    let all = hub.all("anna").await?;
    assert_eq!(all.len(), told + 2);
    assert_eq!(all[told + 1]["message"], smoke["message"]);
    Ok(())
}

/// The door is open, is closed, and is open again: the phone shows that.
#[tokio::test]
async fn what_was_taken_away_can_be_said_again() -> TestResult {
    let hub = Hub::with(&format!("no_repeats_within: 1h\n{HOUSEHOLD}"), wide()).await?;
    let door = |text: &str| json!({ "message": text, "data": { "tag": "door" } });
    hub.call("ben", door("The door is open")).await?;
    for text in ["The door is open", "clear_notification", "The door is open"] {
        hub.call("anna", door(text)).await?;
    }
    let all = hub.all("anna").await?;
    let events: Vec<&Value> = all.iter().map(|it| &it["event"]).collect();
    assert_eq!(events, ["message", "message_clear", "message"]);
    // That was Anna's phone.
    hub.call("ben", door("The door is open")).await?;
    assert_eq!(hub.all("ben").await?.len(), 1);
    Ok(())
}

/// What is taken away or replaced is gone, and everything else is still there.
#[tokio::test]
async fn only_what_had_the_same_tag_can_be_said_again() -> TestResult {
    let hub = Hub::with(&format!("no_repeats_within: 1h\n{HOUSEHOLD}"), wide()).await?;
    let mut expected = Vec::new();
    for (tag, text, is_told) in [
        ("garage", "The garage is open", true),
        ("door", "The door is open", true),
        ("door", "The door is open", false),
        ("door", "clear_notification", true),
        ("garage", "The garage is open", false),
        ("door", "The door is open", true),
        // This is what the phone shows now.
        ("door", "The door is closed", true),
        ("door", "The door is open", true),
        ("garage", "The garage is open", false),
        // Without a tag it is a message like any other.
        ("", "clear_notification", true),
        ("", "clear_notification", false),
        ("garage", "The garage is open", false),
    ] {
        let data = if tag.is_empty() {
            json!({})
        } else {
            json!({ "tag": tag })
        };
        hub.call("anna", json!({ "message": text, "data": data }))
            .await?;
        if is_told {
            expected.push(text);
        }
        assert_eq!(
            hub.all("anna").await?.len(),
            expected.len(),
            "{tag}: {text}"
        );
    }
    Ok(())
}

/// The file says in which room somebody is, by its name or its id.
#[tokio::test]
async fn a_room_from_the_file_gets_a_message() -> TestResult {
    log();
    let people = "people:\n  - name: Anna\n    room: The Attic\n  - name: Ben\n    room: \
                  the_attic\n";
    let hub = Hub::with(people, wide()).await?;
    let to = json!({ "area_id": "the_attic", "message": "a" });
    // The home has no such room yet, and the log says so.
    log().line("`The Attic`", "no room").await?;
    hub.call("send_message", to.clone()).await?;
    assert_eq!(hub.all("anna").await?.len(), 0);
    assert_eq!(hub.home.areas().create("The Attic")?.id, "the_attic");
    hub.call("send_message", to.clone()).await?;
    for person in ["anna", "ben"] {
        assert_eq!(hub.all(person).await?.len(), 1, "{person}");
    }
    // What the home knows about somebody comes first.
    let cellar = hub.home.areas().create("Cellar")?.id;
    hub.home.entities().set_area("notify.ben", Some(&cellar))?;
    hub.call("send_message", to).await?;
    assert_eq!(hub.all("anna").await?.len(), 2);
    assert_eq!(hub.all("ben").await?.len(), 1);
    Ok(())
}

/// A phone can be given a room, that of whoever sleeps there say.
#[tokio::test]
async fn a_room_gets_a_message() -> TestResult {
    log();
    let hub = Hub::new().await?;
    let room = hub.home.areas().create("Upstairs")?.id;
    hub.home.entities().set_area("notify.ben", Some(&room))?;
    let to = |area: &str| json!({ "area_id": area, "message": "a" });
    hub.call("send_message", to(&room)).await?;
    assert_eq!(hub.all("ben").await?.len(), 1);
    // Somebody who is named and in the room is one person.
    let both = json!({ "area_id": [room], "entity_id": "notify.ben, notify.anna", "message": "b" });
    hub.call("send_message", both).await?;
    assert_eq!(texts(&hub.all("ben").await?), ["a", "b"]);
    assert_eq!(texts(&hub.all("anna").await?), ["b"]);
    // A room nobody has is left out, like an entity.
    hub.call("send_message", to("cellar")).await?;
    log().line("`cellar`", "a message was for the room").await?;
    hub.call("send_message", to("none")).await?;
    assert_eq!(log().about("the room `none`").len(), 0);
    assert_eq!(hub.all("ben").await?.len(), 2);
    let nobody = json!({ "message": "a", "entity_id": null, "area_id": null });
    let wrong = hub.wrong("send_message", nobody).await;
    assert!(
        wrong.contains("needs an `entity_id` or an `area_id`"),
        "{wrong}"
    );
    let wrong = hub
        .wrong("send_message", json!({ "message": "a", "device_id": "x" }))
        .await;
    assert!(wrong.contains("does not take `device_id`"), "{wrong}");
    Ok(())
}

/// Everybody but one, or but a room. Other than in Home Assistant, the family
/// stands for its people: whoever is left out is not told by it either.
#[tokio::test]
async fn somebody_can_be_left_out() -> TestResult {
    log();
    let hub = Hub::new().await?;
    let room = hub.home.areas().create("Upstairs")?.id;
    hub.home.entities().set_area("notify.ben", Some(&room))?;
    let (anna, ben) = ("notify.anna", "notify.ben");
    let mut told = [0, 0];
    for (to, exclude, expected) in [
        (json!("all"), json!({ "entity_id": ben }), [1, 0]),
        (json!("all"), json!({ "entity_id": [ben, anna] }), [0, 0]),
        (json!("all"), json!({ "area_id": room }), [1, 0]),
        (
            json!("all"),
            json!({ "area_id": [room], "entity_id": anna }),
            [0, 0],
        ),
        (json!([ben, anna]), json!({ "entity_id": ben }), [1, 0]),
        (json!("notify.family"), json!({ "entity_id": ben }), [1, 0]),
        (
            json!("all"),
            json!({ "entity_id": "notify.family" }),
            [0, 0],
        ),
        (json!(ben), json!({ "area_id": room }), [0, 0]),
        // Nobody is left out by these.
        (json!("all"), json!({}), [1, 1]),
        (
            json!("all"),
            json!({ "entity_id": null, "area_id": null }),
            [1, 1],
        ),
        (
            json!("all"),
            json!({ "entity_id": [], "area_id": "none" }),
            [1, 1],
        ),
        (json!("all"), json!({ "entity_id": "notify.eve" }), [1, 1]),
        (json!("all"), json!({ "area_id": "cellar" }), [1, 1]),
    ] {
        let data = json!({ "message": "a", "entity_id": to, "exclude": exclude });
        hub.call("send_message", data).await?;
        for (told, more) in told.iter_mut().zip(expected) {
            *told += more;
        }
        let now = [hub.all("anna").await?.len(), hub.all("ben").await?.len()];
        assert_eq!(now, told, "{to}, {exclude}");
    }
    // Somebody may wait for it.
    log().line("went to nobody", "`exclude`").await?;
    // Whoever writes them expects that somebody is left out.
    log().line("`notify.eve`", "left out").await?;
    log().line("`cellar`", "left out").await?;
    assert_eq!(log().about("the room `none`").len(), 0);
    for (exclude, expected) in [
        (json!({ "entity_id": "all" }), "`all`"),
        (json!({ "entity_id": "Ben" }), "`Ben`"),
        (
            json!({ "entity_id": "notify.ben, notify.anna" }),
            "is no entity",
        ),
        (json!({ "floor_id": "x" }), "`floor_id`"),
        (json!({ "exclude": { "entity_id": ben } }), "`exclude`"),
        (json!("x"), "`exclude`"),
        (json!(null), "`exclude`"),
        (json!([]), "`exclude`"),
    ] {
        let data = json!({ "message": "a", "entity_id": "all", "exclude": exclude });
        let wrong = hub.wrong("send_message", data).await;
        assert!(wrong.contains(expected), "{exclude}: {wrong}");
    }
    let only = json!({ "message": "a", "exclude": { "entity_id": ben } });
    let wrong = hub.wrong("send_message", only).await;
    assert!(wrong.contains("needs an `entity_id`"), "{wrong}");
    let now = [hub.all("anna").await?.len(), hub.all("ben").await?.len()];
    assert_eq!(now, told);
    Ok(())
}

/// If one of several cannot be told, the log names them, and the others are told.
#[tokio::test]
async fn the_log_names_who_was_not_told() -> TestResult {
    log();
    let people = "people:\n  - name: Zora\n  - name: Yusuf\n";
    let hub = Hub::with(people, wide()).await?;
    let one = json!({ "message": "a" });
    let mut sent = 0;
    while hub.call("zora", one.clone()).await.is_ok() {
        sent += 1;
        assert!(sent < 100);
    }
    // There is room for one more every five seconds, so it may take a few.
    let mut wrong = None;
    for _ in 0..20 {
        let answer = hub.call("family", one.clone()).await;
        if let Err(error) = answer {
            wrong = Some(error.to_string());
            break;
        }
    }
    let wrong = wrong.ok_or("everybody was told")?;
    assert!(wrong.contains("`zora`"), "{wrong}");
    assert_ne!(hub.all("yusuf").await?.len(), 0);
    log()
        .line("`zora`", "did not get a message for several")
        .await?;
    assert_eq!(log().about("`yusuf` did not get").len(), 0);
    Ok(())
}

/// A rule aims at a room with `target`, as at the lights in it.
#[tokio::test]
async fn a_rule_writes_to_a_room() -> TestResult {
    const RULES: &str = r#"
- id: tea
  alias: "Tea is ready"
  triggers:
    - trigger: event
      event_type: tea
  actions:
    - action: notify.send_message
      target:
        area_id: upstairs
      data:
        message: "Tea is ready"
"#;
    let hub = Hub::new().await?;
    assert_eq!(hub.home.areas().create("Upstairs")?.id, "upstairs");
    let entities = hub.home.entities();
    entities.set_area("notify.anna", Some("upstairs"))?;
    let file = rules::from_text(RULES).map_err(|problems| format!("{problems:?}"))?;
    assert!(file.notes.is_empty(), "{:?}", file.notes);
    for rule in file.rules {
        hub.home.automations().add(rule.config)?;
    }
    let mut phone = hub.stream("anna", "/anna/json").await?;
    let (origin, context) = (EventOrigin::Local, Context::new());
    let tea = Event::new("tea".to_owned(), Value::Null, origin, context);
    hub.home.bus().fire(tea);
    assert_eq!(phone.message().await?["message"], "Tea is ready");
    assert_eq!(hub.all("ben").await?.len(), 0);
    // The family has an entity too, and can be placed like the others.
    entities.set_area("notify.family", Some("upstairs"))?;
    let all = json!({ "area_id": "upstairs", "message": "All of you" });
    hub.call("send_message", all).await?;
    assert_eq!(texts(&hub.all("ben").await?), ["All of you"]);
    assert_eq!(
        texts(&hub.all("anna").await?),
        ["Tea is ready", "All of you"]
    );
    Ok(())
}

/// A rule that has gone wild does not fill a phone.
#[tokio::test]
async fn the_home_has_a_pace_for_each_person() -> TestResult {
    let hub = Hub::new().await?;
    let began = std::time::Instant::now();
    let mut sent = 0;
    let error = loop {
        match hub.call("anna", json!({ "message": "a" })).await {
            Ok(()) => sent += 1,
            Err(error) => break error,
        }
        assert!(sent <= 100);
    };
    // And one more for every five seconds that this has taken.
    let more = (began.elapsed().as_secs() + 1) / 5;
    assert!((60..=60 + more).contains(&sent), "{sent}");
    assert!(error.to_string().contains("too many messages"), "{error}");
    hub.call("ben", json!({ "message": "b" })).await?;
    // One of the two is reached, and that is said of the other.
    assert!(hub.call("family", json!({ "message": "c" })).await.is_err());
    assert_eq!(texts(&hub.all("ben").await?), ["b", "c"]);
    // What nobody may miss comes all the same, and has a pace as well.
    let smoke = json!({ "message": "Smoke", "data": { "channel": "alarm_stream" } });
    let mut alarms = 0;
    while hub.call("anna", smoke.clone()).await.is_ok() {
        alarms += 1;
        assert!(alarms <= 100);
    }
    assert!(alarms >= 60, "{alarms}");
    Ok(())
}

/// A program that ends without a stop leaves nobody waiting.
#[tokio::test]
async fn messages_that_are_dropped_end() -> TestResult {
    let hub = Hub::new().await?;
    let mut phone = hub.stream("anna", "/anna/json").await?;
    let Hub {
        home,
        notifications,
        http,
        address,
        scratch,
    } = hub;
    drop(notifications);
    while phone.line().await?.is_some() {}
    within(async {
        while http
            .get(format!("http://{address}/v1/health"))
            .send()
            .await
            .is_ok()
        {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    let data = Some(json!({ "message": "a" }));
    let call = home.services().call("notify", "anna", data, None, false);
    assert!(call.await.is_err());
    drop(scratch);
    Ok(())
}

#[tokio::test]
async fn the_services_end_with_the_messages() -> TestResult {
    let hub = Hub::new().await?;
    let Hub {
        home,
        notifications,
        scratch,
        ..
    } = hub;
    for service in ["anna", "ben", "family", "notify", "send_message"] {
        assert!(home.services().has_service("notify", service), "{service}");
    }
    within(notifications.stop()).await?;
    assert!(!home.services().services().contains_key("notify"));
    assert!(home.states().is_state("notify.anna", "unavailable"));
    // Nobody but a phone presses a button, but everybody can say so.
    let (origin, context) = (EventOrigin::Local, Context::new());
    home.bus()
        .fire(Event::new(PRESSED.to_owned(), Value::Null, origin, context));
    home.stop().await?;
    drop(scratch);
    Ok(())
}

/// Somebody is at the door, with a button that opens it and one that does not.
fn door() -> Value {
    json!({
        "message": "Somebody is at the door",
        "data": {
            "tag": "door",
            "actions": [
                { "action": "OPEN", "title": "Open the door", "authenticationRequired": true },
                { "action": "WAIT", "title": "One moment" },
            ],
        },
    })
}

/// One tap in a pocket opens no door: the phone is asked again, and only the second
/// button does something.
#[tokio::test]
async fn a_button_can_ask_again() -> TestResult {
    let hub = Hub::new().await?;
    let (_listener, mut heard) = hub.answers();
    hub.call("anna", door()).await?;
    let first = hub.all("anna").await?.remove(0);
    // The message stays, with its picture: the person looks at it once more.
    assert_eq!(first["actions"][0]["clear"], false);
    assert_eq!(first["actions"][1]["clear"], true);
    assert_eq!(hub.press(&first["actions"][0]).await?.status(), 200);
    let all = hub.all("anna").await?;
    assert_eq!(all.len(), 2);
    let again = &all[1];
    assert_eq!(again["message"], "Open the door?");
    assert_eq!(again["priority"], 4);
    assert!(again["sequence_id"].is_null());
    let buttons = again["actions"].as_array().ok_or("no buttons")?;
    assert_eq!(buttons.len(), 1);
    assert_eq!(buttons[0]["label"], "Open the door");
    assert_eq!(buttons[0]["clear"], true);
    assert_eq!(hub.all("ben").await?.len(), 0);
    // Whatever was heard before would come first.
    assert_eq!(hub.press(&first["actions"][1]).await?.status(), 200);
    let said = within(heard.recv()).await?.ok_or("nothing")?;
    assert_eq!(said["action"], "WAIT");
    assert_eq!(hub.press(&buttons[0]).await?.status(), 200);
    let said = within(heard.recv()).await?.ok_or("nothing")?;
    let expected = json!({ "action": "OPEN", "person": "anna", "tag": "door" });
    assert_eq!(said, expected);
    // A second tap does not open it once more.
    assert_eq!(hub.press(&buttons[0]).await?.status(), 404);
    assert!(heard.try_recv().is_err());
    // The first button goes on asking.
    assert_eq!(hub.press(&first["actions"][0]).await?.status(), 200);
    assert_eq!(hub.all("anna").await?.len(), 3);
    assert!(heard.try_recv().is_err());
    Ok(())
}

/// A question that lies on the phone for an hour opens nothing any more.
#[tokio::test]
async fn the_second_button_works_for_a_short_time() -> TestResult {
    let limits = Limits {
        asked_again_for: std::time::Duration::from_secs(1),
        ..wide()
    };
    let hub = Hub::with(HOUSEHOLD, limits).await?;
    let (_listener, mut heard) = hub.answers();
    hub.call("anna", door()).await?;
    let first = hub.all("anna").await?.remove(0);
    hub.press(&first["actions"][0]).await?;
    // It may have gone from the board already.
    let mut phone = hub.stream("anna", "/anna/json").await?;
    hub.press(&first["actions"][0]).await?;
    let again = phone.message().await?;
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert_eq!(hub.press(&again["actions"][0]).await?.status(), 404);
    assert!(heard.try_recv().is_err());
    Ok(())
}

/// Whatever stands there, but for a clear no: one tap opens no door.
#[tokio::test]
async fn only_a_clear_no_does_not_ask_again() -> TestResult {
    let hub = Hub::new().await?;
    for (given, asks) in [
        (json!(true), true),
        (json!("true"), true),
        (json!("Yes"), true),
        (json!(1), true),
        (json!("unknown"), true),
        (json!([true]), true),
        (json!(false), false),
        (json!("False"), false),
        (json!("off"), false),
        (json!(0), false),
        (Value::Null, false),
    ] {
        let mut door = door();
        door["data"]["actions"][0]["authenticationRequired"] = given.clone();
        hub.call("anna", door).await?;
        let last = hub.all("anna").await?.pop().ok_or("no message")?;
        // One that asks leaves the message where it is.
        assert_eq!(last["actions"][0]["clear"], !asks, "{given}");
    }
    Ok(())
}

/// Once is once, also if the hub has started anew in between.
#[tokio::test]
async fn a_second_button_counts_once_over_a_restart() -> TestResult {
    let hub = Hub::new().await?;
    hub.call("anna", door()).await?;
    let first = hub.all("anna").await?.remove(0);
    hub.press(&first["actions"][0]).await?;
    let mut button = hub.all("anna").await?.remove(1)["actions"][0].take();
    assert_eq!(hub.press(&button).await?.status(), 200);
    let mut scratch = hub.stop().await?;
    // The first start writes the file anew.
    for _ in 0..2 {
        let hub = Hub::start(scratch, HOUSEHOLD, wide()).await?;
        let (_listener, mut heard) = hub.answers();
        button["url"] = json!(hub.url("/v1/answer"));
        assert_eq!(hub.press(&button).await?.status(), 404);
        assert!(heard.try_recv().is_err());
        scratch = hub.stop().await?;
    }
    Ok(())
}

/// The question is asked also after a restart, and the answer counts then.
#[tokio::test]
async fn a_button_asks_again_after_a_restart() -> TestResult {
    let hub = Hub::new().await?;
    hub.call("anna", door()).await?;
    let first = hub.all("anna").await?.remove(0);
    let hub = Hub::start(hub.stop().await?, HOUSEHOLD, wide()).await?;
    let (_listener, mut heard) = hub.answers();
    let at_new_port = |button: &Value| {
        let mut button = button.clone();
        button["url"] = json!(hub.url("/v1/answer"));
        button
    };
    let button = at_new_port(&first["actions"][0]);
    assert_eq!(hub.press(&button).await?.status(), 200);
    assert!(heard.try_recv().is_err());
    let again = hub.all("anna").await?.pop().ok_or("no question")?;
    assert_eq!(hub.press(&again["actions"][0]).await?.status(), 200);
    let said = within(heard.recv()).await?.ok_or("nothing")?;
    assert_eq!(said["action"], "OPEN");
    Ok(())
}

/// Whoever has the message cannot fill the phone with questions.
#[tokio::test]
async fn questions_have_a_pace() -> TestResult {
    let limits = Limits {
        requests: 5,
        ..Limits::default()
    };
    let hub = Hub::with(HOUSEHOLD, limits).await?;
    let mut phone = hub.stream("anna", "/anna/json").await?;
    hub.call("anna", door()).await?;
    let first = phone.message().await?;
    let mut statuses = Vec::new();
    for _ in 0..6 {
        statuses.push(hub.press(&first["actions"][0]).await?.status().as_u16());
    }
    assert_eq!(statuses, [200, 200, 200, 200, 200, 429]);
    Ok(())
}

/// Whatever lets somebody in: one tap does nothing, two do it once, and the code is
/// in no message.
#[tokio::test]
async fn nothing_lets_somebody_in_after_one_tap() -> TestResult {
    const RULE: &str = r"
- id: way_in
  triggers:
    - trigger: event
      event_type: mobile_app_notification_action
      event_data: { action: WAY_IN }
  actions:
    - action: SERVICE
      target: { entity_id: ENTITY }
      data: { DATA }
";
    for (domain, name, state, service, data) in [
        ("lock", "Front door", "locked", "lock.unlock", ""),
        ("cover", "Door", "closed", "cover.open_cover", ""),
        ("cover", "Gate", "closed", "cover.open_cover", ""),
        ("cover", "Garage", "closed", "cover.open_cover", ""),
        (
            "alarm_control_panel",
            "House",
            "armed_away",
            "alarm_control_panel.alarm_disarm",
            "code: \"0417\"",
        ),
    ] {
        let hub = Hub::new().await?;
        let (sender, mut asked) = unbounded_channel();
        let control = Arc::new(Lamp(sender));
        let id = hub.home.add_entity(entity(domain, name), Some(control))?;
        hub.home.report(&id, state, Attributes::new())?;
        let rule = RULE.replace("SERVICE", service).replace("ENTITY", &id);
        let file = rules::from_text(&rule.replace("DATA", data));
        for rule in file.map_err(|problems| format!("{problems:?}"))?.rules {
            hub.home.automations().add(rule.config)?;
        }
        let button = json!({
            "action": "WAY_IN", "title": format!("Open: {name}"), "authenticationRequired": true,
        });
        let data = json!({ "message": "Somebody rings", "data": { "actions": [button] } });
        hub.call("anna", data).await?;
        let first = hub.all("anna").await?.remove(0);
        assert_eq!(hub.press(&first["actions"][0]).await?.status(), 200);
        let all = hub.all("anna").await?;
        assert_eq!(all.len(), 2, "{service}");
        assert!(!json!(all).to_string().contains("0417"));
        // Nothing has been fired, so no rule can be on its way.
        assert!(asked.try_recv().is_err(), "{service}");
        assert_eq!(hub.press(&all[1]["actions"][0]).await?.status(), 200);
        within(asked.recv()).await?.ok_or("nothing")?;
        assert_eq!(hub.press(&all[1]["actions"][0]).await?.status(), 404);
        assert!(asked.try_recv().is_err(), "{service}");
    }
    Ok(())
}

/// Whoever rang an hour ago is not at the door any more. The other buttons go on.
#[tokio::test]
async fn a_button_that_asks_again_works_while_the_message_is_new() -> TestResult {
    let limits = Limits {
        asks_again_for: std::time::Duration::from_secs(1),
        ..wide()
    };
    let hub = Hub::with(HOUSEHOLD, limits).await?;
    let (_listener, mut heard) = hub.answers();
    hub.call("anna", door()).await?;
    let first = hub.all("anna").await?.remove(0);
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert_eq!(hub.press(&first["actions"][0]).await?.status(), 404);
    assert_eq!(hub.all("anna").await?.len(), 1);
    assert_eq!(hub.press(&first["actions"][1]).await?.status(), 200);
    let said = within(heard.recv()).await?.ok_or("nothing")?;
    assert_eq!(said["action"], "WAIT");
    Ok(())
}
