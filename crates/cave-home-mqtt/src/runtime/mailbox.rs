// SPDX-License-Identifier: Apache-2.0
//! What waits for a client inside the process.

#[cfg(test)]
mod tests {
    //! What a mailbox keeps, what it drops when it is full, and how it ends.

    use super::{Mailbox, Message, PLACE, Slot, mailbox, memory_of};
    use crate::packet::QoS;
    use crate::v5::packet::PublishV5;
    use bytes::Bytes;
    use futures_util::FutureExt;
    use std::collections::HashMap;
    use std::time::Duration;
    use tokio::time::timeout;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Upper bound for a step that waits for another task.
    const WAIT: Duration = Duration::from_secs(30);

    /// A message as the broker addresses it to a client in the process.
    fn publish(topic: &str, payload: &str) -> PublishV5 {
        PublishV5 {
            topic: topic.to_owned(),
            qos: QoS::AtMostOnce,
            retain: false,
            dup: false,
            packet_id: None,
            properties: vec![],
            payload: Bytes::copy_from_slice(payload.as_bytes()),
        }
    }

    /// The same message as the client receives it, `missed` messages after
    /// the one before.
    fn message(topic: &str, payload: &str, missed: u64) -> Message {
        Message {
            topic: topic.to_owned(),
            payload: Bytes::copy_from_slice(payload.as_bytes()),
            qos: QoS::AtMostOnce,
            retained: false,
            missed,
        }
    }

    /// Post messages, each a topic and a payload.
    fn post(slot: &Slot, messages: &[(&str, &str)]) {
        for (topic, payload) in messages {
            slot.post(publish(topic, payload));
        }
    }

    /// Everything the client can take without waiting, in order.
    fn taken(mailbox: &mut Mailbox) -> Vec<Message> {
        let mut taken = Vec::new();
        while let Some(Some(message)) = mailbox.next().now_or_never() {
            taken.push(message);
        }
        taken
    }

    /// What a message with a topic and a payload of one byte each counts as.
    fn one() -> usize {
        memory_of(&message("a", "1", 0))
    }

    #[test]
    fn a_message_counts_its_place_its_topic_twice_and_its_payload() {
        // 32 bytes on top for each allocation, as for a packet that waits
        // for a connection: the topic is there twice, the payload has a
        // buffer and a reference count.
        assert_eq!(memory_of(&message("", "", 0)), PLACE);
        assert_eq!(memory_of(&message("state/lamp", "", 0)), PLACE + 2 * 42);
        assert_eq!(memory_of(&message("", "21.5", 0)), PLACE + 4 + 64);
        // The number the documentation gives.
        if cfg!(target_pointer_width = "64") {
            assert_eq!(PLACE, 384);
        }
    }

    #[test]
    fn messages_are_handed_out_whole_and_in_order() {
        let (slot, mut mailbox) = mailbox(usize::MAX);
        slot.post(PublishV5 {
            qos: QoS::AtLeastOnce,
            retain: true,
            ..publish("tele/lamp/LWT", "Online")
        });
        slot.post(PublishV5 {
            qos: QoS::ExactlyOnce,
            payload: Bytes::from_static(&[0x00, 0xff, 0x80]),
            ..publish("raw", "")
        });
        post(&slot, &[("tele/lamp/LWT", ""), ("tele/lamp/LWT", "Online")]);
        assert_eq!(
            taken(&mut mailbox),
            [
                Message {
                    qos: QoS::AtLeastOnce,
                    retained: true,
                    ..message("tele/lamp/LWT", "Online", 0)
                },
                Message {
                    qos: QoS::ExactlyOnce,
                    payload: Bytes::from_static(&[0x00, 0xff, 0x80]),
                    ..message("raw", "", 0)
                },
                message("tele/lamp/LWT", "", 0),
                message("tele/lamp/LWT", "Online", 0),
            ]
        );
        assert_eq!(taken(&mut mailbox), []);
    }

    #[test]
    fn as_many_messages_wait_as_the_limit_allows() {
        let posted = [("a", "1"), ("b", "1"), ("c", "1")];
        // Room for three messages exactly: nothing is missing.
        let (slot, mut waiting) = mailbox(3 * one());
        post(&slot, &posted);
        assert_eq!(
            taken(&mut waiting),
            [
                message("a", "1", 0),
                message("b", "1", 0),
                message("c", "1", 0)
            ]
        );
        // A message that has been taken does not count any more.
        post(&slot, &posted);
        assert_eq!(taken(&mut waiting).len(), 3);

        // One byte less: the oldest is dropped, and the next one says so.
        let (slot, mut waiting) = mailbox(3 * one() - 1);
        post(&slot, &posted);
        assert_eq!(
            taken(&mut waiting),
            [message("b", "1", 1), message("c", "1", 0)]
        );
    }

    #[test]
    fn a_message_that_a_newer_one_replaces_is_dropped_first() {
        // The door has said once that it is open; the meter does not stop
        // talking. What the door said stays.
        let (slot, mut mailbox) = mailbox(4 * one());
        post(
            &slot,
            &[
                ("d", "1"),
                ("m", "1"),
                ("m", "2"),
                ("m", "3"),
                ("m", "4"),
                ("m", "5"),
            ],
        );
        assert_eq!(
            taken(&mut mailbox),
            [
                message("d", "1", 0),
                message("m", "3", 2),
                message("m", "4", 0),
                message("m", "5", 0),
            ]
        );
    }

    #[test]
    fn the_newest_message_of_a_topic_is_dropped_only_when_no_other_is_left() {
        let (slot, mut mailbox) = mailbox(3 * one());
        post(&slot, &[("a", "1"), ("b", "1"), ("a", "2")]);
        // The first one on "a" makes room.
        post(&slot, &[("c", "1")]);
        // Now every message is the newest of its topic: the oldest goes.
        post(&slot, &[("d", "1")]);
        // And again. That there was something on "b" is forgotten: the new
        // message on it replaces nothing.
        post(&slot, &[("b", "2")]);
        assert_eq!(
            taken(&mut mailbox),
            [
                message("c", "1", 3),
                message("d", "1", 0),
                message("b", "2", 0)
            ]
        );
        // A message that was taken is not replaced either.
        post(&slot, &[("c", "2"), ("c", "3")]);
        assert_eq!(
            taken(&mut mailbox),
            [message("c", "2", 0), message("c", "3", 0)]
        );
    }

    #[test]
    fn the_count_of_missing_messages_stands_where_they_are_missing() {
        let (slot, mut mailbox) = mailbox(4 * one());
        post(&slot, &[("a", "1"), ("b", "1"), ("a", "2"), ("c", "1")]);
        // Drops the first on "a", which is in front of "b".
        post(&slot, &[("c", "2")]);
        // Drops the first on "c", which is in front of the second on "c".
        post(&slot, &[("d", "1")]);
        assert_eq!(
            taken(&mut mailbox),
            [
                message("b", "1", 1),
                message("a", "2", 0),
                message("c", "2", 1),
                message("d", "1", 0),
            ]
        );
    }

    #[test]
    fn a_large_message_makes_room_for_itself_and_is_kept_whatever_its_size() {
        let large = "x".repeat(10 * one());
        let (slot, mut mailbox) = mailbox(3 * one());
        post(&slot, &[("a", "1"), ("b", "1"), ("c", "1"), ("l", &large)]);
        assert_eq!(taken(&mut mailbox), [message("l", &large, 3)]);
        // It is the one that waits; the next one does not fit next to it.
        post(&slot, &[("l", &large), ("a", "2")]);
        assert_eq!(taken(&mut mailbox), [message("a", "2", 1)]);

        // Under the smallest limit the newest message is always there.
        let (slot, mut mailbox) = super::mailbox(1);
        post(&slot, &[("a", "1"), ("a", "2"), ("b", "1")]);
        assert_eq!(taken(&mut mailbox), [message("b", "1", 2)]);
    }

    /// A client that takes a message now and then, and more than it can
    /// take: 20 000 steps in an order that is mixed up and always the same.
    #[test]
    fn every_message_is_handed_out_or_counted_and_the_newest_of_a_topic_always_arrives()
    -> TestResult {
        const TOPICS: u64 = 8;
        let (slot, mut mailbox) = mailbox(16 * memory_of(&message("t0", "00000", 0)));
        let mut state: u64 = 2026;
        let mut posted: u64 = 0;
        let mut newest = HashMap::new();
        let mut received = Vec::new();
        for _ in 0..20_000 {
            // Knuth's MMIX generator; the high bits are the good ones.
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            if (state >> 40) % 4 == 0 {
                received.extend(mailbox.next().now_or_never().flatten());
            } else {
                posted += 1;
                let topic = format!("t{}", (state >> 50) % TOPICS);
                let payload = format!("{posted:05}");
                slot.post(publish(&topic, &payload));
                newest.insert(topic, payload);
            }
        }
        received.extend(taken(&mut mailbox));

        // Nothing is missing without having been counted, and something is.
        let missed: u64 = received.iter().map(|message| message.missed).sum();
        assert_eq!(u64::try_from(received.len())? + missed, posted);
        assert!(missed > 0);
        // In the order they were posted, of which the payload is the number.
        assert!(received.is_sorted_by(|a, b| a.payload < b.payload));
        // The last word of every topic: eight of them always fit.
        let mut last = HashMap::new();
        for message in &received {
            last.insert(message.topic.clone(), message.payload.clone());
        }
        assert_eq!(last.len(), newest.len());
        for (topic, payload) in newest {
            assert_eq!(
                last.get(&topic).map(|last| &last[..]),
                Some(payload.as_bytes())
            );
        }
        // Nothing is left of the count: sixteen fit again, and not one more.
        for (posted, fit) in [(16, 16), (17, 16)] {
            for _ in 0..posted {
                slot.post(publish("t0", "00000"));
            }
            assert_eq!(taken(&mut mailbox).len(), fit);
        }
        Ok(())
    }

    #[test]
    fn when_the_slot_is_gone_what_waits_is_handed_out_and_then_comes_the_end() {
        let (slot, mut mailbox) = mailbox(usize::MAX);
        post(&slot, &[("a", "1"), ("b", "1")]);
        drop(slot);
        assert_eq!(
            mailbox.next().now_or_never(),
            Some(Some(message("a", "1", 0)))
        );
        assert_eq!(
            mailbox.next().now_or_never(),
            Some(Some(message("b", "1", 0)))
        );
        // The end, however often one asks.
        assert_eq!(mailbox.next().now_or_never(), Some(None));
        assert_eq!(mailbox.next().now_or_never(), Some(None));
    }

    #[test]
    fn when_the_mailbox_is_gone_nothing_is_kept() {
        let payload = Bytes::from(vec![0x5a; 1000]);
        let with_payload = |topic| PublishV5 {
            payload: payload.clone(),
            ..publish(topic, "")
        };
        let (slot, mailbox) = mailbox(usize::MAX);
        slot.post(with_payload("a"));
        assert!(!payload.is_unique());
        drop(mailbox);
        assert!(payload.is_unique());
        // Nor is anything that comes now.
        slot.post(with_payload("b"));
        assert!(payload.is_unique());
    }

    #[tokio::test]
    async fn a_client_that_waits_is_woken_by_a_message_and_by_the_end() -> TestResult {
        let (slot, mut mailbox) = mailbox(usize::MAX);
        let client = tokio::spawn(async move {
            let mut received = Vec::new();
            while let Some(message) = mailbox.next().await {
                received.push(message);
            }
            received
        });
        for number in ["1", "2", "3"] {
            // The client has taken what was there and waits again.
            tokio::task::yield_now().await;
            slot.post(publish("a", number));
        }
        tokio::task::yield_now().await;
        drop(slot);
        let received = timeout(WAIT, client).await??;
        assert_eq!(
            received,
            [
                message("a", "1", 0),
                message("a", "2", 0),
                message("a", "3", 0)
            ]
        );
        Ok(())
    }

    /// `next` is one branch of a `select!`: it is begun and given up again
    /// and again.
    #[tokio::test]
    async fn a_wait_that_is_given_up_loses_nothing() -> TestResult {
        let (slot, mut mailbox) = mailbox(usize::MAX);
        // Given up before there was a message.
        assert_eq!(mailbox.next().now_or_never(), None);
        slot.post(publish("a", "1"));
        assert_eq!(
            timeout(WAIT, mailbox.next()).await?,
            Some(message("a", "1", 0))
        );
        // Given up after it was woken and before it looked.
        let mut waiting = Box::pin(mailbox.next());
        assert_eq!(waiting.as_mut().now_or_never(), None);
        slot.post(publish("a", "2"));
        drop(waiting);
        assert_eq!(
            timeout(WAIT, mailbox.next()).await?,
            Some(message("a", "2", 0))
        );
        Ok(())
    }

    /// The hub has few threads. A client that works through a full mailbox
    /// gives the other tasks their turn in between.
    #[tokio::test]
    async fn a_client_that_always_finds_a_message_lets_other_tasks_run() -> TestResult {
        let (slot, mut mailbox) = mailbox(usize::MAX);
        for _ in 0..10_000 {
            slot.post(publish("a", "1"));
        }
        drop(slot);
        // On the one thread of this test it runs when the client lets it.
        let other = tokio::spawn(async {});
        while !other.is_finished() {
            mailbox
                .next()
                .await
                .ok_or("the client took 10 000 messages before another task ran")?;
        }
        Ok(())
    }
}
