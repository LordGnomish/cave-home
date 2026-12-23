// SPDX-License-Identifier: Apache-2.0
//! A file that grows by one line for everything that happens, and is written
//! anew when most of it is history.
//!
//! One thread writes, in the order in which it is told to, and several lines
//! together when they come faster than the disk takes them. The lines are on
//! the disk when [`Written::wait`] returns. When the disk takes none, a full
//! one say, the log says so once, and the file is written whole as soon as it
//! can be: nothing that is still known is missing from it then.
//!
//! The files belong to the user the hub runs as, and nobody else can read
//! them.

use parking_lot::Mutex;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tokio::sync::oneshot;

/// How long a file that could not be written waits for the next attempt, if
/// nothing happens before.
const PAUSE: Duration = Duration::from_secs(30);

/// A file is not written anew for less than this much history.
const SMALL: u64 = 256 * 1024;

/// All lines a file needs, for writing it anew.
pub type Contents = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

/// The file, for whoever has something to write in it.
#[derive(Debug)]
pub struct Journal {
    /// `None` once it is closed.
    orders: Mutex<Option<Sender<Order>>>,
    writer: Mutex<Option<JoinHandle<()>>>,
}

enum Order {
    Line(String),
    Answer(oneshot::Sender<()>),
}

/// The lines so far, on their way to the disk.
#[derive(Debug)]
pub struct Written(oneshot::Receiver<()>);

impl Written {
    /// Wait until the disk has them, or has not taken them: the log says that
    /// then.
    pub async fn wait(self) {
        let _ = self.0.await;
    }
}

/// The lines of the file at `path`, none if there is no such file. One that
/// was being written when the power failed is not whole, and is there all the
/// same.
pub fn read(path: &Path) -> io::Result<Vec<String>> {
    match fs::read(path) {
        Ok(content) => {
            let text = String::from_utf8_lossy(&content);
            Ok(text.lines().map(str::to_owned).collect())
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// Put `content` in the place of the file at `path`, which nobody else can
/// read, all of it or nothing.
pub fn replace(path: &Path, content: &str) -> io::Result<()> {
    let mut unfinished = path.as_os_str().to_owned();
    unfinished.push(".new");
    let unfinished = PathBuf::from(unfinished);
    // Left over when the power failed. Without it the permissions are those
    // given here.
    match fs::remove_file(&unfinished) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&unfinished)?;
    file.write_all(content.as_bytes())?;
    file.sync_all()?;
    fs::rename(&unfinished, path)?;
    // The name is on the disk as well.
    match path.parent() {
        Some(folder) => File::open(folder)?.sync_all(),
        None => Ok(()),
    }
}

impl Journal {
    /// Begin with the file at `path`, which is written anew with `contents`.
    /// `what` is in it, for a person: `the messages of the last hours`.
    ///
    /// # Errors
    /// The file cannot be written, or there is no thread for it.
    pub fn begin(path: PathBuf, what: &'static str, contents: Contents) -> io::Result<Self> {
        Self::with_pause(path, what, contents, PAUSE)
    }

    fn with_pause(
        path: PathBuf,
        what: &'static str,
        contents: Contents,
        pause: Duration,
    ) -> io::Result<Self> {
        let mut paper = Paper {
            path,
            what,
            contents,
            file: None,
            size: 0,
            worth: 0,
            pause,
            has_failed: false,
        };
        paper.write_anew()?;
        let (orders, inbox) = channel();
        let writer = thread::Builder::new()
            .name("notify-disk".to_owned())
            .spawn(move || paper.write(&inbox))?;
        Ok(Self {
            orders: Mutex::new(Some(orders)),
            writer: Mutex::new(Some(writer)),
        })
    }

    /// Write `line` behind the others. It must have no line break in it.
    pub fn add(&self, line: String) {
        self.order(Order::Line(line));
    }

    /// The lines so far.
    pub fn written(&self) -> Written {
        let (answer, written) = oneshot::channel();
        self.order(Order::Answer(answer));
        Written(written)
    }

    fn order(&self, order: Order) {
        if let Some(orders) = &*self.orders.lock() {
            let _ = orders.send(order);
        }
    }

    /// Write everything that was ordered, and wait for it. What is ordered
    /// later is not written.
    pub fn close(&self) {
        *self.orders.lock() = None;
        let writer = self.writer.lock().take();
        if let Some(writer) = writer {
            let _ = writer.join();
        }
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        self.close();
    }
}

/// The file, for the thread that writes it.
struct Paper {
    path: PathBuf,
    what: &'static str,
    contents: Contents,
    /// `None` when it has to be written anew.
    file: Option<File>,
    size: u64,
    /// How large it was when it was new.
    worth: u64,
    /// See [`PAUSE`].
    pause: Duration,
    has_failed: bool,
}

impl Paper {
    fn write(mut self, inbox: &Receiver<Order>) {
        loop {
            let first = if self.file.is_some() {
                inbox.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                inbox.recv_timeout(self.pause)
            };
            let mut orders = match first {
                Ok(order) => vec![order],
                Err(RecvTimeoutError::Timeout) => Vec::new(),
                Err(RecvTimeoutError::Disconnected) => break,
            };
            orders.extend(inbox.try_iter());
            let mut lines = String::new();
            let mut answers = Vec::new();
            for order in orders {
                match order {
                    Order::Line(line) => {
                        lines.push_str(&line);
                        lines.push('\n');
                    }
                    Order::Answer(answer) => answers.push(answer),
                }
            }
            let written = self.add(&lines);
            self.say(written);
            for answer in answers {
                let _ = answer.send(());
            }
        }
        if self.file.is_none() {
            let written = self.write_anew();
            self.say(written);
        }
    }

    fn add(&mut self, lines: &str) -> io::Result<()> {
        let added = u64::try_from(lines.len()).unwrap_or(u64::MAX);
        let is_long = self.size.saturating_add(added) > (2 * self.worth).max(SMALL);
        let Some(file) = self.file.as_mut().filter(|_| !is_long) else {
            // What the lines say is part of the contents already.
            return self.write_anew();
        };
        let written = file
            .write_all(lines.as_bytes())
            .and_then(|()| file.sync_data());
        if written.is_ok() {
            self.size += added;
        } else {
            // There may be a part of them in it.
            self.file = None;
        }
        written
    }

    fn write_anew(&mut self) -> io::Result<()> {
        self.file = None;
        let mut content = (self.contents)().join("\n");
        if !content.is_empty() {
            content.push('\n');
        }
        replace(&self.path, &content)?;
        self.file = Some(OpenOptions::new().append(true).open(&self.path)?);
        self.size = u64::try_from(content.len()).unwrap_or(u64::MAX);
        self.worth = self.size;
        Ok(())
    }

    /// The log says once that nothing can be written, and once that it can.
    fn say(&mut self, written: io::Result<()>) {
        let (what, path) = (self.what, self.path.display());
        match written {
            Err(error) if !self.has_failed => {
                tracing::error!(
                    target: "cave_home_notify",
                    "{what} cannot be kept in `{path}` at the moment ({error}) — make room on the \
                     disk; what is not kept is gone after a restart"
                );
                self.has_failed = true;
            }
            Ok(()) if self.has_failed => {
                tracing::warn!(target: "cave_home_notify", "{what} are kept in `{path}` again");
                self.has_failed = false;
            }
            _ => {}
        }
    }
}

/// Whether others than its owner can read or change the file at `path`.
pub fn is_open_to_others(path: &Path) -> io::Result<bool> {
    Ok(fs::metadata(path)?.permissions().mode() & 0o077 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A folder for one test, with a journal in it and what it is to hold.
    struct Scratch {
        folder: PathBuf,
        known: Arc<Mutex<Vec<String>>>,
    }

    impl Scratch {
        fn new(name: &str) -> io::Result<Self> {
            let folder = std::env::temp_dir().join(format!(
                "cave-home-notify-journal-{}-{name}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder)?;
            Ok(Self {
                folder,
                known: Arc::default(),
            })
        }

        fn path(&self) -> PathBuf {
            self.folder.join("lines")
        }

        fn begin(&self) -> io::Result<Journal> {
            let known = self.known.clone();
            let contents = Arc::new(move || known.lock().clone());
            Journal::with_pause(
                self.path(),
                "the lines",
                contents,
                Duration::from_millis(50),
            )
        }

        fn add(&self, journal: &Journal, line: &str) {
            self.known.lock().push(line.to_owned());
            journal.add(line.to_owned());
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.folder);
        }
    }

    #[test]
    fn the_lines_are_there_in_their_order() -> TestResult {
        let scratch = Scratch::new("order")?;
        let journal = scratch.begin()?;
        for line in ["a", "b", "c"] {
            scratch.add(&journal, line);
        }
        drop(journal);
        assert_eq!(read(&scratch.path())?, ["a", "b", "c"]);
        assert!(!is_open_to_others(&scratch.path())?);
        assert_eq!(read(&scratch.folder.join("none"))?.len(), 0);
        Ok(())
    }

    #[test]
    fn the_history_is_left_out_when_there_is_much_of_it() -> TestResult {
        let scratch = Scratch::new("history")?;
        let journal = scratch.begin()?;
        let line = "x".repeat(1000);
        for _ in 0..1000 {
            journal.add(line.clone());
            // One after the other, as they come in a home.
            journal.written().0.blocking_recv()?;
        }
        *scratch.known.lock() = vec!["all there is".to_owned()];
        for _ in 0..300 {
            journal.add(line.clone());
            journal.written().0.blocking_recv()?;
        }
        drop(journal);
        let lines = read(&scratch.path())?;
        assert_eq!(lines[0], "all there is");
        assert!(lines.len() < 270, "{}", lines.len());
        Ok(())
    }

    /// The disk comes back, a stick that was pulled out say.
    #[test]
    fn what_could_not_be_written_is_written_later() -> TestResult {
        let scratch = Scratch::new("later")?;
        let journal = scratch.begin()?;
        let away = scratch.folder.with_extension("away");
        let _ = fs::remove_dir_all(&away);
        let known = &scratch.known;
        scratch.add(&journal, "a");
        journal.written().0.blocking_recv()?;
        // The next line makes the file so long that it is written anew, which
        // needs the folder.
        fs::rename(&scratch.folder, &away)?;
        known.lock().push("b".to_owned());
        journal.add("x".repeat(300 * 1024));
        journal.written().0.blocking_recv()?;
        fs::rename(&away, &scratch.folder)?;
        // Nothing happens in the home meanwhile.
        for _ in 0..1000 {
            if read(&scratch.path())? == ["a", "b"] {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(read(&scratch.path())?, ["a", "b"]);
        scratch.add(&journal, "c");
        journal.written().0.blocking_recv()?;
        assert_eq!(read(&scratch.path())?, ["a", "b", "c"]);
        Ok(())
    }
}
