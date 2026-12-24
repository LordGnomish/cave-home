// SPDX-License-Identifier: Apache-2.0
//! Under which names the page of a home is shown.

use crate::client::Client;
use crate::support::{Hub, Scratch, TestError, TestResult};
use cave_home_portal_server::{Entrance, Known, KnownNames};
use tokio::net::TcpListener;

/// Ask for the page as `host`.
async fn ask(hub: &Hub, host: &str, path: &str) -> Result<crate::client::Answer, TestError> {
    let mut client: Client = hub.client().await?;
    let request = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nAccept-Language: de\r\n\r\n");
    client.send(request).await?;
    client.answer().await
}

async fn start(known: Known) -> Result<(Hub, KnownNames, Scratch), TestError> {
    let folder = Scratch::new()?;
    let names = KnownNames::default();
    names.are_now(known);
    let entrance = Entrance {
        known: names.clone(),
        ..Entrance::default()
    };
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    Ok((
        Hub::start_behind(listener, entrance, folder.path())?,
        names,
        folder,
    ))
}

/// These are the names that no page in the internet can have.
const AT_HOME: [&str; 7] = [
    "127.0.0.1:8123",
    "203.0.113.4",
    "[2001:db8::7]:8123",
    "localhost:8123",
    "raspberrypi:8123",
    "raspberrypi.local",
    "RaspberryPi.fritz.box:8123",
];

#[tokio::test]
async fn a_name_that_is_not_known_is_refused_once_the_home_knows_its_names() -> TestResult {
    let (hub, names, _folder) = start(Known {
        names: vec!["home.example.org".parse()?, "*.house.example.org".parse()?],
        are_all: true,
        address: "192.0.2.7:8123".to_owned(),
        vouched_for: Vec::new(),
    })
    .await?;
    let ours = [
        "home.example.org",
        "HOME.example.org:443",
        "a.house.example.org",
    ];
    for host in AT_HOME.into_iter().chain(ours) {
        assert_eq!(ask(&hub, host, "/sign-in").await?.status, 200, "{host}");
    }
    assert_eq!(hub.lines.all(), [""; 0]);
    for host in [
        "example.net",
        "home.example.org.example.net",
        "a b",
        "home.example.net:8123",
    ] {
        let answer = ask(&hub, host, "/sign-in").await?;
        assert_eq!(answer.status, 421, "{host}");
        assert_eq!(answer.header("set-cookie"), None);
        assert!(
            answer
                .body
                .contains("Dein Zuhause kennt diesen Namen nicht")
        );
        assert!(answer.body.contains("href=\"http://192.0.2.7:8123/\""));
        // And with its own style sheet.
        let (_, style) = answer
            .body
            .split_once("href=\"/assets/")
            .ok_or("no style")?;
        let style = format!("/assets/{}", style.split('"').next().unwrap_or_default());
        assert_eq!(ask(&hub, host, &style).await?.status, 200);
    }
    // One line, and not one for each.
    let lines = hub.lines.all();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("not shown as example.net"), "{lines:?}");

    // Somebody has given it another name.
    names.are_now(Known {
        names: vec!["example.net".parse()?],
        are_all: true,
        ..Known::default()
    });
    assert_eq!(ask(&hub, "example.net", "/sign-in").await?.status, 200);
    assert_eq!(ask(&hub, "home.example.org", "/sign-in").await?.status, 421);
    hub.stop().await
}

/// Nobody who has a proxy or a name for their home is locked out by an update.
#[tokio::test]
async fn until_then_every_name_is_answered_and_the_log_says_it() -> TestResult {
    let (hub, _names, _folder) = start(Known::default()).await?;
    for host in AT_HOME {
        assert_eq!(ask(&hub, host, "/sign-in").await?.status, 200, "{host}");
    }
    assert_eq!(hub.lines.all(), [""; 0]);
    let long = format!("{}.example.org", "x".repeat(200));
    for host in [&long, "home.example.org"] {
        assert_eq!(ask(&hub, host, "/sign-in").await?.status, 200, "{host}");
    }
    let lines = hub.lines.all();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("does not know"), "{lines:?}");
    assert!(!lines[0].contains(&"x".repeat(101)), "{lines:?}");
    hub.stop().await
}

#[tokio::test]
async fn a_request_says_once_whom_it_is_for() -> TestResult {
    let (hub, _names, _folder) = start(Known::default()).await?;
    for host in ["", "Host: hub\r\nHost: hub\r\n"] {
        let mut client = hub.client().await?;
        client.send(format!("GET / HTTP/1.1\r\n{host}\r\n")).await?;
        assert_eq!(client.answer().await?.status, 400, "{host:?}");
    }
    hub.stop().await
}
