// SPDX-License-Identifier: Apache-2.0
//! What a request is and what is none (RFC 9110, RFC 9112). Whatever has not
//! arrived as a whole, or can be read in two ways, is not carried out.

use crate::client::Client;
use crate::support::{Home, PODS, TestResult, pod};

/// `body` in chunks of ten bytes at most (RFC 9112, section 7.1).
fn in_chunks(body: &str) -> String {
    let chunks = body.as_bytes().chunks(10).map(|chunk| {
        let text = String::from_utf8_lossy(chunk);
        format!("{:x}\r\n{text}\r\n", chunk.len())
    });
    chunks.collect::<String>() + "0\r\n\r\n"
}

/// Every one of `requests` is refused with 400, and none of them has made the
/// pod it is about.
async fn are_refused(home: &Home, requests: &[(&str, String)], about: &str) -> TestResult {
    for (what, request) in requests {
        let mut client = Client::connect(home.address).await?;
        client.send(request).await?;
        let answer = client
            .head()
            .await
            .map_err(|error| format!("{what}: {error}"))?;
        assert_eq!(answer.status, 400, "{what}");
        assert_eq!(answer.header("connection"), Some("close"), "{what}");
        client.rest().await?;
        assert!(!home.has_pod(about).await?, "{what}");
    }
    Ok(())
}

#[tokio::test]
async fn an_answer_has_its_status_its_headers_and_its_body() -> TestResult {
    let home = Home::start().await?;
    let mut client = Client::connect(home.address).await?;
    client.send(home.head("GET /healthz", "")).await?;
    let answer = client.rest().await?;
    assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer:?}");
    assert!(
        answer.contains("\r\nContent-Type: text/plain; charset=utf-8\r\n"),
        "{answer:?}"
    );
    assert!(answer.contains("\r\nContent-Length: 2\r\n"), "{answer:?}");
    assert!(answer.contains("\r\nConnection: close\r\n"), "{answer:?}");
    assert!(answer.ends_with("\r\n\r\nok"), "{answer:?}");

    for (request, first_line) in [
        (home.create("web"), "HTTP/1.1 201 Created\r\n"),
        (
            home.head("GET /api/v1/nodes/none", ""),
            "HTTP/1.1 404 Not Found\r\n",
        ),
        (
            home.head("TRACE /api/v1/nodes", ""),
            "HTTP/1.1 405 Method Not Allowed\r\n",
        ),
        (home.create("web"), "HTTP/1.1 409 Conflict\r\n"),
    ] {
        let mut client = Client::connect(home.address).await?;
        client.send(request).await?;
        let answer = client.rest().await?;
        assert!(answer.starts_with(first_line), "{answer:?}");
    }
    home.stop().await
}

#[tokio::test]
async fn the_name_of_a_header_is_the_same_in_capital_letters() -> TestResult {
    let home = Home::start().await?;
    for name in ["Accept", "accept", "ACCEPT"] {
        let table = format!("{name}: application/json;as=Table;v=v1;g=meta.k8s.io\r\n");
        let answer = home
            .ask(home.head("GET /api/v1/nodes?limit=5", &table))
            .await?;
        assert!(answer.body.contains("\"kind\":\"Table\""), "{answer:?}");
    }
    home.stop().await
}

/// It may come in as many pieces as it likes.
#[tokio::test]
async fn a_body_has_the_length_that_was_said() -> TestResult {
    let home = Home::start().await?;
    let request = home.create("web");
    let (head, body) = request.split_at(request.find("\r\n\r\n").ok_or("no head")? + 4);
    let mut client = Client::connect(home.address).await?;
    for piece in [head, &body[..5], &body[5..]] {
        client.send(piece).await?;
        tokio::task::yield_now().await;
    }
    assert_eq!(client.answer().await?.status, 201);
    assert!(home.has_pod("web").await?);

    // The same length twice is one (RFC 9112, section 6.3).
    let twice = format!("Content-Length: {}\r\n", pod("again").len());
    let request = home.with_body(&format!("POST {PODS}"), &twice, &pod("again"));
    assert_eq!(home.ask(request).await?.status, 201);
    home.stop().await
}

#[tokio::test]
async fn a_body_can_come_in_chunks() -> TestResult {
    let home = Home::start().await?;
    let headers = "Content-Type: application/json\r\nTransfer-Encoding: chunked\r\n";
    let request = home.head(&format!("POST {PODS}"), headers) + &in_chunks(&pod("web"));
    assert_eq!(home.ask(request).await?.status, 201);
    assert!(home.has_pod("web").await?);
    home.stop().await
}

#[tokio::test]
async fn a_length_that_is_none_is_refused() -> TestResult {
    let home = Home::start().await?;
    let body = pod("web");
    let length = body.len();
    let with = |lengths: &str| {
        let headers = format!("Content-Type: application/json\r\n{lengths}");
        home.head(&format!("POST {PODS}"), &headers) + &body
    };
    let requests = [
        (
            "another one",
            with(&format!(
                "Content-Length: {length}\r\nContent-Length: 2\r\n"
            )),
        ),
        ("a letter", with("Content-Length: abc\r\n")),
        ("a sign", with(&format!("Content-Length: +{length}\r\n"))),
        ("nothing", with("Content-Length: \r\n")),
        (
            "too large for a number",
            with(&format!("Content-Length: {length}{}\r\n", "0".repeat(30))),
        ),
    ];
    are_refused(&home, &requests, "web").await?;
    home.stop().await
}

/// The chunks count, and the connection ends with the answer (RFC 9112,
/// section 6.1): what stands behind them is not a request.
#[tokio::test]
async fn with_chunks_a_length_does_not_count() -> TestResult {
    let home = Home::start().await?;
    let chunks = "Transfer-Encoding: chunked\r\n";
    for (name, length) in [("one", 4), ("two", 100_000)] {
        let length = format!("Content-Length: {length}\r\n");
        for (name, headers) in [
            (format!("{name}-first"), format!("{length}{chunks}")),
            (format!("{name}-last"), format!("{chunks}{length}")),
        ] {
            let headers = format!("Content-Type: application/json\r\n{headers}");
            let request = home.head(&format!("POST {PODS}"), &headers)
                + &in_chunks(&pod(&name))
                + &home.create("behind");
            let answer = home.ask(request).await?;
            assert_eq!(answer.status, 201, "{headers:?}");
            assert_eq!(answer.header("connection"), Some("close"), "{headers:?}");
            assert!(home.has_pod(&name).await?, "{headers:?}");
            assert!(!home.has_pod("behind").await?, "{headers:?}");
        }
    }
    home.stop().await
}

/// It ends where nobody can say where the body ends, or does not begin.
#[tokio::test]
async fn chunks_that_are_none_are_refused() -> TestResult {
    let home = Home::start().await?;
    let with = |coding: &str, body: &str| {
        let headers = format!("Content-Type: application/json\r\nTransfer-Encoding: {coding}\r\n");
        home.head(&format!("POST {PODS}"), &headers) + body
    };
    let whole = in_chunks(&pod("web"));
    let requests = [
        (
            "chunks are not the last coding",
            with("chunked, gzip", &whole),
        ),
        ("another coding", with("gzip", &whole)),
        ("no size", with("chunked", "\r\n\r\n")),
        ("a size that is no number", with("chunked", "xyz\r\n")),
        ("a size with a sign", with("chunked", "+a\r\n")),
        (
            "a size that is too large",
            with("chunked", "fffffffffffffffff\r\n"),
        ),
        (
            "more than was said",
            with("chunked", &whole.replacen("\r\n{", "\r\n{{", 1)),
        ),
        (
            "chunks before HTTP had them",
            with("chunked", &whole).replacen("HTTP/1.1", "HTTP/1.0", 1),
        ),
    ];
    for (what, request) in &requests {
        let mut client = Client::connect(home.address).await?;
        client.send(request).await?;
        let answer = client.rest().await?;
        assert!(
            answer.starts_with("HTTP/1.1 400") || answer.starts_with("HTTP/1.0 400"),
            "{what}: {answer:?}"
        );
        assert!(!home.has_pod("web").await?, "{what}");
    }
    home.stop().await
}

#[tokio::test]
async fn a_head_that_is_none_is_refused() -> TestResult {
    let home = Home::start().await?;
    let line = format!("DELETE {PODS}/web");
    let with = |header: &str| home.head(&line, header);
    let requests = [
        ("no address and no version", "GET\r\n\r\n".to_owned()),
        ("no version", "GET /healthz\r\n\r\n".to_owned()),
        (
            "a version there is not",
            "GET /healthz HTTP/3.7\r\n\r\n".to_owned(),
        ),
        ("an empty method", " /healthz HTTP/1.1\r\n\r\n".to_owned()),
        (
            "a method with a colon",
            with("").replacen("DELETE", "DEL:ETE", 1),
        ),
        (
            "a blank in the address",
            with("").replacen("/web", "/we b", 1),
        ),
        ("a header without a colon", with("Accept\r\n")),
        ("a header without a name", with(": a\r\n")),
        ("a blank in the name of a header", with("Ac cept: a\r\n")),
        ("a blank before the colon", with("Content-Length : 5\r\n")),
        (
            "a blank before the first header",
            with("").replacen("Host", " Host", 1),
        ),
        ("a header in two lines", with("Accept: a\r\n b\r\n")),
        (
            "the end of a line in a value",
            with("Accept: a\rContent-Length: 5\r\n"),
        ),
        (
            "a byte without a meaning in a value",
            with("Accept: a\0\r\n"),
        ),
        (
            "the greeting of HTTP/2",
            "PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_owned(),
        ),
    ];
    for (what, request) in &requests {
        let mut client = Client::connect(home.address).await?;
        client.send(request).await?;
        let answer = client.rest().await?;
        // Nobody who speaks HTTP/2 understands an answer.
        let expected = if what.contains("HTTP/2") {
            ""
        } else {
            "HTTP/1.1 400 Bad Request\r\n"
        };
        assert!(answer.starts_with(expected), "{what}: {answer:?}");
        assert!(!answer.contains(" 200 "), "{what}: {answer:?}");
    }
    home.stop().await
}

/// A line may end without the CR (RFC 9112, section 2.2).
#[tokio::test]
async fn a_line_can_end_with_a_line_feed_alone() -> TestResult {
    let home = Home::start().await?;
    let request = home.head("GET /healthz", "").replace("\r\n", "\n");
    assert_eq!(home.ask(request).await?.body, "ok");
    home.stop().await
}

/// Nobody knows what the rest would have been.
#[tokio::test]
async fn a_request_that_is_cut_off_is_not_carried_out() -> TestResult {
    let home = Home::start().await?;
    assert_eq!(home.ask(home.create("web")).await?.status, 201);
    let options = r#"{"kind":"DeleteOptions","apiVersion":"v1"}"#;
    let longer = options.len() + 1;
    let delete = home.with_body(&format!("DELETE {PODS}/web"), "", options);
    let made = format!("Content-Length: {}", pod("made").len());
    for request in [
        // In the middle of the head, also where it looks like one.
        home.head(&format!("DELETE {PODS}/web"), "")
            .trim_end()
            .to_owned(),
        home.head(&format!("DELETE {PODS}/web"), "")
            .trim_end()
            .to_owned()
            + "\r\n",
        // In the middle of the body, also where that is JSON already.
        delete.replacen(
            &format!("Length: {}", options.len()),
            &format!("Length: {longer}"),
            1,
        ),
        home.create("made").replacen(
            &made,
            &format!("Content-Length: {}", pod("made").len() + 1),
            1,
        ),
        // Before the last chunk.
        home.head(
            &format!("POST {PODS}"),
            "Content-Type: application/json\r\nTransfer-Encoding: chunked\r\n",
        ) + in_chunks(&pod("made")).trim_end_matches("0\r\n\r\n"),
    ] {
        let mut client = Client::connect(home.address).await?;
        client.send(&request).await?;
        client.is_done().await?;
        let answer = client.rest().await?;
        assert!(
            answer.is_empty() || answer.starts_with("HTTP/1.1 400"),
            "{request}: {answer}"
        );
        assert!(home.has_pod("web").await?, "{request}");
        assert!(!home.has_pod("made").await?, "{request}");
    }
    home.stop().await
}

/// Whoever has sent all of it and nothing more hears the answer.
#[tokio::test]
async fn whoever_is_done_with_sending_is_answered() -> TestResult {
    let home = Home::start().await?;
    let mut client = Client::connect(home.address).await?;
    client.send(home.create("web")).await?;
    client.is_done().await?;
    assert_eq!(client.answer().await?.status, 201);
    home.stop().await
}

/// So nothing depends on where one request ends and another one begins.
#[tokio::test]
async fn a_connection_has_one_request() -> TestResult {
    let home = Home::start().await?;
    for first in [home.head("GET /healthz", ""), home.create("first")] {
        let answer = home.ask(first + &home.create("second")).await?;
        assert!(answer.status < 300, "{answer:?}");
        assert_eq!(answer.header("connection"), Some("close"));
        assert!(!home.has_pod("second").await?);
    }
    home.stop().await
}

#[tokio::test]
async fn whoever_asks_first_whether_to_send_the_body_is_told() -> TestResult {
    let home = Home::start().await?;
    let request = home.with_body(
        &format!("POST {PODS}"),
        "Expect: 100-continue\r\n",
        &pod("web"),
    );
    let (head, body) = request.split_at(request.find("\r\n\r\n").ok_or("no head")? + 4);
    let mut client = Client::connect(home.address).await?;
    client.send(head).await?;
    assert_eq!(client.head().await?.status, 100);
    client.send(body).await?;
    assert_eq!(client.answer().await?.status, 201);
    assert!(home.has_pod("web").await?);
    home.stop().await
}

/// `HEAD` is `GET` without the body (RFC 9110, section 9.3.2).
#[tokio::test]
async fn the_head_of_an_answer_can_be_had_alone() -> TestResult {
    let home = Home::start().await?;
    for path in [
        "/healthz",
        "/version",
        "/api/v1/nodes",
        "/api/v1/nodes/hub-01",
        "/api/v1/nodes/none",
    ] {
        let whole = home.ask(home.head(&format!("GET {path}"), "")).await?;
        let mut client = Client::connect(home.address).await?;
        client.send(home.head(&format!("HEAD {path}"), "")).await?;
        let head = client.head().await?;
        assert_eq!(head.status, whole.status, "{path}");
        for name in ["content-length", "content-type"] {
            assert_eq!(head.header(name), whole.header(name), "{path}");
        }
        assert_eq!(client.rest().await?, "", "{path}");
    }
    home.stop().await
}

#[tokio::test]
async fn a_method_does_what_it_is_for_or_nothing() -> TestResult {
    let home = Home::start().await?;
    assert_eq!(home.ask(home.create("web")).await?.status, 201);
    let web = format!("{PODS}/web");
    let to_read = "GET, HEAD";
    let to_a_pod = "GET, HEAD, PUT, PATCH, DELETE";
    for (method, path, status, allowed) in [
        // It is not known (RFC 9110, section 9.1).
        ("BREW", "/healthz", 501, None),
        ("BREW", &*web, 501, None),
        ("get", "/healthz", 501, None),
        // It is, and not for this (section 15.5.6).
        ("DELETE", "/healthz", 405, Some(to_read)),
        ("POST", "/version", 405, Some(to_read)),
        ("PUT", "/metrics", 405, Some(to_read)),
        ("DELETE", "/api", 405, Some(to_read)),
        ("DELETE", "/apis/apps/v1", 405, Some(to_read)),
        ("DELETE", "/openapi/v3", 405, Some(to_read)),
        ("DELETE", "/openapi/v3/api/v1", 405, Some(to_read)),
        ("POST", &*web, 405, Some(to_a_pod)),
        ("TRACE", &*web, 405, Some(to_a_pod)),
        ("OPTIONS", &*web, 405, Some(to_a_pod)),
        ("OPTIONS", PODS, 405, Some("GET, HEAD, POST")),
        ("DELETE", PODS, 405, Some("GET, HEAD, POST")),
    ] {
        let request = home.with_body(&format!("{method} {path}"), "", "{}");
        let answer = home.ask(request).await?;
        assert_eq!(answer.status, status, "{method} {path}: {answer:?}");
        assert_eq!(answer.header("allow"), allowed, "{method} {path}");
        assert!(home.has_pod("web").await?, "{method} {path}");
    }
    home.stop().await
}

/// The third part of a path is no word more or less for the second one.
#[tokio::test]
async fn what_belongs_to_a_pod_is_not_the_pod() -> TestResult {
    let home = Home::start().await?;
    assert_eq!(home.ask(home.create("web")).await?.status, 201);
    for (method, part, status) in [
        ("DELETE", "log", 405),
        ("DELETE", "status", 404),
        ("DELETE", "anything", 404),
        ("GET", "log", 200),
        ("GET", "anything", 404),
        ("GET", "anything?watch=true", 404),
    ] {
        let request = home.head(&format!("{method} {PODS}/web/{part}"), "");
        let answer = home.ask(request).await?;
        assert_eq!(answer.status, status, "{method} {part}: {answer:?}");
        assert!(home.has_pod("web").await?, "{method} {part}");
    }
    home.stop().await
}

/// `kubectl delete pods -l …` lists them first and deletes what it hears.
#[tokio::test]
async fn a_list_has_only_what_was_selected() -> TestResult {
    let home = Home::start().await?;
    for name in ["one", "two"] {
        let labels = format!(r#""name":"{name}","labels":{{"app":"{name}"}}"#);
        let pod = pod(name).replacen(&format!(r#""name":"{name}""#), &labels, 1);
        let request = home.with_body(&format!("POST {PODS}"), "", &pod);
        assert_eq!(home.ask(request).await?.status, 201);
    }
    let query = "labelSelector=app%3Done";
    let list = home
        .ask(home.head(&format!("GET {PODS}?{query}"), ""))
        .await?;
    assert!(list.body.contains(r#""name":"one""#), "{list:?}");
    assert!(!list.body.contains(r#""name":"two""#), "{list:?}");
    // `kubectl wait` lists the objects first when it hears 422.
    for (query, status) in [
        ("labelSelector=%zz", 400),
        ("labelSelector=a+in+b&watch=true", 400),
        ("fieldSelector=metadata.nam!%3Dx&watch=true", 400),
        ("resourceVersion=x&watch=true", 400),
        ("sendInitialEvents=true&watch=true", 422),
        ("sendInitialEvents=true", 422),
    ] {
        let answer = home
            .ask(home.head(&format!("GET {PODS}?{query}"), ""))
            .await?;
        assert_eq!(answer.status, status, "{answer:?}");
    }
    home.stop().await
}

/// A letter is the same letter when it is written with a percent sign
/// (RFC 3986, section 6.2.2.2). What is no name here, because it would be read
/// in two ways, is refused.
#[tokio::test]
async fn a_path_has_one_meaning() -> TestResult {
    let home = Home::start().await?;
    assert_eq!(home.ask(home.create("web")).await?.status, 201);
    for path in [
        "/api/v1/namespaces/default/pods/%77eb",
        "/%61pi/v1/namespaces/%64efault/pods/web",
    ] {
        let answer = home.ask(home.head(&format!("GET {path}"), "")).await?;
        assert_eq!(answer.status, 200, "{path}: {answer:?}");
    }
    assert_eq!(home.ask(home.head("GET /he%61lthz", "")).await?.body, "ok");
    for path in [
        "/api/v1/namespaces/default/pods/../pods/web",
        "/api/v1/namespaces/default/pods/%2e%2E/pods/web",
        "/api/v1/namespaces/default/pods/./web",
        "/api/v1/namespaces/default/pods%2Fweb",
        "/api/v1/namespaces/default/pods/web%2f",
        "/api/v1/namespaces/default/pods/web%00",
        "/api/v1/namespaces/default/pods/web%0d%0a",
        "/api/v1/namespaces/default/pods/web%25",
        "/api/v1/namespaces/default/pods/web%",
        "/api/v1/namespaces/default/pods/web%4",
        "/api/v1/namespaces/default/pods/web%zz",
        "/api/v1/namespaces/default/pods/web%ff",
        "/healthz/../version",
    ] {
        for method in ["GET", "DELETE"] {
            let answer = home.ask(home.head(&format!("{method} {path}"), "")).await?;
            assert_eq!(answer.status, 400, "{method} {path}: {answer:?}");
            assert!(home.has_pod("web").await?, "{method} {path}");
        }
    }
    home.stop().await
}

/// RFC 9112, section 3.2.
#[tokio::test]
async fn the_first_line_can_have_the_whole_address() -> TestResult {
    let home = Home::start().await?;
    let address = home.address;
    let whole = home.head(&format!("GET http://{address}/healthz"), "");
    assert_eq!(home.ask(whole).await?.body, "ok");
    // These name nothing that is here: a way through the home to somewhere
    // else, and all of it.
    for line in [&format!("CONNECT {address}"), "OPTIONS *"] {
        let answer = home.ask(home.head(line, "")).await?;
        assert_eq!(answer.status, 400, "{answer:?}");
    }
    home.stop().await
}

#[tokio::test]
async fn whoever_speaks_an_older_http_is_answered() -> TestResult {
    let home = Home::start().await?;
    let mut client = Client::connect(home.address).await?;
    let request = home
        .head("GET /healthz", "")
        .replacen("HTTP/1.1", "HTTP/1.0", 1);
    client.send(request).await?;
    let answer = client.rest().await?;
    assert!(answer.starts_with("HTTP/1.0 200 OK\r\n"), "{answer:?}");
    assert!(answer.ends_with("\r\n\r\nok"), "{answer:?}");
    home.stop().await
}
