// SPDX-License-Identifier: Apache-2.0
//! One tunnel from its first frame to its last (KNX specification 3/8/2 and
//! 3/8/4).

use super::{TestResult, ms, telegram};
use crate::cemi::{Cemi, Message};
use crate::knxip::{Endpoint, Frame, Status, Transport};
use crate::line::tunnel::{News, Tunnel};
use crate::line::{NotSent, Times, Trouble};
use crate::{GroupService, GroupTelegram, IndividualAddress, Payload};
use std::net::{Ipv4Addr, SocketAddrV4};
use tokio::time::Instant;

const HUB: Endpoint = Endpoint::udp(Ipv4Addr::LOCALHOST, 50_000);
const INTERFACE: Endpoint = Endpoint::udp(Ipv4Addr::LOCALHOST, 3671);
const CHANNEL: u8 = 9;

/// A tunnel and the time it is.
struct Talk {
    tunnel: Tunnel,
    now: Instant,
}

impl Talk {
    /// The hub has asked for a tunnel.
    fn begin(own: Endpoint) -> Self {
        let now = Instant::now();
        Self {
            tunnel: Tunnel::new(own, Times::default(), now),
            now,
        }
    }

    /// A tunnel that is open, with nothing left to say.
    fn open(own: Endpoint) -> Result<Self, Box<dyn std::error::Error>> {
        let mut talk = Self::begin(own);
        talk.said();
        let address = IndividualAddress::parse("1.1.250")?;
        talk.hears(Frame::ConnectResponse {
            channel: CHANNEL,
            status: Status::Fine,
            data: Some((INTERFACE, address)),
        });
        assert_eq!(talk.news(), [News::Open(address)]);
        assert_eq!(talk.said(), []);
        Ok(talk)
    }

    fn hears(&mut self, frame: Frame) {
        self.tunnel.hear(frame, self.now);
    }

    /// So much time goes by, in the steps in which the tunnel wants it.
    fn waits(&mut self, milliseconds: u64) {
        let end = self.now + ms(milliseconds);
        while let Some(next) = self.tunnel.next_at().filter(|next| *next <= end) {
            self.now = self.now.max(next);
            self.tunnel.due(self.now);
        }
        self.now = end;
        self.tunnel.due(end);
    }

    fn wants(&mut self, ticket: u64, telegram: GroupTelegram) {
        self.tunnel.send(ticket, telegram, self.now);
    }

    /// What the hub has said since the last time.
    fn said(&mut self) -> Vec<Frame> {
        let said = std::iter::from_fn(|| self.tunnel.out.pop_front());
        said.map(|out| out.frame).collect()
    }

    fn news(&mut self) -> Vec<News> {
        self.tunnel.news.drain(..).collect()
    }

    /// The interface has the frame `sequence`.
    fn acks(&mut self, sequence: u8) {
        self.hears(ack(sequence, Status::Fine));
    }

    /// `telegram` has been on the bus, or not.
    fn confirms(&mut self, telegram: GroupTelegram, sequence: u8, failed: bool) -> TestResult {
        let mut cemi = Cemi::new(Message::Confirmation, telegram);
        cemi.failed = failed;
        self.hears(request(sequence, cemi.encode()?));
        Ok(())
    }
}

const fn ack(sequence: u8, status: Status) -> Frame {
    Frame::TunnellingAck {
        channel: CHANNEL,
        sequence,
        status,
    }
}

const fn request(sequence: u8, cemi: Vec<u8>) -> Frame {
    Frame::TunnellingRequest {
        channel: CHANNEL,
        sequence,
        cemi,
    }
}

/// How the hub sends `telegram`.
fn sent(sequence: u8, telegram: GroupTelegram) -> Result<Frame, crate::KnxError> {
    Ok(request(
        sequence,
        Cemi::new(Message::Request, telegram).encode()?,
    ))
}

const fn goodbye(own: Endpoint) -> Frame {
    Frame::DisconnectRequest {
        channel: CHANNEL,
        control: own,
    }
}

const fn alive(own: Endpoint) -> Frame {
    Frame::ConnectionStateRequest {
        channel: CHANNEL,
        control: own,
    }
}

#[test]
fn the_hub_asks_for_a_tunnel_and_waits_ten_seconds() {
    let mut talk = Talk::begin(HUB);
    let request = Frame::ConnectRequest {
        control: HUB,
        data: HUB,
    };
    assert_eq!(talk.said(), [request]);
    talk.waits(9_999);
    assert_eq!(talk.news(), []);
    talk.waits(1);
    assert_eq!(talk.news(), [News::Closed(Trouble::NoAnswer)]);
    assert_eq!(talk.tunnel.next_at(), None);
}

#[test]
fn an_interface_can_say_no() {
    for (status, trouble) in [
        (Status::NoMoreConnections, Trouble::Full),
        (Status::NoMoreUniqueConnections, Trouble::Full),
        (
            Status::ConnectionType,
            Trouble::Refused(Status::ConnectionType),
        ),
        (Status::Other(0x2e), Trouble::Refused(Status::Other(0x2e))),
    ] {
        let mut talk = Talk::begin(HUB);
        talk.hears(Frame::ConnectResponse {
            channel: 0,
            status,
            data: None,
        });
        assert_eq!(talk.news(), [News::Closed(trouble)]);
    }
}

#[test]
fn an_interface_can_want_a_key() -> TestResult {
    let mut talk = Talk::begin(HUB);
    talk.hears(Frame::Secured);
    assert_eq!(talk.news(), [News::Closed(Trouble::Secured)]);
    // Later on such a frame is none of this tunnel's business.
    let mut talk = Talk::open(HUB)?;
    talk.hears(Frame::Secured);
    assert_eq!(talk.news(), []);
    Ok(())
}

/// Telegrams go to where the interface wants them, everything else to where
/// it was asked for the tunnel.
#[test]
fn telegrams_go_to_the_data_endpoint() -> TestResult {
    let elsewhere = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 4000);
    for (data, to) in [
        (Endpoint::udp(*elsewhere.ip(), 4000), Some(elsewhere)),
        (Endpoint::ROUTE_BACK, None),
    ] {
        let mut talk = Talk::begin(HUB);
        talk.said();
        talk.hears(Frame::ConnectResponse {
            channel: CHANNEL,
            status: Status::Fine,
            data: Some((data, IndividualAddress::from_raw(1))),
        });
        talk.wants(1, telegram(1)?);
        talk.hears(request(0, vec![0x2b]));
        let places: Vec<_> = talk.tunnel.out.iter().map(|out| out.to).collect();
        assert_eq!(places, [to, to]);
        talk.acks(0);
        talk.confirms(telegram(1)?, 1, false)?;
        talk.tunnel.out.clear();
        talk.waits(30_000);
        let state = talk.tunnel.out.iter().find(|out| out.frame == alive(HUB));
        assert_eq!(state.map(|out| out.to), Some(None));
    }
    Ok(())
}

/// One after the other: the next one goes when the one before was on the bus.
#[test]
fn telegrams_wait_for_each_other() -> TestResult {
    let mut talk = Talk::open(HUB)?;
    talk.wants(1, telegram(1)?);
    talk.wants(2, telegram(2)?);
    assert_eq!(talk.said(), [sent(0, telegram(1)?)?]);
    talk.acks(0);
    assert_eq!((talk.said(), talk.news()), (vec![], vec![]));
    talk.confirms(telegram(1)?, 0, false)?;
    assert_eq!(talk.news(), [News::Sent(1)]);
    assert_eq!(talk.said(), [ack(0, Status::Fine), sent(1, telegram(2)?)?]);
    talk.acks(1);
    talk.confirms(telegram(2)?, 1, true)?;
    assert_eq!(talk.news(), [News::NotSent(2, NotSent::NobodyTookIt)]);
    Ok(())
}

/// Two datagrams can overtake each other.
#[test]
fn a_confirmation_can_come_before_the_ack() -> TestResult {
    let mut talk = Talk::open(HUB)?;
    talk.wants(1, telegram(1)?);
    talk.confirms(telegram(1)?, 0, false)?;
    assert_eq!(talk.news(), []);
    talk.acks(0);
    assert_eq!(talk.news(), [News::Sent(1)]);
    Ok(())
}

/// The confirmation of another telegram is not that of this one.
#[test]
fn a_late_confirmation_is_not_mistaken_for_another() -> TestResult {
    let mut talk = Talk::open(HUB)?;
    talk.wants(1, telegram(1)?);
    talk.acks(0);
    talk.waits(2_999);
    assert_eq!(talk.news(), []);
    talk.waits(1);
    assert_eq!(talk.news(), [News::NotSent(1, NotSent::NotConfirmed)]);
    talk.wants(2, telegram(2)?);
    talk.acks(1);
    talk.confirms(telegram(1)?, 0, false)?;
    // It was on the bus after all, and the home hears of it once.
    assert_eq!(talk.news(), [News::Late(1)]);
    // The same group, and another value, or another service.
    let mut off = telegram(2)?;
    off.payload = Payload::Small(0);
    talk.confirms(off, 1, false)?;
    let mut answer = telegram(2)?;
    answer.service = GroupService::Response;
    talk.confirms(answer, 2, false)?;
    talk.confirms(telegram(1)?, 3, false)?;
    assert_eq!(talk.news(), []);
    talk.confirms(telegram(2)?, 4, false)?;
    assert_eq!(talk.news(), [News::Sent(2)]);
    // One that was not on the bus says so late as well.
    talk.wants(3, telegram(1)?);
    talk.acks(2);
    talk.waits(3_000);
    assert_eq!(talk.news(), [News::NotSent(3, NotSent::NotConfirmed)]);
    talk.confirms(telegram(1)?, 5, true)?;
    assert_eq!(talk.news(), []);
    Ok(())
}

#[test]
fn a_frame_nobody_acknowledges_is_sent_twice_and_then_the_tunnel_ends() -> TestResult {
    let mut talk = Talk::open(HUB)?;
    talk.wants(1, telegram(1)?);
    talk.wants(2, telegram(2)?);
    let frame = sent(0, telegram(1)?)?;
    assert_eq!(talk.said(), std::slice::from_ref(&frame));
    talk.waits(999);
    assert_eq!(talk.said(), []);
    // The ack of another frame is none.
    talk.acks(7);
    talk.waits(1);
    assert_eq!(talk.said(), [frame]);
    talk.waits(999);
    assert_eq!(talk.news(), []);
    talk.waits(1);
    assert_eq!(talk.said(), [goodbye(HUB)]);
    assert_eq!(
        talk.news(),
        [
            News::NotSent(1, NotSent::NoConnection),
            News::NotSent(2, NotSent::NoConnection),
            News::Closed(Trouble::Lost),
        ]
    );
    Ok(())
}

#[test]
fn a_repeated_frame_can_still_arrive() -> TestResult {
    let mut talk = Talk::open(HUB)?;
    talk.wants(1, telegram(1)?);
    talk.waits(1_500);
    talk.acks(0);
    talk.confirms(telegram(1)?, 0, false)?;
    assert_eq!(talk.news(), [News::Sent(1)]);
    talk.said();
    // The ack of the first one was only slow.
    talk.acks(0);
    talk.wants(2, telegram(2)?);
    assert_eq!(talk.said(), [sent(1, telegram(2)?)?]);
    Ok(())
}

/// An ack with an error is as good as none.
#[test]
fn an_ack_with_an_error_has_the_frame_repeated() -> TestResult {
    let mut talk = Talk::open(HUB)?;
    talk.wants(1, telegram(1)?);
    talk.said();
    talk.hears(ack(0, Status::Other(0x04)));
    assert_eq!(talk.said(), [sent(0, telegram(1)?)?]);
    talk.hears(ack(0, Status::Other(0x04)));
    assert_eq!(talk.said(), [goodbye(HUB)]);
    Ok(())
}

/// The numbers go round after 255.
#[test]
fn frames_are_counted_to_255_and_from_0_again() -> TestResult {
    let mut talk = Talk::open(HUB)?;
    for number in 0..600_u16 {
        let sequence = number.to_be_bytes()[1];
        talk.wants(number.into(), telegram(number + 1)?);
        assert_eq!(talk.said(), [sent(sequence, telegram(number + 1)?)?]);
        talk.acks(sequence);
        talk.confirms(telegram(number + 1)?, sequence, false)?;
        assert_eq!(talk.said(), [ack(sequence, Status::Fine)]);
        assert_eq!(talk.news(), [News::Sent(number.into())]);
    }
    Ok(())
}

/// A frame that comes twice is acknowledged twice and heard once.
#[test]
fn a_frame_that_comes_twice_is_heard_once() -> TestResult {
    let mut talk = Talk::open(HUB)?;
    for _ in 0..2 {
        talk.hears(request(0, vec![1]));
        assert_eq!(talk.said(), [ack(0, Status::Fine)]);
    }
    assert_eq!(talk.news(), [News::Heard(vec![1])]);
    Ok(())
}

/// A frame out of its order is not acknowledged. If the one that is missing
/// does not come either, there is no way to go on with this tunnel.
#[test]
fn a_frame_out_of_order_ends_the_tunnel_unless_the_right_one_comes() -> TestResult {
    let mut talk = Talk::open(HUB)?;
    talk.hears(request(1, vec![1]));
    assert_eq!((talk.said(), talk.news()), (vec![], vec![]));
    talk.waits(1_999);
    talk.hears(request(0, vec![0]));
    assert_eq!(talk.news(), [News::Heard(vec![0])]);
    talk.waits(5_000);
    assert_eq!(talk.news(), []);
    talk.said();
    talk.hears(request(5, vec![5]));
    talk.waits(1_000);
    talk.hears(request(5, vec![5]));
    talk.waits(1_000);
    assert_eq!(talk.said(), [goodbye(HUB)]);
    assert_eq!(talk.news(), [News::Closed(Trouble::OutOfStep)]);
    Ok(())
}

/// The frames of a tunnel somebody else has.
#[test]
fn another_tunnel_is_none_of_its_business() -> TestResult {
    let mut talk = Talk::open(HUB)?;
    talk.wants(1, telegram(1)?);
    talk.said();
    let channel = CHANNEL + 1;
    let control = INTERFACE;
    for frame in [
        Frame::TunnellingRequest {
            channel,
            sequence: 0,
            cemi: vec![1],
        },
        Frame::TunnellingAck {
            channel,
            sequence: 0,
            status: Status::Other(1),
        },
        Frame::ConnectionStateResponse {
            channel,
            status: Status::NoSuchConnection,
        },
        Frame::ConnectResponse {
            channel,
            status: Status::NoMoreConnections,
            data: None,
        },
    ] {
        talk.hears(frame);
    }
    assert_eq!((talk.said(), talk.news()), (vec![], vec![]));
    // An interface that wants to end it hears that the hub does not know it, and has
    // it free again. The tunnel of the hub stays.
    talk.hears(Frame::DisconnectRequest { channel, control });
    let status = Status::NoSuchConnection;
    let unknown = Frame::DisconnectResponse { channel, status };
    assert_eq!((talk.said(), talk.news()), (vec![unknown], vec![]));
    // The same before there is a tunnel at all.
    let mut talk = Talk::begin(HUB);
    talk.said();
    talk.hears(Frame::DisconnectRequest { channel, control });
    let unknown = Frame::DisconnectResponse { channel, status };
    assert_eq!((talk.said(), talk.news()), (vec![unknown], vec![]));
    Ok(())
}

#[test]
fn twice_a_minute_the_hub_asks_whether_the_tunnel_is_there() -> TestResult {
    let mut talk = Talk::open(HUB)?;
    for _ in 0..3 {
        talk.waits(29_999);
        assert_eq!(talk.said(), []);
        talk.waits(1);
        assert_eq!(talk.said(), [alive(HUB)]);
        talk.hears(Frame::ConnectionStateResponse {
            channel: CHANNEL,
            status: Status::Fine,
        });
    }
    assert_eq!(talk.news(), []);
    Ok(())
}

/// Four times in all, ten seconds each.
#[test]
fn an_interface_that_does_not_answer_any_more_is_gone() -> TestResult {
    let mut talk = Talk::open(HUB)?;
    talk.waits(30_000);
    for _ in 0..3 {
        assert_eq!(talk.said(), [alive(HUB)]);
        talk.waits(10_000);
    }
    assert_eq!(talk.said(), [alive(HUB)]);
    talk.waits(9_999);
    assert_eq!(talk.news(), []);
    talk.waits(1);
    assert_eq!(talk.said(), [goodbye(HUB)]);
    assert_eq!(talk.news(), [News::Closed(Trouble::Lost)]);
    Ok(())
}

/// The plug of the bus is pulled and the interface still has power.
#[test]
fn an_interface_can_lose_the_bus() -> TestResult {
    let mut talk = Talk::open(HUB)?;
    talk.waits(30_000);
    for _ in 0..4 {
        assert_eq!(talk.said(), [alive(HUB)]);
        talk.hears(Frame::ConnectionStateResponse {
            channel: CHANNEL,
            status: Status::BusConnection,
        });
    }
    assert_eq!(talk.said(), [goodbye(HUB)]);
    assert_eq!(talk.news(), [News::Closed(Trouble::BusGone)]);
    Ok(())
}

/// It was started again and knows nothing of the tunnel.
#[test]
fn an_interface_can_have_forgotten_the_tunnel() -> TestResult {
    let mut talk = Talk::open(HUB)?;
    talk.waits(30_000);
    talk.said();
    talk.hears(Frame::ConnectionStateResponse {
        channel: CHANNEL,
        status: Status::NoSuchConnection,
    });
    assert_eq!(
        (talk.said(), talk.news()),
        (vec![], vec![News::Closed(Trouble::Ended)])
    );
    Ok(())
}

#[test]
fn the_interface_can_end_the_tunnel() -> TestResult {
    let mut talk = Talk::open(HUB)?;
    talk.wants(1, telegram(1)?);
    talk.acks(0);
    talk.said();
    talk.hears(Frame::DisconnectRequest {
        channel: CHANNEL,
        control: INTERFACE,
    });
    let answer = Frame::DisconnectResponse {
        channel: CHANNEL,
        status: Status::Fine,
    };
    assert_eq!(talk.said(), [answer]);
    assert_eq!(
        talk.news(),
        [
            News::NotSent(1, NotSent::NoConnection),
            News::Closed(Trouble::Ended)
        ]
    );
    // From now on nothing goes out.
    talk.wants(2, telegram(2)?);
    assert_eq!(talk.news(), [News::NotSent(2, NotSent::NoConnection)]);
    talk.hears(request(0, vec![1]));
    talk.waits(100_000);
    assert_eq!((talk.said(), talk.news()), (vec![], vec![]));
    Ok(())
}

/// The network of the hub goes. Whoever waits for something hears of it.
#[test]
fn a_socket_can_break() -> TestResult {
    let mut talk = Talk::open(HUB)?;
    talk.wants(1, telegram(1)?);
    let trouble = Trouble::Network("gone".to_owned());
    talk.tunnel.broken(trouble.clone());
    assert_eq!(
        talk.news(),
        [
            News::NotSent(1, NotSent::NoConnection),
            News::Closed(trouble)
        ]
    );
    Ok(())
}

#[test]
fn the_hub_can_end_the_tunnel() -> TestResult {
    for is_answered in [true, false] {
        let mut talk = Talk::open(HUB)?;
        talk.tunnel.close(talk.now);
        assert_eq!(talk.said(), [goodbye(HUB)]);
        assert_eq!(talk.news(), []);
        if is_answered {
            talk.hears(Frame::DisconnectResponse {
                channel: CHANNEL,
                status: Status::Fine,
            });
        } else {
            talk.waits(1_000);
        }
        assert_eq!(talk.news(), [News::Over]);
    }
    Ok(())
}

/// Otherwise the interface keeps a tunnel that nobody uses.
#[test]
fn a_tunnel_that_opens_while_the_hub_leaves_is_given_back() {
    let mut talk = Talk::begin(HUB);
    talk.said();
    talk.tunnel.close(talk.now);
    assert_eq!((talk.said(), talk.news()), (vec![], vec![]));
    talk.hears(Frame::ConnectResponse {
        channel: CHANNEL,
        status: Status::Fine,
        data: Some((INTERFACE, IndividualAddress::from_raw(1))),
    });
    assert_eq!(talk.said(), [goodbye(HUB)]);
    talk.waits(1_000);
    assert_eq!(talk.news(), [News::Over]);
}

/// TCP neither loses nor repeats: there are no acks, and nobody looks at the
/// numbers.
#[test]
fn over_tcp_nothing_is_acknowledged() -> TestResult {
    let mut talk = Talk::open(Endpoint::TCP)?;
    assert_eq!(Endpoint::TCP.transport, Transport::Tcp);
    talk.wants(1, telegram(1)?);
    assert_eq!(talk.said(), [sent(0, telegram(1)?)?]);
    talk.waits(2_000);
    assert_eq!((talk.said(), talk.news()), (vec![], vec![]));
    talk.confirms(telegram(1)?, 77, false)?;
    talk.hears(request(3, vec![1]));
    talk.hears(request(3, vec![2]));
    assert_eq!(talk.said(), []);
    assert_eq!(
        talk.news(),
        [News::Sent(1), News::Heard(vec![1]), News::Heard(vec![2])]
    );
    talk.wants(2, telegram(2)?);
    assert_eq!(talk.said(), [sent(1, telegram(2)?)?]);
    Ok(())
}
