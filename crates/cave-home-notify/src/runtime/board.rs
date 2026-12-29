// SPDX-License-Identifier: Apache-2.0
//! The messages of the last hours, by topic, as they are in memory.
//!
//! Nothing here asks what time it is, and nothing touches a disk. Everything
//! that happens is a [`Record`]; those of a file, one after the other, make
//! the same board again.
//!
//! What was delivered has a number, and later is higher, on all topics
//! together. A phone that comes back is given what has a higher number than
//! the last message it has, also one that was written long before and
//! delivered in the meantime.

use super::message::Message;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;

/// What each topic has room for. A topic that is full loses its own oldest
/// messages, and never those of another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Room {
    pub messages: usize,
    /// The bytes of what is in the messages.
    pub bytes: usize,
    /// How many may wait for their time.
    pub waiting: usize,
}

/// What the home is told when somebody presses a button.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// What only those know who have the message.
    pub secret: String,
    pub says: Value,
    /// What stands on the button, if it is to ask again before it says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks: Option<String>,
    /// Until when it counts, in seconds since 1970, if not for as long as its
    /// message. It counts once then, unless it only asks again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<u64>,
}

impl Answer {
    pub const fn counts_once(&self) -> bool {
        self.until.is_some() && self.asks.is_none()
    }
}

/// One thing that has happened, and one line in the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Record {
    /// A message was written. With `waiting` its time has not come yet.
    Written {
        message: Arc<Message>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        answers: Vec<Answer>,
        #[serde(default)]
        waiting: bool,
    },
    /// The time of a message that waited has come.
    Due { topic: String, id: String },
    /// A message that waited will not be delivered.
    Cancelled { topic: String, id: String },
    /// The button with this secret, which counts once, has been pressed.
    Pressed { secret: String },
}

/// A message on the board.
#[derive(Debug, Clone)]
struct Kept {
    number: u64,
    message: Arc<Message>,
    answers: Vec<Answer>,
}

#[derive(Debug, Default)]
struct Shelf {
    delivered: VecDeque<Kept>,
    waiting: Vec<Kept>,
    bytes: usize,
}

/// From where on somebody wants the messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Since {
    Nothing,
    All,
    Latest,
    Time(u64),
    /// After the message with this id, or all if there is none.
    Id(String),
}

/// A topic has no room for one more message that waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Full;

#[derive(Debug)]
pub struct Board {
    shelves: BTreeMap<String, Shelf>,
    /// The answers of the messages that were delivered, by their secrets.
    secrets: HashMap<String, Answer>,
    room: Room,
    last: u64,
}

impl Board {
    /// An empty board for `topics`.
    pub fn new<'t>(topics: impl IntoIterator<Item = &'t str>, room: Room) -> Self {
        let shelf = |topic: &str| (topic.to_owned(), Shelf::default());
        Self {
            shelves: topics.into_iter().map(shelf).collect(),
            secrets: HashMap::new(),
            room,
            last: 0,
        }
    }

    /// The number of the message that was delivered last.
    pub const fn last(&self) -> u64 {
        self.last
    }

    /// The number for a message that is delivered now and not kept.
    pub const fn count(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    /// Let `record` happen. One about a topic or a message that is not there
    /// changes nothing, and neither does one that has happened already.
    /// Returns the number of what has been delivered.
    pub fn happen(&mut self, record: Record) -> Option<u64> {
        match record {
            Record::Written {
                message,
                answers,
                waiting,
            } => {
                let place = self.shelves.get_mut(&message.topic)?;
                let mut there = place.delivered.iter().chain(&place.waiting);
                if there.any(|kept| kept.message.id == message.id) {
                    return None;
                }
                let kept = Kept {
                    number: 0,
                    message,
                    answers,
                };
                if waiting {
                    place.waiting.push(kept);
                    return None;
                }
                self.deliver(kept)
            }
            Record::Due { topic, id } => {
                let kept = self.take_waiting(&topic, &id)?;
                self.deliver(kept)
            }
            Record::Cancelled { topic, id } => {
                self.take_waiting(&topic, &id)?;
                None
            }
            Record::Pressed { secret } => {
                self.secrets.remove(&secret);
                let kept = self.shelves.values_mut().flat_map(|it| &mut it.delivered);
                for kept in kept {
                    kept.answers.retain(|answer| answer.secret != secret);
                }
                None
            }
        }
    }

    fn take_waiting(&mut self, topic: &str, id: &str) -> Option<Kept> {
        let waiting = &mut self.shelves.get_mut(topic)?.waiting;
        let at = waiting.iter().position(|kept| kept.message.id == id)?;
        Some(waiting.remove(at))
    }

    fn deliver(&mut self, mut kept: Kept) -> Option<u64> {
        let number = self.count();
        kept.number = number;
        for answer in &kept.answers {
            self.secrets.insert(answer.secret.clone(), answer.clone());
        }
        let place = self.shelves.get_mut(&kept.message.topic)?;
        place.bytes += kept.message.size();
        place.delivered.push_back(kept);
        // The one that has just come stays, whatever its size.
        while place.delivered.len() > 1
            && (place.delivered.len() > self.room.messages || place.bytes > self.room.bytes)
        {
            if let Some(old) = place.delivered.pop_front() {
                place.bytes = place.bytes.saturating_sub(old.message.size());
                forget(&mut self.secrets, &old);
            }
        }
        Some(number)
    }

    /// Whether `topic` can have one more message that waits.
    ///
    /// # Errors
    /// It cannot.
    pub fn has_room(&self, topic: &str) -> Result<(), Full> {
        let waiting = self.shelves.get(topic).map_or(0, |it| it.waiting.len());
        if waiting < self.room.waiting {
            Ok(())
        } else {
            Err(Full)
        }
    }

    /// The ids of those that wait on `topic` to be replaced or cancelled by
    /// `sequence`.
    pub fn waiting(&self, topic: &str, sequence: &str) -> Vec<String> {
        let waiting = self.shelves.get(topic).map(|shelf| &shelf.waiting);
        waiting
            .into_iter()
            .flatten()
            .filter(|kept| kept.message.sequence() == sequence)
            .map(|kept| kept.message.id.clone())
            .collect()
    }

    /// Those whose time has come, the earliest first.
    pub fn due(&self, now: u64) -> Vec<Arc<Message>> {
        let waiting = self.shelves.values().flat_map(|shelf| &shelf.waiting);
        let mut due: Vec<_> = waiting
            .map(|kept| kept.message.clone())
            .filter(|message| message.time <= now)
            .collect();
        due.sort_by_key(|message| message.time);
        due
    }

    /// When the next one is due.
    pub fn next_due(&self) -> Option<u64> {
        let waiting = self.shelves.values().flat_map(|shelf| &shelf.waiting);
        waiting.map(|kept| kept.message.time).min()
    }

    /// Forget what has been kept long enough. Returns whether there was any.
    pub fn expire(&mut self, now: u64) -> bool {
        let mut some = false;
        for shelf in self.shelves.values_mut() {
            let is_old = |kept: &Kept| kept.message.expires.is_none_or(|end| end <= now);
            for old in shelf.delivered.iter().filter(|kept| is_old(kept)) {
                some = true;
                shelf.bytes = shelf.bytes.saturating_sub(old.message.size());
                forget(&mut self.secrets, old);
            }
            shelf.delivered.retain(|kept| !is_old(kept));
        }
        some
    }

    /// The messages on `topics` that `since` asks for, in the order in which
    /// they were delivered. With `scheduled` those that wait come after them,
    /// but not after the latest.
    pub fn since(
        &self,
        topics: &[String],
        since: &Since,
        scheduled: bool,
        now: u64,
    ) -> Vec<Arc<Message>> {
        let shelves = || topics.iter().filter_map(|topic| self.shelves.get(topic));
        let is_there = |kept: &&Kept| kept.message.expires.is_some_and(|end| end > now);
        let delivered = || {
            shelves()
                .flat_map(|shelf| &shelf.delivered)
                .filter(is_there)
        };
        let mut found: Vec<&Kept> = match since {
            Since::Nothing => return Vec::new(),
            Since::All => delivered().collect(),
            Since::Latest => shelves()
                .filter_map(|shelf| shelf.delivered.iter().rfind(|kept| is_there(kept)))
                .collect(),
            Since::Time(time) => delivered()
                .filter(|kept| kept.message.time >= *time)
                .collect(),
            Since::Id(id) => {
                let last = delivered().find(|kept| kept.message.id == *id);
                let last = last.map_or(0, |kept| kept.number);
                delivered().filter(|kept| kept.number > last).collect()
            }
        };
        found.sort_by_key(|kept| kept.number);
        let mut messages: Vec<_> = found.iter().map(|kept| kept.message.clone()).collect();
        // The latest is one that has been delivered.
        if scheduled && *since != Since::Latest {
            let mut waiting: Vec<_> = shelves()
                .flat_map(|shelf| &shelf.waiting)
                .map(|kept| kept.message.clone())
                .collect();
            waiting.sort_by_key(|message| message.time);
            messages.append(&mut waiting);
        }
        messages
    }

    /// What was delivered on `topics` after number `last`, with its numbers.
    pub fn after(&self, topics: &[String], last: u64) -> Vec<(u64, Arc<Message>)> {
        let shelves = topics.iter().filter_map(|topic| self.shelves.get(topic));
        let mut found: Vec<_> = shelves
            .flat_map(|shelf| &shelf.delivered)
            .filter(|kept| kept.number > last)
            .map(|kept| (kept.number, kept.message.clone()))
            .collect();
        found.sort_by_key(|(number, _)| *number);
        found
    }

    /// The answer of the button with `secret`, while its message is there.
    pub fn answer(&self, secret: &str, now: u64) -> Option<Answer> {
        let answer = self.secrets.get(secret)?;
        let has_ended = answer.until.is_some_and(|until| until <= now);
        (!has_ended).then(|| answer.clone())
    }

    /// Everything on the board, as what has to happen for it to be there.
    pub fn records(&self) -> Vec<Record> {
        let mut delivered: Vec<_> = self
            .shelves
            .values()
            .flat_map(|shelf| &shelf.delivered)
            .collect();
        delivered.sort_by_key(|kept| kept.number);
        let waiting = self.shelves.values().flat_map(|shelf| &shelf.waiting);
        let record = |kept: &Kept, waiting| Record::Written {
            message: kept.message.clone(),
            answers: kept.answers.clone(),
            waiting,
        };
        delivered
            .into_iter()
            .map(|kept| record(kept, false))
            .chain(waiting.map(|kept| record(kept, true)))
            .collect()
    }
}

/// The buttons of `kept` say nothing any more.
fn forget(secrets: &mut HashMap<String, Answer>, kept: &Kept) {
    for answer in &kept.answers {
        secrets.remove(&answer.secret);
    }
}

#[cfg(test)]
mod tests {
    use super::super::message::Event;
    use super::*;
    use serde_json::json;

    const ROOM: Room = Room {
        messages: 3,
        bytes: 1000,
        waiting: 2,
    };

    /// A message on `topic` that is delivered at `time` and kept for 100.
    fn message(topic: &str, id: &str, time: u64) -> Message {
        let mut message = Message::new(id.to_owned(), Event::Message, topic, time);
        message.expires = Some(time + 100);
        message
    }

    fn write(board: &mut Board, message: Message) {
        board.happen(Record::Written {
            message: Arc::new(message),
            answers: Vec::new(),
            waiting: false,
        });
    }

    fn wait(board: &mut Board, message: Message) {
        board.happen(Record::Written {
            message: Arc::new(message),
            answers: Vec::new(),
            waiting: true,
        });
    }

    fn due(board: &mut Board, topic: &str, id: &str) {
        board.happen(Record::Due {
            topic: topic.to_owned(),
            id: id.to_owned(),
        });
    }

    fn ids(messages: &[Arc<Message>]) -> Vec<&str> {
        messages.iter().map(|message| message.id.as_str()).collect()
    }

    fn topics(names: &[&str]) -> Vec<String> {
        names.iter().map(|&name| name.to_owned()).collect()
    }

    #[test]
    fn messages_come_in_the_order_in_which_they_were_delivered() {
        let mut board = Board::new(["a", "b"], ROOM);
        write(&mut board, message("a", "1", 10));
        write(&mut board, message("b", "2", 10));
        write(&mut board, message("a", "3", 10));
        let both = topics(&["a", "b"]);
        let since = |since| board.since(&both, &since, false, 50);
        assert_eq!(ids(&since(Since::All)), ["1", "2", "3"]);
        assert_eq!(ids(&since(Since::Id("1".into()))), ["2", "3"]);
        assert_eq!(ids(&since(Since::Id("gone".into()))), ["1", "2", "3"]);
        assert_eq!(ids(&since(Since::Latest)), ["2", "3"]);
        assert_eq!(since(Since::Nothing).len(), 0);
        assert_eq!(since(Since::Time(11)).len(), 0);
        assert_eq!(since(Since::Time(10)).len(), 3);
        let only_b = board.since(&topics(&["b", "none"]), &Since::All, false, 50);
        assert_eq!(ids(&only_b), ["2"]);
    }

    #[test]
    fn a_message_goes_when_its_time_is_over() {
        let mut board = Board::new(["a"], ROOM);
        write(&mut board, message("a", "1", 10));
        write(&mut board, message("a", "2", 20));
        let all = topics(&["a"]);
        assert_eq!(ids(&board.since(&all, &Since::All, false, 110)), ["2"]);
        assert!(board.expire(110));
        assert!(!board.expire(110));
        assert_eq!(board.records().len(), 1);
    }

    #[test]
    fn a_full_topic_loses_its_own_oldest() {
        let mut board = Board::new(["a", "b"], ROOM);
        write(&mut board, message("b", "b", 1));
        for id in ["1", "2", "3", "4"] {
            write(&mut board, message("a", id, 10));
        }
        let all = topics(&["a", "b"]);
        assert_eq!(
            ids(&board.since(&all, &Since::All, false, 50)),
            ["b", "2", "3", "4"]
        );
        let mut long = message("a", "long", 10);
        long.text = Some("x".repeat(999));
        write(&mut board, long);
        assert_eq!(
            ids(&board.since(&all, &Since::All, false, 50)),
            ["b", "long"]
        );
    }

    /// Whoever has seen a message that came after it was written, and before
    /// it was delivered, has not seen it.
    #[test]
    fn what_waited_comes_after_what_was_delivered_meanwhile() {
        let mut board = Board::new(["a"], ROOM);
        wait(&mut board, message("a", "later", 30));
        write(&mut board, message("a", "now", 10));
        let all = topics(&["a"]);
        assert_eq!(ids(&board.since(&all, &Since::All, false, 20)), ["now"]);
        assert_eq!(
            ids(&board.since(&all, &Since::All, true, 20)),
            ["now", "later"]
        );
        assert_eq!(board.next_due(), Some(30));
        assert_eq!(board.due(29).len(), 0);
        assert_eq!(ids(&board.due(30)), ["later"]);
        due(&mut board, "a", "later");
        assert_eq!(board.next_due(), None);
        let after = board.since(&all, &Since::Id("now".into()), false, 30);
        assert_eq!(ids(&after), ["later"]);
    }

    #[test]
    fn a_topic_has_room_for_so_many_that_wait() {
        let mut board = Board::new(["a", "b"], ROOM);
        wait(&mut board, message("a", "1", 30));
        assert_eq!(board.has_room("a"), Ok(()));
        let mut second = message("a", "2", 30);
        second.sequence_id = Some("s".to_owned());
        wait(&mut board, second);
        assert_eq!(board.has_room("a"), Err(Full));
        assert_eq!(board.has_room("b"), Ok(()));
        assert_eq!(board.waiting("a", "s"), ["2"]);
        assert_eq!(board.waiting("a", "1"), ["1"]);
        board.happen(Record::Cancelled {
            topic: "a".to_owned(),
            id: "2".to_owned(),
        });
        assert_eq!(board.has_room("a"), Ok(()));
        assert_eq!(board.waiting("a", "s").len(), 0);
    }

    #[test]
    fn a_button_says_something_for_as_long_as_its_message_is_there() {
        let mut board = Board::new(["a"], ROOM);
        board.happen(Record::Written {
            message: Arc::new(message("a", "1", 10)),
            answers: vec![Answer {
                secret: "s".to_owned(),
                says: json!({ "action": "YES" }),
                asks: None,
                until: None,
            }],
            waiting: false,
        });
        assert_eq!(
            board.answer("s", 0).map(|answer| answer.says),
            Some(json!({ "action": "YES" }))
        );
        assert_eq!(board.answer("t", 0), None);
        board.expire(110);
        assert_eq!(board.answer("s", 0), None);
    }

    #[test]
    fn the_records_make_the_same_board_again() {
        let mut board = Board::new(["a", "b"], ROOM);
        write(&mut board, message("b", "1", 10));
        wait(&mut board, message("a", "2", 5));
        write(&mut board, message("a", "3", 10));
        due(&mut board, "a", "2");
        wait(&mut board, message("a", "4", 40));
        let mut again = Board::new(["a", "b"], ROOM);
        for record in board.records() {
            // A second time changes nothing.
            again.happen(record.clone());
            again.happen(record);
        }
        let all = topics(&["a", "b"]);
        let read = |board: &Board| board.since(&all, &Since::All, true, 50);
        assert_eq!(ids(&read(&board)), ["1", "3", "2", "4"]);
        assert_eq!(read(&board), read(&again));
        let only_a = Board::new(["a"], ROOM);
        assert_eq!(only_a.last(), 0);
    }

    #[test]
    fn after_a_number_come_those_that_were_delivered_later() {
        let mut board = Board::new(["a", "b"], ROOM);
        write(&mut board, message("a", "1", 10));
        let last = board.last();
        // One that is not kept has a number as well.
        assert_eq!(board.count(), last + 1);
        write(&mut board, message("b", "2", 10));
        write(&mut board, message("a", "3", 10));
        let found = board.after(&topics(&["a"]), last);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, last + 3);
        assert_eq!(found[0].1.id, "3");
    }
}
