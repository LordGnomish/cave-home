// SPDX-License-Identifier: Apache-2.0
//! Servers of other people: one for requests, one for e-mail, and the lines
//! the hub writes about them.

use crate::support::{Scratch, TestError, within};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::fmt;
use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinSet;
use tokio::time::sleep;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::crypto::{
    CryptoProvider, GetRandomFailed, KeyProvider, SecureRandom, WebPkiSupportedAlgorithms, ring,
};
use tokio_rustls::rustls::pki_types::PrivateKeyDer;
use tokio_rustls::rustls::sign::SigningKey;
use tokio_rustls::rustls::{self, ServerConfig};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Metadata, Subscriber};

/// For a server that takes a message and closes the connection without an
/// answer.
pub const HANGS_UP: &str = "nothing";
/// For one that hangs up as well, but not before the test says so with [`HOLD`].
/// Only one test can use it.
pub const HOLDS: &str = "holds";
pub static HOLD: Notify = Notify::const_new();
/// For one that takes it and says nothing.
pub const SILENCE: &str = "silence";

/// For one that takes [`WORK`] before it says that it has the message.
pub const WORKS: &str = "works";
pub const WORK: Duration = Duration::from_millis(1400);
/// For a mail server that takes the letter and does not say goodbye.
pub const NO_GOODBYE: &str = "250 no goodbye";
/// For a mail server without a sign-in.
pub const NO_SIGN_IN: &str = "250 no sign-in";

/// A request, as it came.
#[derive(Debug)]
pub struct Request {
    pub head: String,
    pub body: String,
    /// When all of it was there, and nothing had been answered. A test may hear of
    /// it later.
    pub at: Instant,
}

impl Request {
    /// The value of the header `name`.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (given, value) = line.split_once(':')?;
            given.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }
}

/// A web server that answers with one status after the other, and with 200
/// when there are no more.
pub struct Web {
    pub address: SocketAddr,
    pub requests: UnboundedReceiver<Request>,
    _tasks: JoinSet<()>,
}

impl Web {
    pub async fn new(statuses: &[&str]) -> Result<Self, TestError> {
        Self::at(TcpListener::bind(("127.0.0.1", 0)).await?, statuses)
    }

    /// One that answers each request with the status `status` has for it.
    pub async fn with(
        status: impl FnMut(&Request) -> String + Send + 'static,
    ) -> Result<Self, TestError> {
        Self::serve(TcpListener::bind(("127.0.0.1", 0)).await?, status)
    }

    /// One that [`WORKS`], for several at the same time.
    pub async fn slow() -> Result<Self, TestError> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let (sender, requests) = unbounded_channel();
        let mut tasks = JoinSet::new();
        tasks.spawn(async move {
            let mut open = JoinSet::new();
            while let Ok((stream, _)) = listener.accept().await {
                let sender = sender.clone();
                open.spawn(async move {
                    let _ = answer(stream, &mut |_| WORKS.to_owned(), &sender).await;
                });
            }
        });
        Ok(Self {
            address,
            requests,
            _tasks: tasks,
        })
    }

    /// One with a certificate of its own, which is in no list.
    pub async fn with_tls(scratch: &Scratch) -> Result<Self, TestError> {
        Self::with_tls_at(TcpListener::bind(("127.0.0.1", 0)).await?, scratch)
    }

    pub fn with_tls_at(listener: TcpListener, scratch: &Scratch) -> Result<Self, TestError> {
        let tls = acceptor(scratch)?;
        let address = listener.local_addr()?;
        let (sender, requests) = unbounded_channel();
        let mut tasks = JoinSet::new();
        tasks.spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                if let Ok(stream) = tls.accept(stream).await {
                    let _ = answer(stream, &mut |_| "200 OK".to_owned(), &sender).await;
                }
            }
        });
        Ok(Self {
            address,
            requests,
            _tasks: tasks,
        })
    }

    pub fn at(listener: TcpListener, statuses: &[&str]) -> Result<Self, TestError> {
        let mut statuses: VecDeque<String> = statuses.iter().map(|&it| it.to_owned()).collect();
        Self::serve(listener, move |_| {
            statuses.pop_front().unwrap_or_else(|| "200 OK".to_owned())
        })
    }

    fn serve(
        listener: TcpListener,
        mut status: impl FnMut(&Request) -> String + Send + 'static,
    ) -> Result<Self, TestError> {
        let address = listener.local_addr()?;
        let (sender, requests) = unbounded_channel();
        let mut tasks = JoinSet::new();
        tasks.spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                // Nobody else is served meanwhile.
                let _ = answer(stream, &mut status, &sender).await;
            }
        });
        Ok(Self {
            address,
            requests,
            _tasks: tasks,
        })
    }

    pub async fn next(&mut self) -> Result<Request, TestError> {
        Ok(within(self.requests.recv()).await?.ok_or("nothing came")?)
    }
}

async fn answer<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    status: &mut (dyn FnMut(&Request) -> String + Send),
    requests: &UnboundedSender<Request>,
) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        if stream.read_line(&mut head).await? == 0 {
            return Ok(());
        }
    }
    let mut request = Request {
        head,
        body: String::new(),
        at: Instant::now(),
    };
    let length = request
        .header("Content-Length")
        .and_then(|it| it.parse().ok());
    let mut body = vec![0; length.unwrap_or(0)];
    stream.read_exact(&mut body).await?;
    request.body = String::from_utf8_lossy(&body).into_owned();
    request.at = Instant::now();
    let status = status(&request);
    let _ = requests.send(request);
    if status == HANGS_UP {
        return Ok(());
    }
    if status == HOLDS {
        HOLD.notified().await;
        return Ok(());
    }
    if status == SILENCE {
        // Until the other side has had enough.
        let _ = stream.read(&mut [0]).await?;
        return Ok(());
    }
    let status = if status == WORKS {
        sleep(WORK).await;
        "200 OK".to_owned()
    } else {
        status
    };
    let answer = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    stream.write_all(answer.as_bytes()).await?;
    stream.shutdown().await
}

/// Encryption with a new certificate, which is in the file `certificate.pem`
/// from now on.
pub fn acceptor(scratch: &Scratch) -> Result<TlsAcceptor, TestError> {
    let made = rcgen::generate_simple_self_signed(["127.0.0.1".to_owned()])?;
    scratch.write("certificate.pem", &made.cert.pem())?;
    let key = PrivateKeyDer::try_from(made.signing_key.serialize_der())?;
    let config = ServerConfig::builder_with_provider(Arc::new(provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![made.cert.der().clone()], key)?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

/// What the encryption of these servers is made of. rustls has functions
/// that return the same, and is about to remove them.
fn provider() -> CryptoProvider {
    CryptoProvider {
        cipher_suites: ring::DEFAULT_CIPHER_SUITES.to_vec(),
        kx_groups: ring::DEFAULT_KX_GROUPS.to_vec(),
        // It asks nobody for a certificate.
        signature_verification_algorithms: WebPkiSupportedAlgorithms {
            all: &[],
            mapping: &[],
        },
        secure_random: &Parts,
        key_provider: &Parts,
    }
}

#[derive(Debug)]
struct Parts;

impl SecureRandom for Parts {
    fn fill(&self, bytes: &mut [u8]) -> Result<(), GetRandomFailed> {
        getrandom::fill(bytes).map_err(|_| GetRandomFailed)
    }
}

impl KeyProvider for Parts {
    fn load_private_key(
        &self,
        key: PrivateKeyDer<'static>,
    ) -> Result<Arc<dyn SigningKey>, rustls::Error> {
        ring::sign::any_supported_type(&key)
    }
}

/// A letter, and who has brought it.
#[derive(Debug)]
pub struct Letter {
    /// The name and the password of the sign-in.
    pub sign_in: Option<(String, String)>,
    pub from: String,
    pub to: String,
    pub text: String,
}

/// A mail server with a certificate of its own.
pub struct Mail {
    pub address: SocketAddr,
    pub letters: UnboundedReceiver<Letter>,
    /// When each letter was there, also one that was not taken.
    pub times: UnboundedReceiver<Instant>,
    _tasks: JoinSet<()>,
}

impl Mail {
    /// One that puts its certificate into the file `certificate.pem`. With
    /// `starttls` the talk begins without encryption. It answers a letter with
    /// one of `answers` after the other, and takes it when there are no more.
    pub async fn new(
        scratch: &Scratch,
        starttls: bool,
        answers: &[&str],
    ) -> Result<Self, TestError> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        Self::at(listener, acceptor(scratch)?, starttls, answers)
    }

    pub fn at(
        listener: TcpListener,
        tls: TlsAcceptor,
        starttls: bool,
        answers: &[&str],
    ) -> Result<Self, TestError> {
        let address = listener.local_addr()?;
        let mut answers: VecDeque<String> = answers.iter().map(|&it| it.to_owned()).collect();
        let (letters_sender, letters) = unbounded_channel();
        let (times_sender, times) = unbounded_channel();
        let sender = (letters_sender, times_sender);
        let mut tasks = JoinSet::new();
        tasks.spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                if starttls && !begins_tls(&mut stream).await.unwrap_or(false) {
                    continue;
                }
                let Ok(stream) = tls.accept(stream).await else {
                    continue;
                };
                let answer = answers.pop_front();
                let _ = talk(stream, !starttls, answer.as_deref(), &sender).await;
            }
        });
        Ok(Self {
            address,
            letters,
            times,
            _tasks: tasks,
        })
    }

    /// One that knows no encryption.
    pub async fn without_tls() -> Result<Self, TestError> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let (letters_sender, letters) = unbounded_channel();
        let (times_sender, times) = unbounded_channel();
        let sender = (letters_sender, times_sender);
        let mut tasks = JoinSet::new();
        tasks.spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let _ = talk(stream, true, None, &sender).await;
            }
        });
        Ok(Self {
            address,
            letters,
            times,
            _tasks: tasks,
        })
    }

    pub async fn next(&mut self) -> Result<Letter, TestError> {
        Ok(within(self.letters.recv()).await?.ok_or("nothing came")?)
    }
}

/// The talk before the encryption. Returns whether there is any.
async fn begins_tls<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut S) -> std::io::Result<bool> {
    stream.write_all(b"220 a\r\n").await?;
    let mut line = Vec::new();
    loop {
        let byte = stream.read_u8().await?;
        line.push(byte);
        if byte != b'\n' {
            continue;
        }
        if line.starts_with(b"EHLO") {
            stream.write_all(b"250-a\r\n250 STARTTLS\r\n").await?;
        } else {
            let is_tls = line.starts_with(b"STARTTLS");
            stream
                .write_all(if is_tls { b"220 a\r\n" } else { b"502 a\r\n" })
                .await?;
            return Ok(is_tls);
        }
        line.clear();
    }
}

async fn talk<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    greets: bool,
    answer: Option<&str>,
    (letters, times): &(UnboundedSender<Letter>, UnboundedSender<Instant>),
) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    if greets {
        stream.write_all(b"220 a\r\n").await?;
    }
    let mut letter = Letter {
        sign_in: None,
        from: String::new(),
        to: String::new(),
        text: String::new(),
    };
    loop {
        let mut line = String::new();
        if stream.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let line = line.trim_end();
        if line == "QUIT" && answer == Some(NO_GOODBYE) {
            let _ = stream.read(&mut [0]).await?;
            return Ok(());
        }
        let said = if line.starts_with("EHLO") && answer == Some(NO_SIGN_IN) {
            "250 a"
        } else if line.starts_with("EHLO") {
            "250-a\r\n250 AUTH PLAIN"
        } else if let Some(given) = line.strip_prefix("AUTH PLAIN ") {
            let given = STANDARD.decode(given).unwrap_or_default();
            let given = String::from_utf8_lossy(&given).into_owned();
            let mut parts = given.split('\0').skip(1).map(str::to_owned);
            letter.sign_in = parts.next().zip(parts.next());
            "235 a"
        } else if let Some(from) = line.strip_prefix("MAIL FROM:") {
            from.clone_into(&mut letter.from);
            "250 a"
        } else if let Some(to) = line.strip_prefix("RCPT TO:") {
            to.clone_into(&mut letter.to);
            "250 a"
        } else if line == "DATA" {
            stream.write_all(b"354 a\r\n").await?;
            while !letter.text.ends_with("\r\n.\r\n") {
                if stream.read_line(&mut letter.text).await? == 0 {
                    return Ok(());
                }
            }
            let _ = times.send(Instant::now());
            if answer.is_none_or(|answer| answer.starts_with('2') || answer == WORKS) {
                let _ = letters.send(std::mem::replace(
                    &mut letter,
                    Letter {
                        sign_in: None,
                        from: String::new(),
                        to: String::new(),
                        text: String::new(),
                    },
                ));
            }
            if answer == Some(HANGS_UP) {
                return Ok(());
            }
            if answer == Some(SILENCE) {
                // Until the other side has had enough.
                let _ = stream.read(&mut [0]).await?;
                return Ok(());
            }
            if answer == Some(WORKS) {
                sleep(WORK).await;
                "250 a"
            } else {
                answer.unwrap_or("250 a")
            }
        } else {
            "250 a"
        };
        stream.write_all(format!("{said}\r\n").as_bytes()).await?;
    }
}

/// The lines the hub has written so far, those of all tests.
pub fn log() -> &'static Log {
    static LOG: OnceLock<Log> = OnceLock::new();
    LOG.get_or_init(|| {
        let log = Log::default();
        let _ = tracing::subscriber::set_global_default(log.clone());
        log
    })
}

#[derive(Clone, Default)]
pub struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    /// Those with `word` in them.
    pub fn about(&self, word: &str) -> Vec<String> {
        let lines = self.0.lock();
        lines
            .iter()
            .filter(|line| line.contains(word))
            .cloned()
            .collect()
    }

    /// Wait until there is a line with both of these words.
    pub async fn line(&self, word: &str, other: &str) -> Result<String, TestError> {
        within(async {
            loop {
                if let Some(line) = self.about(word).into_iter().find(|it| it.contains(other)) {
                    return line;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
    }
}

impl Visit for Log {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.0.lock().push(format!("{value:?}"));
        }
    }
}

impl Subscriber for Log {
    fn enabled(&self, about: &Metadata<'_>) -> bool {
        about.target() == "cave_home_notify"
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        event.record(&mut self.clone());
    }
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}
