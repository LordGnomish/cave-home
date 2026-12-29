// SPDX-License-Identifier: Apache-2.0
//! The way from a command to a home that runs: `cave-home zigbee join`.
//!
//! A home that runs has its folder and its devices for itself, so a command that
//! needs them asks it. It does so over a socket in the data folder, [`FILE_NAME`],
//! which is there as long as the home runs. Only the user the home runs as and
//! root can open it, and the home looks who it is as well: nothing of this is in
//! the network.
//!
//! **Whatever takes orders is entered by its adapter**, with [`Orders::take_for`]
//! and a name, at its start. An order is a few words, and what they mean is for
//! that adapter. While it does what they say it can tell something at any time.
//! When nobody waits for the end any more, because somebody has pressed Ctrl-C,
//! it is dropped where it is: what it has opened it closes in its `Drop`.
//!
//! Over the socket goes one line to the home, and lines back until the last:
//!
//! ```text
//! {"to":"zigbee","words":["join"]}
//! {"say":"New devices can join now."}
//! {"done":"One device has joined."}
//! ```
//!
//! `failed` instead of `done` is a sentence for the person who has asked.

use crate::configuration::no_home_in;
use crate::log::log_line;
use cave_home_hub::BoxFuture;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::future::Future;
use std::io::{self, BufRead, ErrorKind, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt, lchown};
use std::os::unix::net::UnixStream as Client;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{sleep, timeout};

/// The socket in the data folder.
pub const FILE_NAME: &str = "orders.sock";

/// The longest order.
const LONGEST: u64 = 4096;

/// How long an order may take to arrive, and a line to be read.
const PATIENCE: Duration = Duration::from_secs(5);

/// How many are heard at the same time.
const MOST: usize = 8;

/// The user who may do everything on this computer.
const ROOT: u32 = 0;

/// How an order has ended: with a sentence, also if it could not be done.
type Outcome = Result<String, String>;

type Taker = Arc<dyn Fn(Vec<String>, Say) -> BoxFuture<'static, Outcome> + Send + Sync>;

/// Used to tell something to whoever has given an order, while it is being done.
#[derive(Clone)]
pub struct Say(UnboundedSender<String>);

impl Say {
    pub fn say(&self, line: impl Into<String>) {
        // Nobody may be there any more, and then the order ends in a moment.
        let _ = self.0.send(line.into());
    }
}

/// Everybody who takes orders in this home.
#[derive(Clone, Default)]
pub struct Orders(Arc<Everybody>);

#[derive(Default)]
struct Everybody {
    takers: Mutex<BTreeMap<&'static str, Taker>>,
    /// Whether all of them have had the time to start.
    are_there: AtomicBool,
}

/// Somebody takes orders as long as this is there.
pub struct Taking {
    orders: Orders,
    name: &'static str,
}

impl Drop for Taking {
    fn drop(&mut self) {
        self.orders.takers().remove(self.name);
    }
}

impl Orders {
    /// From now on `take` is given the orders for `name`.
    #[must_use = "it ends when nobody holds it"]
    pub fn take_for<F>(
        &self,
        name: &'static str,
        take: impl Fn(Vec<String>, Say) -> F + Send + Sync + 'static,
    ) -> Taking
    where
        F: Future<Output = Outcome> + Send + 'static,
    {
        let taker: Taker = Arc::new(move |words, say| Box::pin(take(words, say)));
        self.takers().insert(name, taker);
        Taking {
            orders: self.clone(),
            name,
        }
    }

    /// Everybody has had the time to start. Whoever is not there by now is not
    /// just late.
    pub fn all_are_there(&self) {
        self.0.are_there.store(true, Ordering::Release);
    }

    fn takers(&self) -> MutexGuard<'_, BTreeMap<&'static str, Taker>> {
        self.0.takers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Do what `line` says.
    async fn follow(&self, line: &[u8], say: Say) -> Outcome {
        let not_understood = || "Your home does not understand this command.".to_owned();
        let order: Value = serde_json::from_slice(line).map_err(|_| not_understood())?;
        let to = order.get("to").and_then(Value::as_str);
        let to = to.ok_or_else(not_understood)?;
        let words = order.get("words").and_then(Value::as_array);
        let words = words.ok_or_else(not_understood)?.iter();
        let words: Option<Vec<String>> =
            words.map(|word| word.as_str().map(str::to_owned)).collect();
        let words = words.ok_or_else(not_understood)?;
        let taker = self.takers().get(to).cloned();
        let Some(taker) = taker else {
            if !self.0.are_there.load(Ordering::Acquire) {
                return Err("Your home is still starting. Try again in a moment.".to_owned());
            }
            return Err(format!(
                "Your home runs without this part. Either `{to}:` is not in configuration.yaml \
                 yet, or the log of your home says what is the matter with it. `cave-home help \
                 {to}` says how it gets in."
            ));
        };
        taker(words, say).await
    }
}

/// The socket of a home that runs.
#[derive(Debug)]
pub struct Counter {
    path: PathBuf,
    listening: JoinHandle<()>,
}

impl Counter {
    /// Take `orders` in the data folder `folder`, which has been taken for this
    /// home.
    ///
    /// # Errors
    /// There cannot be a socket. The home can do without it.
    pub fn open(folder: &Path, orders: Orders) -> io::Result<Self> {
        let path = folder.join(FILE_NAME);
        // The one of a home that has not stopped in order. Another file with
        // this name stays, and is an error.
        if fs::symlink_metadata(&path).is_ok_and(|about| about.file_type().is_socket()) {
            fs::remove_file(&path)?;
        }
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        // As the files next to it (cave-home-files), after a start with `sudo`.
        let around = fs::metadata(folder)?;
        if fs::symlink_metadata(&path)?.uid() == ROOT && around.uid() != ROOT {
            let _ = lchown(&path, Some(around.uid()), Some(around.gid()));
        }
        let owner = fs::symlink_metadata(&path)?.uid();
        Ok(Self {
            path,
            listening: tokio::spawn(listen(listener, owner, orders)),
        })
    }

    /// Take no more orders, and end those that are being done.
    pub async fn close(self) {
        self.listening.abort();
        // It says that it was aborted, which is no news.
        let _ = self.listening.await;
        if let Err(error) = fs::remove_file(&self.path) {
            log_line(&format!("{} is left over: {error}", self.path.display()));
        }
    }
}

/// Hear whoever is `owner` or root.
async fn listen(listener: UnixListener, owner: u32, orders: Orders) {
    let mut heard = JoinSet::new();
    loop {
        while heard.len() >= MOST {
            heard.join_next().await;
        }
        while heard.try_join_next().is_some() {}
        match listener.accept().await {
            Ok((stream, _)) => {
                let who = stream.peer_cred().map(|who| who.uid());
                if who.is_ok_and(|who| may_ask(who, owner)) {
                    let orders = orders.clone();
                    heard.spawn(async move {
                        // Whoever is gone needs no answer.
                        let _ = hear(stream, &orders).await;
                    });
                }
            }
            // This computer has no more files to open, say.
            Err(_) => sleep(Duration::from_secs(1)).await,
        }
    }
}

/// Whether the home of the user `owner` listens to the user `who`.
const fn may_ask(who: u32, owner: u32) -> bool {
    who == owner || who == ROOT
}

/// Take one order, do it, and answer.
async fn hear(stream: UnixStream, orders: &Orders) -> io::Result<()> {
    let (read, mut write) = stream.into_split();
    let mut read = BufReader::new(read).take(LONGEST);
    let mut line = Vec::new();
    timeout(PATIENCE, read.read_until(b'\n', &mut line)).await??;
    let (say, mut lines) = unbounded_channel();
    let mut done = std::pin::pin!(orders.follow(&line, Say(say)));
    let mut rest = Vec::new();
    // Nothing more is to come: whoever hangs up does not wait any longer.
    read.set_limit(1);
    let mut gone = std::pin::pin!(read.read_to_end(&mut rest));
    let outcome = loop {
        tokio::select! {
            biased;
            Some(line) = lines.recv() => answer(&mut write, "say", &line).await?,
            outcome = &mut done => break outcome,
            _ = &mut gone => return Ok(()),
        }
    };
    while let Ok(line) = lines.try_recv() {
        answer(&mut write, "say", &line).await?;
    }
    match outcome {
        Ok(line) => answer(&mut write, "done", &line).await,
        Err(line) => answer(&mut write, "failed", &line).await,
    }
}

async fn answer(write: &mut (impl AsyncWriteExt + Unpin), how: &str, line: &str) -> io::Result<()> {
    let line = format!("{}\n", json!({ how: line }));
    timeout(PATIENCE, write.write_all(line.as_bytes())).await?
}

/// Whether somebody takes orders in `folder`.
///
/// # Errors
/// Why not, for the person who has asked.
pub fn is_there(folder: &Path) -> Result<(), String> {
    let home = Client::connect(folder.join(FILE_NAME));
    home.map(drop).map_err(|error| not_there(folder, &error))
}

/// Give the home that runs with its data in `folder` an order: `words`, for
/// `to`. `say` is given what it tells meanwhile. This waits until it is done.
///
/// # Errors
/// What is the matter, for the person who has asked.
pub fn give(
    folder: &Path,
    to: &str,
    words: &[String],
    mut say: impl FnMut(&str),
) -> Result<String, String> {
    let lost = |_| "Your home has stopped in the meantime.".to_owned();
    let mut home =
        Client::connect(folder.join(FILE_NAME)).map_err(|error| not_there(folder, &error))?;
    let order = format!("{}\n", json!({ "to": to, "words": words }));
    home.write_all(order.as_bytes()).map_err(lost)?;
    for line in io::BufReader::new(home).lines() {
        let answer: Value = serde_json::from_str(&line.map_err(lost)?).unwrap_or_default();
        let text = |how: &str| answer.get(how).and_then(Value::as_str);
        if let Some(done) = text("done") {
            return Ok(done.to_owned());
        }
        if let Some(failed) = text("failed") {
            return Err(failed.to_owned());
        }
        if let Some(line) = text("say") {
            say(line);
        }
    }
    Err("Your home has stopped in the meantime.".to_owned())
}

/// Why nobody takes orders in `folder`.
fn not_there(folder: &Path, error: &io::Error) -> String {
    match error.kind() {
        ErrorKind::PermissionDenied => format!(
            "The home in `{}` listens to the user it runs as: put `sudo` in front of this command.",
            folder.display()
        ),
        ErrorKind::NotFound if !folder.is_dir() => no_home_in(folder),
        ErrorKind::NotFound | ErrorKind::ConnectionRefused => format!(
            "The home in `{}` does not run at the moment. Start it, and try again.",
            folder.display()
        ),
        _ => format!(
            "The home in `{}` cannot be asked: {error}",
            folder.display()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::sync::atomic::AtomicU32;
    use tokio::sync::Notify;
    use tokio::task::spawn_blocking;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A folder of its own, removed when the test is over.
    struct Folder(PathBuf);

    impl Folder {
        fn new() -> io::Result<Self> {
            static NUMBER: AtomicU32 = AtomicU32::new(0);
            let number = NUMBER.fetch_add(1, Ordering::Relaxed);
            let name = format!("cave-home-orders-{}-{number}", std::process::id());
            let path = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path)?;
            Ok(Self(path))
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// What somebody reads who gives this order, and how it ends.
    async fn ask(folder: &Path, to: &str, words: &[&str]) -> io::Result<(Vec<String>, Outcome)> {
        let (folder, to) = (folder.to_owned(), to.to_owned());
        let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
        let asked = spawn_blocking(move || {
            let mut said = Vec::new();
            let outcome = give(&folder, &to, &words, |line| said.push(line.to_owned()));
            (said, outcome)
        });
        Ok(asked.await?)
    }

    /// Somebody who counts.
    fn counting(orders: &Orders) -> Taking {
        orders.take_for("numbers", |words, say| async move {
            for word in &words {
                say.say(format!("{word},"));
                tokio::task::yield_now().await;
            }
            say.say("that is all");
            if words.is_empty() {
                Err("there is nothing to count".to_owned())
            } else {
                Ok(words.len().to_string())
            }
        })
    }

    #[tokio::test]
    async fn an_order_is_done_and_everything_is_told() -> TestResult {
        let (folder, orders) = (Folder::new()?, Orders::default());
        let counter = Counter::open(&folder.0, orders.clone())?;
        let taking = counting(&orders);
        let (said, outcome) = ask(&folder.0, "numbers", &["one", "two \"\n"]).await?;
        assert_eq!(said, ["one,", "two \"\n,", "that is all"]);
        assert_eq!(outcome, Ok("2".to_owned()));
        let (said, outcome) = ask(&folder.0, "numbers", &[]).await?;
        assert_eq!(said, ["that is all"]);
        assert_eq!(outcome, Err("there is nothing to count".to_owned()));
        // Nobody of this name: not yet, not at all, and not any more.
        let (_, outcome) = ask(&folder.0, "letters", &[]).await?;
        assert!(outcome.is_err_and(|why| why.contains("still starting")));
        orders.all_are_there();
        let (_, outcome) = ask(&folder.0, "letters", &[]).await?;
        assert!(outcome.is_err_and(|why| why.contains("`letters:` is not in configuration.yaml")));
        drop(taking);
        let (_, outcome) = ask(&folder.0, "numbers", &["one"]).await?;
        assert!(outcome.is_err_and(|why| why.contains("runs without this part")));
        counter.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn only_the_user_of_the_home_can_open_it_and_only_while_it_runs() -> TestResult {
        let folder = Folder::new()?;
        let path = folder.0.join(FILE_NAME);
        let (_, outcome) = ask(&folder.0, "numbers", &[]).await?;
        assert!(outcome.is_err_and(|why| why.contains("does not run at the moment")));
        // One that was left over.
        drop(std::os::unix::net::UnixListener::bind(&path)?);
        let (_, outcome) = ask(&folder.0, "numbers", &[]).await?;
        assert!(outcome.is_err_and(|why| why.contains("does not run at the moment")));
        let counter = Counter::open(&folder.0, Orders::default())?;
        assert_eq!(fs::metadata(&path)?.mode() & 0o777, 0o600);
        counter.close().await;
        assert!(!path.exists());
        // Something else has the name: it stays.
        fs::write(&path, "a letter")?;
        assert!(Counter::open(&folder.0, Orders::default()).is_err());
        assert_eq!(fs::read_to_string(&path)?, "a letter");
        let (_, outcome) = ask(&folder.0.join("none"), "numbers", &[]).await?;
        assert!(outcome.is_err_and(|why| why.contains("There is no home in")));
        Ok(())
    }

    /// The socket belongs to a user nobody is here. Root is heard all the same, and
    /// the test may run as root.
    #[tokio::test]
    async fn nobody_else_is_heard() -> TestResult {
        let heard = [(1000, 1000), (0, 1000), (1001, 1000), (1000, 0)]
            .map(|(who, owner)| may_ask(who, owner));
        assert_eq!(heard, [true, true, false, false]);
        let folder = Folder::new()?;
        let path = folder.0.join("other.sock");
        let listener = UnixListener::bind(&path)?;
        let orders = Orders::default();
        let _taking = counting(&orders);
        let listening = tokio::spawn(listen(listener, u32::MAX, orders));
        let mut stream = UnixStream::connect(&path).await?;
        // It may have hung up by now.
        let _ = stream
            .write_all(b"{\"to\":\"numbers\",\"words\":[]}\n")
            .await;
        let mut said = String::new();
        let _ = stream.read_to_string(&mut said).await;
        let is_root = fs::metadata(&path)?.uid() == ROOT;
        assert_eq!(said.is_empty(), !is_root);
        listening.abort();
        Ok(())
    }

    #[tokio::test]
    async fn what_nobody_waits_for_is_dropped() -> TestResult {
        struct Open(Arc<Notify>);
        impl Drop for Open {
            fn drop(&mut self) {
                self.0.notify_one();
            }
        }
        let (folder, orders) = (Folder::new()?, Orders::default());
        let counter = Counter::open(&folder.0, orders.clone())?;
        let closed = Arc::new(Notify::new());
        let _taking = orders.take_for("door", {
            let closed = closed.clone();
            move |_, say| {
                let open = Open(closed.clone());
                async move {
                    let _open = open;
                    say.say("open");
                    std::future::pending().await
                }
            }
        });
        let mut stream = UnixStream::connect(folder.0.join(FILE_NAME)).await?;
        stream
            .write_all(b"{\"to\":\"door\",\"words\":[]}\n")
            .await?;
        let mut said = [0; 14];
        stream.read_exact(&mut said).await?;
        assert_eq!(&said, b"{\"say\":\"open\"}");
        drop(stream);
        timeout(Duration::from_secs(60), closed.notified()).await?;

        // And when the home stops, whoever waits is told.
        let folder_of_it = folder.0.clone();
        let (told, mut was_told) = unbounded_channel();
        let waiting = spawn_blocking(move || {
            give(&folder_of_it, "door", &[], |line| {
                let _ = told.send(line.to_owned());
            })
        });
        assert_eq!(was_told.recv().await.as_deref(), Some("open"));
        counter.close().await;
        assert!(waiting.await?.is_err_and(|why| why.contains("has stopped")));
        Ok(())
    }

    #[tokio::test]
    async fn what_is_no_order_is_answered_and_has_an_end() -> TestResult {
        let (folder, orders) = (Folder::new()?, Orders::default());
        let counter = Counter::open(&folder.0, orders.clone())?;
        let _taking = counting(&orders);
        let long = format!(
            "{{\"to\":\"numbers\",\"words\":[\"{}\"]}}\n",
            "a".repeat(5000)
        );
        for line in [
            "\n",
            "[]\n",
            "{\"to\":\"numbers\"}\n",
            &long,
            "{\"to\":\"numbers\",\"words\":[1]}\n",
        ] {
            let (path, line) = (folder.0.join(FILE_NAME), line.to_owned());
            let said = spawn_blocking(move || {
                let mut stream = Client::connect(path)?;
                // The end of a long one is not taken.
                let _ = stream.write_all(line.as_bytes());
                let mut said = [0; 60];
                let count = stream.read(&mut said)?;
                io::Result::Ok(String::from_utf8_lossy(&said[..count]).into_owned())
            });
            let said = said.await??;
            assert!(
                said.starts_with("{\"failed\":\"Your home does not understand"),
                "{said}"
            );
        }
        counter.close().await;
        Ok(())
    }
}
