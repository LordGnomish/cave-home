// SPDX-License-Identifier: Apache-2.0
//! The stick's side of the frames: "Serial API Host Application Programming
//! Guide" of Silicon Labs, version 8.1.0, "Frame Layout".

pub const ACK: u8 = 0x06;
pub const NAK: u8 = 0x15;
pub const CAN: u8 = 0x18;

/// A data frame: what it is (0 a request, 1 an answer), the function, the rest.
pub fn data(kind: u8, function: u8, payload: &[u8]) -> Vec<u8> {
    let mut frame = vec![0x01, 0, kind, function];
    frame.extend_from_slice(payload);
    frame[1] = u8::try_from(frame.len() - 1).unwrap_or(u8::MAX);
    let mut check = 0xFF;
    for octet in &frame[1..] {
        check ^= octet;
    }
    frame.push(check);
    frame
}

/// What the home sends.
#[derive(Debug, Eq, PartialEq)]
pub enum FromHome {
    Ack,
    Nak,
    Order { function: u8, payload: Vec<u8> },
    Damaged,
}

/// Take the first frame off `line`, if it is there as a whole.
pub fn take(line: &mut Vec<u8>) -> Option<FromHome> {
    while let Some(first) = line.first().copied() {
        match first {
            ACK | NAK | CAN => {
                line.remove(0);
                return Some(if first == ACK {
                    FromHome::Ack
                } else {
                    FromHome::Nak
                });
            }
            0x01 => {
                let whole = usize::from(*line.get(1)?) + 2;
                if line.len() < whole {
                    return None;
                }
                let frame: Vec<u8> = line.drain(..whole).collect();
                let right = frame.len() >= 5
                    && frame[2] == 0
                    && data(0, frame[3], &frame[4..whole - 1]) == frame;
                return Some(if right {
                    FromHome::Order {
                        function: frame[3],
                        payload: frame[4..whole - 1].to_vec(),
                    }
                } else {
                    FromHome::Damaged
                });
            }
            _ => {
                line.remove(0);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_read_as_it_is_written() {
        let mut line = vec![ACK, 0x99];
        line.extend(data(0, 0x13, &[5, 1, 0x20]));
        line.extend([0x01, 0x03, 0x00, 0x15, 0x00, 0x01, 0x03]);
        assert_eq!(take(&mut line), Some(FromHome::Ack));
        let order = FromHome::Order {
            function: 0x13,
            payload: vec![5, 1, 0x20],
        };
        assert_eq!(take(&mut line), Some(order));
        assert_eq!(take(&mut line), Some(FromHome::Damaged));
        assert_eq!(take(&mut line), None);
        assert_eq!(line, [0x01, 0x03]);
    }

    /// As the guide writes it: FF, and every octet but the first.
    #[test]
    fn the_check_value_is_right() {
        assert_eq!(data(0, 0x15, &[]), [0x01, 0x03, 0x00, 0x15, 0xE9]);
    }
}
