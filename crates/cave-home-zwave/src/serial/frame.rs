// SPDX-License-Identifier: Apache-2.0
//! The frames between the home and a stick.
//!
//! From the "Serial API Host Application Programming Guide" of Silicon Labs,
//! version 8.1.0, chapter "Frame Layout".

/// "Start of Frame".
const START: u8 = 0x01;
const ACK: u8 = 0x06;
const NAK: u8 = 0x15;
const CAN: u8 = 0x18;

/// Which way a message goes in a conversation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    /// Something new: an order, or news.
    Request,
    /// The answer to the last order.
    Response,
}

/// What a data frame carries.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Message {
    /// Something new, or an answer.
    pub kind: Kind,
    /// What it is about, the "Serial API Command ID".
    pub function: u8,
    /// Everything else, 252 octets at most.
    pub payload: Vec<u8>,
}

impl Message {
    /// How much fits into a frame whose length is one octet.
    pub const MOST: usize = 0xFF - 3;

    /// An order for the stick.
    #[must_use]
    pub const fn order(function: u8, payload: Vec<u8>) -> Self {
        Self {
            kind: Kind::Request,
            function,
            payload,
        }
    }

    /// The frame, if the message fits into one.
    #[must_use]
    pub fn frame(&self) -> Option<Vec<u8>> {
        if self.payload.len() > Self::MOST {
            return None;
        }
        // Kind, function and check value belong to the length.
        let length = u8::try_from(self.payload.len() + 3).ok()?;
        let mut frame = vec![START, length, self.kind as u8, self.function];
        frame.extend(&self.payload);
        frame.push(check(&frame[1..]));
        Some(frame)
    }
}

/// "Checksum": everything but the start and the check value itself.
fn check(octets: &[u8]) -> u8 {
    octets.iter().fold(0xFF, |check, octet| check ^ octet)
}

/// What arrives from the stick.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Frame {
    /// It has the last frame.
    Ack,
    /// It has the last frame, but damaged.
    Nak,
    /// It has thrown the last frame away, because it was about to send one
    /// itself.
    Can,
    /// It says something.
    Message(Message),
    /// It has said something that was damaged on its way.
    Damaged,
}

/// Makes frames of the octets of a line.
#[derive(Debug, Default)]
pub struct Reader {
    octets: Vec<u8>,
}

impl Reader {
    /// More octets have arrived.
    pub fn add(&mut self, octets: &[u8]) {
        self.octets.extend(octets);
    }

    /// Whether a frame has begun and is not complete.
    #[must_use]
    pub fn is_waiting(&self) -> bool {
        !self.octets.is_empty()
    }

    /// Throw away the frame that is not complete.
    pub fn give_up(&mut self) {
        self.octets.clear();
    }

    /// The next frame, if there is a whole one.
    pub fn next_frame(&mut self) -> Option<Frame> {
        // "A host waiting for new traffic MUST ignore all other byte values."
        let begin = self
            .octets
            .iter()
            .position(|octet| matches!(*octet, START | ACK | NAK | CAN))
            .unwrap_or(self.octets.len());
        self.octets.drain(..begin);
        let frame = match *self.octets.first()? {
            ACK => Frame::Ack,
            NAK => Frame::Nak,
            CAN => Frame::Can,
            _ => {
                let length = usize::from(*self.octets.get(1)?);
                let frame = self.octets.get(1..length + 2)?;
                let read = message(frame);
                self.octets.drain(..length + 2);
                return Some(read);
            }
        };
        self.octets.remove(0);
        Some(frame)
    }
}

/// A data frame without its start.
fn message(frame: &[u8]) -> Frame {
    let [body @ .., found] = frame else {
        return Frame::Damaged;
    };
    match body {
        [_, kind @ (0 | 1), function, payload @ ..] if check(body) == *found => {
            Frame::Message(Message {
                kind: if *kind == 0 {
                    Kind::Request
                } else {
                    Kind::Response
                },
                function: *function,
                payload: payload.to_vec(),
            })
        }
        _ => Frame::Damaged,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(octets: &[u8]) -> Vec<Frame> {
        let mut reader = Reader::default();
        reader.add(octets);
        std::iter::from_fn(|| reader.next_frame()).collect()
    }

    fn news(function: u8, payload: &[u8]) -> Frame {
        Frame::Message(Message::order(function, payload.to_vec()))
    }

    #[test]
    fn a_message_has_its_length_and_a_check_value() {
        let version = Message::order(0x15, Vec::new());
        assert_eq!(version.frame(), Some(vec![0x01, 0x03, 0x00, 0x15, 0xE9]));
        let answer = Message {
            kind: Kind::Response,
            function: 0x13,
            payload: vec![0x01],
        };
        let frame = vec![0x01, 0x04, 0x01, 0x13, 0x01, 0xE8];
        assert_eq!(answer.frame(), Some(frame.clone()));
        assert_eq!(read(&frame), [Frame::Message(answer)]);
    }

    #[test]
    fn what_does_not_fit_is_not_sent() {
        let long = Message::order(0x13, vec![0; Message::MOST]);
        let frame = long.frame().unwrap_or_default();
        assert_eq!((frame.len(), frame[1]), (257, 0xFF));
        assert_eq!(read(&frame), [Frame::Message(long)]);
        assert_eq!(Message::order(0x13, vec![0; 253]).frame(), None);
    }

    #[test]
    fn frames_come_in_any_pieces() {
        let line = [0x06, 0x01, 0x03, 0x00, 0x15, 0xE9, 0x18, 0x15];
        let whole = [Frame::Ack, news(0x15, &[]), Frame::Can, Frame::Nak];
        for cut in 0..line.len() {
            let mut reader = Reader::default();
            let mut frames = Vec::new();
            for piece in [&line[..cut], &line[cut..]] {
                reader.add(piece);
                frames.extend(std::iter::from_fn(|| reader.next_frame()));
            }
            assert_eq!(frames, whole, "cut at {cut}");
            assert!(!reader.is_waiting());
        }
    }

    #[test]
    fn what_is_no_frame_is_left_out() {
        let line = [0x00, 0xFF, 0x47, 0x06, 0x99, 0x01, 0x03, 0x00, 0x15, 0xE9];
        assert_eq!(read(&line), [Frame::Ack, news(0x15, &[])]);
    }

    #[test]
    fn a_damaged_message_is_told_and_the_next_one_is_read() {
        for damaged in [
            // Another check value, no room for a function, another kind, no
            // room for a check value.
            &[0x01, 0x03, 0x00, 0x15, 0xE8][..],
            &[0x01, 0x02, 0x00, 0xFD],
            &[0x01, 0x03, 0x02, 0x15, 0xEB],
            &[0x01, 0x00],
        ] {
            let line = [damaged, &[0x01, 0x03, 0x00, 0x15, 0xE9]].concat();
            assert_eq!(read(&line), [Frame::Damaged, news(0x15, &[])]);
        }
    }

    #[test]
    fn half_a_frame_can_be_given_up() {
        let mut reader = Reader::default();
        reader.add(&[0x01, 0x09, 0x00]);
        assert_eq!(reader.next_frame(), None);
        assert!(reader.is_waiting());
        reader.give_up();
        reader.add(&[0x06]);
        assert_eq!(reader.next_frame(), Some(Frame::Ack));
    }
}
