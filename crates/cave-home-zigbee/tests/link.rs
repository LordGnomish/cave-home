// SPDX-License-Identifier: Apache-2.0
//! The conversation with a stick, frame by frame and with a clock of its own:
//! "UART-EZSP Gateway Protocol Reference" (UG101), Silicon Labs, version
//! 9.0.0, chapters "CONNECTED State", "FAILED State" and "Configuration
//! Parameters".

use cave_home_zigbee::ezsp::ash::{AshFramer, Frame};
use cave_home_zigbee::ezsp::link::{Down, Link, LinkEvent};
use cave_home_zigbee::ezsp::ncp::{Ncp, NcpError};
use std::time::{Duration, Instant};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A link, the time, and what the link has written.
struct Bench {
    link: Link,
    now: Instant,
}

impl Bench {
    /// A link that has just asked the stick to start afresh.
    fn new() -> Self {
        let now = Instant::now();
        let mut link = Link::new();
        link.start(now);
        Self { link, now }
    }

    /// A link that is up, with nothing on the line.
    fn connected() -> Result<Self, Box<dyn std::error::Error>> {
        let mut bench = Self::new();
        bench.written()?;
        bench.hear(&Frame::ResetAck {
            version: 2,
            code: 0x0b,
        });
        assert_eq!(bench.link.next_event(), Some(LinkEvent::Up { code: 0x0b }));
        Ok(bench)
    }

    fn hear(&mut self, frame: &Frame) {
        self.link.receive(&frame.to_bytes(), self.now);
    }

    fn written(&mut self) -> Result<Vec<Frame>, Box<dyn std::error::Error>> {
        let frames = AshFramer::new().feed(&self.link.take_output())?;
        Ok(frames
            .iter()
            .map(Frame::from_ash)
            .collect::<Result<_, _>>()?)
    }

    fn wait(&mut self, time: Duration) {
        self.now += time;
        self.link.tick(self.now);
    }
}

fn data(number: u8, ack: u8, again: bool, byte: u8) -> Frame {
    Frame::Data {
        number,
        ack,
        again,
        data: vec![byte; 5],
    }
}

const fn ack(ack: u8) -> Frame {
    Frame::Ack { ack, ready: true }
}

const fn nak(ack: u8) -> Frame {
    Frame::Nak { ack, ready: true }
}

#[test]
fn only_an_answer_to_the_reset_brings_the_link_up() -> TestResult {
    let mut bench = Bench::new();
    assert_eq!(bench.written()?, [Frame::Reset]);
    // Left over from before the reset: "The Host must discard all frames".
    bench.hear(&data(3, 1, false, 7));
    bench.link.receive(&[0x12, 0x34, 0x7e], bench.now);
    bench.hear(&Frame::Error {
        version: 2,
        code: 0x51,
    });
    assert_eq!(bench.link.next_event(), None);
    assert_eq!(bench.written()?, []);
    bench.hear(&Frame::ResetAck {
        version: 2,
        code: 0x0b,
    });
    assert_eq!(bench.link.next_event(), Some(LinkEvent::Up { code: 0x0b }));
    Ok(())
}

#[test]
fn a_reset_without_an_answer_is_repeated_five_times() -> TestResult {
    let mut bench = Bench::new();
    let mut resets = bench.written()?.len();
    for _ in 0..1000 {
        bench.wait(Duration::from_millis(100));
        resets += bench.written()?.len();
        if let Some(event) = bench.link.next_event() {
            assert_eq!(event, LinkEvent::Down(Down::Silent));
            assert_eq!(resets, 6);
            assert_eq!(bench.link.deadline(), None);
            return Ok(());
        }
    }
    Err("it never gives up".into())
}

#[test]
fn a_stick_that_speaks_another_ash_is_not_spoken_to() {
    let mut bench = Bench::new();
    bench.hear(&Frame::ResetAck {
        version: 3,
        code: 0x0b,
    });
    assert_eq!(
        bench.link.next_event(),
        Some(LinkEvent::Down(Down::OtherVersion(3)))
    );
}

#[test]
fn what_arrives_in_order_is_acknowledged_at_once() -> TestResult {
    let mut bench = Bench::connected()?;
    for number in 0..10_u8 {
        bench.hear(&data(number % 8, 0, false, number));
        assert_eq!(bench.written()?, [ack((number + 1) % 8)]);
        assert_eq!(
            bench.link.next_event(),
            Some(LinkEvent::Data(vec![number; 5]))
        );
    }
    Ok(())
}

#[test]
fn a_gap_is_told_once_until_it_is_closed() -> TestResult {
    let mut bench = Bench::connected()?;
    bench.hear(&data(0, 0, false, 0));
    bench.written()?;
    bench.hear(&data(2, 0, false, 2));
    assert_eq!(bench.written()?, [nak(1)]);
    bench.hear(&data(3, 0, false, 3));
    assert_eq!(bench.written()?, []);
    for number in 1..4 {
        bench.hear(&data(number, 0, true, number));
        assert_eq!(bench.written()?, [ack(number + 1)]);
    }
    let read: Vec<_> = std::iter::from_fn(|| bench.link.next_event()).collect();
    let expected: Vec<_> = (0..4).map(|byte| LinkEvent::Data(vec![byte; 5])).collect();
    assert_eq!(read, expected);
    // The next gap is told again.
    bench.hear(&data(6, 0, false, 6));
    assert_eq!(bench.written()?, [nak(4)]);
    Ok(())
}

#[test]
fn what_is_sent_again_and_known_is_acknowledged_and_left() -> TestResult {
    let mut bench = Bench::connected()?;
    bench.hear(&data(0, 0, false, 0));
    bench.link.next_event().ok_or("no data")?;
    bench.written()?;
    bench.hear(&data(0, 0, true, 0));
    assert_eq!(bench.written()?, [ack(1)]);
    assert_eq!(bench.link.next_event(), None);
    Ok(())
}

#[test]
fn a_damaged_frame_is_asked_for_again() -> TestResult {
    let mut bench = Bench::connected()?;
    let mut bytes = data(0, 0, false, 9).to_bytes();
    bytes[2] ^= 1;
    bench.link.receive(&bytes, bench.now);
    assert_eq!(bench.written()?, [nak(0)]);
    assert_eq!(bench.link.next_event(), None);
    Ok(())
}

#[test]
fn an_acknowledgement_of_something_never_sent_is_not_believed() -> TestResult {
    let mut bench = Bench::connected()?;
    bench.link.send(vec![1; 5], bench.now);
    bench.written()?;
    bench.hear(&ack(4));
    assert_eq!(bench.written()?, [nak(0)]);
    // The frame is still on its way.
    bench.wait(Duration::from_millis(1700));
    assert_eq!(bench.written()?, [data(0, 0, true, 1)]);
    Ok(())
}

#[test]
fn five_frames_may_be_on_their_way() -> TestResult {
    let mut bench = Bench::connected()?;
    for byte in 0..7 {
        bench.link.send(vec![byte; 5], bench.now);
    }
    let expected: Vec<_> = (0..5).map(|n| data(n, 0, false, n)).collect();
    assert_eq!(bench.written()?, expected);
    bench.hear(&ack(2));
    assert_eq!(
        bench.written()?,
        [data(5, 0, false, 5), data(6, 0, false, 6)]
    );
    Ok(())
}

#[test]
fn a_nak_brings_everything_from_there_on_again() -> TestResult {
    let mut bench = Bench::connected()?;
    for byte in 0..3 {
        bench.link.send(vec![byte; 5], bench.now);
    }
    bench.hear(&data(0, 0, false, 9));
    bench.written()?;
    bench.hear(&nak(1));
    // With the number that is expected now.
    assert_eq!(bench.written()?, [data(1, 1, true, 1), data(2, 1, true, 2)]);
    Ok(())
}

/// `T_RX_ACK_INIT` 1.6 s, doubled after a miss, `T_RX_ACK_MAX` 3.2 s, and
/// `ACK_TIMEOUTS` 4.
#[test]
fn a_frame_without_an_answer_is_repeated_and_given_up() -> TestResult {
    let mut bench = Bench::connected()?;
    bench.link.send(vec![1; 5], bench.now);
    bench.written()?;
    bench.wait(Duration::from_millis(1599));
    assert_eq!(bench.written()?, []);
    bench.wait(Duration::from_millis(1));
    assert_eq!(bench.written()?, [data(0, 0, true, 1)]);
    for _ in 0..3 {
        bench.wait(Duration::from_millis(3199));
        assert_eq!(bench.written()?, []);
        bench.wait(Duration::from_millis(1));
        assert_eq!(bench.written()?, [data(0, 0, true, 1)]);
    }
    assert_eq!(bench.link.next_event(), None);
    bench.wait(Duration::from_millis(3200));
    assert_eq!(
        bench.link.next_event(),
        Some(LinkEvent::Down(Down::NoAnswer))
    );
    Ok(())
}

/// The timeout becomes 7/8 of itself and half of the measured time, but not
/// less than `T_RX_ACK_MIN`, 0.4 s.
#[test]
fn a_quick_line_is_waited_for_less_long() -> TestResult {
    let mut bench = Bench::connected()?;
    for number in 0..40_u8 {
        bench.link.send(vec![1; 5], bench.now);
        bench.wait(Duration::from_millis(10));
        bench.hear(&ack((number + 1) % 8));
    }
    bench.written()?;
    bench.link.send(vec![2; 5], bench.now);
    bench.written()?;
    bench.wait(Duration::from_millis(399));
    assert_eq!(bench.written()?, []);
    bench.wait(Duration::from_millis(1));
    assert_eq!(bench.written()?, [data(0, 0, true, 2)]);
    Ok(())
}

/// Nobody knows to which of the two the acknowledgement belongs, so it does not
/// say how long the line takes.
#[test]
fn a_repeated_frame_does_not_change_the_timeout() -> TestResult {
    let mut bench = Bench::connected()?;
    for number in 0..40_u8 {
        bench.link.send(vec![1; 5], bench.now);
        bench.wait(Duration::from_millis(10));
        bench.hear(&ack((number + 1) % 8));
    }
    // The timeout is 0.4 s by now, and 0.8 s after the miss.
    bench.link.send(vec![1; 5], bench.now);
    bench.wait(Duration::from_millis(400));
    bench.wait(Duration::from_millis(10));
    bench.hear(&ack(1));
    // It would be 0.905 s if the 410 ms counted.
    bench.link.send(vec![2; 5], bench.now);
    bench.written()?;
    bench.wait(Duration::from_millis(799));
    assert_eq!(bench.written()?, []);
    bench.wait(Duration::from_millis(1));
    assert_eq!(bench.written()?, [data(1, 0, true, 2)]);
    Ok(())
}

#[test]
fn a_stick_that_has_started_afresh_or_failed_ends_the_link() -> TestResult {
    let mut bench = Bench::connected()?;
    bench.hear(&Frame::ResetAck {
        version: 2,
        code: 3,
    });
    assert_eq!(
        bench.link.next_event(),
        Some(LinkEvent::Down(Down::Restarted(3)))
    );
    let mut bench = Bench::connected()?;
    bench.hear(&Frame::Error {
        version: 2,
        code: 0x51,
    });
    assert_eq!(
        bench.link.next_event(),
        Some(LinkEvent::Down(Down::Failed(0x51)))
    );
    Ok(())
}

/// "DATA Frame Flow Control": the stick may go on after `T_REMOTE_NOTRDY`,
/// 1 s, so it has to be told again before.
#[test]
fn a_host_that_is_busy_says_so_until_it_is_not() -> TestResult {
    let mut bench = Bench::connected()?;
    let busy = Frame::Ack {
        ack: 0,
        ready: false,
    };
    bench.link.set_ready(false, bench.now);
    assert_eq!(bench.written()?, std::slice::from_ref(&busy));
    bench.link.set_ready(false, bench.now);
    assert_eq!(bench.written()?, []);
    let mut told = 0;
    for _ in 0..30 {
        bench.wait(Duration::from_millis(100));
        for frame in bench.written()? {
            assert_eq!(frame, busy);
            told += 1;
        }
    }
    assert!(told >= 3, "told {told} times in three seconds");
    bench.link.set_ready(true, bench.now);
    assert_eq!(bench.written()?, [ack(0)]);
    bench.wait(Duration::from_secs(3));
    assert_eq!(bench.written()?, []);
    Ok(())
}

/// A stick that takes every frame and answers none of the commands in them. The
/// clock of this test jumps to whatever is due next.
#[tokio::test(start_paused = true)]
async fn a_stick_that_answers_no_command_is_given_up() -> TestResult {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let (hub, mut stick) = tokio::io::duplex(1024);
    let taking = tokio::spawn(async move {
        let mut framer = AshFramer::new();
        let mut buffer = [0; 256];
        while let Ok(count @ 1..) = stick.read(&mut buffer).await {
            framer.push(&buffer[..count]);
            while let Some(Ok(frame)) = framer.next_frame() {
                let answer = match Frame::from_ash(&frame) {
                    Ok(Frame::Reset) => Frame::ResetAck {
                        version: 2,
                        code: 0x0b,
                    },
                    Ok(Frame::Data { number, .. }) => ack((number + 1) & 7),
                    _ => continue,
                };
                if stick.write_all(&answer.to_bytes()).await.is_err() {
                    return;
                }
            }
        }
    });
    let start = tokio::time::Instant::now();
    let refused = Ncp::connect(Box::new(hub)).await;
    assert!(matches!(refused, Err(NcpError::Gone(_))));
    let waited = start.elapsed();
    assert!((9..=12).contains(&waited.as_secs()), "{waited:?}");
    // The line is closed with it.
    taking.await?;
    Ok(())
}
