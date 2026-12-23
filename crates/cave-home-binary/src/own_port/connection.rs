// SPDX-License-Identifier: Apache-2.0
//! One connection, which has one request and its answer.
//!
//! hyper reads the request as RFC 9112 says, and refuses what is none. The
//! connection ends with the answer: so there is never a second request whose
//! beginning somebody else could see in another place. Each step has a time
//! ([`super::limits`]), so every connection comes to an end, except for a watch
//! that somebody reads.

use super::answer::{Answer, answer, goes_on};
use super::limits::{LARGEST_BODY, LARGEST_HEAD, TIME_FOR_A_BODY, TIME_FOR_A_HEAD};
use super::patience::Patient;
use super::watch::Watch;
use super::who::{Here, Refusal};
use super::{Port, flips};
use crate::apirest;
use crate::http::HttpRequest;
use hyper::body::{Body, Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::convert::Infallible;
use std::future::{Future, poll_fn};
use std::net::SocketAddr;
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::timeout;

/// How far a connection has come.
#[derive(Default)]
struct Progress {
    /// All of the request is there, or enough of it to refuse it.
    has_asked: AtomicBool,
    /// The answer is a watch.
    is_watched: AtomicBool,
}

impl Port {
    /// Talk to whoever has connected to this computer at `address`.
    pub(super) async fn talk_to<T>(&self, stream: T, address: SocketAddr)
    where
        T: AsyncRead + AsyncWrite + Unpin,
    {
        let here = Here {
            address,
            names: &self.names,
            is_encrypted: self.tls.is_some(),
        };
        match &self.tls {
            #[cfg(feature = "tls")]
            Some(encryption) => {
                let agreed = timeout(TIME_FOR_A_HEAD, encryption.accept(stream));
                let stream = tokio::select! {
                    biased;
                    () = flips(&self.closing) => return,
                    agreed = agreed => agreed,
                };
                if let Ok(Ok(stream)) = stream {
                    self.answer_over(stream, &here).await;
                }
            }
            _ => self.answer_over(stream, &here).await,
        }
    }

    /// Answer the request that comes over `stream`, which has arrived `here`.
    async fn answer_over<T>(&self, stream: T, here: &Here<'_>)
    where
        T: AsyncRead + AsyncWrite + Unpin,
    {
        let progress = Progress::default();
        let answers = service_fn(|request| async {
            Ok::<_, Infallible>(self.answer(request, here, &progress).await)
        });
        let patient = Patient::new(stream, &progress.is_watched, self.closing.clone());
        let mut http = http1::Builder::new();
        http.timer(TokioTimer::new())
            .header_read_timeout(TIME_FOR_A_HEAD)
            .max_header_size(LARGEST_HEAD)
            .keep_alive(false)
            // Whoever is done with sending may still want to hear the answer.
            .half_close(true)
            .title_case_headers(true);
        // An error concerns nobody but the other side, which knows by now.
        let _ = until_it_ends(
            http.serve_connection(TokioIo::new(patient), answers),
            flips(&self.closing),
            &progress.has_asked,
        )
        .await;
    }

    /// The answer to `request`. Nobody waits for the registry while anything is
    /// on its way.
    async fn answer(
        &self,
        request: Request<Incoming>,
        here: &Here<'_>,
        progress: &Progress,
    ) -> Answer {
        let arrived = arrived(request, here).await;
        progress.has_asked.store(true, Ordering::Relaxed);
        let request = match arrived {
            Ok(request) => request,
            Err(refusal) => return refusal.into(),
        };
        if let Some(watch) = Watch::asked_for(&request, &self.registry, &self.closing) {
            let Ok(place) = self.watches.clone().try_acquire_owned() else {
                let why = "too many programs watch your home at the moment: try again soon";
                return Refusal::new(StatusCode::TOO_MANY_REQUESTS, why).into();
            };
            progress.is_watched.store(true, Ordering::Relaxed);
            return goes_on(watch.at(place));
        }
        let mut registry = self.registry.lock().await;
        let response = apirest::handle(&mut registry, &request);
        drop(registry);
        answer(response)
    }
}

/// Go on with `connection` to its end. When the port `closes`, whoever has not
/// said yet what it wants is not waited for, and that is `None`.
async fn until_it_ends<C: Future>(
    connection: C,
    closes: impl Future<Output = ()>,
    has_asked: &AtomicBool,
) -> Option<C::Output> {
    let mut connection = pin!(connection);
    tokio::select! {
        biased;
        () = closes => {}
        ended = connection.as_mut() => return Some(ended),
    }
    if has_asked.load(Ordering::Relaxed) {
        Some(connection.await)
    } else {
        None
    }
}

/// `request` when all of it is there, if it can be carried out `here`.
async fn arrived(request: Request<Incoming>, here: &Here<'_>) -> Result<HttpRequest, Refusal> {
    let (head, body) = request.into_parts();
    here.check(&head, !body.is_end_stream())?;
    let request = HttpRequest::new(&head, Vec::new()).ok_or_else(|| {
        let why = "nothing here has a path like that";
        Refusal::new(StatusCode::BAD_REQUEST, why)
    })?;
    let body = timeout(TIME_FOR_A_BODY, whole(body)).await;
    let body = body.unwrap_or_else(|_| {
        let why = "the rest of this request did not come in time";
        Err(Refusal::new(StatusCode::REQUEST_TIMEOUT, why))
    })?;
    Ok(HttpRequest { body, ..request })
}

/// All of `body`.
async fn whole<B>(mut body: B) -> Result<Vec<u8>, Refusal>
where
    B: Body<Data = Bytes> + Unpin,
{
    let too_large = || {
        let most = LARGEST_BODY / (1024 * 1024);
        let why = format!("your home takes {most} MiB at once, and this is more");
        Err(Refusal::new(StatusCode::PAYLOAD_TOO_LARGE, why))
    };
    // What the head has said about it.
    if body.size_hint().lower() > LARGEST_BODY as u64 {
        return too_large();
    }
    let mut whole = Vec::new();
    while let Some(frame) = poll_fn(|context| Pin::new(&mut body).poll_frame(context)).await {
        let frame = frame.map_err(|_| {
            let why = "the rest of this request is missing, or cannot be read";
            Refusal::new(StatusCode::BAD_REQUEST, why)
        })?;
        if let Ok(data) = frame.into_data() {
            if whole.len() + data.len() > LARGEST_BODY {
                return too_large();
            }
            whole.extend_from_slice(&data);
        }
    }
    Ok(whole)
}

#[cfg(test)]
mod tests {
    //! Every limit, exactly at it and one above. The clock is paused: it stands
    //! still while something can be done and then moves to the end of the next
    //! wait, so that what it shows is what was waited for. The connection is
    //! one in memory, which takes as much as a test says while nobody reads.

    use crate::node::LocalNode;
    use crate::own_port::Port;
    use crate::own_port::limits::{
        LARGEST_BODY, LARGEST_HEAD, TIME_FOR_A_BODY, TIME_FOR_A_HEAD, TIME_FOR_AN_ANSWER,
        TIME_TO_HEAR, WATCHES,
    };
    use crate::own_port::who::Names;
    use crate::server::{SharedRegistry, TlsListener, seeded_registry};
    use cave_home_apiserver_rs::gvk::GroupVersionResource;
    use cave_home_apiserver_rs::json::Value;
    use std::future::Future;
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};
    use tokio::sync::{Semaphore, watch as flag};
    use tokio::task::JoinHandle;
    use tokio::time::{Instant, sleep, timeout};

    type TestError = Box<dyn std::error::Error + Send + Sync>;
    type TestResult = Result<(), TestError>;

    const MOMENT: Duration = Duration::from_millis(1);
    /// Longer than any step takes. The clock is there at once when nothing else
    /// goes on.
    const FOR_EVER: Duration = Duration::from_secs(60 * 60);
    /// Room for everything but the largest bodies.
    const ROOM: usize = 64 * 1024;
    const PODS: &str = "/api/v1/namespaces/default/pods";

    /// Take `step`, or fail the test when it has no end.
    async fn within<F: Future>(step: F) -> Result<F::Output, TestError> {
        let done = timeout(FOR_EVER, step).await;
        done.map_err(|_| "this would go on for ever".into())
    }

    /// A connection to the port, and what goes on behind it.
    struct Connection {
        program: DuplexStream,
        /// Ends when the home is done with the connection.
        home: JoinHandle<()>,
        registry: SharedRegistry,
        watches: Arc<Semaphore>,
        close: flag::Sender<bool>,
    }

    /// Connect to the port. While nobody reads there is `room` for so many bytes
    /// in each direction.
    fn connect(room: usize) -> Result<Connection, TestError> {
        connect_to(room, None)
    }

    /// [`connect`] to a port that encrypts its connections with `tls`.
    fn connect_to(room: usize, tls: Option<TlsListener>) -> Result<Connection, TestError> {
        let address: SocketAddr = "127.0.0.1:6443".parse()?;
        let registry = seeded_registry(&LocalNode::new("hub-01", "127.0.0.1"));
        let watches = Arc::new(Semaphore::new(WATCHES));
        let (close, closing) = flag::channel(false);
        let port = Port {
            registry: registry.clone(),
            names: Names::new("127.0.0.1", address.ip(), || "hub".to_owned()),
            tls,
            watches: watches.clone(),
            closing,
        };
        let (program, stream) = duplex(room);
        Ok(Connection {
            program,
            home: tokio::spawn(async move { port.talk_to(stream, address).await }),
            registry,
            watches,
            close,
        })
    }

    impl Connection {
        /// Read up to and with `end`.
        async fn until(&mut self, end: &str) -> Result<String, TestError> {
            let mut read = Vec::new();
            while !read.ends_with(end.as_bytes()) {
                read.push(within(self.program.read_u8()).await??);
            }
            Ok(String::from_utf8(read)?)
        }

        /// Wait until the home closes the connection, and return what came
        /// before that and how long it took.
        async fn rest(&mut self) -> Result<(String, Duration), TestError> {
            let begun = Instant::now();
            let mut rest = String::new();
            within(self.program.read_to_string(&mut rest)).await??;
            Ok((rest, begun.elapsed()))
        }

        /// How long the home still has to do with the connection.
        async fn ends(&mut self) -> Result<Duration, TestError> {
            let begun = Instant::now();
            within(&mut self.home).await??;
            Ok(begun.elapsed())
        }

        /// Have something happen that a watch of the pods tells: a pod whose
        /// object has at least so many bytes.
        async fn add_a_pod(&self, name: &str, bytes: usize) -> TestResult {
            let pods = GroupVersionResource::new("", "v1", "pods");
            let pod = Value::parse(&pod_of(bytes, name))?;
            self.registry.lock().await.create(&pods, pod)?;
            Ok(())
        }
    }

    /// The first line of a request with the headers every one of them has, and
    /// `headers`, each with the end of its line.
    fn head(line: &str, headers: &str) -> String {
        format!("{line} HTTP/1.1\r\nHost: 127.0.0.1:6443\r\n{headers}\r\n")
    }

    /// `GET /healthz` with a head of so many bytes.
    fn head_of(bytes: usize) -> String {
        let padded = |padding| head("GET /healthz", &format!("X-Padding: {padding}\r\n"));
        padded("x".repeat(bytes - padded(String::new()).len()))
    }

    /// A pod called `name` as an object of so many bytes, or of as few as there
    /// can be.
    fn pod_of(bytes: usize, name: &str) -> String {
        let padded = |padding: &str| {
            format!(
                r#"{{"kind":"Pod","metadata":{{"namespace":"default","annotations":{{"note":"{padding}"}},"name":"{name}"}}}}"#
            )
        };
        padded(&"x".repeat(bytes.saturating_sub(padded("").len())))
    }

    /// The head of a request that makes an object, and says about its length
    /// what `length` says.
    fn head_of_an_object(length: &str) -> String {
        let headers = format!("Content-Type: application/json\r\n{length}\r\n");
        head(&format!("POST {PODS}"), &headers)
    }

    /// Whether `heard` is an answer with this status, alone.
    fn is_answer(heard: &str, status: u16) -> bool {
        heard.starts_with(&format!("HTTP/1.1 {status} ")) && heard.matches("HTTP/1.1").count() == 1
    }

    // ---- the head ---------------------------------------------------------------------

    #[tokio::test(start_paused = true)]
    async fn whoever_asks_for_nothing_is_not_waited_for_long() -> TestResult {
        for beginning in [
            "",
            "\r\n",
            "GET /healthz HTTP/1.1\r\nHost: 127.0.0.1:6443\r\n",
        ] {
            let mut connection = connect(ROOM)?;
            connection.program.write_all(beginning.as_bytes()).await?;
            let (heard, took) = connection.rest().await?;
            assert_eq!((&*heard, took), ("", TIME_FOR_A_HEAD), "{beginning:?}");
        }
        Ok(())
    }

    /// The time is for all of it, however many pieces it comes in.
    #[tokio::test(start_paused = true)]
    async fn a_head_that_comes_in_pieces_has_no_more_time() -> TestResult {
        let mut connection = connect(ROOM)?;
        let begun = Instant::now();
        let mut pieces = head("GET /healthz", "").into_bytes().into_iter();
        while begun.elapsed() < TIME_FOR_A_HEAD {
            let piece = pieces.next().ok_or("it was all sent")?;
            connection.program.write_u8(piece).await?;
            sleep(TIME_FOR_A_HEAD / 20).await;
        }
        assert_eq!(connection.rest().await?, (String::new(), Duration::ZERO));
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_head_that_is_there_in_the_last_moment_is_answered() -> TestResult {
        let mut connection = connect(ROOM)?;
        let request = head("GET /healthz", "");
        let (first, last) = request.split_at(20);
        connection.program.write_all(first.as_bytes()).await?;
        sleep(TIME_FOR_A_HEAD.saturating_sub(MOMENT)).await;
        connection.program.write_all(last.as_bytes()).await?;
        let (heard, took) = connection.rest().await?;
        assert!(is_answer(&heard, 200), "{heard}");
        assert_eq!(took, Duration::ZERO);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn the_largest_head_is_answered_and_one_byte_more_is_not() -> TestResult {
        for (bytes, status) in [(LARGEST_HEAD, 200), (LARGEST_HEAD + 1, 431)] {
            let request = head_of(bytes);
            assert_eq!(request.len(), bytes);
            // As one piece, and with its end later.
            for ends_later in [0, 1, 1000] {
                let mut connection = connect(ROOM)?;
                let (first, last) = request.split_at(bytes - ends_later);
                connection.program.write_all(first.as_bytes()).await?;
                sleep(MOMENT).await;
                // The home may be done with it by then.
                let _ = connection.program.write_all(last.as_bytes()).await;
                let (heard, _) = connection.rest().await?;
                assert!(is_answer(&heard, status), "{bytes} {ends_later}: {heard}");
            }
        }
        Ok(())
    }

    /// Nobody can have the home keep more than that by not coming to an end.
    #[tokio::test(start_paused = true)]
    async fn a_head_without_an_end_is_not_read_to_the_end() -> TestResult {
        let mut connection = connect(1024)?;
        let mut sent = 0;
        let line = [b'x'; 1024];
        connection
            .program
            .write_all(b"GET /healthz HTTP/1.1\r\nX: ")
            .await?;
        let writes = async {
            while connection.program.write_all(&line).await.is_ok() {
                sent += line.len();
                sleep(MOMENT).await;
            }
        };
        writes.await;
        // What comes after the answer is thrown away, for as long as the home
        // listens at all.
        let listens = usize::try_from(TIME_TO_HEAR.as_millis())? * line.len();
        assert!(sent <= LARGEST_HEAD + listens + 4096, "{sent}");
        Ok(())
    }

    // ---- the body ---------------------------------------------------------------------

    /// Send `request` while the answer is read, which comes to `status`.
    async fn is_answered_with(request: &str, status: u16) -> TestResult {
        let mut connection = connect(ROOM)?;
        let (mut reads, mut writes) = tokio::io::split(connection.program);
        let sends = async {
            // Nobody takes the rest of what is refused.
            let _ = writes.write_all(request.as_bytes()).await;
            let _ = writes.shutdown().await;
        };
        let mut heard = String::new();
        let reads = reads.read_to_string(&mut heard);
        let ((), read) = within(async { tokio::join!(sends, reads) }).await?;
        read?;
        let beginning: String = heard.chars().take(300).collect();
        assert!(is_answer(&heard, status), "{beginning}");
        within(&mut connection.home).await??;
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn the_largest_body_is_taken_and_one_byte_more_is_not() -> TestResult {
        for (bytes, status) in [(LARGEST_BODY, 201), (LARGEST_BODY + 1, 413)] {
            let object = pod_of(bytes, "web");
            assert_eq!(object.len(), bytes);
            let known = head_of_an_object(&format!("Content-Length: {bytes}")) + &object;
            is_answered_with(&known, status).await?;
            // Nobody knows beforehand how large this one is.
            let chunks = head_of_an_object("Transfer-Encoding: chunked");
            let chunks = format!("{chunks}{bytes:x}\r\n{object}\r\n0\r\n\r\n");
            is_answered_with(&chunks, status).await?;
        }
        Ok(())
    }

    /// The head says how large it will be.
    #[tokio::test(start_paused = true)]
    async fn a_body_that_will_be_too_large_is_not_waited_for_at_all() -> TestResult {
        let within = (LARGEST_BODY, 408, TIME_FOR_A_BODY);
        let above = (LARGEST_BODY + 1, 413, Duration::ZERO);
        let much = (usize::MAX / 2, 413, Duration::ZERO);
        for (bytes, status, waits) in [within, above, much] {
            let mut connection = connect(ROOM)?;
            let beginning = head_of_an_object(&format!("Content-Length: {bytes}"));
            connection.program.write_all(beginning.as_bytes()).await?;
            let (heard, took) = connection.rest().await?;
            assert!(is_answer(&heard, status), "{bytes}: {heard}");
            assert_eq!(took, waits, "{bytes}");
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_body_that_is_there_in_the_last_moment_is_taken_and_a_later_one_is_not() -> TestResult
    {
        let object = pod_of(200, "web");
        let beginning = head_of_an_object("Content-Length: 200");
        for (comes_after, status) in [
            (TIME_FOR_A_BODY.saturating_sub(MOMENT), 201),
            (TIME_FOR_A_BODY + MOMENT, 408),
        ] {
            let mut connection = connect(ROOM)?;
            connection.program.write_all(beginning.as_bytes()).await?;
            // It comes piece by piece, and the time is for all of it.
            let (last, first) = object.as_bytes().split_last().ok_or("no object")?;
            let mut pieces = first.chunks(20);
            let pause = comes_after / 10;
            for _ in 0..10 {
                let piece = pieces.next().ok_or("no piece")?;
                let _ = connection.program.write_all(piece).await;
                sleep(pause).await;
            }
            let _ = connection.program.write_u8(*last).await;
            let (heard, _) = connection.rest().await?;
            assert!(is_answer(&heard, status), "{comes_after:?}: {heard}");
        }
        Ok(())
    }

    // ---- the answer -------------------------------------------------------------------

    /// The answer to this has more than the 100 bytes there is room for.
    const LONG_ANSWER: &str = "GET /api/v1/namespaces";
    const LITTLE_ROOM: usize = 100;

    #[tokio::test(start_paused = true)]
    async fn an_answer_that_nobody_reads_ends_the_connection() -> TestResult {
        let mut connection = connect(LITTLE_ROOM)?;
        let request = head(LONG_ANSWER, "");
        connection.program.write_all(request.as_bytes()).await?;
        assert_eq!(connection.ends().await?, TIME_FOR_AN_ANSWER);
        Ok(())
    }

    /// Whoever takes a byte now and then does not have the connection for ever.
    #[tokio::test(start_paused = true)]
    async fn the_time_is_for_the_whole_answer() -> TestResult {
        let mut connection = connect(LITTLE_ROOM)?;
        let request = head(LONG_ANSWER, "");
        connection.program.write_all(request.as_bytes()).await?;
        let begun = Instant::now();
        while connection.program.read_u8().await.is_ok() {
            sleep(TIME_FOR_AN_ANSWER / 100).await;
            if connection.home.is_finished() {
                break;
            }
        }
        let took = begun.elapsed();
        assert!(
            took <= TIME_FOR_AN_ANSWER + TIME_FOR_AN_ANSWER / 100,
            "{took:?}"
        );
        assert!(took >= TIME_FOR_AN_ANSWER, "{took:?}");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_that_is_read_in_the_last_moment_arrives() -> TestResult {
        let mut connection = connect(LITTLE_ROOM)?;
        let request = head(LONG_ANSWER, "");
        connection.program.write_all(request.as_bytes()).await?;
        sleep(TIME_FOR_AN_ANSWER.saturating_sub(MOMENT)).await;
        let (heard, _) = connection.rest().await?;
        assert!(is_answer(&heard, 200), "{heard}");
        assert!(heard.ends_with('}'), "{heard}");
        Ok(())
    }

    /// It sends the whole request, whatever the answer is, and reads that when
    /// it is done.
    #[tokio::test(start_paused = true)]
    async fn whoever_is_refused_can_send_the_rest() -> TestResult {
        let too_large = format!("Content-Length: {}", LARGEST_BODY + 1);
        for (beginning, status) in [
            (head_of_an_object(&too_large), 413),
            (
                head_of_an_object("Content-Length: 5000").replacen("json", "text", 1),
                415,
            ),
            (format!("GET /{} HTTP/1.1", "x".repeat(LARGEST_HEAD)), 431),
            ("nothing that is a request\r\n\r\n".to_owned(), 400),
        ] {
            let mut connection = connect(ROOM)?;
            connection.program.write_all(beginning.as_bytes()).await?;
            sleep(TIME_TO_HEAR.saturating_sub(MOMENT)).await;
            connection.program.write_all(&[b'x'; 1000]).await?;
            let (heard, _) = connection.rest().await?;
            assert!(is_answer(&heard, status), "{heard}");
        }
        Ok(())
    }

    /// Whether the other side says nothing or goes on for ever.
    #[tokio::test(start_paused = true)]
    async fn whoever_is_not_done_after_the_answer_is_not_waited_for_long() -> TestResult {
        let refused = head_of_an_object(&format!("Content-Length: {}", LARGEST_BODY + 1));
        for request in [head("GET /healthz", ""), refused] {
            for sends_more in [false, true] {
                let mut connection = connect(ROOM)?;
                connection.program.write_all(request.as_bytes()).await?;
                connection.rest().await?;
                let begun = Instant::now();
                while !connection.home.is_finished() && begun.elapsed() < 10 * TIME_TO_HEAR {
                    if sends_more {
                        // It cannot be sent any more once the connection is
                        // closed.
                        let _ = connection.program.write_u8(b'x').await;
                    }
                    sleep(100 * MOMENT).await;
                }
                let took = begun.elapsed();
                assert!(took >= TIME_TO_HEAR, "{sends_more} {took:?}");
                assert!(took <= TIME_TO_HEAR + 100 * MOMENT, "{sends_more} {took:?}");
            }
        }
        Ok(())
    }

    /// A client that closes the connection as soon as it has its answer, which
    /// is what they do, is out at once.
    #[tokio::test(start_paused = true)]
    async fn whoever_is_done_is_out_at_once() -> TestResult {
        let mut connection = connect(ROOM)?;
        let request = head("GET /healthz", "");
        connection.program.write_all(request.as_bytes()).await?;
        connection.rest().await?;
        connection.program.shutdown().await?;
        assert_eq!(connection.ends().await?, Duration::ZERO);
        Ok(())
    }

    // ---- a watch ----------------------------------------------------------------------

    /// Open a watch of the pods, with something behind the request.
    async fn watching(room: usize, behind: &str) -> Result<Connection, TestError> {
        let mut connection = connect(room)?;
        let request = head("GET /api/v1/pods?watch=true", "") + behind;
        connection.program.write_all(request.as_bytes()).await?;
        let head = connection.until("\r\n\r\n").await?;
        assert!(is_answer(&head, 200), "{head}");
        assert_eq!(connection.watches.available_permits(), WATCHES - 1);
        Ok(connection)
    }

    #[tokio::test(start_paused = true)]
    async fn a_watch_stays_open_for_as_long_as_somebody_reads_it() -> TestResult {
        let mut connection = watching(ROOM, "").await?;
        for name in ["first", "second"] {
            sleep(100 * TIME_FOR_AN_ANSWER).await;
            connection.add_a_pod(name, 0).await?;
            let event = connection.until("\n\r\n").await?;
            assert!(event.contains(r#""type":"ADDED""#), "{event}");
            assert!(event.contains(name), "{event}");
        }
        Ok(())
    }

    /// Also when there is something behind the request that nobody will read.
    #[tokio::test(start_paused = true)]
    async fn a_watch_ends_when_its_reader_is_gone() -> TestResult {
        for behind in ["", "x", "GET /healthz HTTP/1.1\r\n\r\n"] {
            let Connection {
                program,
                home,
                watches,
                ..
            } = watching(ROOM, behind).await?;
            let begun = Instant::now();
            drop(program);
            within(home).await??;
            assert_eq!(begun.elapsed(), Duration::ZERO, "{behind:?}");
            assert_eq!(watches.available_permits(), WATCHES, "{behind:?}");
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn an_event_that_nobody_takes_ends_a_watch() -> TestResult {
        let mut connection = watching(500, "").await?;
        connection.add_a_pod("web", 1000).await?;
        // It is noticed when the watch looks the next time.
        let took = connection.ends().await?;
        assert!(took >= TIME_FOR_AN_ANSWER, "{took:?}");
        assert!(
            took <= TIME_FOR_AN_ANSWER + Duration::from_secs(1),
            "{took:?}"
        );
        assert_eq!(connection.watches.available_permits(), WATCHES);
        Ok(())
    }

    /// Every event has a time of its own.
    #[tokio::test(start_paused = true)]
    async fn whoever_reads_slowly_keeps_a_watch() -> TestResult {
        let mut connection = watching(500, "").await?;
        for number in 0..5 {
            connection.add_a_pod(&format!("pod-{number}"), 1000).await?;
            sleep(TIME_FOR_AN_ANSWER / 2).await;
            let event = connection.until("\n\r\n").await?;
            assert!(event.contains(&format!("pod-{number}")), "{event}");
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn one_watch_more_than_there_can_be_is_told_to_come_again() -> TestResult {
        let request = head("GET /api/v1/pods?watch=true", "");
        for (places, status) in [(1, 200), (0, 429)] {
            let mut connection = connect(ROOM)?;
            let taken = u32::try_from(WATCHES - places)?;
            let taken = connection.watches.clone().acquire_many_owned(taken).await?;
            connection.program.write_all(request.as_bytes()).await?;
            let head = connection.until("\r\n\r\n").await?;
            assert!(is_answer(&head, status), "{head}");
            assert_eq!(
                head.contains("\r\nRetry-After: 1\r\n"),
                status == 429,
                "{head}"
            );
            drop(taken);
        }
        Ok(())
    }

    // ---- an encrypted connection ------------------------------------------------------

    #[cfg(feature = "tls")]
    mod encrypted {
        use super::{
            Connection, LONG_ANSWER, MOMENT, TIME_FOR_A_HEAD, TIME_FOR_AN_ANSWER, TestError,
            TestResult, connect_to, head, is_answer,
        };
        use crate::tls::{TlsConfig, acceptor, ring_provider};
        use rustls::pki_types::{CertificateDer, ServerName};
        use rustls::{ClientConfig, RootCertStore};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
        use tokio::time::sleep;
        use tokio_rustls::client::TlsStream;
        use tokio_rustls::{TlsAcceptor, TlsConnector};

        /// A certificate for this test alone, and somebody who trusts it.
        fn certificate() -> Result<(TlsAcceptor, TlsConnector), TestError> {
            static NUMBER: AtomicU32 = AtomicU32::new(0);
            let number = NUMBER.fetch_add(1, Ordering::Relaxed);
            let name = format!("cave-home-own-port-{}-{number}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            std::fs::create_dir_all(&folder)?;
            let own = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])?;
            let (cert, key) = (folder.join("own.crt"), folder.join("own.key"));
            std::fs::write(&cert, own.cert.pem())?;
            std::fs::write(&key, own.key_pair.serialize_pem())?;
            let acceptor = acceptor(&TlsConfig::new(cert, key))?;
            std::fs::remove_dir_all(&folder)?;
            let mut roots = RootCertStore::empty();
            roots.add(CertificateDer::from(own.cert.der().to_vec()))?;
            let client = ClientConfig::builder_with_provider(ring_provider())
                .with_safe_default_protocol_versions()?
                .with_root_certificates(roots)
                .with_no_client_auth();
            Ok((acceptor, TlsConnector::from(Arc::new(client))))
        }

        /// A connection on which both sides have agreed on a secret, and what
        /// goes on behind it.
        async fn agreed(room: usize) -> Result<(TlsStream<DuplexStream>, Connection), TestError> {
            let (acceptor, connector) = certificate()?;
            let mut connection = connect_to(room, Some(acceptor))?;
            let name = ServerName::try_from("localhost")?;
            let (nobody, _) = tokio::io::duplex(1);
            let program = std::mem::replace(&mut connection.program, nobody);
            Ok((connector.connect(name, program).await?, connection))
        }

        #[tokio::test(start_paused = true)]
        async fn an_answer_is_the_same() -> TestResult {
            let (mut program, mut connection) = agreed(16 * 1024).await?;
            program.write_all(head(LONG_ANSWER, "").as_bytes()).await?;
            let mut heard = String::new();
            program.read_to_string(&mut heard).await?;
            assert!(is_answer(&heard, 200), "{heard}");
            program.shutdown().await?;
            assert_eq!(connection.ends().await?, Duration::ZERO);
            Ok(())
        }

        #[tokio::test(start_paused = true)]
        async fn an_answer_that_nobody_reads_ends_the_connection() -> TestResult {
            // Room for what the two sides say before, and not for this answer.
            let (mut program, mut connection) = agreed(4096).await?;
            let request = head("GET /openapi/v3/api/v1", "");
            program.write_all(request.as_bytes()).await?;
            assert_eq!(connection.ends().await?, TIME_FOR_AN_ANSWER);
            Ok(())
        }

        #[tokio::test(start_paused = true)]
        async fn whoever_agrees_on_nothing_is_not_waited_for_long() -> TestResult {
            for beginning in [&b""[..], b"\x16\x03\x01"] {
                let (acceptor, _) = certificate()?;
                let mut connection = connect_to(1024, Some(acceptor))?;
                connection.program.write_all(beginning).await?;
                assert_eq!(connection.ends().await?, TIME_FOR_A_HEAD);

                let (acceptor, _) = certificate()?;
                let mut connection = connect_to(1024, Some(acceptor))?;
                connection.program.write_all(beginning).await?;
                sleep(MOMENT).await;
                connection.close.send(true)?;
                assert_eq!(connection.ends().await?, Duration::ZERO);
            }
            Ok(())
        }

        #[tokio::test(start_paused = true)]
        async fn a_watch_ends_when_its_reader_is_gone() -> TestResult {
            let (mut program, mut connection) = agreed(16 * 1024).await?;
            let request = head("GET /api/v1/pods?watch=true", "") + "something else";
            program.write_all(request.as_bytes()).await?;
            assert_eq!(program.read_u8().await?, b'H');
            drop(program);
            assert_eq!(connection.ends().await?, Duration::ZERO);
            Ok(())
        }
    }

    // ---- the port closes --------------------------------------------------------------

    #[tokio::test(start_paused = true)]
    async fn whoever_has_not_said_what_it_wants_does_not_hold_up_a_stop() -> TestResult {
        for beginning in [
            String::new(),
            "GET /healthz HTTP/1.1\r\n".to_owned(),
            head_of_an_object("Content-Length: 5000") + "{",
        ] {
            let mut connection = connect(ROOM)?;
            connection.program.write_all(beginning.as_bytes()).await?;
            sleep(MOMENT).await;
            connection.close.send(true)?;
            assert_eq!(connection.ends().await?, Duration::ZERO, "{beginning}");
            assert_eq!(connection.rest().await?.0, "", "{beginning}");
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_that_is_on_its_way_comes_to_its_end_at_a_stop() -> TestResult {
        let mut connection = connect(LITTLE_ROOM)?;
        let request = head(LONG_ANSWER, "");
        connection.program.write_all(request.as_bytes()).await?;
        sleep(MOMENT).await;
        connection.close.send(true)?;
        sleep(100 * MOMENT).await;
        let (heard, _) = connection.rest().await?;
        assert!(is_answer(&heard, 200), "{heard}");
        assert!(heard.ends_with('}'), "{heard}");
        // It has not said that it is done, and is not asked.
        assert_eq!(connection.ends().await?, Duration::ZERO);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn whoever_has_an_answer_does_not_hold_up_a_stop() -> TestResult {
        let mut connection = connect(ROOM)?;
        let request = head("GET /healthz", "");
        connection.program.write_all(request.as_bytes()).await?;
        connection.rest().await?;
        connection.close.send(true)?;
        assert_eq!(connection.ends().await?, Duration::ZERO);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_watch_is_told_that_it_is_over_at_a_stop() -> TestResult {
        let mut connection = watching(ROOM, "").await?;
        connection.close.send(true)?;
        let (heard, took) = connection.rest().await?;
        // The end of the chunks (RFC 9112, section 7.1).
        assert_eq!((&*heard, took), ("0\r\n\r\n", Duration::ZERO));
        assert_eq!(connection.ends().await?, Duration::ZERO);
        Ok(())
    }
}
