// SPDX-License-Identifier: Apache-2.0
//! What somebody wants of a motor behind the box, and what comes of it.

use crate::devices::{AWNING, awning, garage_door, shutter};
use crate::support::{House, TestError, TestResult, call, quick, within};
use crate::tahoma::Obeys;
use cave_home_cover::somfy::Pace;
use serde_json::{Value, json};
use std::time::Duration;

const ID: &str = "cover.terrace_awning";
const PROBLEM: &str = "binary_sensor.terrace_awning_problem";

#[tokio::test]
async fn an_awning_goes_where_somebody_wants_it() -> TestResult {
    let house = House::with(vec![awning()]).await?;
    house.call("cover.close_cover", ID, Value::Null).await?;
    house.until_state(ID, "closed").await?;
    house.call("cover.open_cover", ID, Value::Null).await?;
    house.until_state(ID, "open").await?;
    house
        .call("cover.set_cover_position", ID, json!({ "position": 30 }))
        .await?;
    house.call("cover.stop_cover", ID, Value::Null).await?;
    let button = "button.terrace_awning_my_position";
    house.call("button.press", button, Value::Null).await?;
    let orders = house.tahoma.orders();
    let orders: Vec<_> = orders
        .iter()
        .map(|(url, command, parameters)| (url.as_str(), command.as_str(), parameters.clone()))
        .collect();
    let nothing = json!([]);
    assert_eq!(
        orders,
        [
            (AWNING, "undeploy", nothing.clone()),
            (AWNING, "deploy", nothing.clone()),
            (AWNING, "setDeployment", json!([30])),
            (AWNING, "stop", nothing.clone()),
            (AWNING, "my", nothing),
        ]
    );
    house
        .until("the button says when", || {
            house.state(button).starts_with("20")
        })
        .await?;
    house.stop().await
}

#[tokio::test]
async fn a_motor_that_runs_is_opening_or_closing() -> TestResult {
    let house = House::with(vec![awning(), shutter("io://1234-1234-1234/5", "Hall")]).await?;
    house.tahoma.behave(|manners| manners.obeys = Obeys::Starts);
    house.call("cover.close_cover", ID, Value::Null).await?;
    house.until_state(ID, "closing").await?;
    house.tahoma.arrives();
    house.until_state(ID, "closed").await?;
    let position = json!({ "position": 60 });
    house
        .call("cover.set_cover_position", "cover.hall", position)
        .await?;
    house.until_state("cover.hall", "opening").await?;
    house.tahoma.arrives();
    house.until_state("cover.hall", "closed").await?;
    assert_eq!(house.attribute("cover.hall", "current_position"), json!(60));
    house.stop().await
}

/// Somebody has pressed the switch at the wall.
#[tokio::test]
async fn a_motor_says_itself_that_it_moves() -> TestResult {
    let url = "io://1234-1234-1234/5";
    let house = House::with(vec![shutter(url, "Hall")]).await?;
    house.tahoma.says(url, "core:TargetClosureState", 20);
    house.tahoma.says(url, "core:MovingState", true);
    house.until_state("cover.hall", "opening").await?;
    house.tahoma.says(url, "core:ClosureState", 0);
    house.until_state("cover.hall", "closing").await?;
    house.tahoma.says(url, "core:MovingState", false);
    house.until_state("cover.hall", "closed").await?;
    house.stop().await
}

/// It is told to whoever has asked, and it is in the home for the others.
#[tokio::test]
async fn a_locked_motor_is_an_error_for_whoever_asks() -> TestResult {
    let house = House::with(vec![awning()]).await?;
    for (why, expected) in [
        (
            "PRIORITY_LOCK__WIND",
            "its protection against wind holds it",
        ),
        ("NONEXEC_BLOCKED_BY_HAZARD", "something is in its way"),
    ] {
        house
            .tahoma
            .behave(|manners| manners.obeys = Obeys::Refuses(why));
        let said = house.refused("cover.open_cover", ID).await?;
        assert!(
            said.contains(&format!("{ID}: it did not move: {expected}")),
            "{said}"
        );
        house
            .until("everybody knows why", || {
                house.attribute(PROBLEM, "reason") == json!(expected)
            })
            .await?;
        assert_eq!(house.state(PROBLEM), "on");
    }
    // The next time all is well.
    house.tahoma.behave(|manners| manners.obeys = Obeys::AtOnce);
    house.call("cover.open_cover", ID, Value::Null).await?;
    house.until_state(PROBLEM, "off").await?;
    house.stop().await
}

/// A door that has stopped on its way says that nobody knows where it is, and
/// where it was to go. Nobody reads that it is there.
#[tokio::test]
async fn a_door_is_not_where_it_was_only_to_go() -> TestResult {
    let mut door = garage_door();
    door["states"] = json!([
        { "name": "core:ClosureState", "type": 1, "value": 124 },
        { "name": "core:TargetClosureState", "type": 1, "value": 100 },
        { "name": "core:OpenClosedUnknownState", "type": 3, "value": "unknown" },
    ]);
    let house = House::with(vec![door]).await?;
    let id = "cover.garage";
    assert_eq!(house.state(id), "unknown");
    assert_eq!(house.attribute(id, "current_position"), Value::Null);
    let blocked = Obeys::Refuses("WHILEEXEC_BLOCKED_BY_HAZARD");
    house.tahoma.behave(|manners| manners.obeys = blocked);
    let said = house.refused("cover.close_cover", id).await?;
    assert!(said.contains("something is in its way"), "{said}");
    house.until_heard().await?;
    assert_eq!(house.state("binary_sensor.garage_problem"), "on");
    house.stop().await
}

/// The box has begun to bring the awning in by itself when a rule wants the
/// same. When it is in, there is no problem any more.
#[tokio::test]
async fn a_problem_goes_when_the_device_is_where_it_was_to_go() -> TestResult {
    let house = House::with(vec![awning()]).await?;
    let locked = Obeys::Refuses("PRIORITY_LOCK__WIND");
    house.tahoma.behave(|manners| manners.obeys = locked);
    house.refused("cover.close_cover", ID).await?;
    house.until_state(PROBLEM, "on").await?;
    house.tahoma.says(AWNING, "core:DeploymentState", 20);
    house.until_heard().await?;
    assert_eq!(house.state(PROBLEM), "on");
    house.tahoma.says(AWNING, "core:DeploymentState", 0);
    house.tahoma.says(AWNING, "core:OpenClosedState", "closed");
    house.until_state(PROBLEM, "off").await?;
    // And whoever wants it now has it already.
    house.call("cover.close_cover", ID, Value::Null).await?;
    house.until_heard().await?;
    assert_eq!(house.state(PROBLEM), "off");
    house.stop().await
}

/// The box takes its time with one motor, and another one is to stop.
#[tokio::test]
async fn a_stop_does_not_wait_for_other_motors() -> TestResult {
    let mut devices = vec![awning()];
    let windows = (0..9).map(|number| {
        shutter(
            &format!("io://1234-1234-1234/w{number}"),
            &format!("Window {number}"),
        )
    });
    devices.extend(windows);
    let house = House::with(devices).await?;
    let slow = Some(("w", Duration::from_secs(3600)));
    house.tahoma.behave(|manners| manners.slow_motors = slow);
    let home = house.home.clone();
    let others = tokio::spawn(async move {
        let ids: Vec<String> = (0..9).map(|one| format!("cover.window_{one}")).collect();
        let data = json!({ "entity_id": ids });
        let services = home.services();
        services
            .call("cover", "open_cover", Some(data), None, false)
            .await
    });
    house
        .until("the box is at it", || house.tahoma.slowed() > 0)
        .await?;
    house.call("cover.stop_cover", ID, Value::Null).await?;
    assert_eq!(house.tahoma.commands(), ["stop"]);
    others.abort();
    house.stop().await
}

/// Nobody waits for the end of the way, and the problem is there all the same.
#[tokio::test]
async fn an_order_that_fails_half_way_is_a_problem() -> TestResult {
    let house = House::with(vec![awning()]).await?;
    house.tahoma.behave(|manners| manners.obeys = Obeys::Starts);
    house.call("cover.close_cover", ID, Value::Null).await?;
    house.until_state(ID, "closing").await?;
    assert_eq!(house.state(PROBLEM), "off");
    house.tahoma.says(AWNING, "core:DeploymentState", 25);
    house.tahoma.fails("WHILEEXEC_BLOCKED_BY_HAZARD");
    house.until_state(PROBLEM, "on").await?;
    assert_eq!(house.state(ID), "open");
    assert_eq!(house.attribute(ID, "current_position"), json!(25));
    assert_eq!(
        house.attribute(PROBLEM, "reason"),
        json!("something is in its way")
    );
    house.stop().await
}

/// Two people at once: the box ends what the first one wanted, and that is no
/// problem.
#[tokio::test]
async fn whoever_comes_last_is_obeyed() -> TestResult {
    let house = House::with(vec![awning()]).await?;
    house.tahoma.behave(|manners| manners.obeys = Obeys::Starts);
    for _ in 0..8 {
        house.call("cover.open_cover", ID, Value::Null).await?;
    }
    house.until_state(ID, "opening").await?;
    house.call("cover.close_cover", ID, Value::Null).await?;
    house.until_state(ID, "closing").await?;
    for number in 1..=8 {
        house.tahoma.happens(&overtaken(number));
    }
    house.until_heard().await?;
    assert_eq!(house.state(ID), "closing");
    assert_eq!(house.state(PROBLEM), "off");
    house.tahoma.arrives();
    house.until_state(ID, "closed").await?;
    house.stop().await
}

/// The box has ended the order `number` for something else.
fn overtaken(number: u32) -> Value {
    json!({
        "name": "ExecutionStateChangedEvent", "execId": format!("exec-{number}"),
        "newState": "FAILED", "failureTypeCode": 106, "failureType": "CMDCANCELLED",
    })
}

/// Somebody presses the switch at the wall while the awning closes.
#[tokio::test]
async fn an_order_that_somebody_overtakes_at_the_wall_is_no_problem() -> TestResult {
    let house = House::with(vec![awning()]).await?;
    house.tahoma.behave(|manners| manners.obeys = Obeys::Starts);
    house.call("cover.close_cover", ID, Value::Null).await?;
    house.until_state(ID, "closing").await?;
    house.tahoma.happens(&overtaken(1));
    house.until_state(ID, "open").await?;
    assert_eq!(house.state(PROBLEM), "off");
    house.stop().await
}

/// The box is busy, and meanwhile the motor has lost its power.
#[tokio::test]
async fn a_motor_that_goes_away_meanwhile_gets_no_order() -> TestResult {
    let house = House::set_up(vec![awning()], |config| {
        config.pace.busy_pause = Duration::from_millis(500);
    })
    .await?;
    house.tahoma.behave(|manners| manners.busy_orders = 1);
    let asks = house.refused("cover.open_cover", ID);
    let goes = async {
        house
            .until("the box was busy", || house.tahoma.asked("exec/apply") == 1)
            .await?;
        let gone = json!({ "name": "DeviceUnavailableEvent", "deviceURL": AWNING });
        house.tahoma.happens(&gone);
        house.until_state(ID, "unavailable").await
    };
    let (said, gone) = tokio::join!(asks, goes);
    gone?;
    let said = said?;
    assert!(said.contains("does not answer your Somfy box"), "{said}");
    assert_eq!(house.tahoma.orders(), []);
    house.stop().await
}

#[tokio::test]
async fn many_at_once_all_get_their_turn() -> TestResult {
    let devices = (0..12).map(|number| {
        shutter(
            &format!("io://1234-1234-1234/{number}"),
            &format!("Window {number}"),
        )
    });
    let house = House::with(devices.collect()).await?;
    house.call("cover.open_cover", "all", Value::Null).await?;
    for number in 0..12 {
        let id = format!("cover.window_{number}");
        house.until_state(&id, "open").await?;
    }
    assert_eq!(house.tahoma.orders().len(), 12);
    house.stop().await
}

#[tokio::test]
async fn a_busy_box_is_asked_again_and_not_for_ever() -> TestResult {
    let house = House::with(vec![awning()]).await?;
    house.tahoma.behave(|manners| manners.busy_orders = 3);
    house.call("cover.close_cover", ID, Value::Null).await?;
    assert_eq!(house.tahoma.commands(), ["undeploy"]);
    assert_eq!(house.tahoma.asked("exec/apply"), 4);
    house.tahoma.behave(|manners| manners.busy_orders = 1000);
    let said = house.refused("cover.open_cover", ID).await?;
    assert!(said.contains("has too much to do"), "{said}");
    assert_eq!(house.tahoma.asked("exec/apply"), 9);
    house.stop().await
}

/// Somebody opens, the box has no time for it, and somebody else says stop.
/// When the box has time again, the awning does not start.
#[tokio::test]
async fn an_old_order_does_not_come_after_a_new_one() -> TestResult {
    let house = House::set_up(vec![awning()], |config| {
        config.pace = Pace {
            busy_pause: Duration::from_millis(500),
            ..quick()
        };
    })
    .await?;
    house.tahoma.behave(|manners| manners.busy_orders = 1);
    // Whoever was first has lost nothing: somebody has only wanted something
    // else since. The rest of a rule goes on.
    let first = house.call("cover.open_cover", ID, Value::Null);
    let second = async {
        house
            .until("the first one is too early", || {
                house.tahoma.asked("exec/apply") == 1
            })
            .await?;
        house.call("cover.stop_cover", ID, Value::Null).await
    };
    let (first, second) = tokio::join!(first, second);
    second?;
    first?;
    assert_eq!(house.tahoma.commands(), ["stop"]);
    house.stop().await
}

/// A blind with slats, which can do both at once if `commands` has that.
fn venetian(more: &[&str]) -> Value {
    let commands = ["open", "close", "stop", "setClosure", "setOrientation"];
    crate::devices::device(
        "io://1234-1234-1234/9",
        "Study",
        ["ExteriorVenetianBlind", "DynamicExteriorVenetianBlind"],
        &[&commands, more].concat(),
        &[
            ("core:ClosureState", json!(0)),
            ("core:SlateOrientationState", json!(0)),
        ],
    )
}

/// A scene gives a blind its position and then its slats. The motor would stop
/// for the second order, so it gets both in one.
#[tokio::test]
async fn slats_after_a_position_do_not_stop_the_blind() -> TestResult {
    let id = "cover.study";
    let house = House::with(vec![venetian(&["setClosureAndOrientation"])]).await?;
    house.tahoma.behave(|manners| manners.obeys = Obeys::Starts);
    let (whole, slats) = (json!({ "position": 20 }), json!({ "tilt_position": 70 }));
    house.call("cover.set_cover_position", id, whole).await?;
    house
        .call("cover.set_cover_tilt_position", id, slats)
        .await?;
    house.until_state(id, "closing").await?;
    let orders = house.tahoma.orders();
    let orders: Vec<_> = orders.iter().map(|one| (&*one.1, one.2.clone())).collect();
    assert_eq!(
        orders,
        [
            ("setClosure", json!([80])),
            ("setClosureAndOrientation", json!([80, 30]))
        ]
    );
    house.stop().await
}

/// One that cannot do both at once turns its slats when it has arrived.
#[tokio::test]
async fn slats_wait_until_the_blind_has_arrived() -> TestResult {
    let id = "cover.study";
    let house = House::with(vec![venetian(&[])]).await?;
    house.tahoma.behave(|manners| manners.obeys = Obeys::Starts);
    house.call("cover.close_cover", id, Value::Null).await?;
    let slats = json!({ "tilt_position": 70 });
    let turn = house.call("cover.set_cover_tilt_position", id, slats);
    let arrive = async {
        house.until_state(id, "closing").await?;
        house.until_heard().await?;
        assert_eq!(house.tahoma.commands(), ["close"]);
        house.tahoma.arrives();
        Ok::<_, TestError>(())
    };
    let (turned, arrived) = tokio::join!(turn, arrive);
    arrived?;
    turned?;
    assert_eq!(house.tahoma.commands(), ["close", "setOrientation"]);
    house.stop().await
}

/// A stop is for the slats that wait as well, and does not wait for anything.
#[tokio::test]
async fn slats_that_wait_do_not_turn_after_a_stop() -> TestResult {
    let id = "cover.study";
    let house = House::with(vec![venetian(&[])]).await?;
    house.tahoma.behave(|manners| manners.obeys = Obeys::Starts);
    house.call("cover.close_cover", id, Value::Null).await?;
    let slats = json!({ "tilt_position": 70 });
    let turn = house.call("cover.set_cover_tilt_position", id, slats);
    let stop = async {
        house.until_heard().await?;
        house.call("cover.stop_cover", id, Value::Null).await
    };
    let (turned, stopped) = tokio::join!(turn, stop);
    stopped?;
    turned?;
    assert_eq!(house.tahoma.commands(), ["close", "stop"]);
    house.stop().await
}

/// A rule that has turned the slats goes on after a moment, and the slats turn
/// when the blind has arrived all the same.
#[tokio::test]
async fn nobody_waits_for_slats_until_the_blind_has_arrived() -> TestResult {
    let id = "cover.study";
    let house = House::set_up(vec![venetian(&[])], |config| {
        config.pace.first_word = Duration::from_millis(100);
    })
    .await?;
    house.tahoma.behave(|manners| manners.obeys = Obeys::Starts);
    house.call("cover.close_cover", id, Value::Null).await?;
    let slats = json!({ "tilt_position": 70 });
    house
        .call("cover.set_cover_tilt_position", id, slats)
        .await?;
    assert_eq!(house.tahoma.commands(), ["close"]);
    house.tahoma.arrives();
    house
        .until("the slats turn", || {
            house.tahoma.commands() == ["close", "setOrientation"]
        })
        .await?;
    house.stop().await
}

/// Whoever still waits hears that the slats could not turn.
#[tokio::test]
async fn slats_that_cannot_turn_after_the_blind_are_an_error() -> TestResult {
    let id = "cover.study";
    let house = House::with(vec![venetian(&[])]).await?;
    house.tahoma.behave(|manners| manners.obeys = Obeys::Starts);
    house.call("cover.close_cover", id, Value::Null).await?;
    let home = house.home.clone();
    let turn = tokio::spawn(async move {
        let to = json!({ "tilt_position": 70 });
        call(&home, "cover.set_cover_tilt_position", id, to).await
    });
    house.until_heard().await?;
    house
        .tahoma
        .behave(|manners| manners.obeys = Obeys::Refuses("X"));
    house.tahoma.arrives();
    let turned = within(turn).await??;
    let said = turned.err().ok_or("it was taken")?.to_string();
    assert!(said.contains("did not move"), "{said}");
    house.stop().await
}

/// Whoever wanted something else of the slats before does not wait for the blind.
#[tokio::test]
async fn slats_that_somebody_wants_otherwise_wait_no_longer() -> TestResult {
    let id = "cover.study";
    let house = House::with(vec![venetian(&[])]).await?;
    house.tahoma.behave(|manners| manners.obeys = Obeys::Starts);
    house.call("cover.close_cover", id, Value::Null).await?;
    let turn = |percent: u8| {
        let (home, to) = (house.home.clone(), json!({ "tilt_position": percent }));
        let service = "cover.set_cover_tilt_position";
        tokio::spawn(async move { call(&home, service, id, to).await })
    };
    let first = turn(70);
    house.until_heard().await?;
    let second = turn(20);
    within(first).await???;
    // The blind has not arrived yet.
    assert_eq!(house.tahoma.commands(), ["close"]);
    house.tahoma.arrives();
    within(second).await???;
    let turned = house.tahoma.orders().pop().map(|one| one.2);
    assert_eq!(turned, Some(json!([80])));
    house.stop().await
}

/// The motor may run already, so nobody gives the order again.
#[tokio::test]
async fn an_order_without_an_answer_is_not_given_twice() -> TestResult {
    let house = House::with(vec![garage_door()]).await?;
    house.tahoma.behave(|manners| {
        manners.says = Some(("exec/apply", 200, "{\"execId\": ".to_owned()));
    });
    let said = house.refused("cover.open_cover", "cover.garage").await?;
    assert!(said.contains("cannot be read"), "{said}");
    house.until_heard().await?;
    assert_eq!(house.tahoma.asked("exec/apply"), 1);
    house.stop().await
}

/// The box says nothing about an order that it has taken. Nobody waits longer
/// than they have to.
#[tokio::test]
async fn an_order_nobody_hears_of_is_given() -> TestResult {
    let house = House::set_up(vec![awning()], |config| {
        config.pace.first_word = Duration::from_millis(50);
        config.pace.longest_run = Duration::from_millis(300);
    })
    .await?;
    house
        .tahoma
        .behave(|manners| manners.obeys = Obeys::Nothing);
    house.call("cover.close_cover", ID, Value::Null).await?;
    house.until_state(ID, "closing").await?;
    // And it does not close for ever.
    house.until_state(ID, "open").await?;
    assert_eq!(house.attribute(ID, "current_position"), json!(40));
    house.stop().await
}

#[tokio::test]
async fn what_a_device_cannot_do_is_refused() -> TestResult {
    let gate = crate::devices::device(
        "io://1234-1234-1234/6",
        "Gate",
        ["Gate", "SlidingDiscreteGateWithPedestrianPosition"],
        &["open", "close"],
        &[("core:OpenClosedState", json!("closed"))],
    );
    let house = House::with(vec![gate]).await?;
    assert_eq!(house.attribute("cover.gate", "device_class"), json!("gate"));
    let said = house.refused("cover.stop_cover", "cover.gate").await?;
    assert!(said.contains("cannot do that"), "{said}");
    house.tahoma.behave(|manners| {
        let words = r#"{"errorCode":"UNSUPPORTED_OPERATION","error":"No such command : open"}"#;
        manners.says = Some(("exec/apply", 400, words.to_owned()));
    });
    let said = house.refused("cover.open_cover", "cover.gate").await?;
    assert!(said.contains("No such command"), "{said}");
    assert_eq!(house.tahoma.orders(), []);
    house.stop().await
}

/// No motor runs because the home starts, stops, or finds its box again.
#[tokio::test]
async fn nothing_moves_by_itself() -> TestResult {
    let mut house = House::with(vec![garage_door(), awning()]).await?;
    house.tahoma.goes_away().await;
    house.until_state("cover.garage", "unavailable").await?;
    let said = within(house.call("cover.open_cover", "cover.garage", Value::Null)).await?;
    // It is not available, so the home asks nobody.
    said?;
    house.tahoma.comes_back().await?;
    house.until_state("cover.garage", "closed").await?;
    house.until_heard().await?;
    assert_eq!(house.tahoma.orders(), []);
    house.stop().await
}
