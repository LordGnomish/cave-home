// SPDX-License-Identifier: Apache-2.0
//! The page over HTTPS, on the same port as the plain one.

use crate::client::{Browser, Client};
use crate::support::{Hub, Scratch, TestError, TestResult, within};
use cave_home_portal_server::{Entrance, Known, KnownNames, Plain, Trust};
use cave_home_tls::{Certificates, Name, provider};
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore, SupportedProtocolVersion};
use std::fmt::Write;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

/// A home with its encrypted page.
struct House {
    hub: Hub,
    certificates: Certificates,
    names: Vec<Name>,
    known: KnownNames,
    folder: Scratch,
}

/// The cookies that a button for signing out takes away over HTTPS.
const BOTH: [&str; 2] = ["__Host-cave-home-session=", "cave-home-session="];

impl House {
    async fn start(plain: Plain) -> Result<Self, TestError> {
        Self::start_with(Entrance {
            plain,
            ..Entrance::default()
        })
        .await
    }

    async fn start_with(entrance: Entrance) -> Result<Self, TestError> {
        let folder = Scratch::new()?;
        let names = vec!["127.0.0.1".parse()?];
        let certificates =
            Certificates::prepare(folder.path(), None, &names, &[], SystemTime::now(), |_| {})?;
        let authority = certificates.authority();
        let trust = Trust::Kept {
            certificate: authority.der().to_vec(),
            title: authority.title(),
            fingerprint: authority.fingerprint(),
            thumbprint: authority.thumbprint(),
        };
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let known = entrance.known.clone();
        let entrance = Entrance {
            encryption: Some(certificates.acceptor()),
            trust: entrance.trust.or_else(|| Some(Arc::new(trust))),
            ..entrance
        };
        Ok(Self {
            hub: Hub::start_behind(listener, entrance, folder.path())?,
            certificates,
            names,
            known,
            folder,
        })
    }

    async fn connect(&self) -> Result<TlsStream<TcpStream>, TestError> {
        let versions = rustls::DEFAULT_VERSIONS;
        connect(&self.certificates, self.hub.address, versions).await
    }

    /// The answer to the button for signing out this browser, which has `cookie`.
    async fn sign_out(&self, cookie: &str) -> Result<String, TestError> {
        let page = self.head("GET /sign-out") + &format!("Cookie: {cookie}\r\n\r\n");
        let page = self.ask(&page).await?;
        let origin = format!("https://{}", self.hub.address);
        let form = self.form(&page, &origin, cookie)?;
        let form = form.replacen("POST /sign-in", "POST /sign-out", 1);
        let length = |form: &str| form.split("\r\n\r\n").nth(1).map_or(0, str::len);
        let before = format!("Content-Length: {}", length(&form));
        let form = form + "&action=here";
        let form = form.replace(&before, &format!("Content-Length: {}", length(&form)));
        self.ask(&form).await
    }

    /// The answer to `request` over HTTPS, as text. The connection ends with it.
    async fn ask(&self, request: &str) -> Result<String, TestError> {
        let mut stream = self.connect().await?;
        let request = request.replacen("\r\n", "\r\nConnection: close\r\n", 1);
        within(stream.write_all(request.as_bytes())).await??;
        let mut answer = Vec::new();
        within(stream.read_to_end(&mut answer)).await??;
        Ok(String::from_utf8(answer)?)
    }

    /// The first line and the headers for this home.
    fn head(&self, line: &str) -> String {
        format!("{line} HTTP/1.1\r\nHost: {}\r\n", self.hub.address)
    }

    /// Sign in over HTTPS. Returns the cookies as a browser sends them back.
    async fn sign_in(&self) -> Result<String, TestError> {
        let page = self.ask(&(self.head("GET /sign-in") + "\r\n")).await?;
        let cookie = cookies_in(&page).concat();
        let form = self.form(&page, &format!("https://{}", self.hub.address), &cookie)?;
        let answer = self.ask(&form).await?;
        assert!(answer.contains("location: /\r\n"), "{answer}");
        Ok(cookies_in(&answer).concat())
    }

    /// The form for signing in that is on `page`.
    fn form(&self, page: &str, origin: &str, cookie: &str) -> Result<String, TestError> {
        let (_, rest) = page
            .split_once("name=\"token\" value=\"")
            .ok_or("no form")?;
        let (token, _) = rest.split_once('"').ok_or("no token")?;
        let body = format!("token={token}&password={}", self.hub.password);
        Ok(format!(
            "{}Origin: {origin}\r\nCookie: {cookie}\r\n\
             Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
            self.head("POST /sign-in"),
            body.len()
        ))
    }
}

/// An encrypted connection of somebody who trusts the authority of the home.
async fn connect(
    certificates: &Certificates,
    address: SocketAddr,
    versions: &[&'static SupportedProtocolVersion],
) -> Result<TlsStream<TcpStream>, TestError> {
    let mut roots = RootCertStore::empty();
    let authority = certificates.authority().der().to_vec();
    roots.add(CertificateDer::from(authority))?;
    let config = ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(versions)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let stream = within(TcpStream::connect(address)).await??;
    let name = ServerName::from(address.ip());
    Ok(within(TlsConnector::from(Arc::new(config)).connect(name, stream)).await??)
}

/// What `Set-Cookie` says in `answer`, without the attributes.
fn cookies_in(answer: &str) -> Vec<String> {
    let lines = answer.lines();
    let cookies = lines.filter_map(|line| line.strip_prefix("set-cookie: "));
    cookies
        .filter_map(|cookie| Some(cookie.split(';').next()?.to_owned()))
        .collect()
}

#[tokio::test]
async fn one_port_has_the_plain_page_and_the_encrypted_one() -> TestResult {
    let house = House::start(Plain::Answered).await?;
    let plain = house.hub.browser("en").get("/sign-in").await?;
    assert_eq!(plain.status, 200);
    let cookie = plain.header("set-cookie").ok_or("no cookie")?;
    assert!(cookie.starts_with("cave-home-session="), "{cookie}");
    assert!(!cookie.contains("Secure"), "{cookie}");
    for versions in [&[&rustls::version::TLS12][..], &[&rustls::version::TLS13]] {
        let mut stream = connect(&house.certificates, house.hub.address, versions).await?;
        stream
            .write_all((house.head("GET /sign-in") + "Connection: close\r\n\r\n").as_bytes())
            .await?;
        let mut answer = String::new();
        within(stream.read_to_string(&mut answer)).await??;
        assert!(answer.starts_with("HTTP/1.1 200 OK"), "{answer}");
        let cookie = answer.lines().find(|line| line.starts_with("set-cookie: "));
        let cookie = cookie.ok_or("no cookie")?;
        assert!(cookie.starts_with("set-cookie: __Host-cave-home-session="));
        for attribute in ["; Secure", "; Path=/;", "; HttpOnly", "; SameSite=Lax"] {
            assert!(cookie.contains(attribute), "{cookie}");
        }
        assert!(!cookie.contains("Domain"), "{cookie}");
        assert!(!answer.contains("strict-transport-security"), "{answer}");
    }
    house.hub.stop().await
}

#[tokio::test]
async fn a_family_signs_in_and_hears_what_happens_over_https() -> TestResult {
    let house = House::start(Plain::Answered).await?;
    let lamp = house
        .hub
        .add("light", "Porch", Some(("off", serde_json::json!({}))))?;
    let cookie = house.sign_in().await?;
    assert!(cookie.starts_with("__Host-cave-home-session="), "{cookie}");
    let home = house.head("GET /") + &format!("Cookie: {cookie}\r\n\r\n");
    let home = house.ask(&home).await?;
    assert!(home.contains("Porch"), "{home}");

    let mut stream = house.connect().await?;
    let events = house.head("GET /events") + &format!("Cookie: {cookie}\r\n\r\n");
    stream.write_all(events.as_bytes()).await?;
    let mut heard = String::new();
    let mut told = false;
    while !heard.contains("data: ") || !heard.contains(&lamp) {
        let mut bytes = [0; 4096];
        let count = within(stream.read(&mut bytes)).await??;
        assert!(count > 0, "{heard}");
        heard.push_str(&String::from_utf8_lossy(&bytes[..count]));
        if !told && heard.contains("\r\n\r\n") {
            assert!(heard.contains("text/event-stream"), "{heard}");
            house.hub.report(&lamp, "on", serde_json::json!({}))?;
            told = true;
        }
    }
    house.hub.stop().await
}

/// The button takes the cookie away under the name that it has there.
#[tokio::test]
async fn somebody_signs_out_over_https() -> TestResult {
    let house = House::start(Plain::Answered).await?;
    let cookie = house.sign_in().await?;
    let answer = house.sign_out(&cookie).await?;
    assert_eq!(cookies_in(&answer), BOTH, "{answer}");
    let home = house.head("GET /") + &format!("Cookie: {cookie}\r\n\r\n");
    let home = house.ask(&home).await?;
    assert!(home.contains("location: /sign-in"), "{home}");
    house.hub.stop().await
}

/// Both ways are there at first, so a phone may be signed in on both. Whoever gives it
/// away signs out once.
#[tokio::test]
async fn whoever_signs_out_over_https_is_out_on_the_plain_page_too() -> TestResult {
    let house = House::start(Plain::Answered).await?;
    let mut phone = house.hub.signed_in("en").await?;
    let mut other = house.hub.signed_in("en").await?;
    let plain = phone.cookies.get("cave-home-session").ok_or("no cookie")?;
    let cookie = format!("{}; cave-home-session={plain}", house.sign_in().await?);
    let answer = house.sign_out(&cookie).await?;
    assert_eq!(cookies_in(&answer), BOTH, "{answer}");
    // The session has ended, and not only its cookie is gone.
    assert_eq!(phone.get("/").await?.leads_to(), Some("/sign-in"));
    assert_eq!(other.get("/").await?.status, 200);
    house.hub.stop().await
}

/// The disk fails after the plain session was written down. The one over HTTPS never
/// was, so only the other one would come back with the next start. The page says so.
#[tokio::test]
async fn the_page_says_it_when_only_the_plain_session_would_come_back() -> TestResult {
    let house = House::start(Plain::Answered).await?;
    let mut phone = house.hub.signed_in("en").await?;
    let list = house.folder.path().join("portal-sessions.json");
    within(async {
        while !list.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    std::fs::remove_file(&list)?;
    std::fs::create_dir(&list)?;
    let plain = phone.cookies.get("cave-home-session").ok_or("no cookie")?;
    let secure = house.sign_in().await?;
    let answer = house
        .sign_out(&format!("{secure}; cave-home-session={plain}"))
        .await?;
    assert!(answer.contains("location: /sign-in"), "{answer}");
    let message = cookies_in(&answer).concat();
    assert!(message.contains("message=out-for-now"), "{answer}");
    assert_eq!(phone.get("/").await?.leads_to(), Some("/sign-in"));
    house.hub.stop().await
}

/// What has been sent over a plain connection could have been read by anybody.
#[tokio::test]
async fn a_cookie_of_the_plain_page_opens_nothing_over_https() -> TestResult {
    let house = House::start(Plain::Answered).await?;
    let mut browser = house.hub.signed_in("en").await?;
    assert_eq!(browser.get("/").await?.status, 200);
    let cookie = browser
        .cookies
        .get("cave-home-session")
        .ok_or("no cookie")?;
    let with = |cookie: String| house.head("GET /") + &format!("Cookie: {cookie}\r\n\r\n");
    let answer = house
        .ask(&with(format!("a=b; cave-home-session={cookie}")))
        .await?;
    assert!(answer.contains("location: /sign-in"), "{answer}");
    // Nor under the name that a cookie has over HTTPS: whoever has read it on the way
    // can write any name in front of it.
    for name in ["__Host-cave-home-session", "__Secure-cave-home-session"] {
        let answer = house.ask(&with(format!("{name}={cookie}"))).await?;
        assert!(answer.contains("location: /sign-in"), "{name}: {answer}");
    }
    // On the plain page it is as good as before.
    assert_eq!(browser.get("/").await?.status, 200);
    // And the other way round.
    let secure = house.sign_in().await?;
    let value = secure.split_once('=').ok_or("no value")?.1.to_owned();
    for cookie in [secure.clone(), format!("cave-home-session={value}")] {
        let mut client = house.hub.client().await?;
        client.send(with(cookie)).await?;
        assert_eq!(client.answer().await?.leads_to(), Some("/sign-in"));
    }
    // A name that no page of the home gives does not count, whatever is behind it.
    let answer = house
        .ask(&with(format!("__Secure-cave-home-session={value}")))
        .await?;
    assert!(answer.contains("location: /sign-in"), "{answer}");
    let answer = house.ask(&with(secure)).await?;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    house.hub.stop().await
}

#[tokio::test]
async fn a_wrong_password_is_told_over_https_as_well() -> TestResult {
    let house = House::start(Plain::Answered).await?;
    let page = house.ask(&(house.head("GET /sign-in") + "\r\n")).await?;
    let cookie = cookies_in(&page).concat();
    let origin = format!("https://{}", house.hub.address);
    let form = house.form(&page, &origin, &cookie)?;
    let wrong = form.replace(&house.hub.password, "aaaa-aaaa-aaaa");
    let answer = house.ask(&wrong).await?;
    let message = cookies_in(&answer).concat();
    assert_eq!(message, "__Secure-cave-home-message=wrong");
    let again = house.head("GET /sign-in") + &format!("Cookie: {cookie}; {message}\r\n\r\n");
    let again = house.ask(&again).await?;
    assert!(again.contains("The password is not right"), "{again}");
    house.hub.stop().await
}

/// Somebody on the way can write a plain page under the name of the home.
#[tokio::test]
async fn a_form_of_a_plain_page_does_nothing_over_https() -> TestResult {
    let house = House::start(Plain::Answered).await?;
    let page = house.ask(&(house.head("GET /sign-in") + "\r\n")).await?;
    let cookie = cookies_in(&page).concat();
    for scheme in ["http", "HTTP"] {
        let origin = format!("{scheme}://{}", house.hub.address);
        let answer = house.ask(&house.form(&page, &origin, &cookie)?).await?;
        assert_eq!(cookies_in(&answer), [""; 0], "{answer}");
    }
    house.hub.stop().await
}

#[tokio::test]
async fn a_plain_request_is_led_to_the_encrypted_page_if_a_household_wants_that() -> TestResult {
    let house = House::start(Plain::LedOn).await?;
    let address = house.hub.address;
    for path in ["/", "/sign-in", "/events", "/attic?a=b"] {
        for method in ["GET", "HEAD"] {
            let mut client = house.hub.client().await?;
            client
                .send(house.head(&format!("{method} {path}")) + "\r\n")
                .await?;
            let answer = client.head().await?;
            assert_eq!(answer.status, 307);
            let expected = format!("https://{address}{path}");
            assert_eq!(answer.header("location"), Some(&*expected));
            assert_eq!(answer.header("cache-control"), Some("no-store"));
        }
    }
    // No header can say where this one was meant to go.
    let mut client = house.hub.client().await?;
    client.send(house.head("GET /?\u{e4}") + "\r\n").await?;
    let answer = client.head().await?;
    assert_eq!(answer.status, 307);
    assert_eq!(
        answer.header("location"),
        Some(&*format!("https://{address}/"))
    );
    // A form from a page that was open before. Its password has been sent already,
    // and is not looked at.
    let mut browser: Browser = house.hub.browser("en");
    let answer = browser
        .post("/sign-in", &[("password", &house.hub.password)])
        .await?;
    assert_eq!(answer.status, 303);
    let expected = format!("https://{address}/sign-in");
    assert_eq!(answer.header("location"), Some(&*expected));
    assert!(browser.cookies.is_empty());
    // Whoever has not installed the file yet needs these.
    let page = house.hub.browser("de").get("/certificate").await?;
    assert_eq!(page.status, 200);
    let (_, style) = page.body.split_once("href=\"/assets/").ok_or("no style")?;
    let style = format!("/assets/{}", style.split('"').next().unwrap_or_default());
    assert_eq!(house.hub.browser("de").get(&style).await?.status, 200);
    let answer = house.ask(&(house.head("GET /sign-in") + "\r\n")).await?;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    house.hub.stop().await
}

#[tokio::test]
async fn anybody_can_load_the_file_that_a_phone_needs() -> TestResult {
    let house = House::start(Plain::Answered).await?;
    let mut client = house.hub.client().await?;
    client
        .send(house.head("GET /certificate/cave-home.crt") + "\r\n")
        .await?;
    let head = client.head().await?;
    assert_eq!(head.status, 200);
    assert_eq!(
        head.header("content-type"),
        Some("application/x-x509-ca-cert")
    );
    let length = house.certificates.authority().der().len().to_string();
    assert_eq!(head.header("content-length"), Some(&*length));

    let page = house.hub.browser("tr").get("/certificate").await?;
    assert_eq!(page.status, 200);
    let authority = house.certificates.authority();
    for expected in [
        authority.title(),
        authority.fingerprint(),
        authority.thumbprint(),
    ] {
        assert!(page.body.contains(&expected), "{expected}");
    }
    assert!(
        page.body
            .contains(&format!("https://{}/", house.hub.address))
    );
    assert!(page.body.contains("Evinle bağlantını koru"));

    // A certificate that every phone knows is for some names only.
    house.known.are_now(Known {
        vouched_for: vec!["home.example.org".parse()?],
        ..Known::default()
    });
    let page = house.hub.browser("tr").get("/certificate").await?;
    assert_eq!(page.status, 200);
    house.hub.stop().await
}

/// The hub has made something for this run only, because its files cannot be used. Nobody
/// is to install that on six phones.
#[tokio::test]
async fn a_file_that_is_gone_tomorrow_is_not_offered() -> TestResult {
    let house = House::start_with(Entrance {
        trust: Some(Arc::new(Trust::Missing)),
        ..Entrance::default()
    })
    .await?;
    for path in ["/certificate", "/certificate/cave-home.crt"] {
        let answer = house.hub.browser("de").get(path).await?;
        assert_eq!(answer.status, 503, "{path}");
        assert!(answer.body.contains("Das Protokoll deines Hubs"));
        assert!(
            !answer
                .body
                .contains(&house.certificates.authority().title())
        );
    }
    house.hub.stop().await
}

#[tokio::test]
async fn browsers_remember_https_only_when_a_household_asks_for_it() -> TestResult {
    let ours = "127.0.0.1";
    for (remembers, vouched_for, expected) in [
        (None, ours, None),
        (Some(true), ours, Some("max-age=2592000")),
        (Some(false), ours, Some("max-age=0")),
        // They would not let anybody past the warning about it any more.
        (Some(true), "home.example.org", None),
    ] {
        let house = House::start_with(Entrance {
            remembers_https: remembers,
            ..Entrance::default()
        })
        .await?;
        house.known.are_now(Known {
            vouched_for: vec![vouched_for.parse()?],
            ..Known::default()
        });
        let answer = house.ask(&(house.head("GET /sign-in") + "\r\n")).await?;
        let line = answer
            .lines()
            .find_map(|line| line.strip_prefix("strict-transport-security: "));
        assert_eq!(line, expected);
        let plain = house.hub.browser("en").get("/sign-in").await?;
        assert_eq!(plain.header("strict-transport-security"), None);
        house.hub.stop().await?;
    }
    Ok(())
}

/// The hub has another address: whoever comes from now on is shown a certificate for
/// that one, and the phones that are connected go on.
#[tokio::test]
async fn a_certificate_changes_while_phones_are_connected() -> TestResult {
    let mut house = House::start(Plain::Answered).await?;
    let mut phones = Vec::new();
    for _ in 0..10 {
        phones.push(house.connect().await?);
    }
    let shown = |stream: &TlsStream<TcpStream>| {
        let certificates = stream.get_ref().1.peer_certificates();
        certificates.and_then(|all| all.first().cloned())
    };
    let before = shown(&phones[0]);
    house.names.push("192.168.1.20".parse()?);
    house
        .certificates
        .look(&house.names, &[], SystemTime::now(), |_| {});
    let mut newest = house.connect().await?;
    assert_ne!(shown(&newest), before);
    phones.push(house.connect().await?);
    for phone in phones.iter_mut().chain([&mut newest]) {
        let request = house.head("GET /attic") + "Connection: close\r\n\r\n";
        phone.write_all(request.as_bytes()).await?;
        let mut answer = String::new();
        within(phone.read_to_string(&mut answer)).await??;
        assert!(answer.starts_with("HTTP/1.1 404"), "{answer}");
    }
    house.hub.stop().await
}

/// The beginning of a handshake (RFC 8446, section 5.1) with this content.
fn record(content: &[u8]) -> Vec<u8> {
    let length = u16::try_from(content.len())
        .unwrap_or_default()
        .to_be_bytes();
    [&[22, 3, 1], &length[..], content].concat()
}

/// Begins that lead nowhere: each ends by itself, and the page is there for others.
#[tokio::test]
async fn whoever_cannot_agree_on_the_encryption_is_told_and_nobody_else_notices() -> TestResult {
    let house = House::start(Plain::Answered).await?;
    // A hello of TLS 1.0 with one old cipher (RFC 2246, section 7.4.1.2).
    let body = [&[3, 1][..], &[7; 32], &[0, 0, 2, 0, 0x2f, 1, 0]].concat();
    let old = [&[1, 0, 0, u8::try_from(body.len())?][..], &body].concat();
    for beginning in [record(&old), record(b"nothing"), record(&[]), vec![22; 5]] {
        let mut client = within(TcpStream::connect(house.hub.address)).await??;
        client.write_all(&beginning).await?;
        let mut heard = Vec::new();
        // The end may come as a reset, if something was not read.
        let _ = within(client.read_to_end(&mut heard)).await?;
        // An alert, if anything.
        assert!(heard.is_empty() || heard[0] == 21, "{heard:?}");
    }
    // Encrypted, and then no request.
    let mut stream = house.connect().await?;
    stream.write_all(b"\x16\x03\x01 nothing\r\n\r\n").await?;
    let mut heard = Vec::new();
    within(stream.read_to_end(&mut heard)).await??;
    assert!(heard.starts_with(b"HTTP/1.1 400"));
    let answer = house.ask(&(house.head("GET /sign-in") + "\r\n")).await?;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    house.hub.stop().await
}

/// They have ten seconds, all together at the same time, and the others get their
/// page meanwhile.
#[tokio::test]
async fn slow_handshakes_end_and_keep_nobody_out() -> TestResult {
    let house = House::start(Plain::Answered).await?;
    let address = house.hub.address;
    let mut slow = JoinSet::new();
    for number in 0..60 {
        slow.spawn(async move {
            // From another address, so that this one has room for the others.
            let client = tokio::net::TcpSocket::new_v4()?;
            client.bind(SocketAddr::from(([127, 0, 0, 2], 0)))?;
            let mut client = client.connect(address).await?;
            let begun = Instant::now();
            // Nothing, the first byte, or the beginning of a long hello.
            let beginning: &[u8] = [&b""[..], b"\x16", b"\x16\x03\x01\x02\x00\x01"][number % 3];
            client.write_all(beginning).await?;
            let mut heard = Vec::new();
            let _ = client.read_to_end(&mut heard).await;
            Ok::<_, std::io::Error>(begun.elapsed())
        });
    }
    let answer = house.ask(&(house.head("GET /sign-in") + "\r\n")).await?;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert_eq!(slow.try_join_next().map(|_| ()), None);
    while let Some(ended) = within(slow.join_next()).await? {
        assert!(ended?? >= Duration::from_secs(9));
    }
    house.hub.stop().await
}

#[tokio::test]
async fn many_phones_come_at_the_same_time() -> TestResult {
    let house = Arc::new(House::start(Plain::Answered).await?);
    let mut phones = JoinSet::new();
    for number in 0..50 {
        let house = house.clone();
        phones.spawn(async move {
            let mut request = house.head("GET /sign-in");
            let _ = write!(request, "X-Number: {number}\r\n\r\n");
            house.ask(&request).await
        });
    }
    while let Some(answer) = within(phones.join_next()).await? {
        assert!(answer??.starts_with("HTTP/1.1 200"));
    }
    let house = Arc::into_inner(house).ok_or("somebody still has it")?;
    house.hub.stop().await?;
    assert!(house.folder.path().join("certificates").is_dir());
    Ok(())
}

/// Nobody is waited for who has not agreed on the encryption yet.
#[tokio::test]
async fn a_stop_does_not_wait_for_a_handshake() -> TestResult {
    let house = House::start(Plain::Answered).await?;
    let mut client: Client = house.hub.client().await?;
    client.send(b"\x16\x03\x01").await?;
    let _open = house.connect().await?;
    let begun = Instant::now();
    house.hub.stop().await?;
    assert!(
        begun.elapsed() < Duration::from_secs(4),
        "{:?}",
        begun.elapsed()
    );
    Ok(())
}
