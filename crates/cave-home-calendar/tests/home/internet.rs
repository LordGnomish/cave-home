// SPDX-License-Identifier: Apache-2.0
//! A calendar that a server on this computer has.

use crate::support::{
    Rig, Scratch, Server, TestError, TestResult, bins, minutes, only, reply, text, whole_day,
};
use cave_home_calendar::home::{Address, Source};
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;
use time::macros::datetime;

const BINS: &str = "calendar.bins";
const MORNING: time::OffsetDateTime = datetime!(2027-01-05 6:00 UTC);

fn paper() -> String {
    whole_day("20270106", "Paper")
}

async fn rig(server: &Server) -> Result<Rig, TestError> {
    let config = only(bins(&server.address("/bins.ics?key=1"))?);
    Rig::new(Scratch::new()?, (MORNING, "UTC"), config, "[]").await
}

/// Everybody has a look at the clock.
async fn moment() {
    tokio::time::sleep(Duration::from_millis(60)).await;
}

/// The server hears what it has said about the calendar, and sends it again
/// only when it is another one.
#[tokio::test]
async fn a_calendar_is_sent_once() -> TestResult {
    let server = Server::new(|head| {
        if head.contains("if-none-match: \"one\"") && head.contains("if-modified-since: mon, 04") {
            reply("304 Not Modified", "", "")
        } else {
            let marks = "ETag: \"one\"\nLast-Modified: Mon, 04 Jan 2027 10:00:00 GMT\n";
            reply("200 OK", marks, &paper())
        }
    })
    .await?;
    let rig = rig(&server).await?;
    rig.until(BINS, "off", "Paper").await?;
    let first = server.last();
    assert!(
        first.starts_with("get /bins.ics?key=1 http/1.1\r\n"),
        "{first}"
    );
    assert!(first.contains("\r\nuser-agent: cave-home\r\n"), "{first}");
    assert!(first.contains("\r\naccept: text/calendar"), "{first}");
    for word in ["if-", "cookie", "referer", "from:", "authorization"] {
        assert!(!first.contains(word), "{word}: {first}");
    }
    // An hour later, and not before.
    rig.hands.pass(minutes(59));
    moment().await;
    assert_eq!(server.count(), 1);
    rig.hands.pass(minutes(1));
    server.until_asked(2).await?;
    assert!(
        server.last().contains("if-none-match: \"one\""),
        "{}",
        server.last()
    );
    let modified = "\r\nif-modified-since: mon, 04 jan 2027 10:00:00 gmt\r\n";
    assert!(server.last().contains(modified), "{}", server.last());
    moment().await;
    assert_eq!(rig.message(BINS), "Paper");
    server.answer(|_| reply("200 OK", "ETag: \"two\"\n", &whole_day("20270106", "Glass")));
    rig.hands.pass(minutes(60));
    rig.until(BINS, "off", "Glass").await?;
    rig.hands.pass(minutes(60));
    server.until_asked(4).await?;
    let last = server.last();
    assert!(last.contains("if-none-match: \"two\""), "{last}");
    assert!(
        !last.contains("if-modified-since"),
        "it has not said when: {last}"
    );
    rig.stop().await?;
    Ok(())
}

/// How often it is asked for: as the calendar wants, or as the household has
/// written down.
#[tokio::test]
async fn how_often_a_calendar_is_asked_for() -> TestResult {
    for (theirs, ours, expected) in [
        ("REFRESH-INTERVAL;VALUE=DURATION:PT3H\n", None, 180),
        ("X-PUBLISHED-TTL:PT1M\n", None, 15),
        ("REFRESH-INTERVAL:P7D\n", None, 24 * 60),
        ("REFRESH-INTERVAL:P7D\n", Some(20), 20),
    ] {
        let server = Server::new(move |_| {
            let event = "BEGIN:VEVENT\nSUMMARY:Paper\nDTSTART:20270106\nEND:VEVENT";
            reply("200 OK", "", &text(&format!("{theirs}{event}")))
        })
        .await?;
        let mut calendar = bins(&server.address("/"))?;
        if let Source::Internet { every, .. } = &mut calendar.source {
            *every = ours.map(minutes);
        }
        let rig = Rig::new(Scratch::new()?, (MORNING, "UTC"), only(calendar), "[]").await?;
        rig.until(BINS, "off", "Paper").await?;
        moment().await;
        rig.hands.pass(Duration::from_secs(expected * 60 - 20));
        moment().await;
        assert_eq!(server.count(), 1, "{theirs}");
        rig.hands.pass(Duration::from_secs(20));
        server.until_asked(2).await?;
        rig.stop().await?;
    }
    Ok(())
}

/// Whatever the server does, the home goes by the last good calendar.
#[tokio::test]
async fn a_server_with_trouble() -> TestResult {
    let server = Server::new(|_| reply("200 OK", "ETag: \"one\"\n", &paper())).await?;
    let rig = rig(&server).await?;
    rig.until(BINS, "off", "Paper").await?;
    let half = paper()[..70].to_owned();
    let long = " ".repeat(11 * 1024 * 1024);
    let answers: Vec<Vec<u8>> = vec![
        reply("500 Internal Server Error", "", "oh"),
        reply("404 Not Found", "", ""),
        reply("401 Unauthorized", "", ""),
        reply("200 OK", "ETag: \"x\"\n", "<html>Sign in</html>"),
        reply("200 OK", "ETag: \"x\"\n", &half),
        // It says more than it sends, and it sends more than anybody reads.
        b"HTTP/1.1 200 OK\r\ncontent-length: 900\r\n\r\nBEGIN:VCALENDAR\r\n".to_vec(),
        b"HTTP/1.1 200 OK\r\ncontent-length: 99999999999\r\n\r\nBEGIN:VCALENDAR\r\n".to_vec(),
        format!("HTTP/1.1 200 OK\r\n\r\nBEGIN:VCALENDAR\r\n{long}").into_bytes(),
        b"nonsense\r\n\r\n".to_vec(),
        Vec::new(),
    ];
    let mut asked = 1;
    for answer in answers {
        let shown = String::from_utf8_lossy(&answer[..answer.len().min(60)]).into_owned();
        server.answer(move |_| answer.clone());
        rig.hands.pass(minutes(24 * 60));
        asked += 1;
        server
            .until_asked(asked)
            .await
            .map_err(|error| format!("{shown}: {error}"))?;
        assert!(server.last().contains("if-none-match: \"one\""), "{shown}");
        moment().await;
        rig.hands.set(MORNING);
        assert_eq!(rig.message(BINS), "Paper", "{shown}");
    }
    server.answer(|_| reply("200 OK", "", &whole_day("20270106", "Glass")));
    rig.hands.pass(minutes(24 * 60));
    rig.hands.set(MORNING);
    rig.until(BINS, "off", "Glass").await?;
    rig.stop().await?;
    Ok(())
}

/// Nobody reads on when a server sends more than any calendar has.
#[tokio::test]
async fn a_server_that_sends_and_sends() -> TestResult {
    let long = format!("HTTP/1.1 200 OK\r\n\r\n{}", " ".repeat(40 * 1024 * 1024));
    let server = Server::new(move |_| long.clone().into_bytes()).await?;
    let rig = rig(&server).await?;
    crate::support::until(|| server.cut_off.load(Ordering::Relaxed) == 1).await?;
    rig.stop().await?;
    Ok(())
}

/// Each pause is twice as long as the one before, and at least as long as the
/// server wants.
#[tokio::test]
async fn pauses_that_grow() -> TestResult {
    let server = Server::new(|_| reply("500 Internal Server Error", "", "")).await?;
    let rig = rig(&server).await?;
    server.until_asked(1).await?;
    assert_eq!(rig.state(BINS), "unavailable");
    let mut asked = 1;
    for pause in [5, 10, 20, 40] {
        moment().await;
        rig.hands.pass(Duration::from_secs(pause * 60 - 20));
        moment().await;
        assert_eq!(server.count(), asked, "{pause}");
        rig.hands.pass(Duration::from_secs(20));
        asked += 1;
        server.until_asked(asked).await?;
    }
    server.answer(|_| reply("503 Service Unavailable", "Retry-After: 36000\n", ""));
    moment().await;
    rig.hands.pass(minutes(80));
    server.until_asked(asked + 1).await?;
    server.answer(|_| reply("200 OK", "", &whole_day("20270108", "Paper")));
    moment().await;
    rig.hands.pass(minutes(599));
    moment().await;
    assert_eq!(server.count(), asked + 1, "ten hours");
    rig.hands.pass(minutes(1));
    rig.until(BINS, "off", "Paper").await?;
    // After an answer it is an hour again, and then five minutes.
    server.answer(|_| reply("500 Internal Server Error", "", ""));
    moment().await;
    rig.hands.pass(minutes(60));
    server.until_asked(asked + 3).await?;
    moment().await;
    rig.hands.pass(minutes(5));
    server.until_asked(asked + 4).await?;
    rig.stop().await?;
    Ok(())
}

/// A server can send the home on only to an address with `https`. The one here
/// has none, so nobody is asked a second time.
#[tokio::test]
async fn nobody_goes_on_without_protection() -> TestResult {
    let other = Server::new(|_| reply("200 OK", "", &paper())).await?;
    let to = other.address("/bins.ics");
    let server = Server::new(move |_| reply("302 Found", &format!("Location: {to}\n"), "")).await?;
    let rig = rig(&server).await?;
    server.until_asked(1).await?;
    moment().await;
    assert_eq!(
        (rig.state(BINS).as_str(), other.count()),
        ("unavailable", 0)
    );
    rig.stop().await?;
    Ok(())
}

#[tokio::test]
async fn a_calendar_with_a_password() -> TestResult {
    let server = Server::new(|head| {
        // `ayşe` and `geheim`, in the form of RFC 7617 and small letters.
        if head.contains("authorization: basic yxnfn2u6z2vozwlt") {
            reply("200 OK", "", &paper())
        } else {
            reply("401 Unauthorized", "", "")
        }
    })
    .await?;
    let mut calendar = bins(&server.address("/"))?;
    let address = Address::new(&server.address("/"))?.with_sign_in("ayşe", "geheim");
    calendar.source = Source::Internet {
        address,
        every: None,
    };
    let rig = Rig::new(Scratch::new()?, (MORNING, "UTC"), only(calendar), "[]").await?;
    rig.until(BINS, "off", "Paper").await?;
    rig.stop().await?;
    Ok(())
}

/// A home that starts without internet has its calendars, and one that starts
/// again soon does not ask.
#[tokio::test]
async fn a_start_without_internet() -> TestResult {
    let server = Server::new(|_| reply("200 OK", "ETag: \"one\"\n", &paper())).await?;
    let config = only(bins(&server.address("/bins.ics?key=geheim"))?);
    let rig = Rig::new(Scratch::new()?, (MORNING, "UTC"), config.clone(), "[]").await?;
    rig.until(BINS, "off", "Paper").await?;
    let scratch = rig.stop().await?;

    let soon = (MORNING + Duration::from_secs(600), "UTC");
    let rig = Rig::new(scratch, soon, config.clone(), "[]").await?;
    assert_eq!(
        (rig.state(BINS).as_str(), rig.message(BINS).as_str()),
        ("off", "Paper")
    );
    moment().await;
    assert_eq!(server.count(), 1, "it has asked ten minutes ago");
    rig.hands.pass(minutes(50));
    server.until_asked(2).await?;
    assert!(
        server.last().contains("if-none-match: \"one\""),
        "{}",
        server.last()
    );
    let scratch = rig.stop().await?;

    // Nobody but the home reads what is kept, and it does not say from where.
    let folder = scratch.path().join("calendars-kept");
    let mut names = Vec::new();
    for file in std::fs::read_dir(&folder)? {
        let file = file?;
        assert_eq!(file.metadata()?.permissions().mode() & 0o777, 0o600);
        let content = std::fs::read_to_string(file.path())?;
        assert!(
            !content.contains("geheim") && !content.contains("127.0.0.1"),
            "{content}"
        );
        names.push(PathBuf::from(file.file_name()));
    }
    names.sort();
    assert_eq!(
        names,
        [PathBuf::from("bins.ics"), PathBuf::from("bins.json")]
    );

    drop(server);
    let later = (datetime!(2027-01-05 23:00 UTC), "UTC");
    let rig = Rig::new(scratch, later, config, "[]").await?;
    assert_eq!(rig.message(BINS), "Paper");
    rig.hands.pass(minutes(61));
    rig.until(BINS, "on", "Paper").await?;
    let scratch = rig.stop().await?;

    // With another address it is another calendar, and one that is taken out
    // of the home leaves nothing behind.
    let server = Server::new(|_| reply("500 Internal Server Error", "", "")).await?;
    let other = only(bins(&server.address("/other"))?);
    let rig = Rig::new(scratch, later, other, "[]").await?;
    assert_eq!(rig.state(BINS), "unavailable");
    let scratch = rig.stop().await?;
    let nothing = cave_home_calendar::home::CalendarsConfig::default();
    let rig = Rig::new(scratch, later, nothing, "[]").await?;
    assert_eq!(rig.state(BINS), "none");
    assert_eq!(std::fs::read_dir(&folder)?.count(), 0);
    rig.stop().await?;
    Ok(())
}

/// Somebody has changed the file that is kept, or the disk has: it is asked for
/// as if there were none.
#[tokio::test]
async fn what_is_kept_is_not_what_was_sent() -> TestResult {
    let server = Server::new(|_| reply("200 OK", "ETag: \"one\"\n", &paper())).await?;
    let config = only(bins(&server.address("/"))?);
    let rig = Rig::new(Scratch::new()?, (MORNING, "UTC"), config.clone(), "[]").await?;
    rig.until(BINS, "off", "Paper").await?;
    let scratch = rig.stop().await?;
    // Half of it, and a whole one that nobody has sent.
    let mut scratch = scratch;
    let kept = scratch.path().join("calendars-kept/bins.ics");
    for (count, other) in [(2, "BEGIN:VCAL"), (3, &whole_day("20270106", "Glass"))] {
        std::fs::write(&kept, other)?;
        let rig = Rig::new(scratch, (MORNING, "UTC"), config.clone(), "[]").await?;
        server.until_asked(count).await?;
        let last = server.last();
        assert!(!last.contains("if-none-match"), "{last}");
        rig.until(BINS, "off", "Paper").await?;
        scratch = rig.stop().await?;
    }
    Ok(())
}

/// The disk does not take the second calendar, and the server says that nothing
/// has changed since. A home that starts then has the first one, and does not
/// say that it is the second.
#[tokio::test]
async fn a_disk_that_does_not_take_a_calendar() -> TestResult {
    let two = |head: &str| {
        if head.contains("if-none-match: \"two\"") {
            reply("304 Not Modified", "", "")
        } else {
            reply("200 OK", "ETag: \"two\"\n", &whole_day("20270106", "Glass"))
        }
    };
    let server = Server::new(|_| reply("200 OK", "ETag: \"one\"\n", &paper())).await?;
    let config = only(bins(&server.address("/bins.ics"))?);
    let rig = Rig::new(Scratch::new()?, (MORNING, "UTC"), config.clone(), "[]").await?;
    rig.until(BINS, "off", "Paper").await?;
    let kept = rig.scratch.path().join("calendars-kept");
    crate::support::until(|| kept.join("bins.json").exists()).await?;
    // Whoever writes a file there finds that it is a folder.
    std::fs::create_dir(kept.join("bins.new"))?;
    server.answer(two);
    rig.hands.pass(minutes(60));
    rig.until(BINS, "off", "Glass").await?;
    moment().await;
    std::fs::remove_dir(kept.join("bins.new"))?;
    rig.hands.pass(minutes(60));
    server.until_asked(3).await?;
    moment().await;
    let scratch = rig.stop().await?;
    let later = (MORNING + Duration::from_secs(3 * 3600), "UTC");
    let rig = Rig::new(scratch, later, config, "[]").await?;
    assert_eq!(rig.message(BINS), "Glass", "it was sent again, and kept");
    rig.stop().await?;
    Ok(())
}
