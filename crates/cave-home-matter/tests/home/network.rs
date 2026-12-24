// SPDX-License-Identifier: Apache-2.0
//! What is announced in the network is only a hint: everybody can announce
//! something, and only a device can answer.

use crate::TestResult;
use crate::device::{DIGITS, Device, Memory, at};
use crate::support::{House, until};
use cave_home_matter::discovery::{Announcement, Kind};
use cave_home_matter::home::Removed;
use cave_home_matter::tlv::Value;
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;

const LAMP: &str = "light.example_lamp";

/// Somebody who hears everything and says nothing.
async fn silent() -> TestResult<(UdpSocket, SocketAddr)> {
    let socket = UdpSocket::bind("127.0.0.1:0").await?;
    let address = socket.local_addr()?;
    Ok((socket, address))
}

/// `there`, at `address`, where one would have to wait for an hour.
fn elsewhere(there: Announcement, address: SocketAddr) -> Announcement {
    let slow = |name: &str| (name.to_owned(), "3600000".to_owned());
    Announcement {
        addresses: vec![address],
        text: [slow("SII"), slow("SAI")].into(),
        ..there
    }
}

fn members(house: &House) -> Vec<Announcement> {
    let all = house.network.changes().borrow().clone();
    let members = all
        .into_iter()
        .filter(|((kind, _), _)| *kind == Kind::Member);
    members.map(|(_, there)| there).collect()
}

#[tokio::test]
async fn a_lamp_that_answers_stays_whatever_is_announced() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let (_socket, address) = silent().await?;
    let there = members(&house).pop().ok_or("nobody is there")?;
    house
        .network
        .announce(Kind::Member, elsewhere(there.clone(), address));
    tokio::time::sleep(Duration::from_millis(300)).await;
    lamp.set(at(1, 6, 0), Value::Bool(true)).await;
    let begin = Instant::now();
    house.is(LAMP, "on").await?;
    let off = serde_json::json!({"entity_id": LAMP});
    house.call("light.turn_off", off).await?;
    house.is(LAMP, "off").await?;
    assert!(begin.elapsed() < Duration::from_secs(3));
    assert_eq!(lamp.sessions(), (1, 0));
    house.network.announce(Kind::Member, there);
    let begin = Instant::now();
    assert_eq!(house.matter.remove(LAMP).await?, Removed::Everywhere);
    assert!(begin.elapsed() < Duration::from_secs(12));
    Ok(())
}

/// The lamp has gone, and something else is said about it. It is not shown as
/// it was until that is clear.
#[tokio::test]
async fn a_lamp_nobody_reaches_is_not_available() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?.talkative()).await?;
    let (_socket, address) = silent().await?;
    let there = members(&house).pop().ok_or("nobody is there")?;
    let memory = lamp.stop().await?;
    house
        .network
        .announce(Kind::Member, elsewhere(there, address));
    let begin = Instant::now();
    house.is(LAMP, "unavailable").await?;
    assert!(begin.elapsed() < Duration::from_secs(27));
    // It comes back itself.
    let _lamp = Device::start(memory, &house.network).await?;
    house.is(LAMP, "off").await?;
    Ok(())
}

/// More devices are silent than are called at the same time.
#[tokio::test]
async fn silent_devices_do_not_hold_up_the_others() -> TestResult {
    let house = House::new().await?;
    let mut lamps = Vec::new();
    for _ in 0..10 {
        lamps.push(Device::start(Memory::lamp()?, &house.network).await?);
        house.matter.add(DIGITS).await?;
    }
    let all = members(&house);
    let last = lamps.pop().ok_or("no lamp")?;
    for lamp in lamps {
        lamp.stop().await?;
    }
    let (_socket, address) = silent().await?;
    let (folder, network) = house.stop().await?;
    let last_place = last.address()?;
    for there in all {
        if there.addresses != [last_place] {
            network.announce(Kind::Member, elsewhere(there, address));
        }
    }
    let _house = House::again(folder, network).await?;
    let begin = Instant::now();
    until(|| last.is_watched()).await?;
    assert!(begin.elapsed() < Duration::from_secs(5));
    Ok(())
}

/// Somebody waits for a device to be added, and that has an end.
#[tokio::test]
async fn a_search_ends_whatever_is_announced() -> TestResult {
    let house = House::new().await?;
    let (_socket, address) = silent().await?;
    for number in 0..3 {
        let mut there = elsewhere(
            Announcement {
                instance: number.to_string(),
                addresses: Vec::new(),
                text: [].into(),
            },
            address,
        );
        let more = [("D", "3840"), ("CM", "1")];
        let more = more.map(|(name, value)| (name.to_owned(), value.to_owned()));
        there.text.extend(more);
        house.network.announce(Kind::Waiting, there);
    }
    let begin = Instant::now();
    assert!(house.matter.add(DIGITS).await.is_err());
    assert!(begin.elapsed() < Duration::from_secs(25));
    Ok(())
}

/// The lamp says where it is while it is looked for in wrong places.
#[tokio::test]
async fn what_is_announced_last_is_tried_next() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?.talkative()).await?;
    let there = members(&house).pop().ok_or("nobody is there")?;
    let memory = lamp.stop().await?;
    let mut sockets = Vec::new();
    for _ in 0..4 {
        sockets.push(silent().await?);
    }
    let addresses = sockets.iter().map(|(_, address)| *address).collect();
    house.network.announce(
        Kind::Member,
        Announcement {
            addresses,
            ..elsewhere(there, sockets[0].1)
        },
    );
    house.is(LAMP, "unavailable").await?;
    let lamp = Device::start(memory, &house.network).await?;
    let begin = Instant::now();
    until(|| lamp.is_watched()).await?;
    assert!(begin.elapsed() < Duration::from_secs(25));
    Ok(())
}

/// A device has a name for each home it is in, and a house has many devices.
#[tokio::test]
async fn devices_of_other_homes_take_no_room() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let (_socket, address) = silent().await?;
    let other = |number: u64| Announcement {
        instance: format!("{:016X}-{number:016X}", 7),
        addresses: vec![address],
        text: [].into(),
    };
    for number in 0..1100 {
        house.network.announce(Kind::Member, other(number));
    }
    assert_eq!(members(&house).len(), 1);
    let there = members(&house).pop().ok_or("nobody is there")?;
    house.network.is_gone(Kind::Member, &there.instance);
    let lamp = Device::start(lamp.stop().await?, &house.network).await?;
    until(|| lamp.is_watched()).await
}

/// Only the devices of the home are remembered, however many names there are.
#[tokio::test]
async fn names_nobody_has_added_take_no_room() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let (_socket, address) = silent().await?;
    let there = members(&house).pop().ok_or("nobody is there")?;
    let home = there.instance.split('-').next().ok_or("no home")?;
    for number in 0..1100 {
        let other = Announcement {
            instance: format!("{home}-{number:016X}"),
            addresses: vec![address],
            text: [].into(),
        };
        house.network.announce(Kind::Member, other);
    }
    assert_eq!(members(&house), std::slice::from_ref(&there));
    // Another one can still come, and one that goes is not remembered.
    let _other = Device::start(Memory::lamp()?, &house.network).await?;
    house.matter.add(DIGITS).await?;
    assert_eq!(members(&house).len(), 2);
    house.matter.remove(LAMP).await?;
    assert!(!lamp.is_member());
    let left = members(&house);
    assert_eq!(left.len(), 1);
    assert_ne!(left[0].instance, there.instance);
    house.network.announce(Kind::Member, there);
    assert_eq!(members(&house).len(), 1);
    // The same after a restart.
    let house = house.restart().await?;
    assert_eq!(members(&house).len(), 1);
    Ok(())
}

/// The lamp moves while it is called where it is not, and before anybody has
/// noticed that it has gone.
#[tokio::test]
async fn a_lamp_that_moves_is_called_there_at_once() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let there = members(&house).pop().ok_or("nobody is there")?;
    let mut sockets = Vec::new();
    for _ in 0..4 {
        sockets.push(silent().await?);
    }
    let addresses = sockets.iter().map(|(_, address)| *address).collect();
    house.network.announce(
        Kind::Member,
        Announcement {
            addresses,
            ..elsewhere(there, sockets[0].1)
        },
    );
    let mut bytes = [0; 2048];
    let calls = async {
        let all = sockets.iter().map(|(socket, _)| socket);
        for socket in all {
            if tokio::time::timeout(Duration::from_secs(2), socket.recv_from(&mut bytes))
                .await
                .is_ok()
            {
                return true;
            }
        }
        false
    };
    assert!(calls.await, "nobody has called there");
    let lamp = Device::start(lamp.stop().await?, &house.network).await?;
    let begin = Instant::now();
    until(|| lamp.is_watched()).await?;
    assert!(begin.elapsed() < Duration::from_secs(5));
    Ok(())
}
