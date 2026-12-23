// SPDX-License-Identifier: Apache-2.0
//! The stick's end of the serial link, from "UART-EZSP Gateway Protocol
//! Reference" (UG101), Silicon Labs, version 9.0.0. It shares no code with the
//! crate, so that a mistake there is not made here as well.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// The stick waits less long than a real one, so that a bad line does not make
/// the tests slow.
const PATIENCE: Duration = Duration::from_millis(400);

pub enum Heard {
    /// The host has asked for a fresh start.
    Reset,
    Data(Vec<u8>),
}

#[derive(Default)]
pub struct Ash {
    partial: Vec<u8>,
    connected: bool,
    next: u8,
    expected: u8,
    rejecting: bool,
    unacknowledged: VecDeque<(u8, Vec<u8>)>,
    waiting: VecDeque<Vec<u8>>,
    since: Option<Instant>,
    /// Frames for the line, each by itself, so that the line can lose one.
    pub output: Vec<Vec<u8>>,
    /// Until when the host does not want to be told anything new.
    pub held_until: Option<Instant>,
}

fn crc(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0xffff, |crc, byte| {
        (0..8).fold(crc ^ (u16::from(*byte) << 8), |crc, _| {
            if crc & 0x8000 == 0 {
                crc << 1
            } else {
                (crc << 1) ^ 0x1021
            }
        })
    })
}

fn mask(data: &[u8]) -> Vec<u8> {
    let mut register = 0x42_u8;
    data.iter()
        .map(|byte| {
            let masked = byte ^ register;
            register = (register >> 1) ^ (if register & 1 == 1 { 0xb8 } else { 0 });
            masked
        })
        .collect()
}

fn frame(control: u8, payload: &[u8]) -> Vec<u8> {
    let mut plain = vec![control];
    plain.extend_from_slice(payload);
    let check = crc(&plain);
    plain.extend_from_slice(&check.to_be_bytes());
    let mut line = Vec::new();
    for byte in plain {
        if [0x7e, 0x7d, 0x11, 0x13, 0x18, 0x1a].contains(&byte) {
            line.extend_from_slice(&[0x7d, byte ^ 0x20]);
        } else {
            line.push(byte);
        }
    }
    line.push(0x7e);
    line
}

impl Ash {
    pub fn hear(&mut self, bytes: &[u8]) -> Vec<Heard> {
        let mut heard = Vec::new();
        for byte in bytes {
            match byte {
                0x1a => self.partial.clear(),
                0x7e => {
                    let line = std::mem::take(&mut self.partial);
                    if !line.is_empty() {
                        self.frame(&line, &mut heard);
                    }
                }
                byte => self.partial.push(*byte),
            }
        }
        heard
    }

    fn frame(&mut self, line: &[u8], heard: &mut Vec<Heard>) {
        let mut plain = Vec::new();
        let mut escaped = false;
        for byte in line {
            if *byte == 0x7d {
                escaped = true;
            } else {
                plain.push(if std::mem::take(&mut escaped) {
                    byte ^ 0x20
                } else {
                    *byte
                });
            }
        }
        let Some((body, check)) = plain.split_last_chunk::<2>() else {
            return self.reject();
        };
        if body.is_empty() || crc(body) != u16::from_be_bytes(*check) {
            return self.reject();
        }
        let (control, payload) = (body[0], &body[1..]);
        if control == 0xc0 {
            *self = Self {
                connected: true,
                ..Self::default()
            };
            // Version 2, "Reset: Software".
            let mut answer = vec![0x1a];
            answer.extend(frame(0xc1, &[2, 0x0b]));
            self.output.push(answer);
            heard.push(Heard::Reset);
            return;
        }
        if !self.connected || control > 0xbf {
            return;
        }
        let acknowledged = control & 7;
        while self
            .unacknowledged
            .front()
            .is_some_and(|(number, _)| *number != acknowledged)
        {
            self.unacknowledged.pop_front();
            self.since = Some(Instant::now());
        }
        if control & 0x80 == 0 {
            let number = (control >> 4) & 7;
            if number == self.expected {
                self.expected = (number + 1) & 7;
                self.rejecting = false;
                self.output.push(frame(0x80 | self.expected, &[]));
                heard.push(Heard::Data(mask(payload)));
            } else if control & 8 != 0 {
                self.output.push(frame(0x80 | self.expected, &[]));
            } else {
                self.reject();
            }
        } else {
            if control & 8 != 0 {
                self.held_until = Some(Instant::now() + Duration::from_secs(1));
            } else {
                self.held_until = None;
            }
            if control & 0x20 != 0 {
                self.repeat();
            }
        }
        self.fill();
    }

    fn reject(&mut self) {
        if self.connected && !std::mem::replace(&mut self.rejecting, true) {
            self.output.push(frame(0xa0 | self.expected, &[]));
        }
    }

    fn repeat(&mut self) {
        self.since = Some(Instant::now());
        for (number, data) in &self.unacknowledged {
            let control = (number << 4) | 8 | self.expected;
            self.output.push(frame(control, &mask(data)));
        }
    }

    pub fn send(&mut self, data: Vec<u8>) {
        self.waiting.push_back(data);
        self.fill();
    }

    fn fill(&mut self) {
        while self.connected && self.unacknowledged.len() < 5 {
            let Some(data) = self.waiting.pop_front() else {
                return;
            };
            if self.unacknowledged.is_empty() {
                self.since = Some(Instant::now());
            }
            let control = (self.next << 4) | self.expected;
            self.output.push(frame(control, &mask(&data)));
            self.unacknowledged.push_back((self.next, data));
            self.next = (self.next + 1) & 7;
        }
    }

    /// Whether another frame could go out at once.
    pub fn has_room(&self) -> bool {
        self.waiting.is_empty() && self.unacknowledged.len() < 5
    }

    pub fn tick(&mut self) {
        let late = self.since.is_some_and(|since| since.elapsed() > PATIENCE);
        if late && !self.unacknowledged.is_empty() {
            self.repeat();
        }
    }
}
