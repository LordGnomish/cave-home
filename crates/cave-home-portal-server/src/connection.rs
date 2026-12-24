// SPDX-License-Identifier: Apache-2.0
//! One connection of a browser, from its first request to its last answer.

use crate::answer;
use crate::door::{Door, Peer};
use crate::guests::Room;
use crate::limits::{LARGEST_HEAD, TIME_FOR_A_HEAD};
use crate::patience::Patient;
use crate::portal::Ending;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use std::convert::Infallible;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, Interest};
use tokio::net::TcpStream;
use tokio::time::{sleep, timeout};

/// Whether the browser has closed the connection before anybody has looked at
/// it. It may have waited for its turn for long, and its page has told the
/// reader by now that the button did not work. So it must not work any more.
pub async fn is_given_up(stream: &TcpStream) -> bool {
    // tokio takes a new connection for open until it has asked the system,
    // which it does before the next timer is due.
    sleep(Duration::from_millis(1)).await;
    let state = timeout(Duration::ZERO, stream.ready(Interest::READABLE)).await;
    matches!(state, Ok(Ok(state)) if state.is_read_closed())
}

/// Answer the requests that come from `peer` over `stream` until the
/// browser closes it, takes too long, or the Portal is `closing`. A request
/// that is being answered then is answered to the end.
///
/// While there is no `room` for anybody else the connection ends with its next
/// answer, and whoever waits has its place. The browser opens another one when
/// it needs it, and may have to wait then.
pub async fn serve<T>(stream: T, peer: Peer, door: Arc<Door>, room: Arc<Room>, mut closing: Ending)
where
    T: AsyncRead + AsyncWrite + Unpin,
{
    let answers = service_fn(move |request| {
        let (door, room) = (door.clone(), room.clone());
        async move {
            let mut answer = door.answer(peer, request).await;
            if room.is_full() {
                answer = answer::last(answer);
            }
            Ok::<_, Infallible>(answer)
        }
    });
    let patient = Patient::new(stream, closing.clone());
    let connection = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(TIME_FOR_A_HEAD)
        .max_header_size(LARGEST_HEAD)
        .serve_connection(TokioIo::new(patient), answers);
    let mut connection = pin!(connection);
    tokio::select! {
        biased;
        () = closing.begins() => {}
        // An error concerns nobody but the browser, and it knows by now.
        _ = connection.as_mut() => return,
    }
    connection.as_mut().graceful_shutdown();
    let _ = connection.await;
}

#[cfg(test)]
mod tests {
    //! How long the hub waits for a browser. The clock is paused: it stands
    //! still while something can be done and then moves to the end of the next
    //! wait, so that what it shows is what was waited for.

    use super::is_given_up;
    use crate::limits::{
        LARGEST_FORM, LARGEST_HEAD, SESSIONS, STREAMS, TIME_FOR_A_DEVICE, TIME_FOR_A_FORM,
        TIME_FOR_A_HEAD, TIME_FOR_A_MOTOR, TIME_FOR_AN_ANSWER, TIME_TO_HEAR, WAITING_DEVICES,
    };
    use crate::sessions::{Cookie, Id};
    use crate::streams::Stream;
    use crate::testing::{Hub, TestError, TestResult};
    use cave_home_hub::Attributes;
    use cave_home_portal::live::{HOME_CHANGED, STILL_THERE};
    use std::task::{Context, Poll, Waker};
    use std::time::{Duration, SystemTime};
    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::time::{Instant, sleep};

    const MOMENT: Duration = Duration::from_millis(1);
    const ROOM: usize = 64 * 1024;
    const REQUEST: &str = "GET /attic HTTP/1.1\r\nHost: hub\r\n\r\n";

    /// Read from `browser` up to and with `end`.
    async fn until(browser: &mut DuplexStream, end: &str) -> Result<String, TestError> {
        let mut read = Vec::new();
        while !read.ends_with(end.as_bytes()) {
            read.push(browser.read_u8().await?);
        }
        Ok(String::from_utf8(read)?)
    }

    /// Wait until the hub closes the connection, and return what came before
    /// that and how long it took.
    async fn rest(browser: &mut DuplexStream) -> Result<(String, Duration), TestError> {
        let begun = Instant::now();
        let mut rest = String::new();
        browser.read_to_string(&mut rest).await?;
        Ok((rest, begun.elapsed()))
    }

    /// What it has sent before that makes no difference.
    #[tokio::test]
    async fn a_browser_that_has_left_before_its_turn_is_noticed() -> TestResult {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        for (sent, has_left) in [("", false), ("", true), (REQUEST, false), (REQUEST, true)] {
            let mut browser = TcpStream::connect(listener.local_addr()?).await?;
            browser.write_all(sent.as_bytes()).await?;
            let browser = (!has_left).then_some(browser);
            let (stream, _) = listener.accept().await?;
            assert_eq!(is_given_up(&stream).await, has_left, "{sent:?}");
            drop(browser);
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_browser_that_asks_for_nothing_is_not_waited_for_long() -> TestResult {
        let hub = Hub::new()?;
        for beginning in ["", "\r\n", "GET / HTTP/1.1\r\nHost: hub\r\n"] {
            let mut connection = hub.connect(ROOM);
            let browser = &mut connection.browser;
            browser.write_all(beginning.as_bytes()).await?;
            let (heard, took) = rest(browser).await?;
            assert_eq!((&*heard, took), ("", TIME_FOR_A_HEAD), "{beginning:?}");
        }
        Ok(())
    }

    /// The time is for all of it, however many pieces it comes in.
    #[tokio::test(start_paused = true)]
    async fn a_head_that_comes_in_pieces_has_no_more_time() -> TestResult {
        let hub = Hub::new()?;
        let mut connection = hub.connect(ROOM);
        let browser = &mut connection.browser;
        let begun = Instant::now();
        let mut pieces = REQUEST.bytes();
        while begun.elapsed() < TIME_FOR_A_HEAD {
            let piece = pieces.next().ok_or("it was all sent")?;
            browser.write_u8(piece).await?;
            sleep(TIME_FOR_A_HEAD / 20).await;
        }
        assert_eq!(rest(browser).await?, (String::new(), Duration::ZERO));
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_head_that_is_there_in_the_last_moment_is_answered() -> TestResult {
        let hub = Hub::new()?;
        let mut connection = hub.connect(ROOM);
        let browser = &mut connection.browser;
        let (first, last) = REQUEST.split_at(20);
        browser.write_all(first.as_bytes()).await?;
        sleep(TIME_FOR_A_HEAD.saturating_sub(MOMENT)).await;
        browser.write_all(last.as_bytes()).await?;
        let answer = until(browser, "</html>").await?;
        assert!(answer.starts_with("HTTP/1.1 404"), "{answer}");
        // From here on it has as long for the next one, again and again.
        for _ in 0..3 {
            sleep(TIME_FOR_A_HEAD.saturating_sub(MOMENT)).await;
            browser.write_all(REQUEST.as_bytes()).await?;
            until(browser, "</html>").await?;
        }
        let (heard, took) = rest(browser).await?;
        assert_eq!((&*heard, took), ("", TIME_FOR_A_HEAD));
        Ok(())
    }

    /// The head of a form for `address` with this many bytes, from the browser
    /// that has `cookie`.
    fn head_of_a_form(address: &str, cookie: &Cookie, length: usize) -> String {
        let value = cookie.for_a_visitor();
        let cookie = value.split(';').next().unwrap_or_default();
        format!(
            "POST {address} HTTP/1.1\r\nHost: hub\r\nCookie: {cookie}\r\nContent-Type: \
             application/x-www-form-urlencoded\r\nContent-Length: {length}\r\n\r\n"
        )
    }

    /// The head of a form for a button and the beginning of its body, of which
    /// something is missing.
    fn beginning_of_a_form(hub: &Hub) -> Result<(String, String), TestError> {
        let cookie = hub.signed_in()?;
        let id = hub.add_lamp("Lamp")?;
        let body = format!("entity={id}&action=turn_on&token={}", cookie.form_token());
        let (first, last) = body.split_at(body.len() - 1);
        let head = head_of_a_form("/action", &cookie, body.len());
        Ok((head + first, last.to_owned()))
    }

    #[tokio::test(start_paused = true)]
    async fn a_form_that_does_not_come_is_not_waited_for_long() -> TestResult {
        let hub = Hub::new()?;
        let (first, _) = beginning_of_a_form(&hub)?;
        let mut connection = hub.connect(ROOM);
        let browser = &mut connection.browser;
        browser.write_all(first.as_bytes()).await?;
        let begun = Instant::now();
        let (heard, took) = rest(browser).await?;
        assert!(heard.starts_with("HTTP/1.1 403"), "{heard}");
        assert_eq!(took, TIME_FOR_A_FORM);
        assert_eq!(begun.elapsed(), TIME_FOR_A_FORM);
        Ok(())
    }

    /// The head says how large it will be.
    #[tokio::test(start_paused = true)]
    async fn a_form_that_will_be_too_large_is_not_waited_for_at_all() -> TestResult {
        let hub = Hub::new()?;
        let cookie = hub.signed_in()?;
        for (length, waits) in [
            (LARGEST_FORM, TIME_FOR_A_FORM),
            (LARGEST_FORM + 1, Duration::ZERO),
        ] {
            let mut connection = hub.connect(ROOM);
            let browser = &mut connection.browser;
            let request = head_of_a_form("/action", &cookie, length);
            browser.write_all(request.as_bytes()).await?;
            let (heard, took) = rest(browser).await?;
            assert!(heard.starts_with("HTTP/1.1 403"), "{heard}");
            assert_eq!(took, waits, "{length} bytes");
        }
        Ok(())
    }

    /// It sends the whole request, whatever the answer is, and reads that when
    /// it is done.
    #[tokio::test(start_paused = true)]
    async fn a_browser_can_send_the_rest_of_what_is_refused() -> TestResult {
        let hub = Hub::new()?;
        let cookie = hub.signed_in()?;
        for (beginning, status) in [
            (head_of_a_form("/action", &cookie, LARGEST_FORM + 1), 403),
            (head_of_a_form("/attic", &cookie, 1000), 404),
            (format!("GET /{} HTTP/1.1", "x".repeat(LARGEST_HEAD)), 431),
        ] {
            let mut connection = hub.connect(ROOM);
            let browser = &mut connection.browser;
            browser.write_all(beginning.as_bytes()).await?;
            sleep(TIME_TO_HEAR.saturating_sub(MOMENT)).await;
            browser.write_all(&[b'x'; 1000]).await?;
            let (heard, _) = rest(browser).await?;
            let answer = format!("HTTP/1.1 {status}");
            assert!(heard.starts_with(&answer), "{heard}");
        }
        Ok(())
    }

    /// hyper is between the two, and looks at the connection anew with
    /// everything that arrives.
    #[tokio::test(start_paused = true)]
    async fn a_connection_that_is_done_ends_in_time_whatever_arrives() -> TestResult {
        const NOW_AND_THEN: Duration = Duration::from_millis(300);
        let hub = Hub::new()?;
        let head = head_of_a_form("/attic", &Cookie::new()?, 1_000_000);
        for has_sent in [0, 30_000] {
            let mut connection = hub.connect(ROOM);
            let browser = &mut connection.browser;
            browser.write_all(head.as_bytes()).await?;
            browser.write_all(&vec![b'x'; has_sent]).await?;
            until(browser, "</html>").await?;
            let begun = Instant::now();
            while !connection.serving.is_finished() && begun.elapsed() < 10 * TIME_TO_HEAR {
                // It cannot be sent any more once the connection is closed.
                let _ = connection.browser.write_u8(b'x').await;
                sleep(NOW_AND_THEN).await;
            }
            let took = begun.elapsed();
            assert!(took >= TIME_TO_HEAR, "{took:?} after {has_sent} bytes");
            assert!(
                took <= TIME_TO_HEAR + NOW_AND_THEN,
                "{took:?} after {has_sent} bytes"
            );
        }
        Ok(())
    }

    /// Nobody is waited for at the stop who has had an answer.
    #[tokio::test(start_paused = true)]
    async fn a_stop_does_not_wait_for_the_rest_of_what_is_refused() -> TestResult {
        let hub = Hub::new()?;
        let form = head_of_a_form("/action", &hub.signed_in()?, LARGEST_FORM + 1);
        let mut connection = hub.connect(ROOM);
        let browser = &mut connection.browser;
        browser.write_all(form.as_bytes()).await?;
        until(browser, "</html>").await?;
        let begun = Instant::now();
        connection.close.send(true)?;
        connection.serving.await?;
        assert_eq!(begun.elapsed(), Duration::ZERO);
        Ok(())
    }

    /// This device never answers, so the form was read when the answer says
    /// so, eight seconds later.
    #[tokio::test(start_paused = true)]
    async fn a_device_has_eight_seconds() -> TestResult {
        let hub = Hub::new()?;
        let (first, last) = beginning_of_a_form(&hub)?;
        let mut connection = hub.connect(ROOM);
        let browser = &mut connection.browser;
        browser.write_all(first.as_bytes()).await?;
        sleep(TIME_FOR_A_FORM.saturating_sub(MOMENT)).await;
        browser.write_all(last.as_bytes()).await?;
        let begun = Instant::now();
        let answer = until(browser, "</html>").await?;
        assert!(answer.starts_with("HTTP/1.1 503"), "{answer}");
        assert_eq!(begun.elapsed(), TIME_FOR_A_DEVICE);
        Ok(())
    }

    /// A bolt may take longer than an answer has to leave the hub. Nothing of the
    /// answer is on its way until then, so the browser still gets it.
    #[tokio::test(start_paused = true)]
    async fn a_lock_has_forty_seconds() -> TestResult {
        const { assert!(TIME_FOR_A_MOTOR.as_secs() > TIME_FOR_AN_ANSWER.as_secs()) };
        let hub = Hub::new()?;
        let cookie = hub.signed_in()?;
        let id = hub.add_silent("lock", "Door", "unlocked")?;
        let body = format!("entity={id}&action=lock&token={}", cookie.form_token());
        let head = head_of_a_form("/action", &cookie, body.len());
        let mut connection = hub.connect(ROOM);
        let browser = &mut connection.browser;
        browser.write_all((head + &body).as_bytes()).await?;
        let begun = Instant::now();
        let answer = until(browser, "</html>").await?;
        assert!(answer.starts_with("HTTP/1.1 503"), "{answer}");
        assert_eq!(begun.elapsed(), TIME_FOR_A_MOTOR);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_browser_that_does_not_read_loses_its_connection() -> TestResult {
        let hub = Hub::new()?;
        let mut connection = hub.connect(500);
        let browser = &mut connection.browser;
        browser.write_all(REQUEST.as_bytes()).await?;
        let begun = Instant::now();
        (&mut connection.serving).await?;
        assert_eq!(begun.elapsed(), TIME_FOR_AN_ANSWER);
        Ok(())
    }

    /// Open the stream of a page on `browser`, up to its headers.
    async fn listen(hub: &Hub, browser: &mut DuplexStream) -> TestResult {
        let value = hub.signed_in()?.for_a_visitor();
        let cookie = value.split(';').next().ok_or("no cookie")?;
        let request = format!("GET /events HTTP/1.1\r\nHost: hub\r\nCookie: {cookie}\r\n\r\n");
        browser.write_all(request.as_bytes()).await?;
        let head = until(browser, "\r\n\r\n").await?;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(part(browser).await?, STILL_THERE);
        Ok(())
    }

    /// The next part of a stream.
    async fn part(browser: &mut DuplexStream) -> Result<String, TestError> {
        let length = until(browser, "\r\n").await?;
        let mut part = vec![0; usize::from_str_radix(length.trim_end(), 16)?];
        browser.read_exact(&mut part).await?;
        until(browser, "\r\n").await?;
        Ok(String::from_utf8(part)?)
    }

    /// What waits for a page that reads slowly does not grow. It hears once
    /// that it has to load itself again, and from then on of every change as
    /// before.
    #[tokio::test(start_paused = true)]
    async fn a_slow_page_loads_itself_again_and_nothing_piles_up() -> TestResult {
        let hub = Hub::new()?;
        let mut lamps = Vec::new();
        for number in 0..200 {
            lamps.push(hub.add_lamp(&format!("Lamp {number}"))?);
        }
        let mut connection = hub.connect(500);
        let browser = &mut connection.browser;
        listen(&hub, browser).await?;
        for lamp in &lamps {
            hub.home.report(lamp, "on", Attributes::new())?;
            // The connection takes what it can.
            tokio::task::yield_now().await;
        }
        let mut changes = 0;
        while part(browser).await? != HOME_CHANGED {
            changes += 1;
        }
        // These were on their way already.
        assert!(changes <= WAITING_DEVICES, "{changes} changes");
        hub.home.report(&lamps[0], "off", Attributes::new())?;
        let next = part(browser).await?;
        assert!(next.contains(&lamps[0]), "{next}");
        Ok(())
    }

    /// This browser is there and does not read. When one has left without a word
    /// it is the system that notices, after as long (`crate::socket`).
    #[tokio::test(start_paused = true)]
    async fn a_page_that_does_not_read_loses_its_stream() -> TestResult {
        let hub = Hub::new()?;
        let lamp = hub.add_lamp("Lamp")?;
        let mut connection = hub.connect(500);
        let browser = &mut connection.browser;
        listen(&hub, browser).await?;
        assert_eq!(hub.show.site.streams.sessions().len(), 1);
        hub.home.report(&lamp, "on", Attributes::new())?;
        let begun = Instant::now();
        (&mut connection.serving).await?;
        assert_eq!(begun.elapsed(), TIME_FOR_AN_ANSWER);
        assert_eq!(hub.show.site.streams.sessions(), []);
        Ok(())
    }

    /// Have somebody new sign in.
    async fn sign_in(hub: &Hub, browser: &mut DuplexStream) -> TestResult {
        let visitor = Cookie::new()?;
        let password = hub.show.site.sign_in.password();
        let form = format!("password={password}&token={}", visitor.form_token());
        let request = head_of_a_form("/sign-in", &visitor, form.len()) + &form;
        browser.write_all(request.as_bytes()).await?;
        let head = until(browser, "\r\n\r\n").await?;
        assert!(head.contains("location: /\r\n"), "{head}");
        Ok(())
    }

    /// A tablet on the wall has asked for nothing for longer than all the
    /// others. A Portal that runs notices its open page also when it saves who
    /// is signed in, which it does after every sign-in. Nobody saves here.
    #[tokio::test(start_paused = true)]
    async fn a_sign_in_does_not_end_the_session_of_an_open_page() -> TestResult {
        let hub = Hub::new()?;
        let site = &hub.show.site;
        let today = SystemTime::now();
        let signed_in = site.sessions.find(vec![hub.signed_in()?], today);
        let on_the_wall = signed_in.ok_or("nobody is signed in")?.id;
        let _page = site.streams.open(on_the_wall);
        for _ in 1..SESSIONS {
            sleep(MOMENT).await;
            hub.signed_in()?;
        }
        sleep(MOMENT).await;
        sign_in(&hub, &mut hub.connect(ROOM).browser).await?;
        assert_eq!(site.sessions.to_keep(&[], today).len(), SESSIONS);
        assert!(site.sessions.touch(on_the_wall, today));
        Ok(())
    }

    /// While the clock stands still all sessions were used at the same moment.
    /// Then it can be any of them that makes room for another one, also one
    /// with an open page.
    #[tokio::test(start_paused = true)]
    async fn a_session_that_makes_room_takes_its_stream_along() -> TestResult {
        let hub = Hub::new()?;
        let site = &hub.show.site;
        let mut pages = Vec::new();
        for _ in 0..SESSIONS {
            let signed_in = site
                .sessions
                .find(vec![hub.signed_in()?], SystemTime::now());
            let id = signed_in.ok_or("nobody is signed in")?.id;
            if pages.len() < STREAMS {
                pages.push((id, site.streams.open(id)));
            }
        }
        let mut connection = hub.connect(ROOM);
        for _ in 0..SESSIONS {
            sign_in(&hub, &mut connection.browser).await?;
        }
        let context = Context::from_waker(Waker::noop());
        for (id, page) in &pages {
            let is_over = page.poll_next(&context) == Poll::Ready(None);
            assert_ne!(is_over, site.sessions.touch(*id, SystemTime::now()));
        }
        let is_in = |(id, _): &&(Id, Stream)| site.sessions.touch(*id, SystemTime::now());
        assert!(pages.iter().filter(is_in).count() < STREAMS);
        Ok(())
    }

    /// The page was closed: the stream is gone at once.
    #[tokio::test(start_paused = true)]
    async fn a_page_that_is_closed_ends_its_stream() -> TestResult {
        let hub = Hub::new()?;
        let mut connection = hub.connect(ROOM);
        let browser = &mut connection.browser;
        listen(&hub, browser).await?;
        drop(connection.browser);
        let begun = Instant::now();
        (&mut connection.serving).await?;
        assert_eq!(begun.elapsed(), Duration::ZERO);
        assert_eq!(hub.show.site.streams.sessions(), []);
        Ok(())
    }

    /// Whoever is being answered when the Portal stops hears the answer.
    #[tokio::test(start_paused = true)]
    async fn a_stop_lets_an_answer_come_to_its_end() -> TestResult {
        let hub = Hub::new()?;
        let (first, last) = beginning_of_a_form(&hub)?;
        let mut connection = hub.connect(ROOM);
        let browser = &mut connection.browser;
        browser.write_all((first + &last).as_bytes()).await?;
        sleep(TIME_FOR_A_DEVICE / 2).await;
        connection.close.send(true)?;
        let (heard, took) = rest(browser).await?;
        assert!(heard.starts_with("HTTP/1.1 503"), "{heard}");
        assert!(heard.contains("connection: close"), "{heard}");
        assert_eq!(took, TIME_FOR_A_DEVICE / 2);
        Ok(())
    }
}
