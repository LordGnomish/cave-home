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
        assert!(since(Since::Nothing).is_empty());
        assert!(since(Since::Time(11)).is_empty());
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
        long.message = Some("x".repeat(999));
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
        assert!(board.due(29).is_empty());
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
        assert!(board.waiting("a", "s").is_empty());
    }

    #[test]
    fn a_button_says_something_for_as_long_as_its_message_is_there() {
        let mut board = Board::new(["a"], ROOM);
        board.happen(Record::Written {
            message: Arc::new(message("a", "1", 10)),
            answers: vec![Answer {
                secret: "s".to_owned(),
                says: json!({ "action": "YES" }),
            }],
            waiting: false,
        });
        assert_eq!(board.answer("s"), Some(json!({ "action": "YES" })));
        assert_eq!(board.answer("t"), None);
        board.expire(110);
        assert_eq!(board.answer("s"), None);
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
