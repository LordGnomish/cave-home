// SPDX-License-Identifier: Apache-2.0
//! The connection to the bus through real sockets.

use crate::interface::{HUB, Interface};
use crate::support::{TestError, TestResult, group, within};
use cave_home_knx::cemi::{Cemi, Message};
use cave_home_knx::knxip::{Endpoint, Family, Frame, Status, Transport};
use cave_home_knx::line::{
    Line, LineConfig, LineEvent, NotSent, Times, Trouble, Way, describe, search,
};
use cave_home_knx::{GroupService, GroupTelegram, IndividualAddress, Payload};
use std::net::{Ipv4Addr, UdpSocket};
use std::time::{Duration, Instant};

const BOTH: [Transport; 2] = [Transport::Udp, Transport::Tcp];

const fn ms(milliseconds: u64) -> Duration {
    Duration::from_millis(milliseconds)
}

/// Times for tests in which something does not come. The rules of the
/// interface for acks are those of the specification.
fn quick() -> Times {
    Times {
        answer: ms(300),
        description: ms(300),
        first_pause: ms(10),
        longest_pause: ms(80),
        ..Times::default()
    }
}

fn line(way: Way, times: Times) -> Line {
    Line::new(LineConfig { way, times })
}

async fn next(line: &mut Line) -> Result<LineEvent, TestError> {
    within("something on the line", line.next()).await
}

/// A line to `interface` that is up.
async fn up(interface: &Interface, times: Times) -> Result<Line, TestError> {
    let mut line = line(interface.way(), times);
    let address = IndividualAddress::parse(HUB)?;
    assert_eq!(next(&mut line).await?, LineEvent::Up { address });
    Ok(line)
}

fn switch(number: u16, on: bool) -> Result<GroupTelegram, TestError> {
    let hub = IndividualAddress::parse(HUB)?;
    let address = cave_home_knx::GroupAddress::from_raw(number);
    Ok(GroupTelegram::write_small(hub, address, on.into())?)
}

#[tokio::test]
async fn telegrams_go_both_ways() -> TestResult {
    for transport in BOTH {
        let interface = Interface::start(transport).await?;
        let mut line = up(&interface, Times::default()).await?;
        assert!(line.is_up());
        for number in 1..=300 {
            line.send(number.into(), switch(number, number % 2 == 0)?);
        }
        for number in 1..=300 {
            assert_eq!(next(&mut line).await?, LineEvent::Sent(number.into()));
            assert_eq!(interface.next().await?, switch(number, number % 2 == 0)?);
        }
        for value in 0..=50 {
            interface.says("1/2/3", Payload::Bytes(vec![value]))?;
        }
        for value in 0..=50 {
            let LineEvent::Telegram(telegram) = next(&mut line).await? else {
                return Err("no telegram".into());
            };
            assert_eq!(telegram.destination, group("1/2/3")?);
            assert_eq!(telegram.service, GroupService::Write);
            assert_eq!(telegram.payload, Payload::Bytes(vec![value]));
        }
        within("the goodbye", line.close()).await?;
        interface.is_free().await?;
        assert_eq!(interface.mistakes(), [""; 0]);
    }
    Ok(())
}

/// What gets lost is sent again, and what comes twice is heard once.
#[tokio::test]
async fn datagrams_get_lost_and_come_twice() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let mut line = up(&interface, Times::default()).await?;
    interface.behaves(|conduct| conduct.loses_telegrams = 1);
    line.send(1, switch(1, true)?);
    assert_eq!(next(&mut line).await?, LineEvent::Sent(1));
    interface.behaves(|conduct| conduct.loses_acks = 1);
    line.send(2, switch(2, true)?);
    assert_eq!(next(&mut line).await?, LineEvent::Sent(2));
    interface.behaves(|conduct| {
        conduct.loses_acks_of_the_hub = 1;
        conduct.says_twice = 2;
    });
    line.send(3, switch(3, true)?);
    assert_eq!(next(&mut line).await?, LineEvent::Sent(3));
    interface.says("1/2/3", Payload::Small(1))?;
    interface.says("1/2/4", Payload::Small(1))?;
    for address in ["1/2/3", "1/2/4"] {
        let LineEvent::Telegram(telegram) = next(&mut line).await? else {
            return Err("no telegram".into());
        };
        assert_eq!(telegram.destination.to_string(), address);
    }
    for number in 1..=3 {
        assert_eq!(interface.next().await?, switch(number, true)?);
    }
    line.close().await;
    assert_eq!(interface.mistakes(), [""; 0]);
    Ok(())
}

/// The bus is slow: the next telegram waits, and nobody takes the interface
/// for gone.
#[tokio::test]
async fn a_slow_bus_is_waited_for() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    interface.behaves(|conduct| conduct.is_slow = ms(100));
    let mut line = up(&interface, Times::default()).await?;
    let begin = Instant::now();
    for number in 1..=5 {
        line.send(number.into(), switch(number, true)?);
    }
    for number in 1..=5 {
        assert_eq!(next(&mut line).await?, LineEvent::Sent(number));
    }
    assert!(begin.elapsed() >= ms(500));
    assert_eq!(interface.mistakes(), [""; 0]);
    Ok(())
}

#[tokio::test]
async fn nobody_on_the_bus_takes_a_telegram() -> TestResult {
    for transport in BOTH {
        let interface = Interface::start(transport).await?;
        interface.behaves(|conduct| conduct.nobody_takes_it = true);
        let mut line = up(&interface, Times::default()).await?;
        line.send(5, switch(1, true)?);
        assert_eq!(
            next(&mut line).await?,
            LineEvent::NotSent(5, NotSent::NobodyTookIt)
        );
        assert!(line.is_up());
    }
    Ok(())
}

/// Two datagrams in a row get lost. The tunnel ends, and there is a new one.
#[tokio::test]
async fn a_tunnel_that_loses_too_much_is_made_anew() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let mut line = up(&interface, quick()).await?;
    interface.behaves(|conduct| conduct.loses_telegrams = 2);
    line.send(1, switch(1, true)?);
    line.send(2, switch(2, true)?);
    for ticket in [1, 2] {
        let gone = LineEvent::NotSent(ticket, NotSent::NoConnection);
        assert_eq!(next(&mut line).await?, gone);
    }
    assert_eq!(next(&mut line).await?, LineEvent::Down(Trouble::Lost));
    assert!(!line.is_up());
    line.send(3, switch(3, true)?);
    let gone = LineEvent::NotSent(3, NotSent::NoConnection);
    assert_eq!(next(&mut line).await?, gone);
    let up = next(&mut line).await?;
    assert!(matches!(up, LineEvent::Up { .. }), "{up:?}");
    line.send(4, switch(4, true)?);
    assert_eq!(next(&mut line).await?, LineEvent::Sent(4));
    assert_eq!(interface.next().await?, switch(4, true)?);
    Ok(())
}

#[tokio::test]
async fn an_interface_that_hangs_up_is_called_again() -> TestResult {
    for transport in BOTH {
        let interface = Interface::start(transport).await?;
        let mut line = up(&interface, quick()).await?;
        for _ in 0..3 {
            interface.hangs_up();
            assert_eq!(next(&mut line).await?, LineEvent::Down(Trouble::Ended));
            let up = next(&mut line).await?;
            assert!(matches!(up, LineEvent::Up { .. }), "{up:?}");
        }
        line.close().await;
        interface.is_free().await?;
        assert_eq!(interface.mistakes(), [""; 0]);
    }
    Ok(())
}

/// The interface loses its power and gets it back.
#[tokio::test]
async fn an_interface_can_be_gone_for_a_while() -> TestResult {
    for transport in BOTH {
        let interface = Interface::start(transport).await?;
        let address = interface.address;
        let times = Times {
            heartbeat: ms(50),
            ..quick()
        };
        let mut line = up(&interface, times).await?;
        tokio::select! {
            asked = interface.heartbeats(3) => asked?,
            event = line.next() => return Err(format!("{event:?}").into()),
        }
        drop(interface);
        let down = next(&mut line).await?;
        assert!(
            matches!(down, LineEvent::Down(Trouble::Lost | Trouble::Ended)),
            "{down:?}"
        );
        assert_eq!(next(&mut line).await?, LineEvent::Down(Trouble::NoAnswer));
        let interface = Interface::start_at(transport, address).await?;
        loop {
            match next(&mut line).await? {
                LineEvent::Up { .. } => break,
                LineEvent::Down(Trouble::NoAnswer) => {}
                other => return Err(format!("{other:?}").into()),
            }
        }
        drop(interface);
    }
    Ok(())
}

/// The interface was started again and knows nothing of the tunnel, or keeps
/// silent although its address is there.
#[tokio::test]
async fn an_interface_that_falls_silent_is_noticed() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let times = Times {
        heartbeat: ms(20),
        answer: ms(30),
        ..quick()
    };
    let mut line = up(&interface, times).await?;
    interface.behaves(|conduct| conduct.is_silent = true);
    assert_eq!(next(&mut line).await?, LineEvent::Down(Trouble::Lost));
    Ok(())
}

#[tokio::test]
async fn an_interface_can_have_no_tunnel_left() -> TestResult {
    for transport in BOTH {
        let interface = Interface::start(transport).await?;
        interface.behaves(|conduct| conduct.refuses = Some(Status::NoMoreConnections));
        let mut line = line(interface.way(), quick());
        for _ in 0..3 {
            assert_eq!(next(&mut line).await?, LineEvent::Down(Trouble::Full));
        }
        interface.behaves(|conduct| conduct.refuses = None);
        loop {
            match next(&mut line).await? {
                LineEvent::Up { .. } => break,
                LineEvent::Down(Trouble::Full) => {}
                other => return Err(format!("{other:?}").into()),
            }
        }
    }
    Ok(())
}

/// It says no without a reason. Asked who it is, it says that it wants a key.
#[tokio::test]
async fn an_interface_that_wants_a_key_is_said_to_want_one() -> TestResult {
    for transport in BOTH {
        let interface = Interface::start(transport).await?;
        interface.behaves(|conduct| conduct.wants_key = true);
        let mut line = line(interface.way(), quick());
        assert_eq!(next(&mut line).await?, LineEvent::Down(Trouble::Secured));
        interface.behaves(|conduct| {
            conduct.wants_key = false;
            conduct.refuses = Some(Status::ConnectionType);
        });
        let expected = LineEvent::Down(Trouble::Refused(Status::ConnectionType));
        while next(&mut line).await? != expected {}
    }
    Ok(())
}

/// The first pause, twice as long, twice as long again, and then always the
/// longest one.
#[tokio::test]
async fn the_pauses_grow() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    interface.behaves(|conduct| conduct.refuses = Some(Status::NoMoreConnections));
    let times = Times {
        first_pause: ms(40),
        longest_pause: ms(160),
        ..Times::default()
    };
    let mut line = line(interface.way(), times);
    next(&mut line).await?;
    for least in [40, 80, 160, 160] {
        let begin = Instant::now();
        next(&mut line).await?;
        assert!(begin.elapsed() >= ms(least - 5), "{least}");
    }
    interface.asked(5).await
}

/// A connection that ends as soon as it is there is none to rely on: the pauses
/// grow all the same. After one that lasted they begin anew.
#[tokio::test]
async fn the_pauses_grow_unless_a_connection_lasts() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let times = Times {
        first_pause: ms(200),
        heartbeat: ms(500),
        ..Times::default()
    };
    let mut line = up(&interface, times).await?;
    let mut pauses = Vec::new();
    for lasts in [false, false, true] {
        if lasts {
            interface.behaves(|conduct| conduct.is_slow = ms(700));
            line.send(1, switch(1, true)?);
            assert_eq!(next(&mut line).await?, LineEvent::Sent(1));
        }
        interface.hangs_up();
        assert_eq!(next(&mut line).await?, LineEvent::Down(Trouble::Ended));
        let begin = Instant::now();
        let up = next(&mut line).await?;
        assert!(matches!(up, LineEvent::Up { .. }), "{up:?}");
        pauses.push(begin.elapsed());
    }
    assert!(pauses[0] >= ms(195) && pauses[1] >= ms(395), "{pauses:?}");
    assert!(pauses[2] < ms(795), "{pauses:?}");
    Ok(())
}

/// The cable of the interface is pulled while a telegram is on its way.
#[tokio::test]
async fn whoever_waits_hears_that_the_connection_broke() -> TestResult {
    let interface = Interface::start(Transport::Tcp).await?;
    interface.behaves(|conduct| conduct.is_slow = Duration::from_secs(3600));
    let mut line = up(&interface, quick()).await?;
    line.send(1, switch(1, true)?);
    line.send(2, switch(2, true)?);
    drop(interface);
    for ticket in [1, 2] {
        let gone = LineEvent::NotSent(ticket, NotSent::NoConnection);
        assert_eq!(next(&mut line).await?, gone);
    }
    assert_eq!(next(&mut line).await?, LineEvent::Down(Trouble::Ended));
    Ok(())
}

#[tokio::test]
async fn a_name_nobody_has() -> TestResult {
    let way = Way::tunnel("nobody.invalid");
    let mut line = line(way, quick());
    assert_eq!(next(&mut line).await?, LineEvent::Down(Trouble::NoSuchName));
    Ok(())
}

/// Whoever waits for the line can stop and begin again as often as it likes.
#[tokio::test]
async fn waiting_can_be_broken_off_at_any_time() -> TestResult {
    for transport in BOTH {
        let interface = Interface::start(transport).await?;
        let mut line = line(interface.way(), Times::default());
        let mut events = Vec::new();
        let patient = async {
            for number in 1..=40_u16 {
                interface.says("1/2/3", Payload::Bytes(number.to_be_bytes().to_vec()))?;
                tokio::task::yield_now().await;
            }
            Ok::<_, TestError>(())
        };
        let up = async {
            while events.is_empty() {
                if let Ok(event) = tokio::time::timeout(ms(0), line.next()).await {
                    events.push(event);
                }
                tokio::task::yield_now().await;
            }
        };
        within("the tunnel", up).await?;
        patient.await?;
        let all = async {
            while events.len() < 41 {
                if let Ok(event) = tokio::time::timeout(ms(0), line.next()).await {
                    events.push(event);
                }
                tokio::task::yield_now().await;
            }
        };
        within("all telegrams", all).await?;
        for (number, event) in (1..=40_u16).zip(&events[1..]) {
            let LineEvent::Telegram(telegram) = event else {
                return Err(format!("{event:?}").into());
            };
            let value = Payload::Bytes(number.to_be_bytes().to_vec());
            assert_eq!(telegram.payload, value);
        }
        assert_eq!(interface.mistakes(), [""; 0]);
    }
    Ok(())
}

/// Behind something that changes addresses the interface answers to where the
/// question came from.
#[tokio::test]
async fn the_way_back_can_be_the_way_there() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let way = Way::Udp {
        host: interface.address.ip().to_string(),
        port: interface.address.port(),
        route_back: true,
    };
    let mut line = line(way, Times::default());
    let up = next(&mut line).await?;
    assert!(matches!(up, LineEvent::Up { .. }), "{up:?}");
    line.send(1, switch(1, true)?);
    assert_eq!(next(&mut line).await?, LineEvent::Sent(1));
    Ok(())
}

/// Only the interface has a say in its connection.
#[tokio::test]
async fn somebody_else_in_the_network_is_not_heard() -> TestResult {
    let interface = tokio::net::UdpSocket::bind("127.0.0.1:0").await?;
    let other = tokio::net::UdpSocket::bind("127.0.0.2:0").await?;
    let way = Way::Udp {
        host: "127.0.0.1".to_owned(),
        port: interface.local_addr()?.port(),
        route_back: false,
    };
    let mut line = line(way, Times::default());
    let answer = |status, data| Frame::ConnectResponse {
        channel: 1,
        status,
        data,
    };
    let answers = async {
        let mut buffer = [0; 512];
        let (_, hub) = interface.recv_from(&mut buffer).await?;
        let no = answer(Status::NoMoreConnections, None).encode()?;
        other.send_to(&no, hub).await?;
        let address = IndividualAddress::parse(HUB)?;
        let data = Some((Endpoint::ROUTE_BACK, address));
        let yes = answer(Status::Fine, data).encode()?;
        interface.send_to(&yes, hub).await?;
        Ok::<_, TestError>(())
    };
    let (event, answered) = tokio::join!(next(&mut line), answers);
    answered?;
    let event = event?;
    assert!(matches!(event, LineEvent::Up { .. }), "{event:?}");
    Ok(())
}

#[tokio::test]
async fn interfaces_are_found_and_say_who_they_are() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    interface.behaves(|conduct| conduct.wants_key = true);
    let found = search(interface.address, ms(300)).await?;
    let [found] = found.as_slice() else {
        return Err(format!("{found:?}").into());
    };
    assert_eq!(found.address, interface.address);
    assert_eq!(found.description.name, "Interface of the test");
    assert!(found.description.wants_key_for(Family::Tunnelling));
    let described = describe(interface.address, Duration::from_secs(30)).await?;
    assert_eq!(described.as_ref(), Some(&found.description));
    interface.behaves(|conduct| conduct.is_silent = true);
    assert_eq!(describe(interface.address, ms(50)).await?, None);
    Ok(())
}

/// A port nobody has at the moment.
fn free_port() -> std::io::Result<u16> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    Ok(socket.local_addr()?.port())
}

/// Two hubs in one group on this computer.
#[tokio::test]
async fn routing_reaches_everybody_in_the_group() -> TestResult {
    let port = free_port()?;
    let way = |address: u16| Way::Routing {
        group: Ipv4Addr::new(224, 0, 23, 12),
        port,
        local: Some(Ipv4Addr::LOCALHOST),
        address: IndividualAddress::from_raw(address),
    };
    let mut one = line(way(240), Times::default());
    let mut other = line(way(241), Times::default());
    for (line, raw) in [(&mut one, 240), (&mut other, 241)] {
        let address = IndividualAddress::from_raw(raw);
        assert_eq!(next(line).await?, LineEvent::Up { address }, "{line:?}");
    }
    let begin = Instant::now();
    for number in 1..=10 {
        one.send(number.into(), switch(number, true)?);
    }
    for number in 1..=10 {
        assert_eq!(next(&mut one).await?, LineEvent::Sent(number));
    }
    // Nine distances between ten telegrams.
    assert!(begin.elapsed() >= ms(180));
    for number in 1..=10 {
        let heard = LineEvent::Telegram(switch(number, true)?);
        assert_eq!(next(&mut other).await?, heard);
    }
    // The own ones are not heard: the first thing that is comes from the other.
    other.send(1, switch(77, false)?);
    assert_eq!(next(&mut other).await?, LineEvent::Sent(1));
    let heard = LineEvent::Telegram(switch(77, false)?);
    assert_eq!(next(&mut one).await?, heard);
    one.close().await;
    other.close().await;
    Ok(())
}

#[test]
fn ways_and_troubles_are_told_in_plain_words() {
    let way = Way::tunnel("192.0.2.20");
    assert_eq!(way.to_string(), "the KNX interface at 192.0.2.20");
    let routing = Way::routing();
    assert_eq!(routing.to_string(), "the KNX routers at 224.0.23.12");
    let Way::Routing { address, .. } = routing else {
        return;
    };
    assert_eq!(address.to_string(), "0.0.240");
    for trouble in [
        Trouble::NoSuchName,
        Trouble::NoAnswer,
        Trouble::Full,
        Trouble::Secured,
        Trouble::Refused(Status::Other(0x2e)),
        Trouble::Ended,
        Trouble::Lost,
        Trouble::BusGone,
        Trouble::OutOfStep,
        Trouble::Network("no route".to_owned()),
    ] {
        let words = trouble.to_string();
        for jargon in ["tunnel", "cEMI", "UDP", "TCP", "ack", "HPAI", "socket"] {
            assert!(!words.contains(jargon), "{words}");
        }
    }
}

/// An interface can have its telegrams come from another address than its
/// answers, and only from that one.
#[tokio::test]
async fn telegrams_from_a_second_address() -> TestResult {
    let control = tokio::net::UdpSocket::bind("127.0.0.1:0").await?;
    let data = tokio::net::UdpSocket::bind("127.0.0.2:0").await?;
    let stranger = tokio::net::UdpSocket::bind("127.0.0.3:0").await?;
    let way = Way::Udp {
        host: "127.0.0.1".to_owned(),
        port: control.local_addr()?.port(),
        route_back: false,
    };
    let mut line = line(way, Times::default());
    let address = IndividualAddress::parse(HUB)?;
    let interface = async {
        let mut buffer = [0; 64];
        let (_, hub) = control.recv_from(&mut buffer).await?;
        let answer = Frame::ConnectResponse {
            channel: 1,
            status: Status::Fine,
            data: Some((
                Endpoint::udp(Ipv4Addr::new(127, 0, 0, 2), data.local_addr()?.port()),
                address,
            )),
        };
        control.send_to(&answer.encode()?, hub).await?;
        for (socket, number) in [(&stranger, 1), (&data, 2)] {
            let cemi = Cemi::new(Message::Indication, switch(number, true)?).encode()?;
            let frame = Frame::TunnellingRequest {
                channel: 1,
                sequence: 0,
                cemi,
            };
            socket.send_to(&frame.encode()?, hub).await?;
        }
        Ok::<_, TestError>(())
    };
    let hub = async {
        assert_eq!(next(&mut line).await?, LineEvent::Up { address });
        next(&mut line).await
    };
    let (interface, heard) = tokio::join!(interface, hub);
    interface?;
    assert_eq!(heard?, LineEvent::Telegram(switch(2, true)?));
    Ok(())
}
