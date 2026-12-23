// SPDX-License-Identifier: Apache-2.0
//! A console that is slow, broken, away, or does not know who asks.

use crate::console::{ACCESS, Console, Fault, NETWORK, PROTECT};
use crate::house::{House, config, things, with_key};
use crate::support::{
    Changes, Scratch, TestResult, call, shown, state, until, until_it_is, within,
};
use cave_home_unifi::home::{LineStatus, Trouble, Unifi};
use serde_json::json;
use std::time::Duration;

const PHONE: &str = "device_tracker.mira_s_phone";
const CAMERA: &str = "camera.front_door";
const LOCK: &str = "lock.street_door";
const BELL: &str = "event.front_door_doorbell";

async fn is_away(unifi: &Unifi, wanted: Trouble) -> TestResult {
    within("the status", async {
        while unifi.status().network != Some(LineStatus::Away(wanted)) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .map_err(|error| format!("{error}: {:?}", unifi.status()).into())
}

#[tokio::test]
async fn a_console_that_comes_later_is_waited_for() -> TestResult {
    let scratch = Scratch::new()?;
    let console = Console::start(things()).await?;
    let settings = config(&scratch, &console);
    let (mind, identity, address) = console.stop().await?;
    let home = scratch.home()?;
    let unifi = Unifi::start(settings, &home)?;
    is_away(&unifi, Trouble::NoAnswer).await?;
    let console = Console::again(mind, identity, address).await?;
    for (id, state) in [(PHONE, "home"), (CAMERA, "recording"), (LOCK, "locked")] {
        until_it_is(&home, id, state).await?;
    }
    assert_eq!(unifi.status().network, Some(LineStatus::Connected));
    unifi.stop().await;
    home.stop().await?;
    console.stop().await?;
    Ok(())
}

/// Nobody is signed in any more after its update, and somebody has rung before.
#[tokio::test]
async fn a_console_that_restarts_is_listened_to_again() -> TestResult {
    let house = House::start().await?;
    house.is_ready().await?;
    let home = house.home.clone();
    let mind = house.console.mind.clone();
    let ring = json!({"type": "ring", "camera": "cam-door", "start": 1});
    mind.protect("add", "event", "ring-1", &ring);
    until(&home, "it has rung", || {
        shown(&home, BELL)["event_id"] == "ring-1"
    })
    .await?;

    let (mind, identity, address) = house.console.stop().await?;
    for id in [PHONE, CAMERA, LOCK, BELL] {
        until_it_is(&home, id, "unavailable").await?;
    }
    // The home leaves out what is not available, and does not make up for it.
    call(&home, "lock.unlock", LOCK, json!({})).await?;

    mind.sign_out();
    {
        let mut things = mind.things.lock();
        if let Some(camera) = things.cameras.first_mut() {
            camera["isRecording"] = json!(false);
        }
        if let Some(door) = things.doors.first_mut() {
            door["door_lock_relay_status"] = json!("unlock");
        }
    }
    let console = Console::again(mind.clone(), identity, address).await?;
    for (id, state) in [(PHONE, "home"), (CAMERA, "idle"), (LOCK, "unlocked")] {
        until_it_is(&home, id, state).await?;
    }
    // Nobody has rung since.
    until_it_is(&home, BELL, "unknown").await?;
    mind.is_heard(PROTECT).await?;
    let ring = json!({"type": "ring", "camera": "cam-door", "start": 2});
    mind.protect("add", "event", "ring-2", &ring);
    until(&home, "it has rung", || {
        shown(&home, BELL)["event_id"] == "ring-2"
    })
    .await?;
    assert_eq!(mind.asked("/api/v1/developer/doors/door-1/unlock"), []);
    // Once at the start and once now, for both applications.
    assert_eq!(mind.asked("/api/auth/login").len(), 2);
    let house = House { console, ..house };
    house.stop().await
}

/// The connection is lost and there again at once. No rule must take that for
/// something that has happened.
#[tokio::test]
async fn a_short_gap_is_not_seen() -> TestResult {
    let house = House::start().await?;
    house.is_ready().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let mut changes = Changes::of(home);
    for (path, id) in [(NETWORK, PHONE), (PROTECT, CAMERA), (ACCESS, LOCK)] {
        mind.hang_up(path);
        mind.is_asked(path, 2).await?;
        mind.is_heard(path).await?;
        assert!(state(home, id).is_some_and(|state| state != "unavailable"));
    }
    // What happens after it is heard.
    mind.door("door-1", &json!({"lock": "unlocked"}));
    until_it_is(home, LOCK, "unlocked").await?;
    mind.protect(
        "update",
        "camera",
        "cam-door",
        &json!({"isRecording": false}),
    );
    until_it_is(home, CAMERA, "idle").await?;
    assert_eq!(changes.so_far(PHONE), ["home"; 0]);
    house.stop().await
}

/// What has changed in the gap is looked at.
#[tokio::test]
async fn what_happened_in_a_gap_is_seen() -> TestResult {
    let house = House::start().await?;
    house.is_ready().await?;
    let mind = &house.console.mind;
    if let Some(door) = mind.things.lock().doors.first_mut() {
        door["door_position_status"] = json!("open");
    }
    mind.hang_up(ACCESS);
    until_it_is(&house.home, "binary_sensor.street_door_opening", "on").await?;
    house.stop().await
}

#[tokio::test]
async fn answers_that_are_none_are_waited_out() -> TestResult {
    let scratch = Scratch::new()?;
    let console = Console::start(things()).await?;
    let (mind, home) = (console.mind.clone(), scratch.home()?);
    let list = "/proxy/network/api/s/default/stat/sta";
    for (fault, wanted) in [
        (Fault::Garbage, Trouble::NoAnswer),
        (Fault::TooLong, Trouble::NoAnswer),
        (Fault::Status(502), Trouble::NoAnswer),
        (Fault::Moved, Trouble::NoAnswer),
        (Fault::Status(404), Trouble::NotThere),
        (Fault::Status(403), Trouble::NotAllowed),
    ] {
        mind.fails(list, Some(fault));
        let mut settings = config(&scratch, &console);
        settings.protect = false;
        settings.access = None;
        let unifi = Unifi::start(settings, &home)?;
        is_away(&unifi, wanted).await?;
        assert_ne!(state(&home, PHONE).as_deref(), Some("home"), "{fault:?}");
        mind.fails(list, None);
        until_it_is(&home, PHONE, "home").await?;
        within("the stop", unifi.stop()).await?;
    }
    // Nobody else is told who the home is.
    assert_eq!(mind.asked("/moved"), []);
    home.stop().await?;
    console.stop().await?;
    Ok(())
}

/// It accepts the connection and never says a word.
#[tokio::test]
async fn a_console_that_never_answers_does_not_hold_up_anybody() -> TestResult {
    let house = House::start().await?;
    house.is_ready().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    mind.fails("/api/v1/developer/doors/door-1", Some(Fault::Silence));
    let opening = home.clone();
    let opening = tokio::spawn(async move {
        let answer = call(&opening, "lock.unlock", LOCK, json!({})).await;
        answer.err().map(|error| error.to_string())
    });
    // Meanwhile everything else goes on, also at the same console.
    call(home, "lock.unlock", "lock.cellar_door", json!({})).await?;
    until_it_is(home, "lock.cellar_door", "unlocked").await?;
    let answer = within("the time limit", opening).await??;
    let answer = answer.ok_or("it was opened")?;
    assert!(answer.contains("does not answer"), "{answer}");
    house.stop().await
}

#[tokio::test]
async fn a_wrong_password_is_tried_once() -> TestResult {
    let house = House::with(things(), |config| {
        config.sign_in = cave_home_unifi::Credentials::password("hub", "another one");
        config.access = None;
    })
    .await?;
    is_away(&house.unifi, Trouble::NotSignedIn).await?;
    within("the cameras as well", async {
        while house.unifi.status().protect != Some(LineStatus::Away(Trouble::NotSignedIn)) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    // Two applications, several attempts to connect, and one to sign in.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(house.console.mind.asked("/api/auth/login").len(), 1);
    house.stop().await
}

/// The console wants to be left alone. That is said until it is over, and not
/// that the password is wrong.
#[tokio::test]
async fn too_many_attempts_are_no_wrong_password() -> TestResult {
    let scratch = Scratch::new()?;
    let console = Console::start(things()).await?;
    let sign_in = "/api/auth/login";
    console.mind.fails(sign_in, Some(Fault::Status(429)));
    let home = scratch.home()?;
    let mut settings = config(&scratch, &console);
    settings.protect = false;
    settings.access = None;
    let unifi = Unifi::start(settings, &home)?;
    is_away(&unifi, Trouble::TooManyAttempts).await?;
    // It has tried to connect once more by then.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let network = unifi.status().network;
    assert_eq!(network, Some(LineStatus::Away(Trouble::TooManyAttempts)));
    assert_eq!(console.mind.asked(sign_in).len(), 1);
    unifi.stop().await;
    home.stop().await?;
    console.stop().await?;
    Ok(())
}

/// Nobody is to look for another password because of the name of a site.
#[tokio::test]
async fn a_site_that_is_not_there_is_no_wrong_password() -> TestResult {
    let house = House::with(things(), |config| {
        config.access = None;
        if let Some(network) = &mut config.network {
            network.site = "garden".to_owned();
        }
    })
    .await?;
    is_away(&house.unifi, Trouble::NoSuchSite).await?;
    until_it_is(&house.home, CAMERA, "recording").await?;
    // It goes on trying, and does not sign in again each time.
    let mind = &house.console.mind;
    mind.is_asked("/proxy/network/api/self/sites", 3).await?;
    assert_eq!(mind.asked("/api/auth/login").len(), 2);
    house.stop().await?;

    // With a key it is the same.
    let house = House::with(things(), |config| {
        with_key(config);
        config.access = None;
        config.protect = false;
        if let Some(network) = &mut config.network {
            network.site = "garden".to_owned();
        }
    })
    .await?;
    is_away(&house.unifi, Trouble::NoSuchSite).await?;
    house.stop().await
}

#[tokio::test]
async fn a_key_that_was_taken_back_is_said() -> TestResult {
    let house = House::with(things(), |config| {
        with_key(config);
        config.sign_in = cave_home_unifi::Credentials::api_key("another-key");
    })
    .await?;
    is_away(&house.unifi, Trouble::NotSignedIn).await?;
    // The doors have a token of their own.
    until_it_is(&house.home, LOCK, "locked").await?;
    assert_eq!(house.console.mind.asked("/api/auth/login"), []);
    house.stop().await
}

/// The session ends while everything goes on. The next command signs in again.
#[tokio::test]
async fn a_session_that_ends_is_begun_again() -> TestResult {
    let house = House::start().await?;
    house.is_ready().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    mind.sign_out();
    let guests = "switch.kestrel_guests";
    call(home, "switch.turn_off", guests, json!({})).await?;
    until_it_is(home, guests, "off").await?;
    assert_eq!(mind.asked("/api/auth/login").len(), 2);
    assert_eq!(state(home, PHONE).as_deref(), Some("home"));
    house.stop().await
}

/// The session and the connection end together, and the phones are all the home
/// has of this console.
#[tokio::test]
async fn the_stream_signs_in_again() -> TestResult {
    let house = House::with(things(), |config| {
        config.protect = false;
        config.access = None;
    })
    .await?;
    until_it_is(&house.home, PHONE, "home").await?;
    let mind = &house.console.mind;
    mind.sign_out();
    mind.hang_up(NETWORK);
    mind.is_asked(NETWORK, 2).await?;
    assert_eq!(mind.asked("/api/auth/login").len(), 2);
    house.stop().await
}

/// An account that may only look: the phones are there, the Wi-Fi is not.
#[tokio::test]
async fn an_account_that_may_not_see_the_wifi_sees_the_phones() -> TestResult {
    let scratch = Scratch::new()?;
    let console = Console::start(things()).await?;
    let wifi = "/proxy/network/api/s/default/rest/wlanconf";
    console.mind.fails(wifi, Some(Fault::Status(403)));
    let home = scratch.home()?;
    let unifi = Unifi::start(config(&scratch, &console), &home)?;
    until_it_is(&home, PHONE, "home").await?;
    assert_eq!(state(&home, "switch.kestrel_guests"), None);
    unifi.stop().await;
    home.stop().await?;
    console.stop().await?;
    Ok(())
}
