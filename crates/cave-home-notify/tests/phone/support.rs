// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a home whose messages a phone can read.

use cave_home_hub::{Home, HomeConfig};
use cave_home_notify::{ACCOUNTS_FILE, Lang, Limits, Notifications, SIGN_IN_FILE, Settings};
use reqwest::{Client, RequestBuilder, Response, StatusCode};
use serde_json::Value;
use std::fs::Permissions;
use std::future::Future;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::time::{sleep, timeout};

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects one to be quick.
pub const WAIT: Duration = Duration::from_secs(60);

/// Take `step`, or fail the test when it is not done within [`WAIT`].
pub async fn within<F: Future>(step: F) -> Result<F::Output, TestError> {
    timeout(WAIT, step)
        .await
        .map_err(|_| "it took too long".into())
}

/// Take `step`, or fail the test when it takes longer than `limit`. Only the time
/// counts in which this program gets on: when a busy computer does nothing for it
/// for a while, that is one short step, however long it was.
pub async fn at_most<F: Future>(limit: Duration, step: F) -> Result<F::Output, TestError> {
    const STEP: Duration = Duration::from_millis(5);
    let over = async {
        // A step takes a little longer than it says, and is counted as long as it was.
        let mut left = limit;
        while !left.is_zero() {
            let began = Instant::now();
            sleep(STEP).await;
            left = left.saturating_sub(began.elapsed().min(2 * STEP));
        }
    };
    tokio::select! {
        biased;
        done = step => Ok(done),
        () = over => Err(format!("it took longer than {limit:?}").into()),
    }
}

/// Tells the folders of one test process apart.
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A folder for one test.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> std::io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-notify-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Put `text` into the file `name`, for its owner only.
    pub fn write(&self, name: &str, text: &str) -> std::io::Result<()> {
        let path = self.0.join(name);
        std::fs::write(&path, text)?;
        std::fs::set_permissions(path, Permissions::from_mode(0o600))
    }

    pub fn read(&self, name: &str) -> std::io::Result<String> {
        std::fs::read_to_string(self.0.join(name))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Anna and Ben, a gate that writes to them both, and the weather for
/// everybody.
pub const HOUSEHOLD: &str = "
people:
  - name: Anna
  - name: Ben
programs: [gate]
topics:
  - name: doorbell
    read: family
    write: gate
  - name: weather
    read: everybody
    write: everybody
";

/// Limits that no test reaches unless it means to.
pub fn wide() -> Limits {
    Limits {
        requests: 100_000,
        ..Limits::default()
    }
}

/// The files with the sign-ins of the first hub, which the others begin with:
/// a password takes its time on purpose, and there are many tests.
static SIGN_INS: OnceLock<[String; 2]> = OnceLock::new();

/// A running home with its messages.
pub struct Hub {
    pub scratch: Scratch,
    pub home: Home,
    pub notifications: Notifications,
    pub address: SocketAddr,
    pub http: Client,
}

impl Hub {
    pub async fn new() -> Result<Self, TestError> {
        Self::with(HOUSEHOLD, wide()).await
    }

    /// `settings` are what stands below the address in the file.
    pub async fn with(settings: &str, limits: Limits) -> Result<Self, TestError> {
        Self::start(Scratch::new()?, settings, limits).await
    }

    pub async fn start(
        scratch: Scratch,
        settings: &str,
        limits: Limits,
    ) -> Result<Self, TestError> {
        Self::start_in(Lang::En, scratch, settings, limits).await
    }

    /// One for a family that speaks `language`.
    pub async fn start_in(
        language: Lang,
        scratch: Scratch,
        settings: &str,
        limits: Limits,
    ) -> Result<Self, TestError> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let text = format!("address: http://{address}\n{settings}");
        scratch.write("notifications.yaml", &text)?;
        let files = [ACCOUNTS_FILE, SIGN_IN_FILE];
        if let Some(texts) = SIGN_INS.get() {
            for (name, text) in files.iter().zip(texts) {
                if !scratch.path().join(name).exists() {
                    scratch.write(name, text)?;
                }
            }
        }
        let settings = Settings::read(scratch.path())?.ok_or("no settings")?;
        let settings = settings.in_language(language);
        let home = Home::start(HomeConfig {
            data_dir: scratch.path().to_owned(),
        })?;
        let notifications =
            Notifications::start(&home, scratch.path(), settings, listener, limits).await?;
        if SIGN_INS.get().is_none() {
            let _ = SIGN_INS.set([scratch.read(ACCOUNTS_FILE)?, scratch.read(SIGN_IN_FILE)?]);
        }
        Ok(Self {
            scratch,
            home,
            notifications,
            address,
            http: client()?,
        })
    }

    /// Stop everything, and hand back the folder.
    pub async fn stop(self) -> Result<Scratch, TestError> {
        within(self.notifications.stop()).await?;
        self.home.stop().await?;
        Ok(self.scratch)
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    /// `field` of the sign-in of `name`: its `password` or its `token`.
    pub fn sign_in(&self, name: &str, field: &str) -> Result<String, TestError> {
        let note = self.scratch.read("notifications-sign-in.txt")?;
        let (_, after) = note
            .rsplit_once(&format!("name: {name}\n"))
            .ok_or("this name is not in the note")?;
        let start = format!("{field}: ");
        let found = after.lines().find_map(|line| line.strip_prefix(&start));
        Ok(found.ok_or("no such field")?.to_owned())
    }

    pub fn token(&self, name: &str) -> Result<String, TestError> {
        self.sign_in(name, "token")
    }

    pub fn get(&self, name: &str, path: &str) -> Result<RequestBuilder, TestError> {
        Ok(self.http.get(self.url(path)).bearer_auth(self.token(name)?))
    }

    pub fn post(&self, name: &str, path: &str) -> Result<RequestBuilder, TestError> {
        Ok(self
            .http
            .post(self.url(path))
            .bearer_auth(self.token(name)?))
    }

    /// Write `text` on `topic` as `name`. Returns the message.
    pub async fn say(&self, name: &str, topic: &str, text: &str) -> Result<Value, TestError> {
        let request = self.post(name, &format!("/{topic}"))?;
        json(request.body(text.to_owned())).await
    }

    /// What `name` is given for `path`, a line of JSON for each message.
    pub async fn poll(&self, name: &str, path: &str) -> Result<Vec<Value>, TestError> {
        let answer = good(self.get(name, path)?).await?;
        lines(&within(answer.text()).await??)
    }

    /// What `name` hears from now on at `path`.
    pub async fn stream(&self, name: &str, path: &str) -> Result<Stream, TestError> {
        Ok(Stream::new(good(self.get(name, path)?).await?))
    }
}

/// One that talks to this computer only, past any proxy, over a new
/// connection each time.
pub fn client() -> reqwest::Result<Client> {
    Client::builder()
        .no_proxy()
        .pool_max_idle_per_host(0)
        .build()
}

pub async fn send(request: RequestBuilder) -> Result<Response, TestError> {
    Ok(within(request.send()).await??)
}

/// The answer to `request`, which has to be a good one.
pub async fn good(request: RequestBuilder) -> Result<Response, TestError> {
    let answer = send(request).await?;
    if answer.status() == StatusCode::OK {
        return Ok(answer);
    }
    let status = answer.status();
    Err(format!("{status}: {}", answer.text().await?).into())
}

pub async fn json(request: RequestBuilder) -> Result<Value, TestError> {
    let text = within(good(request).await?.text()).await??;
    Ok(serde_json::from_str(&text)?)
}

/// The status of the answer to `request`, and the number ntfy has for what is
/// wrong with it.
pub async fn refused(request: RequestBuilder) -> Result<(u16, u64), TestError> {
    let answer = send(request).await?;
    let status = answer.status().as_u16();
    let body: Value = serde_json::from_str(&within(answer.text()).await??)?;
    assert_eq!(body["http"], status);
    assert!(body["error"].is_string());
    Ok((status, body["code"].as_u64().unwrap_or_default()))
}

pub fn lines(text: &str) -> Result<Vec<Value>, TestError> {
    text.lines()
        .map(|line| Ok(serde_json::from_str(line)?))
        .collect()
}

/// The texts of `messages`.
pub fn texts(messages: &[Value]) -> Vec<&str> {
    messages
        .iter()
        .map(|message| message["message"].as_str().unwrap_or_default())
        .collect()
}

/// An answer that goes on, line by line.
pub struct Stream {
    pub answer: Response,
    rest: Vec<u8>,
}

impl Stream {
    pub const fn new(answer: Response) -> Self {
        Self {
            answer,
            rest: Vec::new(),
        }
    }

    /// The next line, `None` at the end.
    pub async fn line(&mut self) -> Result<Option<String>, TestError> {
        loop {
            if let Some(end) = self.rest.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = self.rest.drain(..=end).collect();
                return Ok(Some(String::from_utf8(line)?.trim_end().to_owned()));
            }
            match within(self.answer.chunk()).await?? {
                Some(more) => self.rest.extend_from_slice(&more),
                None => return Ok(None),
            }
        }
    }

    /// The next line, which is JSON.
    pub async fn next(&mut self) -> Result<Value, TestError> {
        let line = self.line().await?.ok_or("the stream has ended")?;
        Ok(serde_json::from_str(&line)?)
    }

    /// The next message, whatever is said about the stream before it.
    pub async fn message(&mut self) -> Result<Value, TestError> {
        within(async {
            loop {
                let next = self.next().await?;
                if next["event"] != "open" && next["event"] != "keepalive" {
                    return Ok(next);
                }
            }
        })
        .await?
    }
}
