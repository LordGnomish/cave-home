// SPDX-License-Identifier: Apache-2.0
//! What everybody gets, signed in or not: the files of the pages, a page for
//! an address where nothing is, and no answer at all without a proper request.

use crate::client::Answer;
use crate::support::{Hub, Scratch, TestResult};
use cave_home_portal::autogen::auto_dashboard;
use cave_home_portal::label::Lang;
use cave_home_portal::page::{DeviceSignIn, HomeView, Pages};
use cave_home_portal::serving::{self, PAGE_HEADERS};
use cave_home_portal::theme::Theme;
use cave_home_portal::view_mode::ViewMode;
use cave_home_portal::{area, words};
use std::collections::HashMap;

/// The addresses of the files that the page of the home names.
fn files() -> Vec<String> {
    let home = area::Home::new();
    let page = Pages {
        theme: &Theme::cave_home_default(),
        lang: Lang::En,
        form_token: "",
        alarms: &[],
        refused: None,
    }
    .home(&HomeView {
        home: &home,
        dashboard: &auto_dashboard(&home, Lang::En),
        states: &HashMap::new(),
        mode: ViewMode::default(),
        has_energy: false,
        device_sign_in: DeviceSignIn {
            address: "",
            name: "",
            password_file: "",
        },
        has_calendars: false,
        lists: &[],
    });
    page.split('"')
        .filter(|value| value.starts_with("/assets/"))
        .map(str::to_owned)
        .collect()
}

/// Every header of `expected` must be in `answer`, and no other of the same
/// name.
pub fn has_headers(answer: &Answer, expected: &[serving::Header]) {
    for (name, value) in expected {
        assert_eq!(answer.header(name), Some(*value), "{name}: {answer:?}");
    }
}

#[tokio::test]
async fn every_file_that_a_page_names_is_there_for_everybody() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let addresses = files();
    assert_eq!(addresses.len(), 4, "{addresses:?}");
    for address in addresses {
        let answer = hub.browser("en").get(&address).await?;
        let file = serving::file(&address).ok_or("no such file")?;
        assert_eq!(answer.status, 200, "{address}");
        assert_eq!(answer.body, file.body, "{address}");
        has_headers(&answer, &file.headers());
    }
    hub.stop().await
}

#[tokio::test]
async fn a_question_for_the_head_is_answered_without_the_body() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut client = hub.client().await?;
    let address = files().pop().ok_or("no files")?;
    let file = serving::file(&address).ok_or("no such file")?;
    // Two requests in one go: what follows the first head is the next answer.
    let next = "GET /attic HTTP/1.1\r\nHost: hub\r\n\r\n";
    let request = format!("HEAD {address} HTTP/1.1\r\nHost: hub\r\n\r\n{next}");
    client.send(request).await?;
    let head = client.head().await?;
    assert_eq!(head.status, 200);
    has_headers(&head, &file.headers());
    let length = file.body.len().to_string();
    assert_eq!(head.header("content-length"), Some(&*length));
    assert_eq!(client.answer().await?.status, 404);
    hub.stop().await
}

#[tokio::test]
async fn an_address_without_a_page_has_one_that_says_so_in_every_language() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    for (language, lang) in [
        ("tr", Lang::Tr),
        ("en", Lang::En),
        ("de-AT,de;q=0.8", Lang::De),
        ("fi", Lang::En),
    ] {
        let mut browser = hub.browser(language);
        for path in ["/attic", "/sign-in/", "/assets/portal.css"] {
            let answer = browser.get(path).await?;
            assert_eq!(answer.status, 404, "{path}");
            has_headers(&answer, PAGE_HEADERS);
            let says = words::NO_PAGE.text(lang);
            assert!(answer.body.contains(says), "{language}: {}", answer.body);
        }
    }
    hub.stop().await
}

#[tokio::test]
async fn an_address_answers_to_nothing_but_what_it_is_for() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let file = files().pop().ok_or("no files")?;
    for line in [
        format!("POST {file}"),
        "PUT /".to_owned(),
        "DELETE /".to_owned(),
        "POST /".to_owned(),
        "OPTIONS /action".to_owned(),
        "GET /action".to_owned(),
        "POST /events".to_owned(),
        "PATCH /sign-in".to_owned(),
    ] {
        let mut client = hub.client().await?;
        client
            .send(format!("{line} HTTP/1.1\r\nHost: hub\r\n\r\n"))
            .await?;
        let answer = client.answer().await?;
        assert_eq!(answer.status, 404, "{line}");
        assert!(answer.body.contains(words::NO_PAGE.text(Lang::En)));
    }
    hub.stop().await
}

/// RFC 9112, section 3.2: a request without its one `Host` is a mistake, and a
/// form is compared with it.
#[tokio::test]
async fn a_request_says_once_which_home_it_is_for() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    for (hosts, status) in [
        ("", 400),
        ("Host: hub\r\nHost: hub\r\n", 400),
        ("Host: hub\r\n", 404),
        ("Host: hub:8123\r\n", 404),
    ] {
        let mut client = hub.client().await?;
        let request = format!("GET /attic HTTP/1.1\r\n{hosts}\r\n");
        client.send(request).await?;
        assert_eq!(client.answer().await?.status, status, "{hosts:?}");
    }
    hub.stop().await
}

/// Room for the cookies of every other program on the computer, and an end. It
/// makes no difference what the connection was used for before.
#[tokio::test]
async fn the_head_of_a_request_has_a_largest_size() -> TestResult {
    const LARGEST: usize = 16 * 1024;
    let request = |size: usize| {
        let (start, end) = ("GET /attic HTTP/1.1\r\nHost: hub\r\nCookie: a=", "\r\n\r\n");
        let cookie = "x".repeat(size - start.len() - end.len());
        format!("{start}{cookie}{end}")
    };
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    for (size, status) in [(LARGEST, 404), (LARGEST + 1, 431), (10 * LARGEST, 431)] {
        for before in [None, Some(100), Some(5_000), Some(LARGEST)] {
            let mut client = hub.client().await?;
            if let Some(before) = before {
                client.send(request(before)).await?;
                assert_eq!(client.answer().await?.status, 404, "{before}");
            }
            client.send(request(size)).await?;
            let head = client.head().await?;
            assert_eq!(head.status, status, "{size} after {before:?}");
        }
    }
    hub.stop().await
}
