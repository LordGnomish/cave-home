// SPDX-License-Identifier: Apache-2.0
//! What the home asks of a garden.

use crate::controller::{Controller, Mood};
use crate::support::{Hub, TestResult, impatient, told, until_asked};
use serde_json::json;
use std::sync::atomic::Ordering;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_valve_opens_for_its_time_and_closes() -> TestResult {
    let garden = Controller::new().await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "closed").await?;
    hub.call(
        "number.set_value",
        "number.lawn_duration",
        json!({ "value": 4 }),
    )
    .await?;
    assert_eq!(hub.state("number.lawn_duration").as_deref(), Some("4"));
    hub.call("valve.open_valve", "valve.lawn", json!({}))
        .await?;
    // The controller itself ends it: the time goes with the command.
    assert_eq!(garden.asked("/cm"), ["/cm?sid=0&en=1&t=240"]);
    hub.until_it_is("valve.lawn", "open").await?;
    assert_eq!(hub.attribute("valve.lawn", "minutes_left"), 4);
    assert_eq!(
        hub.state("sensor.garden_running_program").as_deref(),
        Some("manual")
    );

    // Whoever opens what is open has what they want, and it is not longer.
    hub.call("valve.open_valve", "valve.lawn", json!({}))
        .await?;
    hub.call("valve.close_valve", "valve.lawn", json!({}))
        .await?;
    assert_eq!(garden.asked("/cm?sid=0&en=0"), ["/cm?sid=0&en=0"]);
    hub.until_it_is("valve.lawn", "closed").await?;
    hub.stop().await
}

/// The state is what the controller says and not what it was told.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_state_changes_when_the_controller_says_so() -> TestResult {
    let garden = Controller::new().await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "closed").await?;
    hub.call("valve.open_valve", "valve.lawn", json!({}))
        .await?;
    // Another one has closed it before the home looked.
    garden.change(|garden| garden.rests(0));
    garden.change(|garden| garden.queued(0, 99, 600, 1_797_000_300));
    hub.until_it_has("valve.lawn", "waiting", json!(true))
        .await?;
    assert_eq!(hub.state("valve.lawn").as_deref(), Some("closed"));
    hub.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_station_runs_for_some_minutes_from_now_on() -> TestResult {
    let garden = Controller::with(|garden| garden.runs(1, 1, 3000)).await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.beds", "open").await?;
    let run = "opensprinkler.run_station";
    hub.call(run, "valve.lawn", json!({ "minutes": 3 })).await?;
    // One that runs already runs for this time now, and not for the old one.
    hub.call(run, "valve.beds", json!({ "minutes": 2.5 }))
        .await?;
    assert_eq!(
        garden.asked("/cm"),
        [
            "/cm?sid=0&en=1&t=180",
            "/cm?sid=1&en=0",
            "/cm?sid=1&en=1&t=150&qo=1"
        ]
    );
    hub.until_it_has("valve.beds", "minutes_left", json!(3))
        .await?;

    for (minutes, id) in [(json!(0), "valve.lawn"), (json!(1081), "valve.lawn")] {
        let why = hub.refused(run, id, json!({ "minutes": minutes })).await?;
        assert!(why.contains("1 to 1080"), "{why}");
    }
    let why = hub
        .refused(run, "valve.pump", json!({ "minutes": 1 }))
        .await?;
    assert!(why.contains("valve.pump"), "{why}");
    assert_eq!(garden.asked("/cm").len(), 3);
    hub.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn everything_stops() -> TestResult {
    let garden = Controller::with(|garden| {
        garden.runs(0, 1, 600);
        garden.queued(1, 1, 300, 1_797_000_600);
    })
    .await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "open").await?;
    hub.call(
        "opensprinkler.stop_all",
        "switch.garden_watering",
        json!({}),
    )
    .await?;
    hub.until_it_is("sensor.garden_running_program", "idle")
        .await?;
    assert_eq!(garden.asked("/cv"), ["/cv?rsn=1"]);
    hub.call("button.press", "button.garden_stop_everything", json!({}))
        .await?;
    assert_eq!(garden.asked("/cv?rsn=1").len(), 2);
    // A programme is no garden.
    let why = hub
        .refused(
            "opensprinkler.stop_all",
            "switch.program_morning",
            json!({}),
        )
        .await?;
    assert!(why.contains("cannot do that"), "{why}");
    hub.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rain_delay_is_set_and_ended() -> TestResult {
    let garden = Controller::new().await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("number.garden_rain_delay", "0").await?;
    let delay = "opensprinkler.set_rain_delay";
    hub.call(delay, "switch.garden_watering", json!({ "hours": 24 }))
        .await?;
    hub.until_it_is("number.garden_rain_delay", "24").await?;
    let until = hub.attribute("number.garden_rain_delay", "until");
    assert!(until.is_string(), "{until}");
    // An hour that has begun counts.
    garden.change(|garden| garden.later(5400));
    hub.until_it_is("number.garden_rain_delay", "23").await?;
    hub.call(
        "number.set_value",
        "number.garden_rain_delay",
        json!({ "value": 0 }),
    )
    .await?;
    hub.until_it_is("number.garden_rain_delay", "0").await?;
    assert_eq!(garden.asked("/cv"), ["/cv?rd=24", "/cv?rd=0"]);
    hub.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_garden_pauses_and_goes_on() -> TestResult {
    let garden = Controller::new().await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("binary_sensor.garden_paused", "off")
        .await?;
    let whole = "switch.garden_watering";
    hub.call("opensprinkler.pause", whole, json!({ "minutes": 5 }))
        .await?;
    hub.until_it_is("binary_sensor.garden_paused", "on").await?;
    hub.call("opensprinkler.pause", whole, json!({ "minutes": 0 }))
        .await?;
    hub.until_it_is("binary_sensor.garden_paused", "off")
        .await?;
    assert_eq!(garden.asked("/pq"), ["/pq?repl=300", "/pq?repl=0"]);

    hub.call("switch.turn_off", whole, json!({})).await?;
    hub.until_it_is(whole, "off").await?;
    hub.call("switch.turn_on", whole, json!({})).await?;
    hub.until_it_is(whole, "on").await?;
    assert_eq!(garden.asked("/cv"), ["/cv?en=0", "/cv?en=1"]);
    hub.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_program_starts_as_it_is_set_up() -> TestResult {
    let garden = Controller::new().await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("switch.program_morning", "on").await?;
    // The first one goes by the weather and the second one does not.
    for program in ["morning", "hedge_only"] {
        let button = format!("button.start_program_{program}");
        hub.call("button.press", &button, json!({})).await?;
    }
    assert_eq!(garden.asked("/mp"), ["/mp?pid=0&uwt=1", "/mp?pid=1&uwt=0"]);
    hub.call("switch.turn_off", "switch.program_morning", json!({}))
        .await?;
    hub.until_it_is("switch.program_morning", "off").await?;
    hub.stop().await
}

/// Somebody has moved the programmes in the app a moment ago.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_program_is_looked_up_before_it_starts() -> TestResult {
    let garden = Controller::new().await?;
    let mut pace = crate::support::quick();
    pace.settings = std::time::Duration::from_secs(600);
    let hub = Hub::set_up(vec![told(&garden)?], pace)?;
    hub.until_it_is("switch.program_morning", "on").await?;
    garden.change(|garden| garden.programs.swap(0, 1));
    hub.call("button.press", "button.start_program_morning", json!({}))
        .await?;
    assert_eq!(garden.asked("/mp"), ["/mp?pid=1&uwt=1"]);
    garden.change(|garden| {
        garden.programs.pop();
    });
    let why = hub
        .refused("button.press", "button.start_program_morning", json!({}))
        .await?;
    assert!(why.contains("does not have this program any more"), "{why}");
    assert_eq!(garden.asked("/mp").len(), 1);
    hub.stop().await
}

/// The answer to a command gets lost. Closing is said once more; opening is not,
/// because the water may be running already, and then it would run twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closing_is_said_again_and_opening_is_not() -> TestResult {
    let garden = Controller::with(|garden| garden.runs(1, 99, 600)).await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.beds", "open").await?;
    garden.change(|garden| garden.mood = Mood::Forgetful);
    let why = hub
        .refused("valve.open_valve", "valve.lawn", json!({}))
        .await?;
    assert!(why.contains("does not answer"), "{why}");
    // Nobody knows whether it has heard that.
    let why = hub
        .refused("valve.close_valve", "valve.beds", json!({}))
        .await?;
    assert!(why.contains("does not answer"), "{why}");
    assert_eq!(
        garden.asked("/cm"),
        ["/cm?sid=0&en=1&t=600", "/cm?sid=1&en=0", "/cm?sid=1&en=0"]
    );
    // What has become of it is seen.
    hub.until_it_is("valve.lawn", "open").await?;
    hub.until_it_is("valve.beds", "closed").await?;
    hub.stop().await
}

/// Many people press many buttons. The controller hears one after the other, and
/// what waited to open does not open after somebody has stopped everything.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_comes_before_what_waits_to_open() -> TestResult {
    let garden = Controller::new().await?;
    let mut pace = impatient();
    pace.answer = std::time::Duration::from_secs(2);
    pace.look = std::time::Duration::from_secs(600);
    pace.settings = std::time::Duration::from_secs(600);
    let hub = Hub::set_up(vec![told(&garden)?], pace)?;
    hub.until_it_is("valve.lawn", "closed").await?;
    // The first command keeps it busy.
    garden.change(|garden| garden.mood = Mood::Mute);
    let first = hub.call("valve.close_valve", "valve.hedge", json!({}));
    let others = async {
        until_asked(&garden, "/cm?sid=2").await?;
        garden.change(|garden| garden.mood = Mood::Good);
        let open = async {
            hub.refused("valve.open_valve", "valve.lawn", json!({}))
                .await
        };
        let stop = async {
            // It comes after the other one.
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            hub.call(
                "opensprinkler.stop_all",
                "switch.garden_watering",
                json!({}),
            )
            .await
        };
        let (open, stop) = tokio::join!(open, stop);
        stop?;
        open
    };
    let (_, why) = tokio::join!(first, others);
    let why = why?;
    assert!(why.contains("everything was stopped"), "{why}");
    assert_eq!(garden.asked("/cm?sid=0"), [""; 0]);
    assert_eq!(garden.asked("/cv?rsn"), ["/cv?rsn=1"]);
    assert_eq!(garden.at_once.load(Ordering::SeqCst), 1);
    hub.stop().await
}

/// Firmware 2.2.1(6) and later refuses to stop what neither runs nor waits. For
/// a rule, a valve that is closed already is what it wants, and it goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closing_a_closed_valve_is_no_error() -> TestResult {
    for refuses_with in [17, 48] {
        let garden = Controller::with(|garden| garden.refuses_with = refuses_with).await?;
        let hub = Hub::with(&garden)?;
        hub.until_it_is("valve.lawn", "closed").await?;
        hub.call("valve.close_valve", "valve.lawn", json!({}))
            .await?;
        assert_eq!(garden.asked("/cm"), ["/cm?sid=0&en=0"]);
        hub.stop().await?;
    }
    Ok(())
}

/// Water that runs although the queue does not know of it cannot be stopped like
/// this, and nobody is told that it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_valve_that_stays_open_is_not_closed() -> TestResult {
    let garden = Controller::with(|garden| {
        garden.runs(0, 99, 600);
        garden.settings["ps"][0] = json!([0, 0, 0, 0]);
    })
    .await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "open").await?;
    let why = hub
        .refused("valve.close_valve", "valve.lawn", json!({}))
        .await?;
    assert!(why.contains("did not take the command"), "{why}");
    hub.stop().await
}

/// It is closed, is in the queue for a moment longer, and opens then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_station_runs_again_also_when_the_queue_is_slow() -> TestResult {
    let garden = Controller::with(|garden| {
        garden.runs(1, 1, 3000);
        garden.is_slow = true;
    })
    .await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.beds", "open").await?;
    let minutes = json!({ "minutes": 2 });
    hub.call("opensprinkler.run_station", "valve.beds", minutes)
        .await?;
    assert_eq!(garden.asked("/cm?sid=1&en=1").len(), 2);
    hub.until_it_has("valve.beds", "minutes_left", json!(2))
        .await?;
    hub.stop().await
}

/// It has ended by itself since the last look.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_station_runs_also_when_it_has_just_ended() -> TestResult {
    let garden = Controller::with(|garden| garden.runs(1, 1, 3000)).await?;
    let mut pace = crate::support::quick();
    pace.look = std::time::Duration::from_secs(600);
    let hub = Hub::set_up(vec![told(&garden)?], pace)?;
    hub.until_it_is("valve.beds", "open").await?;
    garden.change(|garden| garden.rests(1));
    let minutes = json!({ "minutes": 2 });
    hub.call("opensprinkler.run_station", "valve.beds", minutes)
        .await?;
    hub.until_it_has("valve.beds", "minutes_left", json!(2))
        .await?;
    hub.stop().await
}

/// The first answer gets lost, and the second one is that there is nothing to
/// stop any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_valve_that_was_closed_the_first_time_is_closed() -> TestResult {
    let garden = Controller::with(|garden| garden.runs(1, 99, 600)).await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.beds", "open").await?;
    garden.change(|garden| garden.mood = Mood::ForgetfulOnce);
    hub.call("valve.close_valve", "valve.beds", json!({}))
        .await?;
    assert_eq!(garden.asked("/cm").len(), 2);
    hub.until_it_is("valve.beds", "closed").await?;
    hub.stop().await
}

/// Every station of the largest garden is closed at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_hundred_valves_close_together() -> TestResult {
    let garden = Controller::with(|garden| {
        let names: Vec<String> = (1..=200).map(|number| format!("Bed {number}")).collect();
        garden.options["mas"] = json!(0);
        garden.stations["snames"] = json!(names);
        garden.stations["stn_dis"] = json!([0]);
        garden.settings["sbits"] = json!(vec![0; 26]);
        garden.settings["ps"] = crate::controller::idle(200);
        (0..200).for_each(|station| garden.runs(station, 99, 600));
    })
    .await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.bed_200", "open").await?;
    hub.call("valve.close_valve", "all", json!({})).await?;
    hub.until("all of them are closed", |hub| {
        !hub.shown().iter().any(|(_, state)| state == "open")
    })
    .await?;
    hub.stop().await
}

/// The controller has lost its power, and a rule closes many valves. The home
/// finds out after the first one, and does not go through all of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_without_an_answer_is_followed_by_a_look() -> TestResult {
    let garden = Controller::with(|garden| {
        garden.stations["stn_dis"] = json!([0]);
        garden.options["mas"] = json!(0);
    })
    .await?;
    let mut pace = impatient();
    pace.look = std::time::Duration::from_secs(600);
    pace.settings = std::time::Duration::from_secs(600);
    let hub = Hub::set_up(vec![told(&garden)?], pace)?;
    hub.until_it_is("valve.lawn", "closed").await?;
    garden.change(|garden| garden.mood = Mood::Mute);
    let why = hub.refused("valve.close_valve", "all", json!({})).await?;
    assert!(why.contains("does not answer"), "{why}");
    hub.until_it_is("valve.lawn", "unavailable").await?;
    // One station, twice, and not all eight of them.
    assert_eq!(garden.asked("/cm").len(), 2);
    hub.stop().await
}

/// A garden that is looked at only after a command, so that the command finds out
/// that nobody is there.
async fn seldom_seen(soon: u64) -> Result<(Controller, Hub), crate::support::TestError> {
    let garden = Controller::with(|garden| garden.runs(1, 99, 600)).await?;
    let mut pace = crate::support::quick();
    pace.look = std::time::Duration::from_secs(600);
    pace.settings = std::time::Duration::from_secs(600);
    pace.soon = std::time::Duration::from_millis(soon);
    let hub = Hub::set_up(vec![told(&garden)?], pace)?;
    hub.until_it_is("valve.beds", "open").await?;
    Ok((garden, hub))
}

/// Without a connection nobody has heard to open, and no water runs. Where water
/// runs already, it goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_nobody_has_heard_has_not_been_done() -> TestResult {
    for (service, id, may_run) in [
        ("valve.open_valve", "valve.lawn", false),
        ("valve.close_valve", "valve.beds", true),
        ("opensprinkler.stop_all", "switch.garden_watering", true),
    ] {
        let (mut garden, hub) = seldom_seen(10).await?;
        garden.unplug().await;
        let why = hub.refused(service, id, json!({})).await?;
        assert!(why.contains("does not answer"), "{service}: {why}");
        assert_eq!(why.contains("may be running"), may_run, "{service}: {why}");
        hub.stop().await?;
    }
    Ok(())
}

/// It has heard to stop, or not: nobody knows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_without_an_answer_says_that_water_may_run() -> TestResult {
    let (garden, hub) = seldom_seen(10).await?;
    garden.change(|garden| garden.mood = Mood::Forgetful);
    for (service, id) in [
        ("valve.close_valve", "valve.beds"),
        ("opensprinkler.stop_all", "switch.garden_watering"),
    ] {
        let why = hub.refused(service, id, json!({})).await?;
        assert!(why.contains("may be running"), "{service}: {why}");
    }
    hub.stop().await
}

/// The controller is away for a moment only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_valve_opens_when_the_controller_is_there_again() -> TestResult {
    let (mut garden, hub) = seldom_seen(3000).await?;
    garden.unplug().await;
    let open = hub.call("valve.open_valve", "valve.lawn", json!({}));
    let power = async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        garden.plug_in().await
    };
    let (open, power) = tokio::join!(open, power);
    power?;
    open?;
    assert_eq!(garden.asked("/cm"), ["/cm?sid=0&en=1&t=600"]);
    hub.stop().await
}

/// Whoever closes a valve wants that no less.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_valve_closes_when_the_controller_is_there_again() -> TestResult {
    let (mut garden, hub) = seldom_seen(3000).await?;
    garden.unplug().await;
    let close = hub.call("valve.close_valve", "valve.beds", json!({}));
    let power = async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        garden.plug_in().await
    };
    let (close, power) = tokio::join!(close, power);
    power?;
    close?;
    assert_eq!(garden.asked("/cm"), ["/cm?sid=1&en=0"]);
    assert!(!garden.garden.lock().is_open(1));
    hub.stop().await
}

/// Before 2.2.1(4) a station that runs again goes behind those that wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_station_that_runs_stays_ahead_of_those_that_wait() -> TestResult {
    let garden = Controller::with(|garden| {
        garden.runs(0, 1, 300);
        garden.queued(1, 1, 300, 1_797_000_300);
    })
    .await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "open").await?;
    let run = "opensprinkler.run_station";
    for (minor, id, expected) in [
        (4, "valve.lawn", "/cm?sid=0&en=1&t=120&qo=1"),
        // It was not its turn yet.
        (4, "valve.beds", "/cm?sid=1&en=1&t=120"),
        (3, "valve.lawn", "/cm?sid=0&en=1&t=120"),
    ] {
        garden.change(|garden| {
            garden.options["fwm"] = json!(minor);
            garden.asked.clear();
        });
        until_asked(&garden, "/jo").await?;
        until_asked(&garden, "/jc").await?;
        hub.call(run, id, json!({ "minutes": 2 })).await?;
        assert_eq!(garden.asked("en=1&t="), [expected]);
        hub.until_it_has(id, "minutes_left", json!(2)).await?;
    }
    hub.stop().await
}

/// A station can be opened by another one, which opens several together. Whoever
/// closes it wants no water there, so the one that holds it open is closed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_station_that_another_one_holds_open_is_closed() -> TestResult {
    // It runs by itself as well, or it does not.
    for runs_as_well in [true, false] {
        let garden = Controller::with(|garden| {
            garden.leads(2, &[0, 1]);
            if runs_as_well {
                garden.runs(0, 99, 300);
            }
        })
        .await?;
        let hub = Hub::with(&garden)?;
        hub.until_it_is("valve.lawn", "open").await?;
        hub.call("valve.close_valve", "valve.lawn", json!({}))
            .await?;
        assert_eq!(garden.asked("/cm"), ["/cm?sid=0&en=0", "/cm?sid=2&en=0"]);
        hub.until("all of it is closed", |hub| {
            ["valve.lawn", "valve.beds", "valve.hedge"]
                .iter()
                .all(|id| hub.state(id).as_deref() == Some("closed"))
        })
        .await?;
        hub.stop().await?;
    }
    Ok(())
}

/// Two stations open the lawn, and one of them has its turn later. Closing the
/// lawn now takes nothing out of the queue.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_station_that_waits_to_open_others_keeps_its_turn() -> TestResult {
    let garden = Controller::with(|garden| {
        garden.leads(2, &[0, 1]);
        garden.bundles.insert(3, vec![0]);
        garden.queued(3, 1, 600, crate::controller::NOW + 3600);
    })
    .await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "open").await?;
    hub.call("valve.close_valve", "valve.lawn", json!({}))
        .await?;
    assert_eq!(garden.asked("/cm"), ["/cm?sid=0&en=0", "/cm?sid=2&en=0"]);
    assert_eq!(garden.garden.lock().settings["ps"][3][0], 1);
    hub.until_it_is("valve.lawn", "closed").await?;
    hub.stop().await
}

/// The valves of one run open one after the other. The one that opens the others may
/// not show it yet: it is closed all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_station_that_does_not_show_yet_that_it_opens_others_is_closed() -> TestResult {
    let garden = Controller::with(|garden| {
        garden.leads(2, &[0, 1]);
        garden.settings["sbits"] = json!([0b0000_0011, 0]);
    })
    .await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "open").await?;
    hub.call("valve.close_valve", "valve.lawn", json!({}))
        .await?;
    assert_eq!(garden.asked("/cm"), ["/cm?sid=0&en=0", "/cm?sid=2&en=0"]);
    hub.until_it_is("valve.lawn", "closed").await?;
    hub.stop().await
}

/// One answer that gets lost is no reason to leave a valve open, nor to tell a rule
/// that it may be: it would not go on to the main tap.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_valve_closes_also_when_a_question_has_no_answer_once() -> TestResult {
    for question in ["/jc", "/je"] {
        let garden = Controller::with(|garden| garden.leads(2, &[0, 1])).await?;
        let mut pace = crate::support::quick();
        pace.look = std::time::Duration::from_secs(600);
        let hub = Hub::set_up(vec![told(&garden)?], pace)?;
        hub.until_it_is("valve.lawn", "open").await?;
        garden.change(|garden| garden.loses = Some(question));
        hub.call("valve.close_valve", "valve.lawn", json!({}))
            .await?;
        assert_eq!(garden.garden.lock().loses, None, "{question}");
        assert_eq!(garden.asked("/cm"), ["/cm?sid=0&en=0", "/cm?sid=2&en=0"]);
        hub.stop().await?;
    }
    Ok(())
}

/// Somebody has just told the controller that one station opens others. The home
/// has not read that yet, and closes the valve all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_station_that_opens_others_since_a_moment_ago_is_closed() -> TestResult {
    let garden = Controller::with(|garden| {
        garden.runs(0, 99, 300);
        garden.settings["bap"] = json!([0]);
    })
    .await?;
    let mut pace = impatient();
    pace.settings = std::time::Duration::from_secs(600);
    let hub = Hub::set_up(vec![told(&garden)?], pace)?;
    hub.until_it_is("valve.lawn", "open").await?;
    garden.change(|garden| garden.leads(2, &[0, 1]));
    hub.call("valve.close_valve", "valve.lawn", json!({}))
        .await?;
    assert_eq!(garden.asked("/cm"), ["/cm?sid=0&en=0", "/cm?sid=2&en=0"]);
    hub.until_it_is("valve.lawn", "closed").await?;
    hub.stop().await
}

/// Nobody can tell which one it is. The answer says what helps.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_station_that_stays_open_with_others_is_told_so() -> TestResult {
    let garden = Controller::with(|garden| {
        garden.leads(2, &[0, 1]);
        garden.bundles.clear();
    })
    .await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "open").await?;
    let why = hub
        .refused("valve.close_valve", "valve.lawn", json!({}))
        .await?;
    assert!(why.contains("together with other stations"), "{why}");
    hub.stop().await
}

/// A new time for one station is no reason to close the others.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_station_runs_for_some_minutes_and_the_others_go_on() -> TestResult {
    let garden = Controller::with(|garden| {
        garden.leads(2, &[0, 1]);
        garden.runs(0, 99, 3000);
    })
    .await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "open").await?;
    let minutes = json!({ "minutes": 2 });
    hub.call("opensprinkler.run_station", "valve.lawn", minutes)
        .await?;
    hub.until_it_has("valve.lawn", "minutes_left", json!(2))
        .await?;
    assert!(garden.garden.lock().is_open(1));
    assert_eq!(garden.asked("sid=2"), Vec::<String>::new());
    hub.stop().await
}

/// A look has had no answer. Whoever wants everything to stop does not wait for
/// the next one, and hears that nobody knows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_is_said_also_when_a_look_had_no_answer() -> TestResult {
    let garden = Controller::with(|garden| garden.runs(0, 99, 600)).await?;
    let mut pace = impatient();
    pace.first_pause = std::time::Duration::from_secs(600);
    let hub = Hub::set_up(vec![told(&garden)?], pace)?;
    hub.until_it_is("valve.lawn", "open").await?;
    garden.change(|garden| {
        garden.asked.clear();
        garden.mood = Mood::Mute;
    });
    // Its time is over, and the next look is far away.
    until_asked(&garden, "/j").await?;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let why = hub
        .refused(
            "opensprinkler.stop_all",
            "switch.garden_watering",
            json!({}),
        )
        .await?;
    assert!(why.contains("may be running"), "{why}");
    assert_eq!(garden.asked("/cv"), ["/cv?rsn=1", "/cv?rsn=1"]);
    hub.stop().await
}

/// It comes while the look runs that finds out that the controller is away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_is_said_before_the_garden_is_given_up() -> TestResult {
    let garden = Controller::with(|garden| garden.runs(0, 99, 600)).await?;
    let mut pace = impatient();
    pace.answer = std::time::Duration::from_secs(1);
    let hub = Hub::set_up(vec![told(&garden)?], pace)?;
    hub.until_it_is("valve.lawn", "open").await?;
    garden.change(|garden| {
        garden.asked.clear();
        garden.mood = Mood::Mute;
    });
    crate::support::within("the second look", async {
        while garden.asked("/j").len() < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await?;
    let stop = hub.call(
        "opensprinkler.stop_all",
        "switch.garden_watering",
        json!({}),
    );
    let back = async {
        until_asked(&garden, "/cv").await?;
        garden.change(|garden| garden.mood = Mood::Good);
        Ok::<(), crate::support::TestError>(())
    };
    let (stop, back) = tokio::join!(stop, back);
    back?;
    stop?;
    hub.until_it_is("valve.lawn", "closed").await?;
    hub.stop().await
}

/// What waits to close when the controller is given up may still be open.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_that_was_never_said_says_that_water_may_run() -> TestResult {
    let garden = Controller::with(|garden| {
        garden.runs(0, 99, 600);
        garden.runs(1, 99, 600);
    })
    .await?;
    let hub = Hub::set_up(vec![told(&garden)?], impatient())?;
    hub.until_it_is("valve.beds", "open").await?;
    garden.change(|garden| garden.mood = Mood::Mute);
    let close = |id: &'static str| hub.refused("valve.close_valve", id, json!({}));
    let (one, other) = tokio::join!(close("valve.lawn"), close("valve.beds"));
    for why in [one?, other?] {
        assert!(why.contains("may be running"), "{why}");
    }
    hub.stop().await
}

/// A programme can go by a sensor in the ground, from 2.2.1(5) on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_program_starts_by_its_sensor() -> TestResult {
    for (minor, flag, expected) in [
        (5, 1, "/mp?pid=0&uwt=1&usa=1"),
        (5, 0, "/mp?pid=0&uwt=1"),
        (4, 1, "/mp?pid=0&uwt=1"),
    ] {
        let garden = Controller::with(|garden| {
            garden.options["fwm"] = json!(minor);
            if let Some(program) = garden.programs[0].as_array_mut() {
                program.push(json!({ "flag": flag, "uuid": 5 }));
            }
        })
        .await?;
        let hub = Hub::with(&garden)?;
        hub.until_it_is("switch.program_morning", "on").await?;
        hub.call("button.press", "button.start_program_morning", json!({}))
            .await?;
        assert_eq!(garden.asked("/mp"), [expected]);
        hub.stop().await?;
    }
    Ok(())
}
