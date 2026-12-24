// SPDX-License-Identifier: Apache-2.0
//! What leaves the house, how often, and what becomes of the answers. The
//! service here is a server on this computer.

use crate::support::{
    HOME, MORNING, Rig, Scratch, Server, TestError, TestResult, forecast, good, holds, hours,
    istanbul, minutes, oslo, packed, reply, until,
};
use cave_home_hub::TestClock;
use cave_home_weather::{Contact, Weather, WeatherConfig};
use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

/// Everybody has a look at the clock.
async fn moment() {
    tokio::time::sleep(Duration::from_millis(60)).await;
}

/// The next question comes when `least` minutes are over and at most ten more
/// and a tenth, and not before.
async fn next_after(rig: &Rig, server: &Server, least: u64) -> TestResult {
    let before = server.count();
    moment().await;
    rig.hands.pass(Duration::from_secs(least * 60 - 20));
    moment().await;
    assert_eq!(server.count(), before, "sooner than {least} minutes");
    rig.hands
        .pass(Duration::from_secs(20) + minutes(10 + least / 10));
    server.until_asked(before + 1).await?;
    moment().await;
    assert_eq!(server.count(), before + 1, "{least}");
    Ok(())
}

/// The place is rounded to about a kilometre, and the service hears whom it can
/// reach. Nothing else about the home is in the request.
#[tokio::test]
async fn what_leaves_the_house() -> TestResult {
    let server = Server::new(|_| good("fog")).await?;
    let rig = Rig::new(&server).await?;
    rig.until("fog").await?;
    let head = server.last();
    let mut lines: Vec<&str> = head.trim_end().split("\r\n").collect();
    lines.sort_unstable();
    let host = format!("host: {}", server.host());
    let mut expected = [
        "get /complete?lat=59.91&lon=10.75 http/1.1",
        "accept: application/json",
        "accept-encoding: gzip",
        "user-agent: cave-home (ada@home.example.org)",
        &host,
    ];
    expected.sort_unstable();
    assert_eq!(lines, expected);
    rig.stop().await?;
    Ok(())
}

/// In the north there is something new every hour, and the home says what it has.
#[tokio::test]
async fn a_forecast_is_sent_once() -> TestResult {
    let server = Server::new(|_| good("fog")).await?;
    let rig = Rig::new(&server).await?;
    rig.until("fog").await?;
    server.answer(|head| {
        if head.contains("\r\nif-modified-since: tue, 05 jan 2027 05:40:00 gmt\r\n") {
            reply("304 Not Modified", &holds(MORNING, 30), "")
        } else {
            reply("400 Bad Request", "", "")
        }
    });
    next_after(&rig, &server, 60).await?;
    next_after(&rig, &server, 60).await?;
    assert_eq!(rig.state(HOME), "fog");
    let rain = forecast(&hours(MORNING, 24, "rain"));
    server.answer(move |_| reply("200 OK", &holds(MORNING, 240), &rain));
    next_after(&rig, &server, 60).await?;
    rig.until("rainy").await?;
    // The answer holds for four hours, and it has not said when it was made.
    next_after(&rig, &server, 240).await?;
    assert!(!server.last().contains("if-modified"), "{}", server.last());
    rig.stop().await?;
    Ok(())
}

/// Everywhere else a home waits for three hours, whatever the answer says.
#[tokio::test]
async fn how_often_in_the_rest_of_the_world() -> TestResult {
    let server = Server::new(|_| good("fog")).await?;
    let (start, scratch) = ((MORNING, "UTC"), Scratch::new()?);
    let rig = Rig::with(scratch, start, &server, istanbul()?, "[]").await?;
    rig.until("fog").await?;
    assert!(server.last().contains("?lat=41.01&lon=28.98&altitude=50 "));
    next_after(&rig, &server, 180).await?;
    rig.stop().await?;
    Ok(())
}

#[tokio::test]
async fn an_answer_that_is_packed() -> TestResult {
    let answer = packed(&forecast(&hours(MORNING, 24, "sleet")))?;
    let server = Server::new(move |_| answer.clone()).await?;
    let rig = Rig::new(&server).await?;
    rig.until("snowy-rainy").await?;
    rig.stop().await?;
    Ok(())
}

/// Whatever the service does, the home goes by the last good forecast, and asks
/// for the next one as if nothing had come.
#[tokio::test]
async fn a_service_with_trouble() -> TestResult {
    let text = forecast(&hours(MORNING, 24, "rain"));
    let other = Server::new(|_| good("rain")).await?;
    let to = format!("Location: {}\n", other.address("/"));
    let mut cut = packed(&text)?;
    cut.truncate(cut.len() - 40);
    let long = format!("{}{}", text, " ".repeat(6 * 1024 * 1024));
    let answers: Vec<(&str, Vec<u8>)> = vec![
        ("an error", reply("500 Internal Server Error", "", "oh")),
        ("not there", reply("404 Not Found", "", "")),
        ("half", reply("200 OK", "", &text[..text.len() / 2])),
        ("a page", reply("200 OK", "", "<html>Sign in</html>")),
        ("no hours", reply("200 OK", "", &forecast(&[]))),
        ("less than it says", cut),
        (
            "no gzip",
            reply("200 OK", "Content-Encoding: gzip\n", &text),
        ),
        ("too long", reply("200 OK", "", &long)),
        ("too long when unpacked", packed(&long)?),
        // The home goes on only to an address with `https`.
        ("another address", reply("302 Found", &to, "")),
        ("no address", reply("302 Found", "", "")),
        ("nonsense", b"nonsense\r\n\r\n".to_vec()),
        ("nothing", Vec::new()),
    ];
    for (name, answer) in answers {
        let server = Server::new(|_| good("fog")).await?;
        let rig = Rig::new(&server).await?;
        rig.until("fog").await?;
        server.answer(move |_| answer.clone());
        rig.hands.pass(minutes(70));
        server.until_asked(2).await?;
        // The first pause after that.
        next_after(&rig, &server, 5)
            .await
            .map_err(|error| format!("{name}: {error}"))?;
        assert!(server.last().contains("if-modified-since: tue"), "{name}");
        assert_eq!(rig.state(HOME), "fog", "{name}");
        rig.stop().await?;
    }
    assert_eq!(other.count(), 0);
    Ok(())
}

/// Nothing has been there yet, and the service says that nothing has changed.
#[tokio::test]
async fn nothing_new_and_nothing_old() -> TestResult {
    let server = Server::new(|_| reply("304 Not Modified", "", "")).await?;
    let rig = Rig::new(&server).await?;
    server.until_asked(1).await?;
    next_after(&rig, &server, 5).await?;
    assert_eq!(rig.state(HOME), "unavailable");
    let told = rig.forecast("daily").await.err().ok_or("it was answered")?;
    assert_ne!(told.to_string(), "");
    rig.stop().await?;
    Ok(())
}

/// Each pause is twice as long as the one before, and after an answer the first
/// one is short again.
#[tokio::test]
async fn pauses_that_grow() -> TestResult {
    let server = Server::new(|_| reply("500 Internal Server Error", "", "")).await?;
    let rig = Rig::new(&server).await?;
    server.until_asked(1).await?;
    for pause in [5, 10, 20, 40] {
        let before = server.count();
        moment().await;
        rig.hands.pass(Duration::from_secs(pause * 60 - 20));
        moment().await;
        assert_eq!(server.count(), before, "{pause}");
        rig.hands.pass(Duration::from_secs(20 + 6 * pause));
        server.until_asked(before + 1).await?;
    }
    server.answer(|_| good("fog"));
    moment().await;
    rig.hands.pass(minutes(88));
    rig.until("fog").await?;
    server.answer(|_| reply("500 Internal Server Error", "", ""));
    next_after(&rig, &server, 60).await?;
    next_after(&rig, &server, 5).await?;
    rig.stop().await?;
    Ok(())
}

/// A service that says no is left alone, also by a home that starts again.
#[tokio::test]
async fn a_service_that_says_no() -> TestResult {
    for (status, headers, pause) in [
        ("429 Too Many Requests", "", 30),
        ("429 Too Many Requests", "Retry-After: 7200\n", 120),
        ("503 Service Unavailable", "", 30),
        ("403 Forbidden", "", 24 * 60),
    ] {
        let server = Server::new(move |_| reply(status, headers, "")).await?;
        let rig = Rig::new(&server).await?;
        server.until_asked(1).await?;
        next_after(&rig, &server, pause).await?;
        let file = rig.scratch.path().join("weather-kept.json");
        until(|| kept(&file, "next") > kept(&file, "asked")).await?;
        let now = rig.home.clock().now();
        let scratch = rig.stop().await?;
        let soon = (now + minutes(pause / 2), "UTC");
        let rig = Rig::with(scratch, soon, &server, oslo()?, "[]").await?;
        moment().await;
        assert_eq!(server.count(), 2, "{status}");
        rig.hands.pass(minutes(pause / 2 + 11));
        server.until_asked(3).await?;
        rig.stop().await?;
    }
    Ok(())
}

/// A service that has trouble is not asked at each start of a home that starts
/// again and again. One that nobody got through to is: the internet may be back.
#[tokio::test]
async fn many_starts_and_a_service_with_trouble() -> TestResult {
    for answer in [
        reply("500 Internal Server Error", "", ""),
        reply("200 OK", "", "<html>Sign in</html>"),
    ] {
        let server = Server::new(move |_| answer.clone()).await?;
        let rig = Rig::new(&server).await?;
        server.until_asked(1).await?;
        let file = rig.scratch.path().join("weather-kept.json");
        until(|| kept(&file, "next") >= kept(&file, "asked") + 300).await?;
        let mut scratch = rig.stop().await?;
        for later in 1..=4 {
            let rig = again(scratch, &server, later).await?;
            moment().await;
            assert_eq!(server.count(), 1, "{later} minutes later");
            scratch = rig.stop().await?;
        }
        let rig = again(scratch, &server, 6).await?;
        server.until_asked(2).await?;
        rig.stop().await?;
    }
    let server = Server::new(|_| Vec::new()).await?;
    let rig = Rig::new(&server).await?;
    server.until_asked(1).await?;
    moment().await;
    let rig = again(rig.stop().await?, &server, 1).await?;
    server.until_asked(2).await?;
    rig.stop().await?;
    Ok(())
}

/// Something that is no forecast can hold for a while as well.
#[tokio::test]
async fn an_answer_without_a_forecast_holds() -> TestResult {
    let nothing = |minutes| reply("200 OK", &holds(MORNING, minutes), "<html>Later</html>");
    let server = Server::new(move |_| nothing(180)).await?;
    let rig = Rig::new(&server).await?;
    server.until_asked(1).await?;
    next_after(&rig, &server, 180).await?;
    server.answer(move |_| nothing(0));
    next_after(&rig, &server, 180).await?;
    // The third one in a row that has nothing, and holds no longer than that.
    next_after(&rig, &server, 20).await?;
    rig.stop().await?;
    Ok(())
}

/// A household that was refused and then says whom else the service can reach
/// does not wait for a day.
#[tokio::test]
async fn another_contact_after_a_no() -> TestResult {
    let server = Server::new(|_| reply("403 Forbidden", "", "")).await?;
    let rig = Rig::new(&server).await?;
    server.until_asked(1).await?;
    let file = rig.scratch.path().join("weather-kept.json");
    until(|| kept(&file, "next") > kept(&file, "asked")).await?;
    let rig = again(rig.stop().await?, &server, 1).await?;
    moment().await;
    assert_eq!(server.count(), 1, "the same one");
    let scratch = rig.stop().await?;
    // The next one is heard, and does not ask at each start either.
    server.answer(|_| reply("500 Internal Server Error", "", ""));
    for later in [2, 3] {
        let home = scratch.home(&TestClock::at(MORNING + minutes(later)), "UTC")?;
        let config = WeatherConfig {
            contact: Contact::new("https://home.example.org/ada")?,
            place: Some(oslo()?),
            service: server.address("/complete"),
        };
        let weather = Weather::start(config, home.clone()).await?;
        server.until_asked(2).await?;
        assert!(server.last().contains("(https://home.example.org/ada)"));
        let asked = (MORNING + minutes(2)).unix_timestamp();
        until(|| kept(&file, "asked") == asked).await?;
        moment().await;
        assert_eq!(server.count(), 2, "{later} minutes later");
        weather.stop().await;
        home.stop().await?;
    }
    Ok(())
}

/// A number in the file with what is kept.
fn kept(file: &std::path::Path, name: &str) -> i64 {
    let bytes = std::fs::read(file).unwrap_or_default();
    let kept: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
    kept[name].as_i64().unwrap_or_default()
}

/// A home that starts again.
async fn again(scratch: Scratch, server: &Server, later: u64) -> Result<Rig, TestError> {
    let start = (MORNING + minutes(later), "UTC");
    Rig::with(scratch, start, server, oslo()?, "[]").await
}

/// The weather is there at once, without internet, and nobody is asked before it
/// is time.
#[tokio::test]
async fn a_start_without_internet() -> TestResult {
    let server = Server::new(|_| good("fog")).await?;
    let rig = Rig::new(&server).await?;
    rig.until("fog").await?;
    let scratch = rig.stop().await?;
    let file = scratch.path().join("weather-kept.json");
    let mode = std::fs::metadata(&file)?.permissions().mode();
    assert_eq!(mode & 0o077, 0, "only the home reads it: {mode:o}");
    let rig = again(scratch, &server, 30).await?;
    assert_eq!(rig.state(HOME), "fog");
    moment().await;
    assert_eq!(server.count(), 1);
    rig.hands.pass(minutes(41));
    server.until_asked(2).await?;
    assert!(server.last().contains("if-modified-since: tue"));
    let scratch = rig.stop().await?;
    // When it is long over, some minutes are enough. The town starts at once.
    server.answer(|_| reply("500 Internal Server Error", "", ""));
    let rig = again(scratch, &server, 20 * 60).await?;
    assert_eq!(rig.attribute(HOME, "temperature"), 20.0);
    rig.hands.pass(minutes(2));
    server.until_asked(3).await?;
    let scratch = rig.stop().await?;
    // The clock was wrong then.
    let rig = Rig::with(
        scratch,
        (MORNING - minutes(600), "UTC"),
        &server,
        oslo()?,
        "[]",
    )
    .await?;
    assert_eq!(rig.state(HOME), "unavailable", "ten hours before it begins");
    rig.hands.pass(minutes(2));
    server.until_asked(4).await?;
    rig.stop().await?;
    Ok(())
}

/// What is kept belongs to one place, and a file that is broken is no trouble.
#[tokio::test]
async fn what_was_kept_and_is_of_no_use() -> TestResult {
    let server = Server::new(|_| good("fog")).await?;
    let rig = Rig::new(&server).await?;
    rig.until("fog").await?;
    let scratch = rig.stop().await?;
    let file = scratch.path().join("weather-kept.json");
    server.answer(|_| good("rain"));
    let start = (MORNING, "UTC");
    let rig = Rig::with(scratch, start, &server, istanbul()?, "[]").await?;
    assert_eq!(rig.state(HOME), "unavailable");
    rig.until("rainy").await?;
    let scratch = rig.stop().await?;
    std::fs::write(&file, "{\"address\": ")?;
    let scratch = {
        let rig = again(scratch, &server, 0).await?;
        assert_eq!(rig.state(HOME), "unavailable");
        rig.until("rainy").await?;
        rig.stop().await?
    };
    // What the service had said about it does not count either.
    let mut note: serde_json::Value = serde_json::from_slice(&std::fs::read(&file)?)?;
    assert!(note["modified"].is_string(), "{note}");
    note["forecast"] = "nothing".into();
    std::fs::write(&file, note.to_string())?;
    let rig = again(scratch, &server, 1).await?;
    assert_eq!(rig.state(HOME), "unavailable");
    rig.until("rainy").await?;
    assert!(!server.last().contains("if-modified"), "{}", server.last());
    rig.stop().await?;
    Ok(())
}

/// Whoever looks at the weather sees how old it is: when the service has answered
/// for the last time, also that nothing has changed. A no is no answer.
#[tokio::test]
async fn how_old_a_forecast_is() -> TestResult {
    let server = Server::new(|_| good("fog")).await?;
    let rig = Rig::new(&server).await?;
    rig.until("fog").await?;
    let shown = |rig: &Rig| {
        let shown = rig.attribute(HOME, "last_answer");
        shown.as_str().unwrap_or("none")[..13].to_owned()
    };
    assert_eq!(shown(&rig), "2027-01-05T06");
    server.answer(|_| reply("304 Not Modified", &holds(MORNING, 30), ""));
    rig.hands.pass(minutes(70));
    until(|| shown(&rig) == "2027-01-05T07").await?;
    // Eight hours in which nobody gets through, and then a no.
    server.answer(|_| reply("500 Internal Server Error", "", ""));
    rig.hands.pass(minutes(70));
    server.until_asked(3).await?;
    server.answer(|_| reply("403 Forbidden", "", ""));
    moment().await;
    rig.hands.pass(minutes(7 * 60));
    server.until_asked(4).await?;
    until(|| rig.attribute(HOME, "temperature") == 9.0).await?;
    assert_eq!(shown(&rig), "2027-01-05T07");
    let file = rig.scratch.path().join("weather-kept.json");
    until(|| kept(&file, "next") > kept(&file, "asked") + 80_000).await?;
    let scratch = rig.stop().await?;
    let rig = again(scratch, &server, 10 * 60).await?;
    assert_eq!(shown(&rig), "2027-01-05T07", "also after a restart");
    rig.stop().await?;
    Ok(())
}
