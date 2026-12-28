// SPDX-License-Identifier: Apache-2.0
//! An evcc that goes, comes back, or does not answer as it should.

use crate::evcc::{Lines, SmallEvcc, a_while, at_pace, home, listen, noon};
use cave_home_energy::Address;
use cave_home_energy::testing::{Device, Log, Reply, TestResult, impatient, quick, within};
use cave_home_solar_evcc::home::{Evcc, EvccConfig};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};

const SUN: &str = "sensor.home_solar_power";

#[tokio::test]
async fn an_evcc_that_starts_again_is_heard_again() -> TestResult {
    let log = Log::listen();
    let mut evcc = SmallEvcc::start(noon(), Lines::Open).await?;
    let home = home()?;
    let adapter = listen(&home, &evcc)?;
    home.until_it_is(SUN, "6100").await?;
    // A line that ends is no more than that.
    evcc.change("pvPower", &json!(6200));
    home.until_it_is(SUN, "6200").await?;
    evcc.hang_up();
    evcc.line(2).await?;
    evcc.change("pvPower", &json!(6300));
    home.until_it_is(SUN, "6300").await?;
    assert_eq!(log.lines(), [""; 0]);

    evcc.device.unplug().await;
    home.until_it_is(SUN, "unavailable").await?;
    home.until_it_is("select.garage_mode", "unavailable")
        .await?;
    a_while().await;
    let said = format!(
        "evcc at {} does not answer — check that it is running",
        evcc.device.address
    );
    assert_eq!(log.lines(), [said.as_str()]);
    // The carport is gone from its settings, and the garage has a new name.
    let mut state = noon();
    state["loadpoints"] = json!([state["loadpoints"][0]]);
    state["loadpoints"][0]["title"] = json!("Barn");
    evcc.becomes(state);
    evcc.device.plug_in_again().await?;
    home.until_it_is(SUN, "6100").await?;
    home.until_it_is("select.garage_mode", "smart").await?;
    let name = home.attribute("select.garage_mode", "friendly_name");
    assert_eq!(name, json!("Barn Mode"));
    assert_eq!(
        home.state("select.carport_mode").as_deref(),
        Some("unavailable")
    );
    // Once, however often it answers after that.
    evcc.change("pvPower", &json!(6400));
    home.until_it_is(SUN, "6400").await?;
    a_while().await;
    let back = format!("evcc at {} answers now", evcc.device.address);
    assert_eq!(log.lines(), [said, back]);
    adapter.stop().await;
    home.stop().await
}

/// A computer without power says nothing about it.
#[tokio::test]
async fn a_line_on_which_nobody_is_any_more_ends() -> TestResult {
    let evcc = SmallEvcc::start(noon(), Lines::Open).await?;
    let home = home()?;
    let adapter = at_pace(&home, &evcc, impatient())?;
    home.until_it_is(SUN, "6100").await?;
    // It has nothing to say for a while, and is asked whether it is there.
    a_while().await;
    evcc.line(1).await?;
    assert_eq!(home.state(SUN).as_deref(), Some("6100"));
    evcc.lines(Lines::Dead);
    evcc.hang_up();
    home.until_it_is(SUN, "unavailable").await?;
    evcc.lines(Lines::Open);
    home.until_it_is(SUN, "6100").await?;
    adapter.stop().await;
    home.stop().await
}

/// Something between here and evcc lets the line through and nothing on it.
#[tokio::test]
async fn where_nothing_comes_on_the_line_evcc_is_asked() -> TestResult {
    let log = Log::listen();
    let evcc = SmallEvcc::start(noon(), Lines::Mute).await?;
    let home = home()?;
    let adapter = at_pace(&home, &evcc, impatient())?;
    home.until_it_is(SUN, "6100").await?;
    let mut state = noon();
    state["pvPower"] = json!(6000);
    evcc.becomes(state);
    home.until_it_is(SUN, "6000").await?;
    assert_eq!(log.lines(), [""; 0]);
    adapter.stop().await;
    home.stop().await
}

/// Nothing that comes this way is taken for the state of the house.
#[tokio::test]
async fn an_answer_that_is_none_is_not_taken() -> TestResult {
    let count = AtomicUsize::new(0);
    let strange = Device::plug_in(move |asked| {
        if asked.what != "GET /api/state" {
            return Reply::With(404, String::new());
        }
        let whole = noon().to_string();
        match count.fetch_add(1, Ordering::SeqCst) {
            0 => Reply::With(200, "{}".to_owned()),
            1 => Reply::With(200, whole[..200].to_owned()),
            2 => Reply::With(200, "[]".to_owned()),
            3 => Reply::With(500, whole),
            4 => Reply::With(200, format!("{whole}{}", " ".repeat(5 * 1024 * 1024))),
            5 => Reply::Bytes(vec![0; 1000]),
            _ => Reply::Silence,
        }
    })
    .await?;
    let home = home()?;
    let address = Address::read(&strange.address.to_string(), 80)?;
    let config = EvccConfig {
        pace: quick(),
        ..EvccConfig::at(address)
    };
    let adapter = Evcc::start(config, &home.home)?;
    strange.is_asked("GET /api/state", 7).await?;
    assert_eq!(home.shown(), []);
    within("the stop in the middle of a question", adapter.stop()).await?;
    home.stop().await
}

/// Forecasts can make the state long. That is not too long.
#[tokio::test]
async fn a_long_state_is_taken() -> TestResult {
    let mut state = noon();
    state["forecast"] = json!({ "solar": "x".repeat(3 * 1024 * 1024) });
    for lines in [Lines::Open, Lines::None] {
        let evcc = SmallEvcc::start(state.clone(), lines).await?;
        let home = home()?;
        let adapter = listen(&home, &evcc)?;
        home.until_it_is(SUN, "6100").await?;
        let is_asked = !evcc.device.asked().is_empty();
        assert_eq!(is_asked, lines == Lines::None);
        adapter.stop().await;
        home.stop().await?;
    }
    Ok(())
}

/// evcc needs a moment before it says the first word.
#[tokio::test]
async fn a_line_has_time_for_its_first_word() -> TestResult {
    let evcc = SmallEvcc::start(noon(), Lines::Late).await?;
    let home = home()?;
    let adapter = listen(&home, &evcc)?;
    home.until_it_is(SUN, "6100").await?;
    assert_eq!(evcc.device.asked(), []);
    adapter.stop().await;
    home.stop().await
}

/// One answer that is none is not worth a word.
#[tokio::test]
async fn an_evcc_may_miss_one_question() -> TestResult {
    let log = Log::listen();
    let evcc = SmallEvcc::start(noon(), Lines::None).await?;
    evcc.has_an_error();
    let home = home()?;
    let adapter = listen(&home, &evcc)?;
    for power in 1..6 {
        let mut state = noon();
        state["pvPower"] = json!(power);
        evcc.becomes(state);
        home.until_it_is(SUN, &power.to_string()).await?;
        evcc.has_an_error();
    }
    assert_eq!(log.lines(), [""; 0]);
    adapter.stop().await;
    home.stop().await
}

#[tokio::test]
async fn a_message_that_is_too_long_ends_the_line() -> TestResult {
    let evcc = SmallEvcc::start(noon(), Lines::Open).await?;
    let home = home()?;
    let adapter = listen(&home, &evcc)?;
    home.until_it_is(SUN, "6100").await?;
    evcc.say(&"x".repeat(5 * 1024 * 1024));
    evcc.line(2).await?;
    evcc.change("pvPower", &json!(1));
    home.until_it_is(SUN, "1").await?;
    adapter.stop().await;
    home.stop().await
}

#[tokio::test]
async fn the_end_comes_in_any_order() -> TestResult {
    let evcc = SmallEvcc::start(noon(), Lines::Open).await?;
    let home = home()?;
    let adapter = listen(&home, &evcc)?;
    home.until_it_is(SUN, "6100").await?;
    home.home.stop().await?;
    evcc.change("pvPower", &json!(1));
    within("the stop after the home", adapter.stop()).await?;
    Ok(())
}
