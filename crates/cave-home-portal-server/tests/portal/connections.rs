// SPDX-License-Identifier: Apache-2.0
//! How many browsers the home talks to at once.

use crate::client::Client;
use crate::support::{Does, Hub, Scratch, TestError, TestResult};
use cave_home_hub::{Command, ControlError};
use std::net::{IpAddr, Ipv4Addr};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::task::yield_now;

const REQUEST: &str = "GET /attic HTTP/1.1\r\nHost: hub\r\n\r\n";

/// The most connections the home has, and the most of one address.
const AT_ONCE: usize = 128;
const OF_ONE_ADDRESS: usize = 64;

const fn computer(number: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(127, 0, 0, number))
}

/// Ask on `client` and wait for the answer: the home talks to it.
async fn is_served(client: &mut Client) -> TestResult {
    client.send(REQUEST).await?;
    let answer = client.answer().await?;
    if answer.status == 404 {
        Ok(())
    } else {
        Err(format!("{answer:?}").into())
    }
}

/// `count` connections from `computer` that the home talks to.
async fn connected(hub: &Hub, computer: IpAddr, count: usize) -> Result<Vec<Client>, TestError> {
    let mut clients = Vec::new();
    for _ in 0..count {
        let mut client = Client::connect_from(computer, hub.address).await?;
        is_served(&mut client).await?;
        clients.push(client);
    }
    Ok(clients)
}

/// All but one of the connections there can be, from two computers.
async fn nearly_all(hub: &Hub) -> Result<Vec<Client>, TestError> {
    let mut clients = connected(hub, computer(2), OF_ONE_ADDRESS).await?;
    clients.extend(connected(hub, computer(3), AT_ONCE - OF_ONE_ADDRESS - 1).await?);
    Ok(clients)
}

/// All the connections there can be. The last one has not asked for anything.
async fn a_full_house(hub: &Hub) -> Result<Vec<Client>, TestError> {
    let mut clients = nearly_all(hub).await?;
    clients.push(Client::connect_from(computer(3), hub.address).await?);
    Ok(clients)
}

#[tokio::test]
async fn while_there_is_a_place_left_a_connection_has_as_many_answers_as_it_wants() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut clients = nearly_all(&hub).await?;
    for _ in 0..3 {
        for client in &mut clients {
            is_served(client).await?;
        }
    }
    assert_eq!(hub.lines.all(), [""; 0]);
    hub.stop().await
}

/// A connection is closed with its next answer then, so whoever waits has a
/// place soon. The browser of the other one opens another connection when it
/// needs one.
#[tokio::test]
async fn one_more_than_there_is_room_for_has_the_place_of_the_next_one_that_is_answered()
-> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut clients = a_full_house(&hub).await?;
    let mut waiting = Client::connect_from(computer(4), hub.address).await?;
    waiting.send(REQUEST).await?;
    // Whoever says nothing keeps the place, up to the end of its time.
    while hub.lines.all().is_empty() {
        yield_now().await;
    }
    assert!(!waiting.has_heard()?, "there was room for one more");

    let mut next = clients.swap_remove(0);
    next.send(REQUEST).await?;
    let answer = next.answer().await?;
    assert_eq!(answer.status, 404);
    assert_eq!(answer.header("connection"), Some("close"));
    assert_eq!(next.rest().await?, "");
    drop(next);
    assert_eq!(waiting.answer().await?.status, 404);
    // With room for others nobody has to go any more.
    drop(clients);
    let mut another = connected(&hub, computer(4), 1).await?.remove(0);
    is_served(&mut another).await?;

    // The person at the hub is told, and not each time.
    let lines = hub.lines.all();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("nobody else can open"), "{lines:?}");
    hub.stop().await
}

/// A lamp that every press asks, because it stays off, and what a browser sends
/// when somebody presses its button.
async fn a_press(hub: &Hub) -> Result<(String, UnboundedReceiver<Command>), TestError> {
    static WITHOUT_POWER: ControlError = ControlError::Unreachable(String::new());
    let does = Does::Nothing(&WITHOUT_POWER);
    let (lamp, asked) = hub.add_switched("light", "Lamp", "off", does)?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/").await?.token()?;
    let origin = format!("http://{}", hub.address);
    let fields = [
        ("entity", &*lamp),
        ("action", "turn_on"),
        ("token", &*token),
    ];
    Ok((browser.form("/action", &origin, &fields), asked))
}

/// The page has told its reader by then that the button did not work.
#[tokio::test]
async fn what_a_browser_has_given_up_while_it_waited_is_not_done_any_more() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (press, mut asked) = a_press(&hub).await?;
    let clients = a_full_house(&hub).await?;
    let mut gives_up = hub.client().await?;
    gives_up.send(&press).await?;
    drop(gives_up);
    let mut waits = hub.client().await?;
    waits.send(&press).await?;
    drop(clients);
    assert_eq!(waits.answer().await?.status, 503);
    // Whatever was begun has come to its end then.
    hub.stop().await?;
    asked.try_recv()?;
    assert!(asked.try_recv().is_err(), "it was asked twice");
    Ok(())
}

/// The same when the hub was busy with something else, or its computer asleep.
#[tokio::test]
async fn what_a_browser_has_given_up_on_an_open_connection_is_not_done_either() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (press, mut asked) = a_press(&hub).await?;
    let mut gives_up = hub.client().await?;
    is_served(&mut gives_up).await?;
    gives_up.send_and_leave(&press)?;
    let mut waits = hub.client().await?;
    waits.send(&press).await?;
    assert_eq!(waits.answer().await?.status, 503);
    hub.stop().await?;
    asked.try_recv()?;
    assert!(asked.try_recv().is_err(), "it was asked twice");
    Ok(())
}

#[tokio::test]
async fn one_address_never_has_more_than_half_of_the_room() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut clients = connected(&hub, computer(1), OF_ONE_ADDRESS).await?;
    let mut one_more = Client::connect_from(computer(1), hub.address).await?;
    assert_eq!(one_more.rest().await?, "", "one more was let in");

    // Others are not concerned, and neither are those that are there.
    connected(&hub, computer(2), 1).await?;
    for client in &mut clients {
        is_served(client).await?;
    }
    // One that leaves makes room for one that comes.
    let mut last = clients.pop().ok_or("nobody is there")?;
    last.send("GET /attic HTTP/1.1\r\nHost: hub\r\nConnection: close\r\n\r\n")
        .await?;
    last.rest().await?;
    drop(last);
    connected(&hub, computer(1), 1).await?;
    hub.stop().await
}
