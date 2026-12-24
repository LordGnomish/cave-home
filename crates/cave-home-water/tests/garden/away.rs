// SPDX-License-Identifier: Apache-2.0
//! A controller that is away, that says something else, or that has another
//! password.

use crate::controller::{Controller, Mood, PASSWORD};
use crate::support::{Hub, TestResult, impatient, quick, told, until_asked, within};
use cave_home_energy::testing::Log;
use cave_home_water::opensprinkler::{ControllerSettings, Pace, Password, Trouble};
use serde_json::json;
use std::time::Duration;
use tokio::time::Instant;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_that_is_away_is_not_available_until_it_is_back() -> TestResult {
    let garden = Controller::new().await?;
    let hub = Hub::set_up(vec![told(&garden)?], impatient())?;
    for (mood, trouble) in [
        (Mood::Gone, Trouble::Silent),
        (Mood::Mute, Trouble::Silent),
        (Mood::Broken, Trouble::Strange),
        (Mood::HalfWay, Trouble::Strange),
        (Mood::Endless, Trouble::Strange),
    ] {
        hub.until_it_is("valve.lawn", "closed").await?;
        assert_eq!(hub.trouble(), None);
        garden.change(|garden| garden.mood = mood);
        hub.until_it_is("valve.lawn", "unavailable").await?;
        hub.until_it_is("switch.garden_watering", "unavailable")
            .await?;
        hub.until_it_has_trouble(trouble).await?;
        garden.change(|garden| garden.mood = Mood::Good);
    }
    hub.until_it_is("valve.lawn", "closed").await?;
    hub.stop().await
}

#[tokio::test]
async fn that_it_is_back_is_told_where_its_loss_was() -> TestResult {
    let log = Log::listen();
    let garden = Controller::new().await?;
    let hub = Hub::set_up(vec![told(&garden)?], impatient())?;
    hub.until_it_is("valve.lawn", "closed").await?;
    assert_eq!(log.lines(), [""; 0]);
    garden.change(|garden| garden.mood = Mood::Gone);
    hub.until_it_has_trouble(Trouble::Silent).await?;
    hub.until_it_is("valve.lawn", "unavailable").await?;
    garden.change(|garden| garden.mood = Mood::Good);
    hub.until_it_is("valve.lawn", "closed").await?;
    // It is asked again and again, and nothing more is said about it.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let lines = log.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[1].starts_with("your garden at "), "{lines:?}");
    assert!(lines[1].ends_with(" is there again"), "{lines:?}");
    hub.stop().await
}

/// It is a small computer in a shed. One answer that gets lost changes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_lost_answer_is_no_reason_to_be_away() -> TestResult {
    let garden = Controller::new().await?;
    let mut pace = quick();
    pace.first_pause = Duration::from_millis(400);
    let hub = Hub::set_up(vec![told(&garden)?], pace)?;
    hub.until_it_is("valve.lawn", "closed").await?;
    garden.change(|garden| {
        garden.asked.clear();
        garden.mood = Mood::Gone;
    });
    until_asked(&garden, "/j").await?;
    garden.change(|garden| {
        garden.asked.clear();
        garden.mood = Mood::Good;
    });
    until_asked(&garden, "/jc").await?;
    assert_eq!(hub.state("valve.lawn").as_deref(), Some("closed"));
    assert_eq!(hub.trouble(), None);
    hub.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pauses_grow() -> TestResult {
    let garden = Controller::with(|garden| garden.mood = Mood::Gone).await?;
    let mut pace = quick();
    pace.first_pause = Duration::from_millis(20);
    pace.longest_pause = Duration::from_secs(60);
    let begin = Instant::now();
    let hub = Hub::set_up(vec![told(&garden)?], pace)?;
    within("six tries", async {
        while garden.asked("/jo").len() < 6 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    // 20, 40, 80, 160 and 320 milliseconds.
    assert!(
        begin.elapsed() >= Duration::from_millis(620),
        "{:?}",
        begin.elapsed()
    );
    hub.stop().await
}

/// It is asked with a wrong password once in a long while and not all the time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrong_password_is_told_and_not_repeated_all_the_time() -> TestResult {
    let garden = Controller::new().await?;
    let slow = Pace {
        wrong_password: Duration::from_secs(600),
        ..quick()
    };
    let mut settings = ControllerSettings::new(garden.address()?);
    let hub = Hub::set_up(vec![settings.clone()], slow)?;
    hub.until_it_has_trouble(Trouble::NoPassword).await?;
    hub.stop().await?;
    settings.password = Some(Password::new("something else"));
    let hub = Hub::set_up(vec![settings], slow)?;
    hub.until_it_has_trouble(Trouble::WrongPassword).await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(garden.asked("").len(), 2);
    hub.stop().await?;

    // Somebody changes it while everything runs.
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "closed").await?;
    let before = garden.garden.lock().password;
    garden.change(|garden| garden.password = Some("another"));
    hub.until_it_has_trouble(Trouble::WrongPassword).await?;
    hub.until_it_is("valve.lawn", "unavailable").await?;
    garden.change(|garden| garden.password = before);
    hub.until_it_is("valve.lawn", "closed").await?;
    hub.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_controller_without_a_password_needs_none() -> TestResult {
    let garden = Controller::with(|garden| garden.password = None).await?;
    let hub = Hub::set_up(vec![ControllerSettings::new(garden.address()?)], quick())?;
    hub.until_it_is("valve.lawn", "closed").await?;
    hub.stop().await
}

#[test]
fn a_password_is_nowhere_to_be_read() -> TestResult {
    let mut settings = ControllerSettings::new("192.0.2.30".parse()?);
    settings.password = Some(Password::new(PASSWORD));
    let shown = format!("{settings:?}");
    assert!(shown.contains("192.0.2.30"), "{shown}");
    assert!(!shown.contains(PASSWORD), "{shown}");
    // What goes over the wire is as good as the password.
    assert!(!shown.contains(crate::controller::HASH), "{shown}");
    Ok(())
}

/// The controller was replaced by a new one at the same address.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_controller_is_another_garden() -> TestResult {
    let garden = Controller::new().await?;
    let hub = Hub::with(&garden)?;
    hub.until_it_is("valve.lawn", "closed").await?;
    garden.change(|garden| {
        garden.settings["mac"] = json!("00:00:5E:00:53:09");
        garden.stations["snames"][0] = json!("Meadow");
    });
    hub.until_it_is("valve.meadow", "closed").await?;
    hub.until_it_is("valve.lawn", "unavailable").await?;
    hub.stop().await
}

/// A stop does not wait for a controller that says nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_is_quick_also_when_nobody_answers() -> TestResult {
    let garden = Controller::with(|garden| garden.mood = Mood::Mute).await?;
    let hub = Hub::with(&garden)?;
    until_asked(&garden, "/jo").await?;
    let begin = Instant::now();
    hub.stop().await?;
    // It would wait ten seconds for the answer.
    assert!(begin.elapsed() < Duration::from_secs(8));
    Ok(())
}

/// The rules of the home are read when the adapters have started. So the start
/// waits for a garden that answers, and not long for one that does not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_waits_for_the_first_answer_but_not_for_ever() -> TestResult {
    let garden = Controller::new().await?;
    let hub = Hub::with(&garden)?;
    let adapter = hub.adapter.as_ref().ok_or("no adapter")?;
    within("the answer", adapter.settled(Duration::from_secs(600))).await?;
    assert_eq!(hub.state("valve.lawn").as_deref(), Some("closed"));
    assert_eq!(hub.state("switch.program_morning").as_deref(), Some("on"));
    hub.stop().await?;

    for (mood, most) in [(Mood::Gone, 600_000), (Mood::Mute, 50)] {
        garden.change(|garden| garden.mood = mood);
        let hub = Hub::with(&garden)?;
        let adapter = hub.adapter.as_ref().ok_or("no adapter")?;
        within("its silence", adapter.settled(Duration::from_millis(most))).await?;
        hub.stop().await?;
    }
    Ok(())
}
