// SPDX-License-Identifier: Apache-2.0
//! What the home asks of a strip.

use crate::strip::{Model, Says, Strip, kitchen, television};
use crate::support::{Changes, Hub, TestError, TestResult, call, impatient, quick, within};
use cave_home_lighting_wled::home::Pace;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::task::JoinSet;

const LIGHT: &str = "light.television";
const COMMAND: &str = "POST /json/state";

#[tokio::test]
async fn the_services_of_the_home_switch_a_strip() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    hub.call("light.turn_off", LIGHT, json!({})).await?;
    // The strip has said so before anybody heard that it is done.
    assert_eq!(hub.state(LIGHT).as_deref(), Some("off"));
    hub.call("light.toggle", LIGHT, json!({})).await?;
    assert_eq!(hub.state(LIGHT).as_deref(), Some("on"));
    hub.call("light.turn_on", LIGHT, json!({ "brightness": 40 }))
        .await?;
    assert_eq!(hub.attribute(LIGHT, "brightness"), json!(40));
    assert_eq!(
        strip.commands(),
        [
            json!({ "on": false, "v": true }),
            json!({ "on": true, "v": true, "seg": [{ "id": 0, "on": true }] }),
            json!({ "on": true, "bri": 40, "v": true, "seg": [{ "id": 0, "on": true, "bri": 255 }] }),
        ]
    );
    hub.stop().await
}

#[tokio::test]
async fn a_part_and_the_whole_strip_are_switched_apart() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.kitchen_sink", "on").await?;
    hub.call("light.turn_off", "light.kitchen_sink", json!({}))
        .await?;
    assert_eq!(hub.state("light.kitchen_sink").as_deref(), Some("off"));
    assert_eq!(hub.state("light.kitchen").as_deref(), Some("on"));
    let dim = json!({ "brightness": 9 });
    hub.call("light.turn_on", "light.kitchen_main", dim.clone())
        .await?;
    hub.call("light.turn_on", "light.kitchen", dim).await?;
    assert_eq!(hub.attribute("light.kitchen_main", "brightness"), json!(9));
    assert_eq!(
        strip.commands(),
        [
            json!({ "v": true, "seg": [{ "id": 1, "on": false }] }),
            json!({ "on": true, "bri": 9, "v": true }),
            json!({ "v": true, "seg": [{ "id": 0, "on": true, "bri": 9 }] }),
        ]
    );
    hub.stop().await
}

/// The strip has a mind of its own, a limit for its power say.
#[tokio::test]
async fn the_home_shows_what_the_strip_says_and_not_what_it_was_told() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.answers_commands(false);
    let mut changes = Changes::of(&hub.home);
    let command = call(
        hub.home.clone(),
        "light.turn_on".to_owned(),
        json!({ "entity_id": LIGHT, "brightness": 200 }),
    );
    let command = tokio::spawn(command);
    strip.is_asked(COMMAND, 1).await?;
    assert_eq!(hub.attribute(LIGHT, "brightness"), json!(128));
    assert_eq!(changes.so_far(LIGHT).len(), 0);
    assert!(!command.is_finished());
    let mut answer = strip.with(|model| model.state.clone());
    answer["bri"] = json!(77);
    strip.says("/json/state", Says::Text(200, answer.to_string()));
    let second = json!({ "brightness": 201 });
    strip.answers_commands(true);
    within("the first one", command).await???;
    hub.call("light.turn_on", LIGHT, second).await?;
    let shown = changes.so_far(LIGHT);
    let last = shown.last().ok_or("nothing has changed")?;
    assert_eq!(last["attributes"]["brightness"], json!(77));
    hub.stop().await
}

/// The answer says only that it is done. How it is then has to be asked.
#[tokio::test]
async fn a_strip_that_only_says_that_it_is_done_is_asked_how_it_is() -> TestResult {
    let mut model = television();
    model.is_verbose = false;
    model.tells = false;
    let strip = Strip::plug_in(model).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.line(1).await?;
    hub.call("light.turn_off", LIGHT, json!({})).await?;
    hub.until_it_is(LIGHT, "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_strip_that_does_not_take_a_command_says_so_to_the_caller() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    let (busy, not_taken, silent) = (
        "it has no time at the moment",
        "it did not take the command",
        "it does not answer",
    );
    for (says, expected) in [
        (Says::Text(200, r#"{"error":3}"#.to_owned()), busy),
        (Says::Text(503, r#"{"error":3}"#.to_owned()), busy),
        (Says::Text(200, r#"{"error":9}"#.to_owned()), not_taken),
        (Says::Text(200, "<html>".to_owned()), not_taken),
        (Says::Text(200, "x".repeat(300_000)), not_taken),
        (Says::Raw(b"nonsense\r\n\r\n".to_vec()), not_taken),
        (breaks_off(), silent),
    ] {
        strip.says("/json/state", says);
        let why = hub.refused("light.turn_off", LIGHT, json!({})).await?;
        assert!(why.contains(expected), "{why}");
        assert_eq!(hub.state(LIGHT).as_deref(), Some("on"));
    }
    strip.is_well();
    hub.call("light.turn_off", LIGHT, json!({})).await?;
    assert_eq!(hub.state(LIGHT).as_deref(), Some("off"));
    hub.stop().await
}

#[tokio::test]
async fn a_strip_that_does_not_answer_a_command_says_so_to_the_caller() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::at_pace(&[&strip], impatient())?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.says("/json/state", Says::Nothing);
    let why = hub.refused("light.turn_off", LIGHT, json!({})).await?;
    assert!(why.contains("it does not answer"), "{why}");
    // It is there: it says how it is.
    strip.is_well();
    hub.until_it_is(LIGHT, "on").await?;
    hub.call("light.turn_off", LIGHT, json!({})).await?;
    hub.stop().await
}

/// A finger on the slider: fifty times another brightness while the strip is
/// busy with the first one.
#[tokio::test]
async fn of_a_finger_on_the_slider_the_strip_hears_the_end() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.answers_commands(false);
    let mut finger = JoinSet::new();
    for brightness in 1..=50 {
        let data = json!({ "entity_id": LIGHT, "brightness": brightness });
        finger.spawn(call(hub.home.clone(), "light.turn_on".to_owned(), data));
        if brightness == 1 {
            strip.is_asked(COMMAND, 1).await?;
        }
        // The next one comes after this one.
        tokio::task::yield_now().await;
    }
    // The effect goes behind all of them: it comes when they are sorted.
    let effect = json!({ "entity_id": LIGHT, "effect": "Candle" });
    finger.spawn(call(hub.home.clone(), "light.turn_on".to_owned(), effect));
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
    strip.answers_commands(true);
    while let Some(done) = within("the end of the finger", finger.join_next()).await? {
        // Everybody hears that it is done.
        done??;
    }
    let commands = strip.commands();
    let brightness: Vec<&Value> = commands
        .iter()
        .filter_map(|command| command.get("bri"))
        .collect();
    assert_eq!(brightness, [&json!(1), &json!(50)], "{commands:?}");
    assert_eq!(commands.len(), 3);
    assert_eq!(strip.most_at_once(), 1);
    assert_eq!(hub.attribute(LIGHT, "brightness"), json!(50));
    assert_eq!(hub.attribute(LIGHT, "effect"), json!("Candle"));
    hub.stop().await
}

/// Two people want different things at the same time, and a third one uses the
/// app.
#[tokio::test]
async fn what_two_people_want_at_once_is_all_done() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.kitchen_sink", "on").await?;
    let sink = |data| hub.call("light.turn_on", "light.kitchen_sink", data);
    let (speed, palette) = ("number.kitchen_speed", "select.kitchen_color_palette");
    let one = async {
        for brightness in 1..=20 {
            sink(json!({ "brightness": brightness })).await?;
        }
        sink(json!({ "effect": "Blink" })).await
    };
    let other = async {
        for value in 1..=20 {
            hub.call("number.set_value", speed, json!({ "value": value }))
                .await?;
        }
        let choose = json!({ "option": "Sea" });
        hub.call("select.select_option", palette, choose).await
    };
    let app = async {
        for brightness in 1..=20 {
            strip.app(|model| model.state["bri"] = json!(brightness));
            tokio::task::yield_now().await;
        }
    };
    let (one, other, ()) = tokio::join!(one, other, app);
    one?;
    other?;
    hub.until_it_has("light.kitchen_main", "brightness", json!(20))
        .await?;
    hub.until_it_has("light.kitchen_sink", "brightness", json!(20))
        .await?;
    hub.until_it_has("light.kitchen_sink", "effect", json!("Blink"))
        .await?;
    hub.until_it_is(speed, "20").await?;
    hub.until_it_is(palette, "Sea").await?;
    assert_eq!(strip.most_at_once(), 1);
    assert_eq!(strip.commands().len(), 42);
    hub.stop().await
}

/// Different kinds of wishes wait for each other, in their order.
#[tokio::test]
async fn wishes_that_leave_something_behind_are_all_done() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.answers_commands(false);
    let mut people = JoinSet::new();
    let wishes = [
        ("light.turn_on", json!({ "brightness": 11 })),
        ("light.turn_on", json!({ "effect": "Candle" })),
        ("light.turn_off", json!({})),
        ("light.turn_on", json!({ "effect": "Blink" })),
        ("light.turn_on", json!({})),
        ("light.turn_off", json!({})),
    ];
    for (service, mut data) in wishes {
        data["entity_id"] = json!(LIGHT);
        people.spawn(call(hub.home.clone(), service.to_owned(), data));
        strip.is_asked(COMMAND, 1).await?;
        for _ in 0..200 {
            tokio::task::yield_now().await;
        }
    }
    strip.answers_commands(true);
    while let Some(done) = within("all of them", people.join_next()).await? {
        done??;
    }
    // The first one was on its way; `Blink` covers `Candle`, and what is off at
    // the end need not go off and on before.
    let commands = strip.commands();
    let effects: Vec<Value> = commands
        .iter()
        .map(|command| command["seg"][0]["fx"].clone())
        .collect();
    assert_eq!(
        effects,
        [Value::Null, json!(1), Value::Null],
        "{commands:?}"
    );
    assert_eq!(commands[2], json!({ "on": false, "v": true }));
    assert_eq!(hub.state(LIGHT).as_deref(), Some("off"));
    hub.stop().await
}

/// Whoever wanted it has gone. The lamp does not go on by itself later.
#[tokio::test]
async fn a_wish_nobody_waits_for_is_not_done() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.answers_commands(false);
    let data = |value: Value| {
        let mut data = value;
        data["entity_id"] = json!(LIGHT);
        data
    };
    let service = || "wled.effect".to_owned();
    let first = tokio::spawn(call(
        hub.home.clone(),
        service(),
        data(json!({ "speed": 1 })),
    ));
    strip.is_asked(COMMAND, 1).await?;
    let second = tokio::spawn(call(
        hub.home.clone(),
        service(),
        data(json!({ "intensity": 2 })),
    ));
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
    second.abort();
    let _ = second.await;
    strip.answers_commands(true);
    within("the first one", first).await???;
    hub.call("wled.effect", LIGHT, json!({ "effect": "Blink" }))
        .await?;
    let commands = strip.commands();
    assert_eq!(commands.len(), 2, "{commands:?}");
    assert!(
        commands
            .iter()
            .all(|command| command["seg"][0].get("ix").is_none())
    );
    hub.stop().await
}

/// The file with the presets is large, and the strip can be long about it.
/// Nobody stands in the dark for that.
#[tokio::test]
async fn a_command_does_not_wait_for_what_the_home_wants_to_know() -> TestResult {
    type Change = fn(&mut Model);
    let lists: [(&str, Change); 3] = [
        ("/json/eff", |model| model.info["fxcount"] = json!(9)),
        ("/json/pal", |model| model.info["palcount"] = json!(9)),
        ("/presets.json", |model| {
            model.info["fs"]["pmt"] = json!(9);
            model.presets = json!({ "1": { "n": "Film" } });
        }),
    ];
    let strip = Strip::plug_in(television()).await?;
    let pace = Pace {
        // Nobody gives up a question while the test lasts.
        answer: Duration::from_secs(3600),
        ..quick()
    };
    let hub = Hub::at_pace(&[&strip], pace)?;
    hub.until_it_is(LIGHT, "on").await?;
    for (path, change) in lists {
        let what = format!("GET {path}");
        let asked = strip.times(&what);
        strip.says(path, Says::Nothing);
        strip.app(change);
        strip.is_asked(&what, asked + 1).await?;
        hub.call("light.turn_off", LIGHT, json!({})).await?;
        assert_eq!(hub.state(LIGHT).as_deref(), Some("off"));
        // It is asked again as soon as nobody wants anything.
        strip.is_asked(&what, asked + 2).await?;
        strip.is_well();
        hub.call("light.turn_on", LIGHT, json!({})).await?;
        strip.is_asked(&what, asked + 3).await?;
    }
    hub.until_it_has("select.television_preset", "options", json!(["Film"]))
        .await?;
    hub.stop().await
}

/// A strip without a line is asked all the time how it is. The answer to the
/// command says that as well.
#[tokio::test]
async fn a_command_does_not_wait_for_a_look_either() -> TestResult {
    let mut model = television();
    model.info["ws"] = json!(-1);
    let strip = Strip::plug_in(model).await?;
    let pace = Pace {
        answer: Duration::from_secs(3600),
        ..quick()
    };
    let hub = Hub::at_pace(&[&strip], pace)?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.says_once("/json/si", Says::Nothing);
    while strip.with(|model| !model.says_once.is_empty()) {
        let asked = strip.times("GET /json/si");
        strip.is_asked("GET /json/si", asked + 1).await?;
    }
    hub.call("light.turn_off", LIGHT, json!({})).await?;
    // And the looks go on.
    strip.with(|model| model.state["on"] = json!(true));
    hub.until_it_is(LIGHT, "on").await?;
    hub.stop().await
}

/// There is no reason to ask a second time when nothing comes of a wish, or when
/// nobody knows whether the strip is there: a command waits for that answer then.
#[tokio::test]
async fn a_look_does_not_give_way_without_need() -> TestResult {
    const LOOK: &str = "GET /json/si";
    let strip = Strip::plug_in(television()).await?;
    let pace = Pace {
        poll: Duration::from_secs(3600),
        ..quick()
    };
    let hub = Hub::at_pace(&[&strip], pace)?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.line(1).await?;
    let slowly = || strip.says_once("/json/si", Says::Late(Duration::from_millis(300)));
    slowly();
    for _ in 0..3 {
        strip.says_once("/json/state", Says::Raw(Vec::new()));
    }
    hub.refused("light.turn_off", LIGHT, json!({})).await?;
    strip.is_asked(LOOK, 2).await?;
    let (one, other) = tokio::join!(
        hub.call("light.turn_off", LIGHT, json!({})),
        hub.call(
            "number.set_value",
            "number.television_speed",
            json!({ "value": 9 })
        ),
    );
    one?;
    other?;
    assert_eq!(strip.times(LOOK), 2);
    // Only its answer says that the light is on.
    strip.with(|model| {
        model.is_verbose = false;
        model.tells = false;
    });
    slowly();
    hub.call("light.turn_on", LIGHT, json!({})).await?;
    strip.is_asked(LOOK, 3).await?;
    let nonsense = json!({ "effect": "Nonsense" });
    hub.refused("light.turn_on", LIGHT, nonsense).await?;
    hub.until_it_is(LIGHT, "on").await?;
    assert_eq!(strip.times(LOOK), 3);
    hub.stop().await
}

/// An answer that ends in the middle.
fn breaks_off() -> Says {
    Says::Raw(b"HTTP/1.1 200 X\r\nContent-Length: 900\r\n\r\n{".to_vec())
}

/// The strip closes a connection, or has no time for a moment. Nobody presses
/// the button twice for that.
#[tokio::test]
async fn a_command_that_is_lost_on_the_way_is_sent_again() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    for (count, says) in [
        Says::Raw(Vec::new()),
        breaks_off(),
        Says::Text(503, r#"{"error":3}"#.to_owned()),
        Says::Text(503, "busy".to_owned()),
        Says::Text(200, r#"{"error":3}"#.to_owned()),
    ]
    .into_iter()
    .enumerate()
    {
        strip.says_once("/json/state", says.clone());
        strip.says_once("/json/state", says);
        hub.call("light.toggle", LIGHT, json!({})).await?;
        let state = if count % 2 == 0 { "off" } else { "on" };
        assert_eq!(hub.state(LIGHT).as_deref(), Some(state));
        assert_eq!(strip.commands().len(), 3 * (count + 1));
    }
    let told = strip.commands().len();
    let night_light = "switch.television_nightlight";
    strip.says_once("/json/state", Says::Raw(Vec::new()));
    hub.call("switch.turn_on", night_light, json!({})).await?;
    assert_eq!(strip.commands().len(), told + 2);
    hub.stop().await
}

/// Whoever has pressed a button waits for all tries together, and not for each of
/// them.
#[tokio::test]
async fn a_command_has_one_time_however_often_it_is_sent() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let pace = Pace {
        answer: Duration::from_secs(1),
        ..quick()
    };
    let hub = Hub::at_pace(&[&strip], pace)?;
    hub.until_it_is(LIGHT, "on").await?;
    // The third try would be answered.
    for _ in 0..2 {
        strip.says_once("/json/state", Says::Gone(Duration::from_millis(600)));
    }
    let why = hub.refused("light.turn_off", LIGHT, json!({})).await?;
    assert!(why.contains("it does not answer"), "{why}");
    hub.stop().await
}

/// Somebody has pulled the plug by mistake and put it back at once. The strip
/// has heard nothing of the first try, so a saved look goes out again as well.
#[tokio::test]
async fn a_command_reaches_a_strip_that_has_just_started_again() -> TestResult {
    let mut strip = Strip::plug_in(kitchen()).await?;
    let pace = Pace {
        again: [Duration::from_secs(1), Duration::from_secs(3)],
        ..quick()
    };
    let hub = Hub::at_pace(&[&strip], pace)?;
    let (main, presets) = ("light.kitchen_main", "select.kitchen_preset");
    hub.until_it_is(main, "on").await?;
    for (service, id, data) in [
        ("light.turn_off", main, json!({})),
        (
            "select.select_option",
            presets,
            json!({ "option": "Dinner" }),
        ),
    ] {
        let told = strip.commands().len();
        strip.unplug().await;
        let mut data = data;
        data["entity_id"] = json!(id);
        let command = tokio::spawn(call(hub.home.clone(), service.to_owned(), data));
        // Nobody is there for the first try.
        tokio::time::sleep(Duration::from_millis(100)).await;
        strip.plug_in_again().await?;
        within("the command", command).await???;
        assert_eq!(strip.commands().len(), told + 1);
    }
    assert_eq!(hub.state(presets).as_deref(), Some("Dinner"));
    hub.stop().await
}

/// What is saved can be a command that does something else the second time: on
/// if it was off, or a little brighter. If the strip may have heard it, it is
/// not sent again.
#[tokio::test]
async fn a_saved_look_is_not_chosen_twice() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    let hub = Hub::with(&[&strip])?;
    let presets = "select.kitchen_preset";
    let dinner = json!({ "option": "Dinner" });
    hub.until_it_is(presets, "unknown").await?;
    for (told, says) in [Says::Raw(Vec::new()), breaks_off()]
        .into_iter()
        .enumerate()
    {
        strip.says_once("/json/state", says);
        let why = hub
            .refused("select.select_option", presets, dinner.clone())
            .await?;
        assert!(why.contains("it does not answer"), "{why}");
        assert_eq!(strip.commands().len(), told + 1);
    }
    // One that has no time has not done anything.
    strip.says_once("/json/state", Says::Text(503, r#"{"error":3}"#.to_owned()));
    hub.call("select.select_option", presets, dinner).await?;
    assert_eq!(strip.commands().len(), 4);
    assert_eq!(hub.state(presets).as_deref(), Some("Dinner"));
    hub.stop().await
}

/// The strip does not say how it is when it has done something, so the home wants
/// to know. Somebody else waits already.
#[tokio::test]
async fn a_command_that_waits_goes_before_a_look() -> TestResult {
    let mut model = television();
    model.is_verbose = false;
    let strip = Strip::plug_in(model).await?;
    let pace = Pace {
        poll: Duration::from_secs(3600),
        ..quick()
    };
    let hub = Hub::at_pace(&[&strip], pace)?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.line(1).await?;
    let before = strip.asked().len();
    let wishes = ["number.television_speed", "number.television_intensity"].map(|number| {
        let data = json!({ "entity_id": number, "value": 9 });
        ("number.set_value", data)
    });
    told_while_it_is_busy(&hub, &strip, wishes).await?;
    strip.is_asked("GET /json/si", 2).await?;
    assert_eq!(
        strip.asked()[before..],
        [COMMAND, COMMAND, "GET /json/si"].map(str::to_owned)
    );
    hub.stop().await
}

/// The second look need not have everything in it that the first one has, and
/// "a little brighter" twice is brighter than once.
#[tokio::test]
async fn every_saved_look_somebody_chooses_is_chosen() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    let hub = Hub::with(&[&strip])?;
    let presets = "select.kitchen_preset";
    hub.until_it_is(presets, "unknown").await?;
    let wishes = ["Dinner", "Cooking", "Dinner", "Dinner"].map(|option| {
        let data = json!({ "entity_id": presets, "option": option });
        ("select.select_option", data)
    });
    let told = told_while_it_is_busy(&hub, &strip, wishes).await?;
    let chosen: Vec<&Value> = told.iter().map(|command| &command["ps"]).collect();
    assert_eq!(chosen, [2, 1, 2, 2]);
    hub.stop().await
}

/// Somebody cannot make up their mind.
#[tokio::test]
async fn of_the_night_light_the_strip_hears_the_last_wish() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    let night_light = "switch.television_nightlight";
    hub.until_it_is(night_light, "off").await?;
    let [on, off] = ["switch.turn_on", "switch.turn_off"];
    let wishes = [on, off, on, off].map(|service| (service, json!({ "entity_id": night_light })));
    let told = told_while_it_is_busy(&hub, &strip, wishes).await?;
    let told: Vec<&Value> = told.iter().map(|command| &command["nl"]["on"]).collect();
    // The first one was on its way.
    assert_eq!(told, [true, false]);
    assert_eq!(hub.state(night_light).as_deref(), Some("off"));
    hub.stop().await
}

/// These calls in their order, each of which comes while the strip is busy with
/// the first one. Returns what the strip was told.
async fn told_while_it_is_busy<const N: usize>(
    hub: &Hub,
    strip: &Strip,
    calls: [(&str, Value); N],
) -> Result<Vec<Value>, TestError> {
    strip.answers_commands(false);
    let mut people = JoinSet::new();
    for (service, data) in calls {
        people.spawn(call(hub.home.clone(), service.to_owned(), data));
        strip.is_asked(COMMAND, 1).await?;
        for _ in 0..200 {
            tokio::task::yield_now().await;
        }
    }
    strip.answers_commands(true);
    while let Some(done) = within("all of them", people.join_next()).await? {
        done??;
    }
    Ok(strip.commands())
}

/// The strip says more than the home can read in the same time. What somebody
/// wants is not behind all of that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_strip_that_does_not_stop_talking_can_be_told_something() -> TestResult {
    const TIMES: usize = 4_000;
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.line(1).await?;
    let mut changes = Changes::of(&hub.home);
    strip.app(|model| model.babbles = TIMES);
    hub.until_it_has(LIGHT, "brightness", json!(2)).await?;
    hub.call("light.turn_off", LIGHT, json!({})).await?;
    let read = changes.so_far(LIGHT).len();
    assert!(read < TIMES / 2, "{read}");
    hub.stop().await
}

#[tokio::test]
async fn a_strip_that_loses_power_during_a_command_says_so() -> TestResult {
    let mut strip = Strip::plug_in(television()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is(LIGHT, "on").await?;
    strip.answers_commands(false);
    let mut people = JoinSet::new();
    for speed in ["speed", "intensity"] {
        let data = json!({ "entity_id": LIGHT, speed: 3 });
        people.spawn(call(hub.home.clone(), "wled.effect".to_owned(), data));
    }
    strip.is_asked(COMMAND, 1).await?;
    tokio::time::sleep(Duration::from_millis(20)).await;
    strip.unplug().await;
    while let Some(done) = within("both", people.join_next()).await? {
        let why = done?.err().ok_or("it has worked")?.to_string();
        assert!(why.contains("it does not answer"), "{why}");
    }
    hub.until_it_is(LIGHT, "unavailable").await?;
    hub.stop().await
}

/// Nobody waits for each of them in turn when the strip is silent.
#[tokio::test]
async fn a_silent_strip_is_not_told_what_waits() -> TestResult {
    let strip = Strip::plug_in(television()).await?;
    let hub = Hub::at_pace(&[&strip], impatient())?;
    hub.until_it_is(LIGHT, "on").await?;
    for path in ["/json/state", "/json/si"] {
        strip.says(path, Says::Nothing);
    }
    let speed = hub.refused("wled.effect", LIGHT, json!({ "speed": 1 }));
    let effect = hub.refused("wled.effect", LIGHT, json!({ "effect": "Blink" }));
    let (speed, effect) = tokio::join!(speed, effect);
    assert!(speed?.contains("it does not answer"));
    assert!(effect?.contains("it does not answer"));
    assert_eq!(strip.commands().len(), 1);
    hub.until_it_is(LIGHT, "unavailable").await?;
    hub.stop().await
}

/// The same wish for two parts is two wishes.
#[tokio::test]
async fn a_wish_for_one_part_does_not_cover_that_for_another() -> TestResult {
    let strip = Strip::plug_in(kitchen()).await?;
    let hub = Hub::with(&[&strip])?;
    hub.until_it_is("light.kitchen_sink", "on").await?;
    strip.answers_commands(false);
    let mut people = JoinSet::new();
    for id in ["light.kitchen_main", "light.kitchen", "light.kitchen_sink"] {
        let data = json!({ "entity_id": id, "brightness": 7 });
        people.spawn(call(hub.home.clone(), "light.turn_on".to_owned(), data));
        strip.is_asked(COMMAND, 1).await?;
    }
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
    strip.answers_commands(true);
    while let Some(done) = within("all of them", people.join_next()).await? {
        done??;
    }
    for id in ["light.kitchen_main", "light.kitchen", "light.kitchen_sink"] {
        assert_eq!(hub.attribute(id, "brightness"), json!(7), "{id}");
    }
    hub.stop().await
}
