// SPDX-License-Identifier: Apache-2.0
//! How much one program can have, and that the others have the home meanwhile.
//! How long something may take is tested in the crate, where the clock can be
//! moved (`src/own_port/connection.rs`).

use crate::client::Client;
use crate::support::{Home, PODS, TestError, TestResult, pod, within};
use std::time::{Duration, Instant};
use tokio::time::timeout;

/// The most connections there can be, and the most of them that watch.
const AT_ONCE: usize = 128;
const WATCHES: usize = 32;

/// The most bytes of the first line with the headers, and of an object.
const LARGEST_HEAD: usize = 16 * 1024;
const LARGEST_BODY: usize = 3 * 1024 * 1024;

/// How long an answer has that is on its way when the home stops.
const TIME_TO_FINISH: Duration = Duration::from_secs(1);

/// Long enough for an answer on a computer that is not busy. A test only says
/// with it that there is none.
const A_WHILE: Duration = Duration::from_millis(300);

/// A pod called `name` with so many bytes.
fn large_pod(name: &str, bytes: usize) -> String {
    let padded = |padding: &str| {
        let note = format!(r#""name":"{name}","annotations":{{"note":"{padding}"}}"#);
        pod(name).replacen(&format!(r#""name":"{name}""#), &note, 1)
    };
    padded(&"x".repeat(bytes - padded("").len()))
}

impl Home {
    async fn is_well(&self) -> TestResult {
        let answer = self.ask(self.head("GET /healthz", "")).await?;
        assert_eq!(answer.status, 200, "{answer:?}");
        Ok(())
    }

    /// A program that has begun to watch the pods, with the status it has heard.
    async fn watching(&self) -> Result<(Client, u16), TestError> {
        let mut client = Client::connect(self.address).await?;
        let request = self.head(&format!("GET {PODS}?watch=true"), "");
        client.send(request).await?;
        let head = client.head().await?;
        Ok((client, head.status))
    }
}

/// So many programs that have connected and say nothing.
async fn silent(home: &Home, count: usize) -> Result<Vec<Client>, TestError> {
    let mut clients = Vec::new();
    for _ in 0..count {
        clients.push(Client::connect(home.address).await?);
    }
    Ok(clients)
}

#[tokio::test]
async fn one_more_than_there_is_room_for_waits_until_somebody_leaves() -> TestResult {
    let home = Home::start().await?;
    let silent = silent(&home, AT_ONCE - 1).await?;
    // One place is left, for one after the other.
    for _ in 0..3 {
        home.is_well().await?;
    }
    let last = Client::connect(home.address).await?;
    let mut waits = Client::connect(home.address).await?;
    waits.send(home.head("GET /healthz", "")).await?;
    let answered = timeout(A_WHILE, waits.head()).await;
    assert!(answered.is_err(), "there was room for one more");

    drop(last);
    assert_eq!(waits.answer().await?.status, 200);
    drop(silent);
    home.stop().await
}

#[tokio::test]
async fn whoever_watches_leaves_room_for_the_others() -> TestResult {
    let home = Home::start().await?;
    let mut watches = Vec::new();
    for number in 0..WATCHES {
        let (client, status) = home.watching().await?;
        assert_eq!(status, 200, "{number}");
        watches.push(client);
    }
    let one_more = home
        .ask(home.head("GET /api/v1/nodes?watch=true", ""))
        .await?;
    assert_eq!(one_more.status, 429, "{one_more:?}");
    assert_eq!(one_more.header("retry-after"), Some("1"));

    // All the others go on, and those who watch hear of it.
    home.is_well().await?;
    assert_eq!(home.ask(home.create("web")).await?.status, 201);
    for watch in &mut watches {
        let event = watch.part().await?.ok_or("the watch is over")?;
        assert!(event.contains(r#""type":"ADDED""#), "{event}");
        assert!(event.ends_with("}\n"), "{event}");
    }
    home.stop().await?;
    // And of the end of the home.
    for watch in &mut watches {
        while watch.part().await?.is_some() {}
        assert_eq!(watch.rest().await?, "");
    }
    Ok(())
}

/// Whether it closes the connection or only says that it will send nothing
/// more, and whatever it has sent behind its request.
#[tokio::test]
async fn a_watch_leaves_its_place_when_its_reader_is_gone() -> TestResult {
    let home = Home::start().await?;
    let mut are_done = Vec::new();
    for number in 0..4 * WATCHES {
        let (mut client, _) = within("a place for a watch", async {
            loop {
                let (client, status) = home.watching().await?;
                if status == 200 {
                    return Ok::<_, TestError>((client, status));
                }
            }
        })
        .await??;
        if number % 2 == 0 {
            client.send("something else").await?;
        }
        if number % 4 < 2 {
            client.is_done().await?;
            are_done.push(client);
        }
    }
    for client in &mut are_done {
        client.rest().await?;
    }
    home.stop().await
}

#[tokio::test]
async fn the_largest_head_is_answered_and_one_byte_more_is_not() -> TestResult {
    let home = Home::start().await?;
    let padded = |padding: &str| home.head("GET /healthz", &format!("X-Padding: {padding}\r\n"));
    let without = padded("").len();
    for (bytes, status) in [(LARGEST_HEAD, 200), (LARGEST_HEAD + 1, 431)] {
        let mut client = Client::connect(home.address).await?;
        client.send(padded(&"x".repeat(bytes - without))).await?;
        assert_eq!(client.head().await?.status, status, "{bytes}");
    }
    home.stop().await
}

/// Whoever sends too much hears that, also if it goes on to the end first.
#[tokio::test]
async fn the_largest_object_is_taken_and_one_byte_more_is_not() -> TestResult {
    let home = Home::start().await?;
    for (name, bytes, status) in [
        ("largest", LARGEST_BODY, 201),
        ("too-large", LARGEST_BODY + 1, 413),
    ] {
        let object = large_pod(name, bytes);
        assert_eq!(object.len(), bytes);
        let begun = Instant::now();
        let request = home.with_body(&format!("POST {PODS}"), "", &object);
        let answer = home.ask(request).await?;
        assert_eq!(answer.status, status, "{bytes}");
        // Nobody else gets to the objects while one is read.
        assert!(begun.elapsed() < Duration::from_secs(20), "{bytes}");
        assert_eq!(home.has_pod(name).await?, status == 201, "{bytes}");
    }
    // It is not waited for.
    let headers = "Content-Type: application/json\r\nContent-Length: 1000000000000\r\n";
    let mut client = Client::connect(home.address).await?;
    client
        .send(home.head(&format!("POST {PODS}"), headers))
        .await?;
    assert_eq!(client.answer().await?.status, 413);
    home.stop().await
}

/// What somebody does not read, half of a request, silence, a watch: the others
/// have the home meanwhile. When it stops, an answer that is on its way has a
/// second, and nobody else is waited for.
#[tokio::test]
async fn a_slow_program_holds_up_nobody_and_no_stop() -> TestResult {
    let home = Home::start().await?;
    // More than there is room for on the way to somebody who does not go on
    // reading.
    for number in 0..5 {
        let name = format!("large-{number}");
        let object = large_pod(&name, LARGEST_BODY - 1000);
        let request = home.with_body(&format!("POST {PODS}"), "", &object);
        assert_eq!(home.ask(request).await?.status, 201);
    }
    let mut reads_no_more = Client::connect_with_little_room(home.address).await?;
    let request = home.head(&format!("GET {PODS}"), "");
    reads_no_more.send(request).await?;
    let answer = reads_no_more.head().await?;
    let half = home.create("half");
    let mut slow = Vec::new();
    for request in [
        "",
        &home.head("GET /healthz", "")[..20],
        &half[..half.len() - 1],
        &home.head(&format!("GET {PODS}?watch=true"), ""),
        &home.head("GET /healthz", ""),
    ] {
        let mut client = Client::connect_with_little_room(home.address).await?;
        client.send(request).await?;
        slow.push(client);
    }
    home.is_well().await?;
    assert_eq!(home.ask(home.create("web")).await?.status, 201);

    let begun = Instant::now();
    home.stop().await?;
    let took = begun.elapsed();
    assert!(took >= TIME_TO_FINISH, "{took:?}");
    assert!(took < 10 * TIME_TO_FINISH, "{took:?}");
    drop(slow);
    // It is over then: the rest of the answer does not come any more.
    let length: usize = answer
        .header("content-length")
        .ok_or("no length")?
        .parse()?;
    let came = reads_no_more.rest().await?.len();
    assert!(came < length, "{came} of {length}");
    Ok(())
}

// ---- when there is no room ------------------------------------------------------------

/// Somebody who asks for something is not to wait for those who do not: the
/// home waits for them for as long as nobody else does.
#[tokio::test]
async fn silent_programs_make_way_for_others() -> TestResult {
    let home = Home::start().await?;
    let half = home.create("half");
    let half = &half[..half.len() - 1];
    // Several times as many as there is room for, each time.
    for beginning in ["", "GET /healthz HTTP/1.1\r\n", half] {
        let mut silent = silent(&home, 4 * AT_ONCE).await?;
        for client in &mut silent {
            client.send(beginning).await?;
        }
        let begun = Instant::now();
        home.is_well().await?;
        // Each of them has ten seconds, and a body thirty, when there is room.
        let took = begun.elapsed();
        assert!(took < Duration::from_secs(9), "{beginning:?}: {took:?}");
        drop(silent);
    }
    assert!(!home.has_pod("half").await?);
    home.stop().await
}

/// A watch is no silence.
#[tokio::test]
async fn whoever_watches_does_not_make_way() -> TestResult {
    let home = Home::start().await?;
    let (mut watch, status) = home.watching().await?;
    assert_eq!(status, 200);
    let silent = silent(&home, 2 * AT_ONCE).await?;
    assert_eq!(home.ask(home.create("web")).await?.status, 201);
    let event = watch.part().await?.ok_or("the watch is over")?;
    assert!(event.contains(r#""type":"ADDED""#), "{event}");
    drop(silent);
    home.stop().await
}

/// Nobody hears of what is done then, and a person may have done something else
/// since.
#[tokio::test]
async fn what_somebody_has_given_up_while_waiting_is_not_done() -> TestResult {
    let home = Home::start().await?;
    let silent = silent(&home, AT_ONCE).await?;
    let mut gone = Client::connect(home.address).await?;
    gone.send(home.create("gone")).await?;
    drop(gone);
    // It may still listen: so it hears that nothing was done.
    let mut listens = Client::connect(home.address).await?;
    listens.send(home.create("listens")).await?;
    listens.is_done().await?;
    let mut waits = Client::connect(home.address).await?;
    waits.send(home.create("waits")).await?;
    drop(silent);

    let answer = listens.answer().await?;
    assert_eq!(answer.status, 429, "{answer:?}");
    assert_eq!(answer.header("retry-after"), Some("1"));
    assert_eq!(waits.answer().await?.status, 201);
    for (name, is_there) in [("gone", false), ("listens", false), ("waits", true)] {
        assert_eq!(home.has_pod(name).await?, is_there, "{name}");
    }
    home.stop().await
}

/// So many bytes of objects can be on their way to the home at once.
const BODIES: usize = 8 * LARGEST_BODY;

#[tokio::test]
async fn large_objects_on_their_way_have_so_much_room_and_not_more() -> TestResult {
    let home = Home::start().await?;
    let head = |length: &str| {
        let headers = format!("Content-Type: application/json\r\n{length}\r\n");
        home.head(&format!("POST {PODS}"), &headers)
    };
    let largest = head(&format!("Content-Length: {LARGEST_BODY}"));
    let mut on_their_way = Vec::new();
    for _ in 0..BODIES / LARGEST_BODY {
        let mut client = Client::connect(home.address).await?;
        client.send(largest.clone() + "{").await?;
        on_their_way.push(client);
    }
    // They have arrived when somebody who came later has an answer.
    home.is_well().await?;
    // Nobody knows how large this one will be.
    let chunks = large_pod("chunks", 100_000);
    let length = chunks.len();
    let chunks = format!("{length:x}\r\n{chunks}\r\n0\r\n\r\n");
    let chunks = head("Transfer-Encoding: chunked") + &chunks;
    let large = home.with_body(&format!("POST {PODS}"), "", &large_pod("large", 100_000));
    for request in [&chunks, &large] {
        let answer = home.ask(request).await?;
        assert_eq!(answer.status, 429, "{answer:?}");
        assert_eq!(answer.header("retry-after"), Some("1"));
    }
    // A usual one finds its way.
    assert_eq!(home.ask(home.create("web")).await?.status, 201);

    drop(on_their_way.pop());
    for request in [&chunks, &large] {
        within("room for another one", async {
            while home.ask(request).await?.status != 201 {}
            Ok::<_, TestError>(())
        })
        .await??;
    }
    home.stop().await
}

/// So many bytes of answers can wait to be read.
const ANSWERS: usize = 64 * 1024 * 1024;

#[tokio::test]
async fn large_answers_have_so_much_room_and_not_more() -> TestResult {
    let home = Home::start().await?;
    for number in 0..7 {
        let object = large_pod(&format!("large-{number}"), LARGEST_BODY - 1000);
        let request = home.with_body(&format!("POST {PODS}"), "", &object);
        assert_eq!(home.ask(request).await?.status, 201);
    }
    let list = home.head(&format!("GET {PODS}"), "");
    let mut do_not_read = Vec::new();
    for _ in 0..ANSWERS / (7 * LARGEST_BODY) {
        let mut client = Client::connect_with_little_room(home.address).await?;
        client.send(&list).await?;
        assert_eq!(client.head().await?.status, 200);
        do_not_read.push(client);
    }
    let answer = home.ask(&list).await?;
    assert_eq!(answer.status, 429, "{}", answer.body.len());
    assert_eq!(answer.header("retry-after"), Some("1"));
    // Whatever is small goes on.
    home.is_well().await?;
    assert_eq!(home.ask(home.create("web")).await?.status, 201);

    drop(do_not_read.pop());
    within("room for another one", async {
        while home.ask(&list).await?.status != 200 {}
        Ok::<_, TestError>(())
    })
    .await??;
    drop(do_not_read);
    home.stop().await
}

/// `kubectl` lists the objects again then.
#[tokio::test]
async fn a_watch_from_before_the_history_is_told_so() -> TestResult {
    // Nothing in the home changes these, as it does with pods.
    const TEXTS: &str = "/api/v1/namespaces/default/configmaps";
    let home = Home::start().await?;
    for name in ["first", "second", "third", "fourth"] {
        let object = large_pod(name, LARGEST_BODY - 1000).replacen("Pod", "ConfigMap", 1);
        let request = home.with_body(&format!("POST {TEXTS}"), "", &object);
        assert_eq!(home.ask(request).await?.status, 201);
    }
    let watch = |after: &str| home.head(&format!("GET {TEXTS}?watch=true{after}"), "");
    let answer = home.ask(watch("&resourceVersion=1")).await?;
    assert_eq!(answer.status, 410, "{answer:?}");
    assert!(answer.body.contains(r#""reason":"Expired""#), "{answer:?}");
    // Whoever does not say from when hears what is there.
    let mut from_the_beginning = Client::connect(home.address).await?;
    from_the_beginning.send(watch("")).await?;
    assert_eq!(from_the_beginning.head().await?.status, 200);
    for name in ["first", "second", "third", "fourth"] {
        let event = from_the_beginning.part().await?.ok_or("it is over")?;
        assert!(event.contains(&format!(r#""name":"{name}""#)), "{name}");
        assert!(event.ends_with("\"type\":\"ADDED\"}\n"), "{name}");
    }
    home.stop().await
}
