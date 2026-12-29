// SPDX-License-Identifier: Apache-2.0
//! The address at which a device leaves what it has to say: a weather station that
//! asks for nothing, cannot sign in and speaks plain HTTP.

use crate::client::Client;
use crate::support::{Hub, Scratch, TestError, TestResult};
use cave_home_portal_server::{Delivered, Deliveries, Delivery, Entrance, Plain};
use cave_home_tls::Certificates;
use parking_lot::Mutex;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;
use tokio::net::TcpListener;

const WORD: &str = "0123456789abcdef0123456789abcdef";

type Fields = Vec<(String, String)>;

/// What has been delivered.
#[derive(Clone, Default)]
struct Heard(Arc<Mutex<Vec<Fields>>>, Arc<AtomicUsize>);

impl Heard {
    /// Listen at the address with [`WORD`]. Whatever has a field `odd` is not taken.
    fn at(&self, deliveries: &Deliveries) -> Result<Delivery, TestError> {
        let heard = self.0.clone();
        let others = self.1.clone();
        let taken = deliveries.open(WORD, move |delivered| {
            let Delivered::Form(fields) = delivered else {
                others.fetch_add(1, Ordering::Relaxed);
                return false;
            };
            heard.lock().push(fields.to_vec());
            fields.iter().all(|(name, _)| name != "odd")
        });
        Ok(taken.ok_or("there is something at this address")?)
    }

    fn count(&self) -> usize {
        self.0.lock().len()
    }

    /// How often something came that is no form.
    fn others(&self) -> usize {
        self.1.load(Ordering::Relaxed)
    }
}

struct House {
    hub: Hub,
    deliveries: Deliveries,
    _folder: Scratch,
}

impl House {
    async fn start(entrance: Entrance) -> Result<Self, TestError> {
        let folder = Scratch::new()?;
        let deliveries = entrance.deliveries.clone();
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        Ok(Self {
            hub: Hub::start_behind(listener, entrance, folder.path())?,
            deliveries,
            _folder: folder,
        })
    }

    /// The status and the body of the answer to `method path` with `body`.
    async fn send(&self, line: &str, body: &str) -> Result<(u16, String), TestError> {
        let kind = "Content-Type: application/x-www-form-urlencoded";
        let length = body.len();
        let head = format!("{line} HTTP/1.1\r\nHost: hub\r\n{kind}\r\nContent-Length: {length}");
        let mut client = Client::connect(self.hub.address).await?;
        client.send(format!("{head}\r\n\r\n{body}")).await?;
        let answer = client.answer().await?;
        Ok((answer.status, answer.body))
    }

    /// The status of the answer to something that is delivered from the address `from`.
    async fn deliver_from(&self, from: IpAddr) -> Result<u16, TestError> {
        let mut client = Client::connect_from(from, self.hub.address).await?;
        let head = format!("POST /api/webhook/{WORD} HTTP/1.1\r\nHost: hub\r\n");
        let kind = "Content-Type: application/x-www-form-urlencoded\r\nContent-Length: 3";
        client.send(format!("{head}{kind}\r\n\r\na=1")).await?;
        Ok(client.answer().await?.status)
    }

    async fn deliver(&self, word: &str, body: &str) -> Result<(u16, String), TestError> {
        self.send(&format!("POST /api/webhook/{word}"), body).await
    }
}

#[tokio::test]
async fn a_device_says_something_without_signing_in() -> TestResult {
    let house = House::start(Entrance::default()).await?;
    let heard = Heard::default();
    let _delivery = heard.at(&house.deliveries)?;
    let answer = house.deliver(WORD, "tempf=50.0&model=GW+2000%41").await?;
    assert_eq!(answer, (200, "OK".to_owned()));
    let expected = [("tempf", "50.0"), ("model", "GW 2000A")];
    let expected = expected.map(|(name, value)| (name.to_owned(), value.to_owned()));
    assert_eq!(*heard.0.lock(), [expected.to_vec()]);
    // Whoever listens does not want this one.
    assert_eq!(house.deliver(WORD, "odd=1").await?.0, 400);
    house.hub.stop().await
}

/// It is as if there were nothing, and nobody can tell that somebody is near.
#[tokio::test]
async fn another_address_is_no_page() -> TestResult {
    let house = House::start(Entrance::default()).await?;
    let nothing = house.deliver(WORD, "a=1").await?;
    assert_eq!(nothing.0, 404);
    let heard = Heard::default();
    let delivery = heard.at(&house.deliveries)?;
    let longer = format!("{WORD}0");
    let upper = WORD.to_uppercase();
    let other = WORD.replace('f', "e");
    for word in ["", &WORD[..31], &longer, &upper, &other, "?", "../webhook"] {
        assert_eq!(house.deliver(word, "a=1").await?, nothing, "{word}");
    }
    for method in ["GET", "PUT", "DELETE"] {
        let line = format!("{method} /api/webhook/{WORD}");
        assert_eq!(house.send(&line, "a=1").await?.0, 404, "{method}");
    }
    assert_eq!(heard.count(), 0);
    // Whoever asks is told nothing, and whoever listens knows that somebody has.
    assert_eq!(heard.others(), 3);
    // With the protocol of Wunderground a station writes what it measures right behind
    // what somebody has typed into it.
    for asked in [&format!("{WORD}?ID=1"), &format!("{WORD}ID=1"), &other] {
        let line = format!("GET /api/webhook/{asked}");
        assert_eq!(house.send(&line, "").await?.0, 404, "{asked}");
    }
    assert_eq!(heard.others(), 5);
    // Nobody listens any more.
    assert_eq!(house.deliver(WORD, "a=1").await?.0, 200);
    drop(delivery);
    assert_eq!(house.deliver(WORD, "a=1").await?, nothing);
    assert_eq!(heard.count(), 1);
    house.hub.stop().await
}

#[tokio::test]
async fn what_is_too_large_or_no_form_is_not_taken() -> TestResult {
    let house = House::start(Entrance::default()).await?;
    let heard = Heard::default();
    let _delivery = heard.at(&house.deliveries)?;
    let large = format!("a={}", "1".repeat(16 * 1024));
    for body in [&*large, "a=%zz"] {
        assert_eq!(house.deliver(WORD, body).await?.0, 400);
    }
    let mut client = Client::connect(house.hub.address).await?;
    let start = format!("POST /api/webhook/{WORD} HTTP/1.1\r\nHost: hub\r\n");
    let start = start + "Content-Type: application/json\r\nContent-Length: 2\r\n\r\n{}";
    client.send(start).await?;
    assert_eq!(client.answer().await?.status, 400);
    assert_eq!((heard.count(), heard.others()), (0, 3));
    house.hub.stop().await
}

/// A device that goes wrong, or somebody who has the address, does not keep the home
/// busy.
#[tokio::test]
async fn there_is_an_end_to_how_often_something_is_taken() -> TestResult {
    let house = House::start(Entrance::default()).await?;
    let heard = Heard::default();
    let _delivery = heard.at(&house.deliveries)?;
    let mut answers = Vec::new();
    for _ in 0..70 {
        answers.push(house.deliver(WORD, "a=1").await?.0);
    }
    assert_eq!(answers[..60], [200; 60]);
    assert_eq!(answers[60..], [429; 10]);
    assert_eq!(heard.count(), 60);
    // The page is there all the same.
    assert_eq!(house.send("GET /sign-in", "").await?.0, 200);
    house.hub.stop().await
}

/// Each device has its own.
#[tokio::test]
async fn one_device_does_not_take_the_place_of_another() -> TestResult {
    let house = House::start(Entrance::default()).await?;
    let heard = Heard::default();
    let _delivery = heard.at(&house.deliveries)?;
    let from = |last: u8| IpAddr::V4(Ipv4Addr::new(127, 0, 0, last));
    let station = from(2);
    assert_eq!(house.deliver_from(station).await?, 200);
    for _ in 0..60 {
        assert_eq!(house.deliver_from(from(3)).await?, 200);
    }
    assert_eq!(house.deliver_from(from(3)).await?, 429);
    // There is room for some, and the first ones keep their places.
    for last in 4..=9 {
        assert_eq!(house.deliver_from(from(last)).await?, 200, "{last}");
    }
    assert_eq!(house.deliver_from(from(10)).await?, 429);
    assert_eq!(house.deliver_from(station).await?, 200);
    house.hub.stop().await
}

/// A station knows no encryption. It is heard also where every page is encrypted, and
/// under whatever name it has the home.
#[tokio::test]
async fn a_station_speaks_plainly_in_every_home() -> TestResult {
    let folder = Scratch::new()?;
    let names = ["127.0.0.1".parse()?];
    let now = SystemTime::now();
    let certificates = Certificates::prepare(folder.path(), None, &names, &[], now, |_| {})?;
    let entrance = Entrance {
        encryption: Some(certificates.acceptor()),
        plain: Plain::LedOn,
        ..Entrance::default()
    };
    let known = entrance.known.clone();
    let house = House::start(entrance).await?;
    known.are_now(cave_home_portal_server::Known {
        are_all: true,
        ..Default::default()
    });
    let heard = Heard::default();
    let _delivery = heard.at(&house.deliveries)?;
    assert_eq!(house.send("GET /", "").await?.0, 307);
    let body = "a=1";
    let mut client = Client::connect(house.hub.address).await?;
    let start = format!("POST /api/webhook/{WORD} HTTP/1.1\r\nHost: weather.example.com\r\n");
    let start = start + "Content-Type: application/x-www-form-urlencoded\r\nContent-Length: 3\r\n";
    client.send(format!("{start}\r\n{body}")).await?;
    assert_eq!(client.answer().await?.status, 200);
    assert_eq!(heard.count(), 1);
    house.hub.stop().await
}

#[test]
fn an_address_that_somebody_can_guess_is_none() -> TestResult {
    let deliveries = Deliveries::default();
    let take = |_: Delivered<'_>| true;
    for word in ["", "garden", &WORD[..31], &format!("{}/", &WORD[..31])] {
        assert!(deliveries.open(word, take).is_none(), "{word}");
    }
    let first = deliveries.open(WORD, take).ok_or("not opened")?;
    // There is one who listens.
    assert!(deliveries.open(WORD, take).is_none());
    drop(first);
    assert!(deliveries.open(WORD, take).is_some());
    Ok(())
}
