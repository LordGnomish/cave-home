// SPDX-License-Identifier: Apache-2.0
//! Where messages come in and go out: the board, its file, and everybody who
//! is listening at the moment.

use super::board::{Answer, Board, Full, Record, Room, Since};
use super::journal::{self, Journal};
use super::message::{Event, Message};
use super::now;
use parking_lot::Mutex;
use std::io;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::broadcast::{self, Receiver, Sender};
use tokio::sync::{Notify, broadcast::error::RecvError};
use tokio::time::sleep;

/// The name of the file with the messages in the data folder.
pub const FILE_NAME: &str = "notifications-messages.jsonl";

/// How many messages a listener can be behind before it has to look on the
/// board.
const BEHIND: usize = 256;

/// The longest pause of the task that looks after the time: the clock of the
/// computer may be set meanwhile.
const LONGEST_PAUSE: Duration = Duration::from_secs(30);

/// Whom a message is for besides those who listen to its topic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    /// The other ways of its person as well.
    One,
    /// It says the same to several people. Each of them has one of their own, all
    /// with the same number.
    Several(u64),
    /// Nobody: it is about something on the phone.
    PhoneOnly,
}

/// Something that hears of every message that is delivered, on the thread that
/// delivers it.
pub type Forward = Box<dyn Fn(&Arc<Message>, Audience) + Send + Sync>;

/// A message that was delivered just now, with its number.
pub type Live = (u64, Arc<Message>);

pub struct Post {
    board: Arc<Mutex<Board>>,
    journal: Journal,
    live: Sender<Live>,
    /// Told when a message has been written that waits.
    waits: Notify,
    forward: OnceLock<Forward>,
}

impl Post {
    /// The messages for `topics` in the folder at `folder`.
    pub fn open<'t>(
        folder: &Path,
        topics: impl IntoIterator<Item = &'t str>,
        room: Room,
    ) -> io::Result<Self> {
        let path = folder.join(FILE_NAME);
        let mut board = Board::new(topics, room);
        for line in journal::read(&path)? {
            // One that is not whole was being written when the power failed.
            if let Ok(mut record) = serde_json::from_str(&line) {
                if let Record::Written { message, .. } = &mut record {
                    // The picture was in the memory of the last run.
                    Arc::make_mut(message).forget_picture();
                }
                board.happen(record);
            }
        }
        board.expire(now());
        let board = Arc::new(Mutex::new(board));
        let known = board.clone();
        let contents = Arc::new(move || {
            let records = known.lock().records();
            records.iter().filter_map(line).collect()
        });
        Ok(Self {
            journal: Journal::begin(path, "the messages of the last hours", contents)?,
            board,
            live: broadcast::channel(BEHIND).0,
            waits: Notify::new(),
            forward: OnceLock::new(),
        })
    }

    /// Have `forward` hear of every message from now on. Only the first one
    /// does.
    pub fn forward(&self, forward: Forward) {
        let _ = self.forward.set(forward);
    }

    /// Deliver `message` at its time, which is now if it is over. It is kept if
    /// it says until when. Returns when it is on the disk.
    ///
    /// # Errors
    /// Its time is later, and there are too many already that wait.
    pub async fn publish(
        &self,
        message: Message,
        answers: Vec<Answer>,
    ) -> Result<Arc<Message>, Full> {
        self.publish_to(Audience::One, message, answers).await
    }

    /// [`publish`](Self::publish), for `audience`.
    pub async fn publish_to(
        &self,
        audience: Audience,
        message: Message,
        answers: Vec<Answer>,
    ) -> Result<Arc<Message>, Full> {
        let message = self.put(message, answers, audience)?;
        self.journal.written().wait().await;
        Ok(message)
    }

    fn put(
        &self,
        message: Message,
        answers: Vec<Answer>,
        audience: Audience,
    ) -> Result<Arc<Message>, Full> {
        let message = Arc::new(message);
        let mut board = self.board.lock();
        let written = self.write(&mut board, &message, answers, audience);
        drop(board);
        written.map(|()| message)
    }

    fn write(
        &self,
        board: &mut Board,
        message: &Arc<Message>,
        answers: Vec<Answer>,
        audience: Audience,
    ) -> Result<(), Full> {
        // A message takes the place of one that waits and has the same name,
        // and a word that it is to go takes it away.
        if matches!(message.event, Event::Message | Event::MessageDelete) {
            for id in board.waiting(&message.topic, message.sequence()) {
                let topic = message.topic.clone();
                self.happen(board, Record::Cancelled { topic, id });
            }
        }
        let waiting = message.time > now();
        if waiting {
            board.has_room(&message.topic)?;
        }
        let number = if message.expires.is_some() {
            let record = Record::Written {
                message: message.clone(),
                answers,
                waiting,
            };
            self.happen(board, record)
        } else {
            Some(board.count())
        };
        if let Some(number) = number {
            self.deliver(number, message, audience);
        }
        if waiting {
            self.waits.notify_one();
        }
        Ok(())
    }

    /// Let `record` happen, on the board and in the file.
    fn happen(&self, board: &mut Board, record: Record) -> Option<u64> {
        if let Some(line) = line(&record) {
            self.journal.add(line);
        }
        board.happen(record)
    }

    /// Tell those who are listening. The board is locked meanwhile, so nobody
    /// hears of two messages in another order than they are on the board.
    fn deliver(&self, number: u64, message: &Arc<Message>, audience: Audience) {
        let _ = self.live.send((number, message.clone()));
        if let Some(forward) = self.forward.get() {
            forward(message, audience);
        }
    }

    /// The messages on `topics` that `since` asks for, and a way to hear of
    /// those that come after them: none is in both, and none in neither.
    pub fn listen(
        &self,
        topics: &[String],
        since: &Since,
        scheduled: bool,
    ) -> (Vec<Arc<Message>>, Listener) {
        let board = self.board.lock();
        let before = board.since(topics, since, scheduled, now());
        let listener = Listener {
            board: self.board.clone(),
            topics: topics.to_vec(),
            live: self.live.subscribe(),
            last: board.last(),
            missed: Vec::new(),
        };
        drop(board);
        (before, listener)
    }

    /// The answer of the button with `secret`, while its message is there.
    pub fn answer(&self, secret: &str) -> Option<Answer> {
        let mut board = self.board.lock();
        let answer = board.answer(secret, now());
        if answer.as_ref().is_some_and(Answer::counts_once) {
            let secret = secret.to_owned();
            self.happen(&mut board, Record::Pressed { secret });
        }
        drop(board);
        answer
    }

    /// Wait until everything is on the disk. What comes later is not kept.
    pub fn close(&self) {
        self.journal.close();
    }

    /// Deliver the messages that wait at their time, and forget the old ones,
    /// for ever.
    pub async fn look_after_time(&self) {
        loop {
            let pause = {
                let mut board = self.board.lock();
                let now = now();
                for message in board.due(now) {
                    let record = Record::Due {
                        topic: message.topic.clone(),
                        id: message.id.clone(),
                    };
                    if let Some(number) = self.happen(&mut board, record) {
                        self.deliver(number, &message, Audience::One);
                    }
                }
                board.expire(now);
                let next = board.next_due();
                drop(board);
                next.map_or(LONGEST_PAUSE, |next| {
                    LONGEST_PAUSE.min(Duration::from_secs(next.saturating_sub(now).max(1)))
                })
            };
            tokio::select! {
                () = sleep(pause) => {}
                () = self.waits.notified() => {}
            }
        }
    }
}

fn line(record: &Record) -> Option<String> {
    serde_json::to_string(record).ok()
}

/// Hears of the messages on some topics from a moment on.
pub struct Listener {
    board: Arc<Mutex<Board>>,
    topics: Vec<String>,
    live: Receiver<Live>,
    /// The number of the last message it knows of.
    last: u64,
    /// Those it was too slow to hear of, from the board, the last one first.
    missed: Vec<Live>,
}

impl Listener {
    /// The next message, or `None` when there are none any more. It can be
    /// given up where it is and asked for again.
    pub async fn next(&mut self) -> Option<Arc<Message>> {
        loop {
            if let Some((number, message)) = self.missed.pop() {
                self.last = number;
                return Some(message);
            }
            match self.live.recv().await {
                Ok((number, _)) if number <= self.last => {}
                Ok((number, message)) => {
                    self.last = number;
                    if self.topics.contains(&message.topic) {
                        return Some(message);
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    self.missed = self.board.lock().after(&self.topics, self.last);
                    self.missed.reverse();
                }
                Err(RecvError::Closed) => return None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;
    use std::path::PathBuf;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const ROOM: Room = Room {
        messages: 1000,
        bytes: 1_000_000,
        waiting: 1,
    };

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> io::Result<Self> {
            let folder = std::env::temp_dir().join(format!(
                "cave-home-notify-post-{}-{name}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder)?;
            Ok(Self(folder))
        }

        fn open(&self) -> io::Result<Post> {
            Post::open(&self.0, ["a", "b"], ROOM)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn message(topic: &str, id: &str, after: u64) -> Message {
        let time = now() + after;
        let mut message = Message::new(id.to_owned(), Event::Message, topic, time);
        message.expires = Some(time + 100);
        message
    }

    fn full(_: Full) -> &'static str {
        "there is no room"
    }

    fn topics() -> Vec<String> {
        vec!["a".to_owned()]
    }

    /// A listener that does not listen for a while misses nothing, and hears
    /// nothing twice.
    #[tokio::test]
    async fn who_is_slow_misses_nothing() -> TestResult {
        let scratch = Scratch::new("slow")?;
        let post = scratch.open()?;
        let (before, mut listener) = post.listen(&topics(), &Since::All, false);
        assert_eq!(before.len(), 0);
        for number in 0..600 {
            let topic = if number % 2 == 0 { "a" } else { "b" };
            post.publish(message(topic, &number.to_string(), 0), Vec::new())
                .await
                .map_err(full)?;
        }
        for number in 0..300 {
            let heard = listener.next().await.ok_or("no more")?;
            assert_eq!(heard.id, (2 * number).to_string());
        }
        post.publish(message("a", "last", 0), Vec::new())
            .await
            .map_err(full)?;
        assert_eq!(listener.next().await.ok_or("no more")?.id, "last");
        assert!(listener.next().now_or_never().is_none());
        Ok(())
    }

    /// The hub looks at the clock when a message is written for later, and not
    /// only every now and then.
    #[tokio::test]
    async fn what_is_written_for_later_comes_in_time() -> TestResult {
        let scratch = Scratch::new("in-time")?;
        let post = scratch.open()?;
        let (_, mut listener) = post.listen(&topics(), &Since::Nothing, false);
        let written = async {
            // The other one sleeps by now.
            sleep(Duration::from_millis(100)).await;
            let written = post.publish(message("a", "1", 1), Vec::new()).await;
            written.map_err(full)?;
            Ok::<_, Box<dyn std::error::Error>>(listener.next().await)
        };
        tokio::select! {
            () = post.look_after_time() => Err("the time stands still".into()),
            () = sleep(LONGEST_PAUSE / 2) => Err("it is late".into()),
            heard = written => {
                assert_eq!(heard?.ok_or("no more")?.id, "1");
                Ok(())
            }
        }
    }

    #[tokio::test]
    async fn what_is_not_kept_is_heard_and_forgotten() -> TestResult {
        let scratch = Scratch::new("forgotten")?;
        let post = scratch.open()?;
        let (_, mut listener) = post.listen(&topics(), &Since::Nothing, false);
        let mut fleeting = message("a", "1", 0);
        fleeting.expires = None;
        post.publish(fleeting, Vec::new()).await.map_err(full)?;
        assert_eq!(listener.next().await.ok_or("no more")?.id, "1");
        assert_eq!(post.listen(&topics(), &Since::All, false).0.len(), 0);
        Ok(())
    }

    /// The hub was off when the time of a message came.
    #[tokio::test]
    async fn what_waited_over_a_restart_is_delivered() -> TestResult {
        let scratch = Scratch::new("restart")?;
        let post = scratch.open()?;
        post.publish(message("a", "1", 1), Vec::new())
            .await
            .map_err(full)?;
        let refused = post.publish(message("a", "2", 1), Vec::new()).await;
        assert_eq!(refused.err(), Some(Full));
        drop(post);
        let post = scratch.open()?;
        let (before, mut listener) = post.listen(&topics(), &Since::All, false);
        assert_eq!(before.len(), 0);
        tokio::select! {
            () = post.look_after_time() => return Err("the time stands still".into()),
            heard = listener.next() => assert_eq!(heard.ok_or("no more")?.id, "1"),
        }
        drop((listener, post));
        let post = scratch.open()?;
        assert_eq!(post.listen(&topics(), &Since::All, false).0.len(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn half_a_line_is_no_harm() -> TestResult {
        let scratch = Scratch::new("half")?;
        let post = scratch.open()?;
        for id in ["1", "2"] {
            post.publish(message("a", id, 0), Vec::new())
                .await
                .map_err(full)?;
        }
        drop(post);
        let path = scratch.0.join(FILE_NAME);
        let content = std::fs::read(&path)?;
        std::fs::write(&path, &content[..content.len() - 10])?;
        let post = scratch.open()?;
        let (before, _) = post.listen(&topics(), &Since::All, false);
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].id, "1");
        Ok(())
    }
}
