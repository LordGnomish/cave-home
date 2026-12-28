// SPDX-License-Identifier: Apache-2.0
//! The other ways out of the home, and the word that wakes an iPhone.

use crate::others::{
    HANGS_UP, HOLD, HOLDS, Mail, NO_GOODBYE, NO_SIGN_IN, SILENCE, WORKS, Web, acceptor, log,
};
use crate::support::{Hub, Scratch, TestError, TestResult, at_most, json, texts, wide, within};
use cave_home_notify::{Limits, SECRETS_FILE, Settings};
use reqwest::Method;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::time::Duration;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc2822;
use tokio::io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

/// Limits with which the next attempt comes soon.
fn soon() -> Limits {
    Limits {
        first_pause: Duration::from_millis(50),
        ..wide()
    }
}

/// Anna and Ben, and the way `name` for Ben with `fields`.
fn with_way(name: &str, fields: &str) -> String {
    format!(
        "people:\n  - name: Anna\n  - name: Ben\n    also: {name}\nother_ways:\n  - name: \
         {name}\n{fields}"
    )
}

async fn hub(scratch: Scratch, name: &str, fields: &str) -> Result<Hub, TestError> {
    log();
    Hub::start(scratch, &with_way(name, fields), soon()).await
}

async fn tell(hub: &Hub, service: &str, data: Value) -> TestResult {
    let services = hub.home.services();
    services
        .call("notify", service, Some(data), None, false)
        .await?;
    Ok(())
}

/// Have messages with these words, about the same thing, wait for the way `name`
/// before the hub starts.
fn waiting(scratch: &Scratch, name: &str, texts: &[&str]) -> std::io::Result<()> {
    let lines = texts.iter().enumerate().map(|(number, text)| {
        let message = json!({
            "id": format!("{number:012}"), "time": 1, "event": "message", "topic": "ben",
            "message": text, "sequence_id": "door",
        });
        json!({ "added": { "until": u32::MAX, "message": message } }).to_string() + "\n"
    });
    let lines: String = lines.collect();
    scratch.write(&format!("notifications-outbox-{name}.jsonl"), &lines)
}

/// Wait until a request with `word` comes.
async fn comes(web: &mut Web, word: &str) -> TestResult {
    within(async {
        while !web.next().await?.body.contains(word) {}
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn a_web_address_hears_of_a_message() -> TestResult {
    let mut web = Web::new(&[]).await?;
    let scratch = Scratch::new()?;
    scratch.write(SECRETS_FILE, "board: \"a secret\"\n")?;
    let fields = format!(
        "    type: webhook\n    address: http://{}/hook?a=1\n",
        web.address
    );
    let hub = hub(scratch, "board", &fields).await?;
    tell(&hub, "anna", json!({ "message": "not for Ben" })).await?;
    let data = json!({
        "title": "Cellar", "message": "It is wet",
        "data": { "priority": 5, "actions": [
            { "action": "OK", "title": "I go" },
            { "action": "URI", "title": "Look", "uri": "https://example.org" },
        ] },
    });
    tell(&hub, "ben", data).await?;
    let request = web.next().await?;
    assert!(request.head.starts_with("POST /hook?a=1 HTTP/1.1\r\n"));
    assert_eq!(request.header("Content-Type"), Some("application/json"));
    assert_eq!(request.header("Authorization"), Some("Bearer a secret"));
    let said: Value = serde_json::from_str(&request.body)?;
    assert_eq!(said["topic"], "ben");
    assert_eq!(said["title"], "Cellar");
    assert_eq!(said["message"], "It is wet");
    assert_eq!(said["priority"], 5);
    // What answers for Ben stays at home.
    let buttons = said["actions"].as_array().ok_or("no buttons")?;
    assert_eq!(buttons.len(), 1);
    assert_eq!(buttons[0]["label"], "Look");
    Ok(())
}

/// Ways with their kind and address, whether they have a password, and whether there
/// is something to say about them.
const WAYS_OUT: [(&str, &str, &str, bool, bool); 25] = [
    (
        "clear_a",
        "webhook",
        "http://example.net/hook/b7",
        true,
        true,
    ),
    ("clear_b", "ntfy", "http://198.51.100.7/cabin", true, true),
    ("clear_c", "webhook", "http://[2001:db8::7]/", true, true),
    ("clear_d", "webhook", "https://example.net/", true, false),
    ("clear_e", "webhook", "http://example.net/", false, true),
    ("clear_f", "webhook", "http://192.168.7.7/", true, false),
    ("clear_g", "ntfy", "http://10.7.7.7/cabin", true, false),
    ("clear_h", "webhook", "http://[fd00::7]/", true, false),
    (
        "clear_i",
        "webhook",
        "http://board.local:8080/",
        true,
        false,
    ),
    ("clear_j", "webhook", "http://board/", true, false),
    ("clear_k", "webhook", "http://127.0.0.1/", true, false),
    ("clear_l", "webhook", "http://local/", true, false),
    (
        "clear_o",
        "webhook",
        "http://nas.fritz.box:8080/hook",
        true,
        false,
    ),
    ("clear_p", "webhook", "http://nas.home.arpa/", true, false),
    ("clear_q", "webhook", "http://nas.internal/", true, false),
    ("clear_r", "webhook", "http://NAS.LAN/", true, false),
    (
        "clear_s",
        "webhook",
        "http://[::ffff:192.168.7.7]/",
        true,
        false,
    ),
    (
        "clear_t",
        "webhook",
        "http://[::ffff:198.51.100.7]/",
        true,
        true,
    ),
    ("clear_u", "webhook", "http://notfritz.box/", true, true),
    ("clear_w", "webhook", "http://board.box/", true, true),
    (
        "clear_x",
        "webhook",
        "http://example.com/board.lan",
        true,
        true,
    ),
    ("clear_y", "webhook", "http://board.lan./", true, false),
    (
        "clear_v",
        "webhook",
        "http://fritz.box.example.com/",
        true,
        true,
    ),
    ("clear_m", "webhook", "http://172.32.0.1/", true, true),
    (
        "clear_n",
        "webhook",
        "http://notlocal.example.com/",
        true,
        true,
    ),
];

/// What leaves the home without encryption is worth a line in the log, and a password
/// is named in it. In the home there is nothing to say.
#[tokio::test]
async fn a_way_without_encryption_is_named() -> TestResult {
    log();
    let scratch = Scratch::new()?;
    let mut settings = "people:\n  - name: Anna\nother_ways:\n".to_owned();
    let mut secrets = String::new();
    for (name, kind, address, has_secret, _) in WAYS_OUT {
        writeln!(
            settings,
            "  - name: {name}\n    type: {kind}\n    address: {address}"
        )?;
        if has_secret {
            writeln!(secrets, "{name}: b7b7b7")?;
        }
    }
    scratch.write(SECRETS_FILE, &secrets)?;
    let hub = Hub::start(scratch, &settings, wide()).await?;
    let read = Settings::read(hub.scratch.path())?.ok_or("no settings")?;
    let remarks = read.remarks();
    for (name, _, address, has_secret, is_told) in WAYS_OUT {
        let name = format!("`{name}`");
        for (place, lines) in [
            ("log", log().about(&name)),
            (
                "remarks",
                remarks
                    .iter()
                    .filter(|it| it.contains(&name))
                    .cloned()
                    .collect(),
            ),
        ] {
            assert_eq!(
                lines.len(),
                usize::from(is_told),
                "{place}: {address}: {lines:?}"
            );
            let names_it = lines.iter().any(|line| line.contains("password"));
            assert_eq!(names_it, is_told && has_secret, "{lines:?}");
            // Neither the password nor what an address may have of one.
            assert!(!lines.concat().contains("b7"), "{lines:?}");
        }
    }
    Ok(())
}

/// The question whether somebody means it is for the phone in their hand.
#[tokio::test]
async fn a_question_stays_on_the_phone() -> TestResult {
    let mut web = Web::new(&[]).await?;
    let fields = format!("    type: webhook\n    address: http://{}/\n", web.address);
    let hub = hub(Scratch::new()?, "asked", &fields).await?;
    let button = json!({ "action": "OPEN", "title": "Open", "authenticationRequired": true });
    let data = json!({ "message": "Somebody rings", "data": { "actions": [button] } });
    tell(&hub, "ben", data).await?;
    assert!(web.next().await?.body.contains("Somebody rings"));
    let message = hub.poll("ben", "/ben/json?poll=1").await?.remove(0);
    let secret = message["actions"][0]["body"].as_str().unwrap_or_default();
    let press = hub.http.post(hub.url("/v1/answer")).body(secret.to_owned());
    json(press).await?;
    assert_eq!(hub.poll("ben", "/ben/json?poll=1").await?.len(), 2);
    tell(&hub, "ben", json!({ "message": "next" })).await?;
    let sent = web.next().await?.body;
    assert!(sent.contains("\"next\""), "{sent}");
    Ok(())
}

/// Two homes: what one says, the other one shows.
#[tokio::test]
async fn another_server_for_the_app() -> TestResult {
    let cabin = Hub::new().await?;
    let mut phone = cabin.stream("anna", "/doorbell/json").await?;
    let scratch = Scratch::new()?;
    scratch.write(SECRETS_FILE, &format!("cabin: {}\n", cabin.token("gate")?))?;
    let fields = format!("    type: ntfy\n    address: {}\n", cabin.url("/doorbell"));
    let hub = hub(scratch, "cabin", &fields).await?;
    let data = json!({
        "title": "Kapı", "message": "Somebody rang",
        "data": { "tag": "bell", "priority": "high", "url": "https://example.org" },
    });
    tell(&hub, "family", data).await?;
    let message = phone.message().await?;
    assert_eq!(message["topic"], "doorbell");
    assert_eq!(message["title"], "Kapı");
    assert_eq!(message["message"], "Somebody rang");
    assert_eq!(message["priority"], 4);
    assert_eq!(message["sequence_id"], "bell");
    assert_eq!(message["click"], "https://example.org");
    Ok(())
}

#[tokio::test]
async fn an_email_over_tls() -> TestResult {
    for (name, starttls) in [("letters", false), ("letters_later", true)] {
        let scratch = Scratch::new()?;
        let mut mail = Mail::new(&scratch, starttls, &[]).await?;
        scratch.write(SECRETS_FILE, &format!("{name}: pass word\n"))?;
        let fields = format!(
            "    type: email\n    server: 127.0.0.1\n    port: {}\n    encryption: {}\n    user: \
             hub\n    from: Our home <hub@example.org>\n    to: ben@example.net\n    certificate: \
             {}\n",
            mail.address.port(),
            if starttls { "starttls" } else { "tls" },
            scratch.path().join("certificate.pem").display(),
        );
        let hub = hub(scratch, name, &fields).await?;
        let data = json!({
            "title": "Bodrum\r\nBcc: eve@example.net", "message": "Çok ıslak",
            "data": { "url": "https://example.org/cellar" },
        });
        tell(&hub, "ben", data).await?;
        let letter = mail.next().await?;
        let sign_in = Some(("hub".to_owned(), "pass word".to_owned()));
        assert_eq!(letter.sign_in, sign_in);
        assert!(letter.from.starts_with("<hub@example.org>"));
        assert!(letter.to.starts_with("<ben@example.net>"));
        // A title is a title, whatever is in it.
        assert!(!letter.text.contains("\nBcc:"), "{}", letter.text);
        assert!(letter.text.contains("\nSubject: "), "{}", letter.text);
        assert!(letter.text.contains("charset=utf-8"), "{}", letter.text);
        // As mail writes letters that others may not know (RFC 2045), in lines
        // of 76.
        let text = letter.text.replace("=\r\n", "");
        assert!(text.contains("\r\n=C3=87ok =C4=B1slak\r\n"), "{text}");
        assert!(text.contains("\r\nhttps://example.org/cellar"), "{text}");
        assert!(letter.text.contains("Message-ID: <"), "{}", letter.text);
        hub.stop().await?;
    }
    Ok(())
}

/// Nothing is said to a mail server that could be somebody else.
#[tokio::test]
async fn an_email_needs_a_certificate_that_is_known() -> TestResult {
    let scratch = Scratch::new()?;
    let mut mail = Mail::new(&scratch, false, &[]).await?;
    let fields = format!(
        "    type: email\n    server: 127.0.0.1\n    port: {}\n    from: a@example.org\n    to: \
         b@example.org\n",
        mail.address.port()
    );
    let hub = hub(scratch, "stranger", &fields).await?;
    tell(&hub, "ben", json!({ "message": "a" })).await?;
    let line = log().line("`stranger`", "certificate").await?;
    assert!(line.contains("messages by"), "{line}");
    assert!(mail.letters.try_recv().is_err());
    Ok(())
}

/// Without encryption nothing is said either, also if the server offers none.
#[tokio::test]
async fn an_email_needs_encryption() -> TestResult {
    let mut mail = Mail::without_tls().await?;
    let fields = format!(
        "    type: email\n    server: 127.0.0.1\n    port: {}\n    encryption: starttls\n    \
         from: a@example.org\n    to: b@example.org\n",
        mail.address.port()
    );
    let hub = hub(Scratch::new()?, "open", &fields).await?;
    tell(&hub, "ben", json!({ "message": "a" })).await?;
    let line = log().line("`open`", "encryption").await?;
    assert!(line.contains("messages by"), "{line}");
    assert!(mail.letters.try_recv().is_err());
    Ok(())
}

/// A message goes to the address in the file and to no other.
#[tokio::test]
async fn a_message_follows_nobody_elsewhere() -> TestResult {
    let mut other = Web::new(&[]).await?;
    let elsewhere = format!("307 Elsewhere\r\nLocation: http://{}/", other.address);
    let mut web = Web::new(&[elsewhere.as_str()]).await?;
    let fields = format!("    type: webhook\n    address: http://{}/\n", web.address);
    let hub = hub(Scratch::new()?, "moved", &fields).await?;
    tell(&hub, "ben", json!({ "message": "a" })).await?;
    web.next().await?;
    log().line("`moved`", "check the address").await?;
    assert!(other.requests.try_recv().is_err());
    Ok(())
}

/// A server that is down is asked less and less often.
#[tokio::test]
async fn the_pauses_grow() -> TestResult {
    log();
    for status in ["503 Down", "429 Slowly"] {
        let mut web = Web::new(&[status; 4]).await?;
        let fields = format!("    type: webhook\n    address: http://{}/\n", web.address);
        let limits = Limits {
            first_pause: Duration::from_millis(100),
            ..wide()
        };
        let hub = Hub::with(&with_way("down", &fields), limits).await?;
        tell(&hub, "ben", json!({ "message": "a" })).await?;
        let mut times = Vec::new();
        for _ in 0..5 {
            times.push(web.next().await?.at);
        }
        for (pair, pause) in times.windows(2).zip([100, 200, 400, 800]) {
            let waited = pair[1] - pair[0];
            assert!(
                waited >= Duration::from_millis(pause),
                "{status}: {waited:?}"
            );
        }
    }
    Ok(())
}

/// While the internet is away for long, the newest messages are kept.
#[tokio::test]
async fn so_many_messages_wait() -> TestResult {
    let scratch = Scratch::new()?;
    let mut lines = String::new();
    for number in 0..200 {
        let message = json!({
            "id": format!("{number:012}"), "time": 1, "event": "message", "topic": "ben",
            "message": number.to_string(),
        });
        let line = json!({ "added": { "until": u32::MAX, "message": message } });
        lines += &line.to_string();
        lines.push('\n');
    }
    scratch.write("notifications-outbox-full.jsonl", &lines)?;
    // Somebody else's way, from before.
    scratch.write("notifications-outbox-gone.jsonl", &lines)?;
    let mut web = Web::new(&["500 Down"]).await?;
    let fields = format!("    type: webhook\n    address: http://{}/\n", web.address);
    log();
    let limits = Limits {
        first_pause: Duration::from_secs(1),
        ..wide()
    };
    let hub = Hub::start(scratch, &with_way("full", &fields), limits).await?;
    assert!(
        !hub.scratch
            .path()
            .join("notifications-outbox-gone.jsonl")
            .exists()
    );
    assert!(web.next().await?.body.contains("\"0\""));
    tell(&hub, "ben", json!({ "message": "new" })).await?;
    log().line("`full`", "more than 200").await?;
    for number in 1..200 {
        let body: Value = serde_json::from_str(&web.next().await?.body)?;
        assert_eq!(body["message"], number.to_string());
    }
    assert!(web.next().await?.body.contains("new"));
    Ok(())
}

/// What does not work now is tried again, and said once.
#[tokio::test]
async fn a_message_is_tried_again() -> TestResult {
    let statuses = ["429 Slowly", "429 Slowly", "429 Slowly", "200 OK"];
    let mut web = Web::new(&statuses).await?;
    let fields = format!("    type: webhook\n    address: http://{}/\n", web.address);
    let hub = hub(Scratch::new()?, "busy", &fields).await?;
    for text in ["one", "two"] {
        tell(&hub, "ben", json!({ "message": text })).await?;
    }
    let mut said = Vec::new();
    for _ in 0..5 {
        said.push(serde_json::from_str(&web.next().await?.body)?);
    }
    // One after the other: the second one waits for the first.
    assert_eq!(texts(&said), ["one", "one", "one", "one", "two"]);
    log().line("`busy`", "go out again").await?;
    assert_eq!(
        log().about("`busy`").len(),
        2,
        "{:?}",
        log().about("`busy`")
    );
    Ok(())
}

/// A message that a server cannot digest does not hold up the others.
#[tokio::test]
async fn a_message_that_a_server_chokes_on_goes_behind_the_others() -> TestResult {
    let mut web = Web::with(|request| {
        let is_bad = request.body.contains("poison");
        if is_bad { "500 Broken" } else { "200 OK" }.to_owned()
    })
    .await?;
    let fields = format!("    type: webhook\n    address: http://{}/\n", web.address);
    let hub = hub(Scratch::new()?, "choosy", &fields).await?;
    for text in ["poison", "fire", "water"] {
        tell(&hub, "ben", json!({ "message": text })).await?;
    }
    let mut said: Vec<Value> = Vec::new();
    while !texts(&said).contains(&"water") || texts(&said).last() != Some(&"poison") {
        said.push(serde_json::from_str(&web.next().await?.body)?);
        assert!(said.len() < 50, "{said:?}");
    }
    let good: Vec<&str> = texts(&said)
        .into_iter()
        .filter(|it| *it != "poison")
        .collect();
    assert_eq!(good, ["fire", "water"]);
    // It is tried again, and that is said once.
    let mut again = 0;
    while again < 2 {
        again += usize::from(web.next().await?.body.contains("poison"));
    }
    assert_eq!(
        log().about("`choosy`").len(),
        1,
        "{:?}",
        log().about("`choosy`")
    );
    Ok(())
}

/// Whoever takes a message and does not answer, as a small script does that ends
/// with an error, has trouble with this one.
#[tokio::test]
async fn a_message_without_an_answer_goes_behind_the_others() -> TestResult {
    for trouble in [HANGS_UP, SILENCE] {
        let mut web = Web::with(move |request| {
            let is_bad = request.body.contains("poison");
            if is_bad { trouble } else { "200 OK" }.to_owned()
        })
        .await?;
        let fields = format!("    type: webhook\n    address: http://{}/\n", web.address);
        let limits = Limits {
            first_pause: Duration::from_millis(500),
            delivery_patience: Duration::from_millis(500),
            ..wide()
        };
        // Both are there before the first try.
        let scratch = Scratch::new()?;
        waiting(&scratch, "script", &["poison", "fire"])?;
        log();
        let _hub = Hub::start(scratch, &with_way("script", &fields), limits).await?;
        for text in ["poison", "fire", "poison"] {
            let body = web.next().await?.body;
            assert!(body.contains(text), "{trouble}: {body}");
        }
    }
    Ok(())
}

/// Messages that are never taken do not make the others wait for longer.
#[tokio::test]
async fn each_message_has_pauses_of_its_own() -> TestResult {
    for trouble in ["502 Later", HANGS_UP, "429 Slowly"] {
        let mut is_first = true;
        let mut web = Web::with(move |request| {
            let status = if request.body.contains("poison") {
                "500 Broken"
            } else if std::mem::take(&mut is_first) {
                trouble
            } else {
                "200 OK"
            };
            status.to_owned()
        })
        .await?;
        let fields = format!("    type: webhook\n    address: http://{}/\n", web.address);
        let hub = hub(Scratch::new()?, "patient", &fields).await?;
        for number in 0..3 {
            tell(
                &hub,
                "ben",
                json!({ "message": format!("poison {number}") }),
            )
            .await?;
        }
        // Each of them has to wait for 800 milliseconds and more by then.
        for _ in 0..15 {
            web.next().await?;
        }
        tell(&hub, "ben", json!({ "message": "fire" })).await?;
        comes(&mut web, "fire").await?;
        at_most(Duration::from_millis(700), comes(&mut web, "fire")).await??;
    }
    Ok(())
}

/// The pauses for all of them begin small again after any other answer.
#[tokio::test]
async fn the_pauses_for_all_begin_again() -> TestResult {
    for answer in ["200 OK", "500 Broken", "403 No"] {
        let slowly = "429 Slowly";
        let statuses = [slowly, slowly, slowly, slowly, slowly, answer, slowly];
        let mut web = Web::new(&statuses).await?;
        let fields = format!("    type: webhook\n    address: http://{}/\n", web.address);
        let hub = hub(Scratch::new()?, "again", &fields).await?;
        for text in ["one", "two"] {
            tell(&hub, "ben", json!({ "message": text })).await?;
        }
        for _ in 0..statuses.len() {
            web.next().await?;
        }
        // It was at 1600 milliseconds.
        let next = at_most(Duration::from_millis(800), web.next()).await??;
        assert!(next.body.contains("two"), "{answer}");
    }
    Ok(())
}

/// Who is new does not wait until it is the turn of one that was tried.
#[tokio::test]
async fn a_new_message_goes_out_at_once() -> TestResult {
    let mut web = Web::with(|request| {
        let is_bad = request.body.contains("poison");
        if is_bad { "500 Broken" } else { "200 OK" }.to_owned()
    })
    .await?;
    let fields = format!("    type: webhook\n    address: http://{}/\n", web.address);
    let hub = hub(Scratch::new()?, "prompt", &fields).await?;
    tell(&hub, "ben", json!({ "message": "poison" })).await?;
    for _ in 0..7 {
        web.next().await?;
    }
    // The next try is after 3200 milliseconds, and the way has gone to sleep.
    sleep(Duration::from_millis(300)).await;
    tell(&hub, "ben", json!({ "message": "fire" })).await?;
    let next = at_most(Duration::from_millis(1600), web.next()).await??;
    assert!(next.body.contains("fire"));
    Ok(())
}

/// Whoever does not even take the connection is away, however long that takes to
/// find out.
#[tokio::test]
async fn a_server_that_takes_no_connection_is_away() -> TestResult {
    let socket = TcpSocket::new_v4()?;
    socket.bind(SocketAddr::from(([127, 0, 0, 1], 0)))?;
    let listener = socket.listen(1)?;
    let address = listener.local_addr()?;
    // Nobody takes these, and there is no place for more.
    let mut open = Vec::new();
    let short = Duration::from_millis(300);
    while let Ok(stream) = timeout(short, TcpStream::connect(address)).await {
        open.push(stream?);
        assert!(open.len() < 20);
    }
    let fields = format!("    type: webhook\n    address: http://{address}/\n");
    let limits = Limits {
        delivery_patience: Duration::from_millis(500),
        ..soon()
    };
    log();
    let hub = Hub::with(&with_way("full_house", &fields), limits).await?;
    tell(&hub, "ben", json!({ "message": "a" })).await?;
    let line = log().line("`full_house`", "have to wait").await?;
    assert!(line.contains("cannot be reached"), "{line}");
    Ok(())
}

/// A connection from before may lead nowhere, so there is a new one each time.
#[tokio::test]
async fn each_message_has_a_connection_of_its_own() -> TestResult {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let fields = format!(
        "    type: webhook\n    address: http://{}/\n",
        listener.local_addr()?
    );
    let patience = Duration::from_secs(20);
    let limits = Limits {
        delivery_patience: patience,
        ..soon()
    };
    let hub = Hub::with(&with_way("keeper", &fields), limits).await?;
    let mut open: Vec<TcpStream> = Vec::new();
    for text in ["one", "two"] {
        tell(&hub, "ben", json!({ "message": text })).await?;
        // And nothing comes on the last one but its end.
        let new = async {
            if let Some(last) = open.last_mut() {
                let came = last.read(&mut [0]).await?;
                assert_eq!(came, 0, "the last connection is used again");
            }
            listener.accept().await
        };
        let (mut stream, _) = within(new).await??;
        let mut request = Vec::new();
        while !String::from_utf8_lossy(&request).contains(text) {
            assert!(within(stream.read_buf(&mut request)).await?? > 0);
        }
        // This server would keep the connection.
        let answer = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";
        stream.write_all(answer).await?;
        open.push(stream);
        // There is time to put it aside for the next message.
        sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(open.len(), 2);
    Ok(())
}

/// The log says whether it is one message or all of them, and why.
#[tokio::test]
async fn the_log_says_what_waits() -> TestResult {
    let mut web = Web::with(|request| {
        let is_bad = request.body.contains("poison");
        if is_bad { "500 Broken" } else { "200 OK" }.to_owned()
    })
    .await?;
    let address = web.address;
    let fields = format!("    type: webhook\n    address: http://{address}/\n");
    let hub = hub(Scratch::new()?, "moody", &fields).await?;
    for text in ["poison", "fire"] {
        tell(&hub, "ben", json!({ "message": text })).await?;
    }
    comes(&mut web, "fire").await?;
    let line = log().line("`moody`", "answer 500").await?;
    assert!(line.contains("a message by `moody` has to wait"), "{line}");
    // Now it is all of them.
    drop(web);
    let line = log().line("`moody`", "cannot be reached").await?;
    assert!(line.contains("messages by `moody` have to wait"), "{line}");
    let _web = Web::at(TcpListener::bind(address).await?, &[])?;
    log().line("`moody`", "go out again").await?;
    log().line("`moody`", "takes every message again").await?;
    assert_eq!(log().about("`moody`").len(), 4);
    Ok(())
}

/// After a power cut the hub is there before the router, and what is wrong
/// besides shows up later.
#[tokio::test]
async fn a_new_reason_is_said() -> TestResult {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let address = listener.local_addr()?;
    drop(listener);
    let scratch = Scratch::new()?;
    let fields = format!("    type: webhook\n    address: https://{address}/\n");
    let hub = hub(Scratch::new()?, "power_cut", &fields).await?;
    tell(&hub, "ben", json!({ "message": "a" })).await?;
    log().line("`power_cut`", "cannot be reached").await?;
    let _web = Web::with_tls_at(TcpListener::bind(address).await?, &scratch)?;
    log().line("`power_cut`", "certificate").await?;
    assert_eq!(log().about("`power_cut`").len(), 2);
    Ok(())
}

/// A server that says how long it needs is given that time.
#[tokio::test]
async fn a_server_says_when_to_come_again() -> TestResult {
    // In seconds, or as a date, which has whole seconds only.
    let date = || {
        let date = OffsetDateTime::now_utc() + Duration::from_secs(3);
        let date = date.format(&Rfc2822).unwrap_or_default();
        date.replace("+0000", "GMT")
    };
    for (status, is_date) in [
        ("503 Later", true),
        ("429 Slowly", false),
        ("503 Later", false),
    ] {
        let mut is_first = true;
        let mut web = Web::with(move |_| {
            if !std::mem::take(&mut is_first) {
                return "200 OK".to_owned();
            }
            let wait = if is_date { date() } else { "2".to_owned() };
            format!("{status}\r\nRetry-After: {wait}")
        })
        .await?;
        let fields = format!("    type: webhook\n    address: http://{}/\n", web.address);
        let hub = hub(Scratch::new()?, "slowly", &fields).await?;
        tell(&hub, "ben", json!({ "message": "a" })).await?;
        let first = web.next().await?;
        // It means all of them.
        tell(&hub, "ben", json!({ "message": "b" })).await?;
        let again = web.next().await?;
        let waited = again.at - first.at;
        assert!(waited > Duration::from_millis(1900), "{status}: {waited:?}");
        assert!(again.body.contains("\"a\""), "{}", again.body);
    }
    Ok(())
}

/// Whoever asks for time means all of them, also in words nobody can read.
#[tokio::test]
async fn a_time_that_cannot_be_read_is_for_all() -> TestResult {
    let mut web = Web::new(&["503 Later\r\nRetry-After: soon"]).await?;
    let fields = format!("    type: webhook\n    address: http://{}/\n", web.address);
    let limits = Limits {
        first_pause: Duration::from_millis(500),
        ..wide()
    };
    let hub = Hub::with(&with_way("vague", &fields), limits).await?;
    for text in ["one", "two"] {
        tell(&hub, "ben", json!({ "message": text })).await?;
    }
    for text in ["one", "one", "two"] {
        assert!(web.next().await?.body.contains(text), "{text}");
    }
    Ok(())
}

/// The file was written anew while a message came, and has it twice.
#[tokio::test]
async fn a_message_that_is_written_twice_goes_out_once() -> TestResult {
    let scratch = Scratch::new()?;
    let message = |id: &str, text| {
        let message = json!({
            "id": id, "time": 1, "event": "message", "topic": "ben", "message": text,
        });
        json!({ "added": { "until": u32::MAX, "message": message } })
    };
    let first = message("AAAAAAAAAAAA", "one");
    let lines = format!("{first}\n{first}\n{}\n", message("BBBBBBBBBBBB", "two"));
    scratch.write("notifications-outbox-twice.jsonl", &lines)?;
    let mut web = Web::new(&[]).await?;
    let fields = format!("    type: webhook\n    address: http://{}/\n", web.address);
    let _hub = hub(scratch, "twice", &fields).await?;
    for text in ["one", "two"] {
        assert!(web.next().await?.body.contains(text), "{text}");
    }
    Ok(())
}

/// The board in the hall is there for all of them, and shows it once.
#[tokio::test]
async fn a_way_that_people_share_has_a_message_once() -> TestResult {
    let mut web = Web::new(&[]).await?;
    let settings = format!(
        "people:\n  - name: Anna\n    also: hall\n  - name: Ben\n    also: hall\nother_ways:\n  \
         - name: hall\n    type: webhook\n    address: http://{}/\n",
        web.address
    );
    let hub = Hub::with(&settings, soon()).await?;
    tell(&hub, "family", json!({ "message": "all" })).await?;
    for person in ["anna", "ben"] {
        tell(&hub, person, json!({ "message": person })).await?;
    }
    let mut said = Vec::new();
    for _ in 0..3 {
        said.push(serde_json::from_str(&web.next().await?.body)?);
    }
    assert_eq!(texts(&said), ["all", "anna", "ben"]);
    // The phones have it each.
    for person in ["anna", "ben"] {
        let all = hub.poll(person, &format!("/{person}/json?poll=1")).await?;
        assert_eq!(texts(&all), ["all", person]);
    }
    Ok(())
}

/// Whoever has to do something about it is told what it is.
#[tokio::test]
async fn a_certificate_that_is_not_known_is_said() -> TestResult {
    let scratch = Scratch::new()?;
    let web = Web::with_tls(&scratch).await?;
    let fields = format!("    type: webhook\n    address: https://{}/\n", web.address);
    let hub = hub(scratch, "unknown_tls", &fields).await?;
    tell(&hub, "ben", json!({ "message": "a" })).await?;
    log().line("`unknown_tls`", "certificate").await?;
    Ok(())
}

/// The mail server says "later" (451), or takes the letter and says nothing
/// more. It gets it a second time.
#[tokio::test]
async fn an_email_is_tried_again() -> TestResult {
    for answer in ["451 later", HANGS_UP, SILENCE] {
        let scratch = Scratch::new()?;
        let mut mail = Mail::new(&scratch, false, &[answer]).await?;
        let fields = letters(mail.address, &scratch);
        let limits = Limits {
            first_pause: Duration::from_secs(1),
            delivery_patience: Duration::from_secs(1),
            ..wide()
        };
        waiting(&scratch, "greylist", &["patience", "quick"])?;
        log();
        let _hub = Hub::start(scratch, &with_way("greylist", &fields), limits).await?;
        // The mail server may take another one, so that goes first.
        assert!(mail.next().await?.text.contains("quick"), "{answer}");
        assert!(mail.next().await?.text.contains("patience"), "{answer}");
    }
    Ok(())
}

/// Letters keep their order while the mail server is away.
#[tokio::test]
async fn letters_wait_for_the_mail_server() -> TestResult {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let address = listener.local_addr()?;
    drop(listener);
    let scratch = Scratch::new()?;
    let tls = acceptor(&scratch)?;
    let fields = letters(address, &scratch);
    let hub = hub(scratch, "post", &fields).await?;
    for text in ["one", "two"] {
        tell(&hub, "ben", json!({ "message": text })).await?;
    }
    log().line("`post`", "cannot be reached").await?;
    let mut mail = Mail::at(TcpListener::bind(address).await?, tls, false, &[])?;
    for text in ["one", "two"] {
        assert!(mail.next().await?.text.contains(text), "{text}");
    }
    Ok(())
}

/// A way for letters to the mail server at `address`.
fn letters(address: SocketAddr, scratch: &Scratch) -> String {
    format!(
        "    type: email\n    server: 127.0.0.1\n    port: {}\n    from: a@example.org\n    to: \
         b@example.org\n    certificate: {}\n",
        address.port(),
        scratch.path().join("certificate.pem").display(),
    )
}

/// A sign-in that the mail server does not know is nothing about one letter.
#[tokio::test]
async fn an_email_needs_a_sign_in_that_the_server_knows() -> TestResult {
    let scratch = Scratch::new()?;
    let mut mail = Mail::new(&scratch, false, &[NO_SIGN_IN; 50]).await?;
    scratch.write(SECRETS_FILE, "no_sign_in: pass word\n")?;
    let fields = letters(mail.address, &scratch) + "    user: hub\n";
    let hub = hub(scratch, "no_sign_in", &fields).await?;
    tell(&hub, "ben", json!({ "message": "a" })).await?;
    let line = log().line("`no_sign_in`", "sign-in").await?;
    assert!(line.contains("messages by"), "{line}");
    assert!(mail.letters.try_recv().is_err());
    Ok(())
}

/// A mail server that takes the connection and says nothing has no trouble with
/// the letter, which it has not seen.
#[tokio::test]
async fn a_mail_server_that_does_not_greet_is_away() -> TestResult {
    log();
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let fields = letters(listener.local_addr()?, &Scratch::new()?);
    let fields = fields.lines().filter(|line| !line.contains("certificate"));
    let fields: Vec<&str> = fields.collect();
    let limits = Limits {
        delivery_patience: Duration::from_millis(300),
        ..soon()
    };
    let settings = with_way("mute", &(fields.join("\n") + "\n"));
    let hub = Hub::with(&settings, limits).await?;
    tell(&hub, "ben", json!({ "message": "a" })).await?;
    let line = log().line("`mute`", "does not answer").await?;
    assert!(line.contains("messages by"), "{line}");
    assert!(!line.contains("encryption"), "{line}");
    Ok(())
}

/// Whoever takes a while to say that they have it gets it a few times, and not
/// for hours. The log says that it can be there more than once.
#[tokio::test]
async fn a_slow_receiver_has_more_time_each_time() -> TestResult {
    let limits = Limits {
        delivery_patience: Duration::from_millis(500),
        ..soon()
    };
    log();
    // It has 500 milliseconds, then 1000, then 2000.
    let mut web = Web::slow().await?;
    let fields = format!("    type: webhook\n    address: http://{}/\n", web.address);
    let hub = Hub::with(&with_way("worker", &fields), limits.clone()).await?;
    // One that is tried again as well does not take that time away.
    for text in ["one", "two"] {
        tell(&hub, "ben", json!({ "message": text })).await?;
    }
    log().line("`worker`", "takes every message again").await?;
    let line = log().line("`worker`", "does not answer").await?;
    assert!(line.contains("may have the message already"), "{line}");
    let mut said = Vec::new();
    while let Ok(request) = web.requests.try_recv() {
        said.push(request.body);
    }
    for text in ["one", "two"] {
        let copies = said.iter().filter(|body| body.contains(text)).count();
        // How many there are at most depends on how busy this computer is. The test
        // of `in_time` has a clock of its own for that.
        assert!(copies >= 2, "{text}: {copies}");
    }

    let scratch = Scratch::new()?;
    let mut mail = Mail::new(&scratch, false, &[WORKS; 50]).await?;
    let fields = letters(mail.address, &scratch);
    let hub = Hub::start(scratch, &with_way("slow_post", &fields), limits).await?;
    tell(&hub, "ben", json!({ "message": "a" })).await?;
    log()
        .line("`slow_post`", "takes every message again")
        .await?;
    let mut copies = 0;
    while mail.letters.try_recv().is_ok() {
        copies += 1;
    }
    assert!(copies >= 2, "{copies}");
    Ok(())
}

/// A letter has been taken when the mail server says so, whatever comes after.
#[tokio::test]
async fn a_letter_needs_no_goodbye() -> TestResult {
    log();
    let scratch = Scratch::new()?;
    let mut mail = Mail::new(&scratch, false, &[NO_GOODBYE; 50]).await?;
    let fields = letters(mail.address, &scratch);
    let limits = Limits {
        delivery_patience: Duration::from_secs(4),
        ..soon()
    };
    let hub = Hub::start(scratch, &with_way("rude", &fields), limits).await?;
    for text in ["one", "two", "three"] {
        tell(&hub, "ben", json!({ "message": text })).await?;
    }
    for text in ["one", "two", "three"] {
        let letter = mail.next().await?.text;
        assert!(letter.contains(text), "{letter}");
    }
    assert_eq!(log().about("`rude`").len(), 0);
    Ok(())
}

/// A letter that had to wait says when it was written.
#[tokio::test]
async fn a_letter_has_the_date_of_its_message() -> TestResult {
    let scratch = Scratch::new()?;
    let message = json!({
        "id": "AAAAAAAAAAAA", "time": 784_111_777, "event": "message", "topic": "ben",
        "message": "old",
    });
    let line = json!({ "added": { "until": u32::MAX, "message": message } });
    scratch.write("notifications-outbox-late.jsonl", &format!("{line}\n"))?;
    let mut mail = Mail::new(&scratch, false, &[]).await?;
    let fields = letters(mail.address, &scratch);
    let _hub = hub(scratch, "late", &fields).await?;
    let letter = mail.next().await?.text;
    assert!(
        letter.contains("\nDate: Sun, 06 Nov 1994 08:49:37 "),
        "{letter}"
    );
    Ok(())
}

/// What a newer message has replaced does not come back, as on the phones of
/// this home. Another web address is told everything.
#[tokio::test]
async fn an_old_message_does_not_replace_a_newer_one() -> TestResult {
    for (kind, trouble) in [
        ("ntfy", "502 Later"),
        ("ntfy", HANGS_UP),
        ("webhook", "502 Later"),
    ] {
        let mut is_first = true;
        let mut web = Web::with(move |request| {
            let is_open = request.body.contains("open");
            let is_bad = is_open && std::mem::take(&mut is_first);
            if is_bad { trouble } else { "200 OK" }.to_owned()
        })
        .await?;
        let fields = format!(
            "    type: {kind}\n    address: http://{}/door\n",
            web.address
        );
        let limits = Limits {
            first_pause: Duration::from_millis(300),
            ..wide()
        };
        log();
        let scratch = Scratch::new()?;
        waiting(&scratch, "porch", &["open", "closed"])?;
        let _hub = Hub::start(scratch, &with_way("porch", &fields), limits).await?;
        for text in ["open", "closed"] {
            assert!(web.next().await?.body.contains(text), "{kind}: {text}");
        }
        if kind == "webhook" {
            assert!(web.next().await?.body.contains("open"));
        } else {
            // The next try of the first one would be before this.
            sleep(Duration::from_millis(900)).await;
            assert!(web.requests.try_recv().is_err(), "{trouble}");
        }
    }
    Ok(())
}

/// Some mail servers look up who is calling before they say anything, and that
/// can take a while each time.
#[tokio::test]
async fn a_mail_server_can_take_its_time_to_greet() -> TestResult {
    let scratch = Scratch::new()?;
    let mut mail = Mail::new(&scratch, false, &[]).await?;
    let behind = mail.address;
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let fields = letters(listener.local_addr()?, &scratch);
    let mut tasks = JoinSet::new();
    tasks.spawn(async move {
        while let Ok((mut caller, _)) = listener.accept().await {
            sleep(Duration::from_millis(1500)).await;
            if let Ok(mut mail) = TcpStream::connect(behind).await {
                let _ = copy_bidirectional(&mut caller, &mut mail).await;
            }
        }
    });
    let limits = Limits {
        delivery_patience: Duration::from_secs(1),
        ..soon()
    };
    let hub = Hub::start(scratch, &with_way("thorough", &fields), limits).await?;
    tell(&hub, "ben", json!({ "message": "a" })).await?;
    // Not only the last try has the time for it.
    at_most(Duration::from_secs(10), mail.next()).await??;
    Ok(())
}

/// The usual mistake: the port for one kind of encryption with the other kind.
#[tokio::test]
async fn an_email_needs_the_right_encryption_for_the_port() -> TestResult {
    log();
    for (name, starttls, expected) in [
        ("port_587", true, ["`encryption`", "`port`"]),
        ("port_465", false, ["does not answer", "`encryption: tls`"]),
    ] {
        let scratch = Scratch::new()?;
        let mail = Mail::new(&scratch, starttls, &[]).await?;
        let encryption = if starttls { "tls" } else { "starttls" };
        let fields = letters(mail.address, &scratch) + "    encryption: " + encryption + "\n";
        let limits = Limits {
            delivery_patience: Duration::from_millis(300),
            ..soon()
        };
        let hub = Hub::start(scratch, &with_way(name, &fields), limits).await?;
        tell(&hub, "ben", json!({ "message": "a" })).await?;
        let line = log().line(&format!("`{name}`"), "have to wait").await?;
        for word in expected {
            assert!(line.contains(word), "{line}");
        }
    }
    Ok(())
}

/// A message that a server does not answer has more time with each try, but only
/// while nothing new comes.
#[tokio::test]
async fn a_new_message_does_not_wait_for_a_long_try() -> TestResult {
    let limits = || Limits {
        delivery_patience: Duration::from_secs(1),
        ..soon()
    };
    log();
    let mut web = Web::with(|request| {
        let is_bad = request.body.contains("poison");
        if is_bad { SILENCE } else { "200 OK" }.to_owned()
    })
    .await?;
    let fields = format!("    type: webhook\n    address: http://{}/\n", web.address);
    let hub = Hub::with(&with_way("abyss", &fields), limits()).await?;
    tell(&hub, "ben", json!({ "message": "poison" })).await?;
    // The third try has four seconds.
    for _ in 0..3 {
        web.next().await?;
    }
    sleep(Duration::from_millis(300)).await;
    tell(&hub, "ben", json!({ "message": "leak" })).await?;
    let next = at_most(Duration::from_millis(2500), web.next()).await??;
    assert!(next.body.contains("leak"));

    let scratch = Scratch::new()?;
    let mut mail = Mail::new(&scratch, false, &[SILENCE; 3]).await?;
    let fields = letters(mail.address, &scratch);
    let hub = Hub::start(scratch, &with_way("abyss_too", &fields), limits()).await?;
    tell(&hub, "ben", json!({ "message": "poison" })).await?;
    for _ in 0..3 {
        within(mail.times.recv()).await?;
    }
    sleep(Duration::from_millis(300)).await;
    tell(&hub, "ben", json!({ "message": "leak" })).await?;
    let next = at_most(Duration::from_millis(2500), mail.next()).await??;
    assert!(next.text.contains("leak"));
    Ok(())
}

/// Each try has the usual time in any case.
#[tokio::test]
async fn a_new_message_waits_for_the_usual_time() -> TestResult {
    let mut is_first = true;
    let mut web = Web::with(move |request| {
        let is_slow = request.body.contains("slow");
        let status = match (is_slow, std::mem::take(&mut is_first)) {
            (true, true) => HANGS_UP,
            (true, false) => WORKS,
            (false, _) => "200 OK",
        };
        status.to_owned()
    })
    .await?;
    let fields = format!("    type: webhook\n    address: http://{}/\n", web.address);
    let hub = hub(Scratch::new()?, "steady", &fields).await?;
    tell(&hub, "ben", json!({ "message": "slow" })).await?;
    for _ in 0..2 {
        assert!(web.next().await?.body.contains("slow"));
    }
    for text in ["new", "newer"] {
        tell(&hub, "ben", json!({ "message": text })).await?;
        assert!(web.next().await?.body.contains(text));
    }
    sleep(Duration::from_millis(500)).await;
    assert!(web.requests.try_recv().is_err());
    Ok(())
}

/// What was taken back while it waited does not go out to another server for the
/// app, where nothing would take it away. A web address is told everything.
#[tokio::test]
async fn what_was_taken_back_stays_here() -> TestResult {
    for (kind, is_deleted) in [("ntfy", false), ("ntfy", true), ("webhook", false)] {
        let mut is_first = true;
        let mut web = Web::with(move |_| {
            let is_first = std::mem::take(&mut is_first);
            if is_first { HOLDS } else { "200 OK" }.to_owned()
        })
        .await?;
        let fields = format!(
            "    type: {kind}\n    address: http://{}/door\n",
            web.address
        );
        let limits = Limits {
            first_pause: Duration::from_millis(500),
            ..wide()
        };
        log();
        let hub = Hub::with(&with_way("shed", &fields), limits).await?;
        let door = |text: &str| json!({ "message": text, "data": { "tag": "door" } });
        tell(&hub, "ben", door("open")).await?;
        // It is taken back before the server hangs up.
        web.next().await?;
        if is_deleted {
            let delete = hub.http.request(Method::DELETE, hub.url("/ben/door"));
            let delete = delete.bearer_auth(hub.token("ben")?);
            assert_eq!(delete.send().await?.status(), 200);
        } else {
            tell(&hub, "ben", door("clear_notification")).await?;
        }
        HOLD.notify_one();
        if kind == "webhook" {
            assert!(web.next().await?.body.contains("open"));
        } else {
            // The next try would be before this.
            sleep(Duration::from_millis(1200)).await;
            assert!(web.requests.try_recv().is_err(), "{is_deleted}");
        }
    }
    Ok(())
}

/// A server that wants nothing of it will not want it later either.
#[tokio::test]
async fn a_message_that_is_refused_is_given_up_and_said() -> TestResult {
    let mut web = Web::new(&["403 No", "302 Elsewhere"]).await?;
    let fields = format!("    type: webhook\n    address: http://{}/\n", web.address);
    let hub = hub(Scratch::new()?, "closed", &fields).await?;
    for text in ["one", "two", "three"] {
        tell(&hub, "ben", json!({ "message": text })).await?;
        assert!(web.next().await?.body.contains(text));
    }
    let line = log().line("`closed`", "sign-in").await?;
    assert!(line.contains("`ben`"), "{line}");
    // What is in a message is not for the log.
    assert!(!line.contains("one"), "{line}");
    log().line("`closed`", "address").await?;
    Ok(())
}

/// A server that says nothing is not waited for.
#[tokio::test]
async fn a_way_has_a_time_limit() -> TestResult {
    log();
    let mut web = Web::new(&[SILENCE]).await?;
    let fields = format!("    type: webhook\n    address: http://{}/\n", web.address);
    let limits = Limits {
        delivery_patience: Duration::from_millis(300),
        ..soon()
    };
    let hub = Hub::with(&with_way("silent", &fields), limits).await?;
    tell(&hub, "ben", json!({ "message": "a" })).await?;
    for _ in 0..2 {
        assert!(web.next().await?.body.contains("\"a\""));
    }
    Ok(())
}

/// The internet is away, the hub is started again, and then it is back.
#[tokio::test]
async fn a_message_waits_on_the_disk() -> TestResult {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let address = listener.local_addr()?;
    drop(listener);
    let fields = format!("    type: webhook\n    address: http://{address}/\n");
    let first = hub(Scratch::new()?, "away", &fields).await?;
    for text in ["one", "two"] {
        tell(&first, "ben", json!({ "message": text })).await?;
    }
    log().line("`away`", "tried again").await?;
    let scratch = first.stop().await?;
    let mut web = Web::at(TcpListener::bind(address).await?, &[])?;
    let second = hub(scratch, "away", &fields).await?;
    for text in ["one", "two"] {
        assert!(web.next().await?.body.contains(text));
    }
    // And only once.
    let scratch = second.stop().await?;
    let third = hub(scratch, "away", &fields).await?;
    tell(&third, "ben", json!({ "message": "three" })).await?;
    assert!(web.next().await?.body.contains("three"));
    Ok(())
}

/// Nobody wants to hear tomorrow that somebody rang today.
#[tokio::test]
async fn a_message_is_given_up_in_the_end() -> TestResult {
    let scratch = Scratch::new()?;
    let message = json!({
        "id": "AAAAAAAAAAAA", "time": 1, "event": "message", "topic": "ben", "message": "old",
    });
    let line = json!({ "added": { "until": 2, "message": message } });
    scratch.write("notifications-outbox-late.jsonl", &format!("{line}\n"))?;
    let mut web = Web::new(&[]).await?;
    let fields = format!("    type: webhook\n    address: http://{}/\n", web.address);
    let hub = hub(scratch, "late", &fields).await?;
    let line = log().line("`late`", "given up").await?;
    assert!(line.contains("`ben`"), "{line}");
    tell(&hub, "ben", json!({ "message": "new" })).await?;
    assert!(web.next().await?.body.contains("new"));
    Ok(())
}

/// Only what is urgent goes to the cabin.
#[tokio::test]
async fn a_way_from_a_priority_on() -> TestResult {
    let mut web = Web::new(&[]).await?;
    let settings = format!(
        "people:\n  - name: Ben\n    also:\n      - way: urgent\n        from_priority: \
         high\nother_ways:\n  - name: urgent\n    type: webhook\n    address: http://{}/\n",
        web.address
    );
    let hub = Hub::with(&settings, soon()).await?;
    for (text, priority) in [("quiet", 3), ("loud", 4)] {
        let data = json!({ "message": text, "data": { "priority": priority } });
        tell(&hub, "ben", data).await?;
    }
    assert!(web.next().await?.body.contains("loud"));
    // What a program writes for Ben takes the same way.
    json(
        hub.post("ben", "/ben")?
            .header("p", "5")
            .body("from outside"),
    )
    .await?;
    assert!(web.next().await?.body.contains("from outside"));
    Ok(())
}

/// What the server for iPhones learns is the hash of the address of the topic
/// and the id of a message, and nothing else.
#[tokio::test]
async fn an_iphone_is_woken() -> TestResult {
    let mut upstream = Web::new(&["500 Broken"]).await?;
    let settings = format!(
        "people:\n  - name: Anna\nupstream-base-url: http://{}\n",
        upstream.address
    );
    let hub = Hub::with(&settings, soon()).await?;
    let mut phone = hub.stream("anna", "/anna/json").await?;
    let data = json!({ "title": "Cellar", "message": "It is wet", "data": { "tag": "cellar" } });
    tell(&hub, "anna", data).await?;
    let id = phone.message().await?["id"]
        .as_str()
        .ok_or("no id")?
        .to_owned();
    let topic = format!("{:x}", Sha256::digest(hub.url("/anna")));
    for _ in 0..2 {
        let request = upstream.next().await?;
        let line = request.head.lines().next();
        assert_eq!(line, Some(format!("POST /{topic} HTTP/1.1").as_str()));
        assert_eq!(request.header("X-Poll-ID"), Some(id.as_str()));
        assert_eq!(request.body, "");
        let all = request.head.to_lowercase();
        for word in ["anna", "cellar", "wet", "authorization"] {
            assert!(!all.contains(word), "{all}");
        }
    }
    // The phone then asks for that one.
    let found = hub
        .poll("anna", &format!("/anna/json?poll=1&id={id}"))
        .await?;
    assert_eq!(texts(&found), ["It is wet"]);
    // That a message is to go wakes nobody.
    let clear = json!({ "message": "clear_notification", "data": { "tag": "cellar" } });
    tell(&hub, "anna", clear).await?;
    tell(&hub, "anna", json!({ "message": "next" })).await?;
    let id = phone.message().await?["id"].take();
    let next = phone.message().await?["id"].take();
    let request = upstream.next().await?;
    assert_ne!(request.header("X-Poll-ID"), id.as_str());
    assert_eq!(request.header("X-Poll-ID"), next.as_str());
    Ok(())
}

/// Nobody outside hears of anything unless the file says so.
#[tokio::test]
async fn iphones_are_not_woken_by_default() -> TestResult {
    let hub = Hub::new().await?;
    tell(&hub, "anna", json!({ "message": "a" })).await?;
    let scratch = within(hub.stop()).await??;
    for file in std::fs::read_dir(scratch.path())? {
        let name = file?.file_name().to_string_lossy().into_owned();
        assert!(!name.contains("outbox"), "{name}");
    }
    Ok(())
}
