// SPDX-License-Identifier: Apache-2.0
//! Who is asked for, who asks, and in which form. That is looked at before
//! anything is done, and before the body of a request has arrived.

use crate::client::{Answer, Client};
use crate::support::{Home, PODS, TestError, TestResult, pod};

/// The headers with which a browser would let another page have the answer.
fn lets_others_have_it(answer: &Answer) -> bool {
    let mut names = answer.headers.iter().map(|(name, _)| name);
    names.any(|name| name.to_ascii_lowercase().starts_with("access-control-"))
}

/// The answer to `line` with nothing but `headers`.
async fn ask(home: &Home, line: &str, headers: &str) -> Result<Answer, TestError> {
    home.ask(format!("{line} HTTP/1.1\r\n{headers}\r\n")).await
}

#[tokio::test]
async fn this_computer_is_asked_by_its_address_or_as_localhost() -> TestResult {
    let home = Home::start().await?;
    let port = home.address.port();
    for host in [
        "127.0.0.1",
        "127.9.9.9",
        "localhost",
        "LocalHost",
        "[::1]",
        "[0:0:0:0:0:0:0:1]",
        "[::ffff:127.0.0.1]",
    ] {
        let answer = ask(&home, "GET /healthz", &format!("Host: {host}:{port}\r\n")).await?;
        assert_eq!(answer.status, 200, "{host}: {answer:?}");
        assert!(!lets_others_have_it(&answer), "{answer:?}");
    }
    home.stop().await
}

/// The name of a page can lead to this computer as well.
#[tokio::test]
async fn whoever_asks_for_somebody_else_is_told_where_the_home_is() -> TestResult {
    let home = Home::start().await?;
    let (address, port) = (home.address, home.address.port());
    // The home is only there for this computer, so nobody else has a name for it.
    let own_name = std::fs::read_to_string("/proc/sys/kernel/hostname")?;
    let body = pod("web");
    for host in [
        format!("example.net:{port}"),
        "example.net".to_owned(),
        format!("localhost.example.net:{port}"),
        format!("127.0.0.1.example.net:{port}"),
        format!("127.1:{port}"),
        format!("192.0.2.7:{port}"),
        format!("[2001:db8::7]:{port}"),
        format!("0.0.0.0:{port}"),
        format!("{}:{port}", own_name.trim()),
        // Without the port it is the one of HTTP, which is another one.
        "127.0.0.1".to_owned(),
        "localhost".to_owned(),
        format!("localhost:{}", port ^ 1),
    ] {
        let headers = format!("Host: {host}\r\n");
        let answer = ask(&home, "GET /healthz", &headers).await?;
        assert_eq!(answer.status, 403, "{host}: {answer:?}");
        assert!(
            answer.body.contains(&format!("use http://{address} ")),
            "{answer:?}"
        );
        assert!(!lets_others_have_it(&answer), "{answer:?}");

        let length = body.len();
        let request = format!(
            "POST {PODS} HTTP/1.1\r\n{headers}Content-Type: application/json\r\nContent-Length: \
             {length}\r\n\r\n{body}"
        );
        assert_eq!(home.ask(request).await?.status, 403, "{host}");
        assert!(!home.has_pod("web").await?, "{host}");
    }
    home.stop().await
}

/// RFC 9112, section 3.2.
#[tokio::test]
async fn a_request_says_once_whom_it_is_for() -> TestResult {
    let home = Home::start().await?;
    let (address, port) = (home.address, home.address.port());
    for headers in [
        String::new(),
        format!("Host: {address}\r\nHost: {address}\r\n"),
        format!("Host: {address}\r\nHost: example.net\r\n"),
        "Host: \r\n".to_owned(),
        "Host: 127.0.0.1:\r\n".to_owned(),
        "Host: 127.0.0.1:http\r\n".to_owned(),
        format!("Host: 127.0.0.1:+{port}\r\n"),
        format!("Host: 127.0.0.1:{}\r\n", u32::from(port) + 65536),
        format!("Host: somebody@{address}\r\n"),
        format!("Host: {address}/healthz\r\n"),
        format!("Host: 127.0.0.1, {address}\r\n"),
        format!("Host: http://{address}\r\n"),
        format!("Host: ::1:{port}\r\n"),
        format!("Host: [::1:{port}\r\n"),
    ] {
        let answer = ask(&home, "GET /healthz", &headers).await?;
        assert_eq!(answer.status, 400, "{headers:?}: {answer:?}");
        assert!(!answer.body.is_empty(), "{headers:?}");
    }
    home.stop().await
}

/// It counts more than `Host` (RFC 9112, section 3.2.2).
#[tokio::test]
async fn the_whole_address_in_the_first_line_says_whom_it_is_for() -> TestResult {
    let home = Home::start().await?;
    let address = home.address;
    let (here, elsewhere) = (format!("Host: {address}\r\n"), "Host: example.net\r\n");
    for (target, host, status) in [
        (format!("http://{address}/healthz"), &*here, 200),
        (format!("HTTP://{address}/healthz"), &here, 200),
        (format!("http://{address}/healthz"), elsewhere, 200),
        ("http://example.net/healthz".to_owned(), &here, 403),
        // This home does not encrypt anything.
        (format!("https://{address}/healthz"), &here, 403),
        (format!("ws://{address}/healthz"), &here, 403),
        (format!("http://somebody@{address}/healthz"), &here, 400),
        // `Host` has to be there all the same.
        (format!("http://{address}/healthz"), "", 400),
    ] {
        let answer = ask(&home, &format!("GET {target}"), host).await?;
        assert_eq!(answer.status, status, "{target}, {host:?}: {answer:?}");
    }
    home.stop().await
}

/// A browser says for every request which page it is from.
#[tokio::test]
async fn a_page_from_elsewhere_gets_no_answer_and_changes_nothing() -> TestResult {
    let home = Home::start().await?;
    let (address, port) = (home.address, home.address.port());
    for from in [
        "Origin: http://example.net\r\n".to_owned(),
        "Origin: null\r\n".to_owned(),
        "Origin: \r\n".to_owned(),
        // Another program on this computer has pages, too.
        format!("Origin: http://localhost:{}\r\n", port ^ 1),
        format!("Origin: http://localhost:{port}\r\n"),
        "Origin: http://127.0.0.1\r\n".to_owned(),
        format!("Origin: https://{address}\r\n"),
        format!("Origin: http://{address}.example.net\r\n"),
        format!("Origin: http://example.net/{address}\r\n"),
        format!("Origin: http://{address}\r\nOrigin: null\r\n"),
        "Sec-Fetch-Site: cross-site\r\n".to_owned(),
        "Sec-Fetch-Site: same-site\r\n".to_owned(),
        "Sec-Fetch-Site: \r\n".to_owned(),
        "Sec-Fetch-Site: none\r\nSec-Fetch-Site: cross-site\r\n".to_owned(),
        format!("Origin: http://{address}\r\nSec-Fetch-Site: cross-site\r\n"),
    ] {
        let create = home.with_body(&format!("POST {PODS}"), &from, &pod("web"));
        // A page may send these without asking first (Fetch, "CORS-safelisted
        // method" and "CORS-safelisted request-header").
        let plain = create.replacen("application/json", "text/plain", 1);
        for request in [
            home.head("GET /api/v1/nodes", &from),
            home.head("HEAD /healthz", &from).replacen("HEAD", "GET", 1),
            home.head("GET /api/v1/pods?watch=true", &from),
            create,
            plain,
            home.head(&format!("DELETE {PODS}/none"), &from),
            // This is how it asks.
            home.head(
                &format!("OPTIONS {PODS}/none"),
                &format!("{from}Access-Control-Request-Method: DELETE\r\n"),
            ),
        ] {
            let answer = home.ask(&request).await?;
            assert_eq!(answer.status, 403, "{request}: {answer:?}");
            assert!(!lets_others_have_it(&answer), "{answer:?}");
        }
        assert!(!home.has_pod("web").await?, "{from}");
    }
    home.stop().await
}

/// A person types the address, or goes on from there.
#[tokio::test]
async fn what_a_person_opens_in_a_browser_is_answered() -> TestResult {
    let home = Home::start().await?;
    let own = format!("Origin: http://{}\r\n", home.address);
    for from in [
        "Sec-Fetch-Site: none\r\n",
        "Sec-Fetch-Site: same-origin\r\n",
        &own,
        &format!("{own}Sec-Fetch-Site: same-origin\r\n"),
    ] {
        let answer = home.ask(home.head("GET /healthz", from)).await?;
        assert_eq!(answer.status, 200, "{from}: {answer:?}");
        assert!(!lets_others_have_it(&answer), "{answer:?}");
    }
    home.stop().await
}

/// `body` for `line` with `kind`, a header or none.
fn typed(home: &Home, line: &str, kind: &str, body: &str) -> String {
    let length = body.len();
    home.head(line, &format!("{kind}Content-Length: {length}\r\n")) + body
}

#[tokio::test]
async fn an_object_says_that_it_is_one() -> TestResult {
    let home = Home::start().await?;
    let kinds = [
        "application/json",
        "application/json; charset=utf-8",
        "Application/JSON ;charset=utf-8",
        "application/yaml",
    ];
    for (number, kind) in kinds.into_iter().enumerate() {
        let name = format!("pod-{number}");
        let kind = format!("Content-Type: {kind}\r\n");
        let request = typed(&home, &format!("POST {PODS}"), &kind, &pod(&name));
        assert_eq!(home.ask(request).await?.status, 201, "{kind}");
    }
    for (kind, status) in [
        ("application/merge-patch+json", 200),
        ("application/strategic-merge-patch+json", 200),
        // It is an object, and is not done as one of the others would be.
        ("application/apply-patch+yaml", 415),
    ] {
        let kind = format!("Content-Type: {kind}\r\n");
        let patch = r#"{"metadata":{"labels":{"colour":"red"}}}"#;
        let request = typed(&home, &format!("PATCH {PODS}/pod-0"), &kind, patch);
        assert_eq!(home.ask(request).await?.status, status, "{kind}");
    }
    home.stop().await
}

/// Before a page sends something else than a form or plain text, its browser
/// asks whether it may.
#[tokio::test]
async fn whatever_a_page_could_send_without_asking_changes_nothing() -> TestResult {
    let home = Home::start().await?;
    assert_eq!(home.ask(home.create("web")).await?.status, 201);
    let web = format!("{PODS}/web");
    for kind in [
        "",
        "Content-Type: \r\n",
        "Content-Type: text/plain\r\n",
        "Content-Type: text/plain; charset=utf-8\r\n",
        "Content-Type: application/x-www-form-urlencoded\r\n",
        "Content-Type: multipart/form-data; boundary=x\r\n",
        "Content-Type: text/plain; application/json\r\n",
        "Content-Type: text/plain;+json\r\n",
        "Content-Type: application/json, text/plain\r\n",
        "Content-Type: application/json\r\nContent-Type: text/plain\r\n",
        "Content-Type: json\r\n",
        "Content-Type: text/json\r\n",
        // The home cannot read these.
        "Content-Type: application/vnd.kubernetes.protobuf\r\n",
        "Content-Type: application/octet-stream\r\n",
    ] {
        let labels = r#"{"metadata":{"labels":{"colour":"red"}}}"#;
        for (line, body) in [
            (format!("POST {PODS}"), &*pod("made")),
            (format!("PUT {web}"), &pod("web")),
            (format!("PATCH {web}"), labels),
            (format!("DELETE {web}"), "{}"),
            // Nothing is something as well.
            (format!("POST {PODS}"), ""),
            (format!("PATCH {web}"), ""),
        ] {
            let answer = home.ask(typed(&home, &line, kind, body)).await?;
            assert_eq!(answer.status, 415, "{line}, {kind:?}: {answer:?}");
        }
        assert!(!home.has_pod("made").await?, "{kind:?}");
        let web = home.ask(home.head(&format!("GET {web}"), "")).await?;
        assert_eq!(web.status, 200, "{kind:?}");
        assert!(!web.body.contains("colour"), "{kind:?}");
    }
    home.stop().await
}

/// A page has to ask before it sends a `DELETE`, whatever is in it.
#[tokio::test]
async fn nothing_has_to_be_said_about_a_body_that_is_not_there() -> TestResult {
    let home = Home::start().await?;
    assert_eq!(home.ask(home.create("web")).await?.status, 201);
    let delete = home.head(&format!("DELETE {PODS}/web"), "");
    assert_eq!(home.ask(delete).await?.status, 200);
    assert!(!home.has_pod("web").await?);
    home.stop().await
}

/// Nobody sends a large body in vain.
#[tokio::test]
async fn whoever_is_refused_hears_it_before_the_body() -> TestResult {
    let home = Home::start().await?;
    let address = home.address;
    for (headers, status) in [
        (
            "Host: example.net\r\nContent-Type: application/json\r\n".to_owned(),
            403,
        ),
        (
            format!("Host: {address}\r\nOrigin: null\r\nContent-Type: application/json\r\n"),
            403,
        ),
        (
            format!("Host: {address}\r\nContent-Type: text/plain\r\n"),
            415,
        ),
    ] {
        for expects in ["", "Expect: 100-continue\r\n"] {
            let mut client = Client::connect(address).await?;
            let head =
                format!("POST {PODS} HTTP/1.1\r\n{headers}{expects}Content-Length: 1000\r\n\r\n");
            client.send(head).await?;
            let answer = client.answer().await?;
            assert_eq!(answer.status, status, "{headers:?}: {answer:?}");
            assert_eq!(answer.header("connection"), Some("close"));
        }
    }
    home.stop().await
}

/// It is read by whoever has typed something wrong, and not only by people who
/// know the words (Charter §6.3).
#[tokio::test]
async fn a_refusal_is_a_plain_sentence() -> TestResult {
    let home = Home::start().await?;
    let own = format!("Host: {}\r\n", home.address);
    for (headers, stands_alone) in [
        (String::new(), false),
        ("Host: example.net\r\n".to_owned(), true),
        (format!("{own}Origin: null\r\n"), true),
        (format!("{own}Content-Type: text/plain\r\n"), false),
    ] {
        let answer = ask(&home, &format!("POST {PODS}"), &headers).await?;
        // The form in which `kubectl` shows it, whatever it was about to do.
        let message = if stands_alone {
            let kind = answer.header("content-type");
            assert_eq!(kind, Some("text/plain; charset=utf-8"), "{answer:?}");
            assert_eq!(answer.status, 403, "{answer:?}");
            assert!(!answer.body.contains(['{', '"']), "{answer:?}");
            answer.body
        } else {
            let status: serde_json::Value = serde_json::from_str(&answer.body)?;
            assert_eq!(status["kind"], "Status", "{answer:?}");
            assert_eq!(status["code"], answer.status, "{answer:?}");
            status["message"].as_str().ok_or("no sentence")?.to_owned()
        };
        assert!(message.split_whitespace().count() > 5, "{message}");
        let lower = message.to_ascii_lowercase();
        for word in [
            "apiserver",
            "authority",
            "cors",
            "cross",
            "header",
            "loopback",
            "media",
            "origin",
            "server",
            "site",
        ] {
            assert!(!lower.contains(word), "`{word}` in: {message}");
        }
    }
    home.stop().await
}
