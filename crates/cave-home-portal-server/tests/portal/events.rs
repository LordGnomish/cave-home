// SPDX-License-Identifier: Apache-2.0
//! What an open page is told while it is open (`cave_home_portal::live`).

use crate::client::{Browser, Client};
use crate::serving::has_headers;
use crate::support::{Does, Hub, Scratch, TestError, TestResult};
use cave_home_portal::live::{HOME_CHANGED, STILL_THERE};
use cave_home_portal::serving::EVENT_HEADERS;
use serde_json::{Value, json};
use tokio::task::yield_now;

/// The most streams of one session, and of all together.
const OF_A_SESSION: usize = 5;
const OF_ALL: usize = 48;

/// Open the stream of a page, up to the sign of life at its beginning.
async fn listen(hub: &Hub, browser: &Browser) -> Result<Client, TestError> {
    listen_on(hub.client().await?, browser).await
}

async fn listen_on(mut client: Client, browser: &Browser) -> Result<Client, TestError> {
    let request = browser.head("GET /events") + "Accept: text/event-stream\r\n\r\n";
    client.send(request).await?;
    let head = client.head().await?;
    assert_eq!(head.status, 200, "{head:?}");
    has_headers(&head, EVENT_HEADERS);
    assert_eq!(client.part().await?.as_deref(), Some(STILL_THERE));
    Ok(client)
}

/// The next event on `stream`: the device it is about and its new tile. It
/// must be one about a device.
async fn next_change(stream: &mut Client) -> Result<(String, String), TestError> {
    let event = stream.part().await?.ok_or("the stream has ended")?;
    let data = event
        .strip_prefix("data: ")
        .and_then(|rest| rest.strip_suffix("\n\n"))
        .ok_or_else(|| format!("another event: {event:?}"))?;
    let data: Value = serde_json::from_str(data)?;
    let text = |name: &str| data[name].as_str().map(str::to_owned);
    Ok((
        text("entity").ok_or("no device")?,
        text("html").ok_or("no tile")?,
    ))
}

/// The next event on `stream` must say that the home is another one.
async fn home_changed(stream: &mut Client) -> TestResult {
    let event = stream.part().await?;
    if event.as_deref() == Some(HOME_CHANGED) {
        Ok(())
    } else {
        Err(format!("another event: {event:?}").into())
    }
}

#[tokio::test]
async fn a_change_comes_to_every_open_page_in_its_own_words() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Lamp \"1\" <b>", Some(("off", json!({}))))?;
    let mut pages = Vec::new();
    for (language, says) in [("tr", "Kapat"), ("de", "Ausschalten"), ("en", "Turn off")] {
        let mut browser = hub.signed_in(language).await?;
        let token = browser.get("/").await?.token()?;
        pages.push((listen(&hub, &browser).await?, says, token));
    }
    hub.report(&lamp, "on", json!({ "brightness": 128 }))?;
    for (stream, says, token) in &mut pages {
        let (id, tile) = next_change(stream).await?;
        assert_eq!(id, lamp);
        assert!(tile.contains(*says), "{tile}");
        assert!(tile.contains(&format!("value=\"{token}\"")), "{tile}");
        assert!(tile.contains("Lamp &quot;1&quot; &lt;b&gt;"), "{tile}");
    }
    hub.stop().await
}

/// The page that has pressed a button is told like all the others.
#[tokio::test]
async fn a_press_on_one_page_is_seen_on_another() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (lamp, _) = hub.add_switched("light", "Lamp", "off", Does::AsAsked)?;
    let mut hall = hub.signed_in("en").await?;
    let kitchen = hub.signed_in("en").await?;
    let mut streams = [listen(&hub, &hall).await?, listen(&hub, &kitchen).await?];
    let token = hall.get("/").await?.token()?;
    let fields = [
        ("entity", &*lamp),
        ("action", "turn_on"),
        ("token", &*token),
    ];
    assert_eq!(hall.post("/action", &fields).await?.leads_to(), Some("/"));
    for stream in &mut streams {
        let (id, tile) = next_change(stream).await?;
        assert_eq!(id, lamp);
        assert!(tile.contains("Turn off"), "{tile}");
    }
    hub.stop().await
}

/// Whatever happens after the headers of the stream are there is on it. The
/// page looks once itself for what happened before.
#[tokio::test]
async fn nothing_is_missed_from_the_headers_on() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Lamp", Some(("off", json!({}))))?;
    let browser = hub.signed_in("en").await?;
    for (number, state) in ["on", "off"].into_iter().cycle().take(100).enumerate() {
        let mut stream = listen(&hub, &browser).await?;
        hub.report(&lamp, state, json!({}))?;
        let (id, tile) = next_change(&mut stream).await?;
        assert_eq!(id, lamp);
        let says = format!(
            "<p class=\"status\" dir=\"auto\">{}</p>",
            if state == "on" { "On" } else { "Off" }
        );
        assert!(tile.contains(&says), "{number}: {tile}");
    }
    hub.stop().await
}

/// A device that reports faster than a page takes it is told about less often,
/// and the last thing the page hears is how it is.
#[tokio::test]
async fn the_last_event_about_a_device_is_how_it_is() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let sensor = hub.add("sensor", "Power", Some(("0", json!({}))))?;
    let lamp = hub.add("light", "Lamp", Some(("off", json!({}))))?;
    let browser = hub.signed_in("en").await?;
    let mut stream = listen(&hub, &browser).await?;
    for value in 1..=5000 {
        hub.report(&sensor, &value.to_string(), json!({}))?;
    }
    hub.report(&lamp, "on", json!({}))?;
    let mut last = 0;
    loop {
        let (id, tile) = next_change(&mut stream).await?;
        if id == lamp {
            break;
        }
        let status = tile
            .split_once("<p class=\"status\" dir=\"auto\">")
            .and_then(|(_, rest)| rest.split_once("</p>"))
            .ok_or("no status")?;
        let value: u32 = status.0.parse()?;
        assert!(value > last, "{value} after {last}");
        last = value;
    }
    assert_eq!(last, 5000);
    hub.stop().await
}

#[tokio::test]
async fn a_page_loads_itself_again_when_a_device_comes_goes_or_is_renamed() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let browser = hub.signed_in("en").await?;
    let mut stream = listen(&hub, &browser).await?;
    let lamp = hub.add("light", "Lamp", None)?;
    home_changed(&mut stream).await?;
    hub.report(&lamp, "on", json!({}))?;
    assert_eq!(next_change(&mut stream).await?.0, lamp);
    hub.home.entities().rename(&lamp, Some("Reading lamp"))?;
    home_changed(&mut stream).await?;
    hub.home.set_available(&lamp, false)?;
    let (id, tile) = next_change(&mut stream).await?;
    assert_eq!(id, lamp);
    assert!(tile.contains("Not responding"), "{tile}");
    hub.home.remove_entity(&lamp)?;
    home_changed(&mut stream).await?;
    hub.stop().await
}

#[tokio::test]
async fn what_the_page_has_no_tile_for_is_not_told() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Lamp", Some(("off", json!({}))))?;
    let browser = hub.signed_in("en").await?;
    let mut stream = listen(&hub, &browser).await?;
    let robot = hub.add("vacuum", "Robot", Some(("docked", json!({}))))?;
    hub.report(&robot, "cleaning", json!({}))?;
    hub.home.remove_entity(&robot)?;
    // The same again is no change.
    hub.report(&lamp, "off", json!({}))?;
    hub.report(&lamp, "on", json!({}))?;
    let (id, tile) = next_change(&mut stream).await?;
    assert_eq!(id, lamp);
    assert!(tile.contains("Turn off"), "{tile}");
    hub.stop().await
}

#[tokio::test]
async fn a_question_for_the_head_opens_no_stream() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let browser = hub.signed_in("en").await?;
    let mut client = hub.client().await?;
    let head = browser.head("HEAD /events") + "\r\n";
    client
        .send(head + &browser.head("GET /attic") + "\r\n")
        .await?;
    let head = client.head().await?;
    assert_eq!(head.status, 200);
    has_headers(&head, EVENT_HEADERS);
    // There is no length that would be the one of a stream.
    assert_eq!(head.header("content-length"), None);
    assert_eq!(client.answer().await?.status, 404);

    // So no open page has to make room for one.
    let lamp = hub.add("light", "Lamp", Some(("off", json!({}))))?;
    let mut streams = Vec::new();
    for _ in 0..OF_A_SESSION {
        streams.push(listen(&hub, &browser).await?);
    }
    client.send(browser.head("HEAD /events") + "\r\n").await?;
    assert_eq!(client.head().await?.status, 200);
    hub.report(&lamp, "on", json!({}))?;
    for stream in &mut streams {
        assert_eq!(next_change(stream).await?.0, lamp);
    }
    hub.stop().await
}

/// A browser has six connections to one address. With five streams there is
/// always one left for a button.
#[tokio::test]
async fn one_more_page_of_a_browser_takes_the_place_of_the_oldest() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Lamp", Some(("off", json!({}))))?;
    let other = hub.signed_in("en").await?;
    let mut of_the_other = listen(&hub, &other).await?;
    let browser = hub.signed_in("en").await?;
    let mut streams = Vec::new();
    for _ in 0..OF_A_SESSION {
        streams.push(listen(&hub, &browser).await?);
    }
    hub.report(&lamp, "on", json!({}))?;
    for stream in &mut streams {
        assert_eq!(next_change(stream).await?.0, lamp);
    }
    streams.push(listen(&hub, &browser).await?);
    let mut oldest = streams.remove(0);
    assert_eq!(oldest.part().await?, None, "it has not ended");
    hub.report(&lamp, "off", json!({}))?;
    for stream in &mut streams {
        assert_eq!(next_change(stream).await?.0, lamp);
    }
    // Nobody else is concerned.
    for _ in 0..2 {
        assert_eq!(next_change(&mut of_the_other).await?.0, lamp);
    }
    hub.stop().await
}

#[tokio::test]
async fn one_more_page_than_there_can_be_takes_the_place_of_the_oldest() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Lamp", Some(("off", json!({}))))?;
    let mut streams = Vec::new();
    let mut browser = hub.signed_in("en").await?;
    for number in 1..=OF_ALL {
        streams.push(listen(&hub, &browser).await?);
        if number % (OF_A_SESSION - 1) == 0 {
            browser = hub.signed_in("en").await?;
        }
    }
    hub.report(&lamp, "on", json!({}))?;
    for stream in &mut streams {
        assert_eq!(next_change(stream).await?.0, lamp);
    }
    streams.push(listen(&hub, &browser).await?);
    assert_eq!(streams.remove(0).part().await?, None, "it has not ended");
    hub.report(&lamp, "off", json!({}))?;
    for stream in &mut streams {
        assert_eq!(next_change(stream).await?.0, lamp);
    }
    hub.stop().await
}

#[tokio::test]
async fn the_streams_of_a_session_end_with_it() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Lamp", Some(("off", json!({}))))?;
    let mut browser = hub.signed_in("en").await?;
    let other = hub.signed_in("en").await?;
    let mut streams = [listen(&hub, &browser).await?, listen(&hub, &browser).await?];
    let mut of_the_other = listen(&hub, &other).await?;
    // Signing in again ends the session before.
    let answer = browser.try_to_sign_in("family", &hub.password).await?;
    assert_eq!(answer.leads_to(), Some("/"));
    for stream in &mut streams {
        assert_eq!(stream.part().await?, None);
    }
    hub.report(&lamp, "on", json!({}))?;
    assert_eq!(next_change(&mut of_the_other).await?.0, lamp);
    hub.stop().await
}

/// It has asked for nothing for longer than all the others, but its page is
/// open.
#[tokio::test]
async fn a_browser_with_an_open_page_does_not_make_room_for_another() -> TestResult {
    const SIGNED_IN: usize = 64;
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Lamp", Some(("off", json!({}))))?;
    let on_the_wall = hub.signed_in("en").await?;
    let mut stream = listen(&hub, &on_the_wall).await?;
    let mut others = Vec::new();
    for _ in 0..SIGNED_IN {
        others.push(hub.signed_in("en").await?);
    }
    hub.report(&lamp, "on", json!({}))?;
    assert_eq!(next_change(&mut stream).await?.0, lamp);
    assert_eq!(others[0].get("/").await?.leads_to(), Some("/sign-in"));
    assert_eq!(others[1].get("/").await?.status, 200);
    hub.stop().await
}

#[tokio::test]
async fn a_stop_ends_every_stream() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Lamp", Some(("off", json!({}))))?;
    let mut streams = Vec::new();
    for _ in 0..4 {
        let browser = hub.signed_in("en").await?;
        for _ in 0..OF_A_SESSION {
            streams.push(listen(&hub, &browser).await?);
        }
    }
    hub.report(&lamp, "on", json!({}))?;
    for stream in &mut streams {
        assert_eq!(next_change(stream).await?.0, lamp);
    }
    let address = hub.address;
    let begun = tokio::time::Instant::now();
    hub.stop().await?;
    let took = begun.elapsed().as_secs();
    assert!(took < 5, "somebody has waited for a stream: {took} s");
    tokio::net::TcpListener::bind(address).await?;
    for mut stream in streams {
        assert_eq!(stream.part().await?, None);
        assert_eq!(stream.rest().await?, "");
    }
    Ok(())
}

/// What the browser does not take yet waits as a list of devices, and the page
/// is told to load itself again when it is long. The system between the two
/// must not take hundreds of tiles that are old when they arrive.
#[tokio::test]
async fn a_page_that_does_not_read_is_told_nothing_old() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut lamps = Vec::new();
    for number in 0..500 {
        lamps.push(hub.add("light", &format!("Lamp {number}"), Some(("off", json!({}))))?);
    }
    let browser = hub.signed_in("en").await?;
    let client = Client::connect_with_little_room(hub.address).await?;
    let mut stream = listen_on(client, &browser).await?;
    for lamp in &lamps {
        hub.report(lamp, "on", json!({}))?;
        // The hub has its turn, and so has the system.
        for _ in 0..3 {
            yield_now().await;
        }
    }
    let mut changes = 0;
    loop {
        match stream.part().await?.as_deref() {
            Some(HOME_CHANGED) => break,
            Some(STILL_THERE) | None => return Err(format!("it took all {changes}").into()),
            Some(_) => changes += 1,
        }
    }
    assert!(changes < 100, "{changes} changes were on their way");
    hub.stop().await
}
