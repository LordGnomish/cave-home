// SPDX-License-Identifier: Apache-2.0
//! Homes with a proxy in front. It is believed if the household has named it.

use crate::client::{Answer, Browser};
use crate::support::{Hub, Scratch, TestError, TestResult};
use cave_home_portal_server::{Entrance, Known, KnownNames, Plain};
use cave_home_tls::Certificates;
use std::net::IpAddr;
use std::time::SystemTime;
use tokio::net::TcpListener;

/// The address of the proxy of the household. All of 127.0.0.0/8 is this computer.
const PROXY: &str = "127.0.0.9";
const DOMAIN: &str = "home.example.org";

async fn start(entrance: Entrance) -> Result<(Hub, Scratch), TestError> {
    let folder = Scratch::new()?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let entrance = Entrance {
        proxies: vec![PROXY.parse()?],
        ..entrance
    };
    Ok((
        Hub::start_behind(listener, entrance, folder.path())?,
        folder,
    ))
}

/// What a proxy at `from` sends for somebody at `client`, who has a page of
/// `https://home.example.org` open.
struct Through {
    browser: Browser,
    said: String,
}

impl Through {
    fn new(hub: &Hub, from: &str, said: &str) -> Result<Self, TestError> {
        let mut browser = hub.browser("en");
        browser.from = from.parse::<IpAddr>()?;
        Ok(Self {
            browser,
            said: said.to_owned(),
        })
    }

    fn with_headers(&self, request: &str) -> String {
        request.replacen("\r\n", &format!("\r\n{}", self.said), 1)
    }

    async fn get(&mut self, path: &str) -> Result<Answer, TestError> {
        let request = self.browser.head(&format!("GET {path}")) + "\r\n";
        let request = self.with_headers(&request);
        self.browser.ask(&request).await
    }

    /// Try to sign in with `password` from the page of `origin`.
    async fn sign_in(&mut self, password: &str, origin: &str) -> Result<Answer, TestError> {
        let token = self.get("/sign-in").await?.token()?;
        let fields = [("token", &*token), ("password", password)];
        let form = self.browser.form("/sign-in", origin, &fields);
        let form = self.with_headers(&form);
        self.browser.ask(&form).await
    }
}

fn said(client: &str, proto: &str) -> String {
    format!(
        "X-Forwarded-For: {client}\r\nX-Forwarded-Proto: {proto}\r\nX-Forwarded-Host: {DOMAIN}\r\n"
    )
}

#[tokio::test]
async fn a_family_signs_in_through_its_proxy() -> TestResult {
    let (hub, _folder) = start(Entrance::default()).await?;
    let mut phone = Through::new(&hub, PROXY, &said("198.51.100.7", "https"))?;
    let password = hub.password.clone();
    let answer = phone.sign_in(&password, "https://home.example.org").await?;
    assert_eq!(answer.leads_to(), Some("/"), "{answer:?}");
    let cookie = answer.header("set-cookie").ok_or("no cookie")?;
    assert!(cookie.starts_with("__Host-cave-home-session="), "{cookie}");
    assert!(cookie.ends_with("; Secure"), "{cookie}");
    assert_eq!(phone.get("/").await?.status, 200);
    // The name behind the proxy is not that of the page any more.
    let other = phone.sign_in(&password, "https://192.0.2.7:8123").await;
    assert!(other.is_err() || other?.header("set-cookie").is_none());
    hub.stop().await
}

/// Six wrong tries of one phone make that phone wait, and nobody else.
#[tokio::test]
async fn the_pauses_after_wrong_tries_are_for_the_address_behind_the_proxy() -> TestResult {
    let (hub, _folder) = start(Entrance::default()).await?;
    let origin = "https://home.example.org";
    for number in 0..6 {
        // What somebody writes in front makes no difference.
        let line = said(&format!("203.0.113.{number}, 198.51.100.7"), "https");
        let mut one = Through::new(&hub, PROXY, &line)?;
        let answer = one.sign_in("aaaa-aaaa-aaaa", origin).await?;
        let expected = if number < 4 { "wrong" } else { "again" };
        let message = answer.header("set-cookie").unwrap_or_default();
        assert!(message.contains(expected), "{number}: {message}");
    }
    let mut other = Through::new(&hub, PROXY, &said("198.51.100.8", "https"))?;
    let answer = other.sign_in("aaaa-aaaa-aaaa", origin).await?;
    let message = answer.header("set-cookie").unwrap_or_default();
    assert!(message.contains("=wrong"), "{message}");
    let lines = hub.lines.all();
    assert!(
        lines.iter().any(|line| line.contains("198.51.100.7")),
        "{lines:?}"
    );
    assert!(!lines.concat().contains(PROXY), "{lines:?}");
    hub.stop().await
}

/// With IPv6 a computer has as many addresses as it likes.
#[tokio::test]
async fn the_addresses_of_one_ipv6_network_count_together() -> TestResult {
    let (hub, _folder) = start(Entrance::default()).await?;
    let mut last = String::new();
    for number in 0..5 {
        let line = said(&format!("2001:db8:1:2::{number}"), "https");
        let mut one = Through::new(&hub, PROXY, &line)?;
        let answer = one
            .sign_in("aaaa-aaaa-aaaa", "https://home.example.org")
            .await?;
        answer
            .header("set-cookie")
            .unwrap_or_default()
            .clone_into(&mut last);
    }
    assert!(last.contains("=again"), "{last}");
    hub.stop().await
}

/// Everybody can send these headers. From somebody who is no proxy of the household
/// they say nothing, and the request is answered as before.
#[tokio::test]
async fn nobody_else_is_believed() -> TestResult {
    let (hub, _folder) = start(Entrance::default()).await?;
    for number in 0..5 {
        let line = format!("X-Forwarded-For: 198.51.100.{number}\r\nX-Forwarded-Proto: https\r\n");
        let mut one = Through::new(&hub, "127.0.0.1", &line)?;
        let origin = format!("http://{}", hub.address);
        let answer = one.sign_in("aaaa-aaaa-aaaa", &origin).await?;
        let cookie = answer.header("set-cookie").unwrap_or_default();
        assert!(cookie.starts_with("cave-home-message="), "{cookie}");
        assert!(!cookie.contains("Secure"), "{cookie}");
        let expected = if number < 4 { "=wrong" } else { "=again" };
        assert!(cookie.contains(expected), "{number}: {cookie}");
    }
    let lines = hub.lines.all();
    let about: Vec<_> = lines
        .iter()
        .filter(|line| line.contains("trusted_proxies"))
        .collect();
    assert_eq!(about.len(), 1, "{lines:?}");
    assert!(about[0].contains("the proxy 127.0.0.1 "), "{lines:?}");
    hub.stop().await
}

/// A home that shows its page over HTTPS only, behind a proxy that sees to that.
#[tokio::test]
async fn a_proxy_that_has_https_is_not_led_on() -> TestResult {
    let certificates = Scratch::new()?;
    let names = ["127.0.0.1".parse()?];
    let certificates = Certificates::prepare(
        certificates.path(),
        None,
        &names,
        &[],
        SystemTime::now(),
        |_| {},
    )?;
    let (hub, _folder) = start(Entrance {
        encryption: Some(certificates.acceptor()),
        plain: Plain::LedOn,
        remembers_https: Some(true),
        ..Entrance::default()
    })
    .await?;
    for (from, line, status) in [
        (PROXY, said("198.51.100.7", "https"), 200),
        (PROXY, said("198.51.100.7", "http"), 307),
        // It does not say how somebody came, so nobody knows whether others can read
        // along. And somebody who has the address of a proxy can open the page too.
        (PROXY, "X-Forwarded-For: 198.51.100.7\r\n".to_owned(), 307),
        (PROXY, String::new(), 307),
        (PROXY, "X-Forwarded-Proto: https\r\n".to_owned(), 307),
        ("127.0.0.1", said("198.51.100.7", "https"), 307),
    ] {
        let mut one = Through::new(&hub, from, &line)?;
        let answer = one.get("/sign-in").await?;
        assert_eq!(answer.status, status, "{from} {line}");
        if status == 307 && line.contains("X-Forwarded-Host") && from == PROXY {
            let expected = "https://home.example.org/sign-in";
            assert_eq!(answer.header("location"), Some(expected));
        }
        let remembers = answer.header("strict-transport-security").is_some();
        assert_eq!(remembers, status == 200, "{line}");
    }
    // The person at the hub can do something about that, and hears of it once.
    let lines = hub.lines.all();
    let about = lines
        .iter()
        .filter(|line| line.contains("X-Forwarded-Proto"));
    assert_eq!(about.count(), 1, "{lines:?}");
    hub.stop().await
}

/// The name that the browser has asked the proxy for is the one that counts.
#[tokio::test]
async fn the_name_that_the_proxy_was_asked_for_has_to_be_known() -> TestResult {
    let known = KnownNames::default();
    known.are_now(Known {
        names: vec![DOMAIN.parse()?],
        are_all: true,
        ..Known::default()
    });
    let (hub, _folder) = start(Entrance {
        known,
        ..Entrance::default()
    })
    .await?;
    let line = said("198.51.100.7", "https");
    let mut one = Through::new(&hub, PROXY, &line)?;
    assert_eq!(one.get("/sign-in").await?.status, 200);
    let mut other = Through::new(&hub, PROXY, &line.replace(DOMAIN, "home.example.net"))?;
    assert_eq!(other.get("/sign-in").await?.status, 421);
    hub.stop().await
}
