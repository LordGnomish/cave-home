// SPDX-License-Identifier: Apache-2.0
//! What announces itself is found, and what goes is gone.

use super::devices::{Announcers, listen};
use super::{change, config, list, ports};
use crate::testing::{Answer, Folder, TestResult};
use crate::{Change, Finder, Found, Interfaces, Kind, Known, Place, Standing};
use std::io::Write as _;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

const SHELF: &str = "02005eaa0001";

fn wled(number: u32) -> Answer {
    let mac = format!("mac=02005e{number:06x}");
    let address = Ipv4Addr::from_bits(0x7f01_0000 + number);
    Answer::new(
        "_wled._tcp.local",
        &format!("Strip {number}"),
        &format!("wled-{number}.local"),
        80,
    )
    .txt(&[&mac])
    .address(&address.to_string())
}

fn shelf(address: &str) -> Answer {
    Answer::new("_wled._tcp.local", "Shelf", "shelf.local", 80)
        .txt(&["mac=02005eaa0001"])
        .address(address)
}

fn addresses(found: &Found) -> Vec<String> {
    match &found.place {
        Place::Network(addresses) => addresses.iter().map(ToString::to_string).collect(),
        Place::Stick(path) => vec![path.display().to_string()],
    }
}

#[tokio::test]
async fn a_strip_comes_and_says_goodbye() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let devices = Announcers::start(ports, vec![shelf("127.0.0.9")])?;
    let finder = Finder::start(config(&folder, ports))?;
    let (there, mut changes) = finder.watch();
    assert_eq!(there, []);
    let Change::Came(strip) = change(&mut changes, |_| true).await? else {
        return Err("it comes first".into());
    };
    assert_eq!((strip.kind, strip.unique_id.as_str()), (Kind::Wled, SHELF));
    assert_eq!(strip.name.as_deref(), Some("Shelf"));
    assert_eq!(addresses(&strip), ["127.0.0.9:80"]);
    assert!(strip.is_new());
    assert_eq!(finder.list(), std::slice::from_ref(&strip));

    devices.say(&shelf("127.0.0.9").goodbye().bytes()).await?;
    let gone = change(&mut changes, |_| true).await?;
    assert_eq!(gone, Change::Gone(strip));
    assert_eq!(finder.list(), []);
    finder.stop().await;
    assert_eq!(changes.next().await, None);
    Ok(())
}

#[tokio::test]
async fn a_strip_that_is_switched_on_later_is_found_without_a_question() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let devices = Announcers::start(ports, Vec::new())?;
    let finder = Finder::start(config(&folder, ports))?;
    while devices.questions().len() < 2 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    devices.say(&shelf("127.0.0.9").bytes()).await?;
    list(&finder, |list| list.len() == 1).await?;
    finder.stop().await;
    Ok(())
}

#[tokio::test]
async fn a_strip_that_only_gives_its_name_is_asked_for_the_rest() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let devices = Announcers::start(ports, Vec::new())?;
    let finder = Finder::start(config(&folder, ports))?;
    while devices.questions().is_empty() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    devices.are_now(vec![shelf("127.0.0.9")]).await?;
    devices.say(&shelf("127.0.0.9").only_pointer().bytes()).await?;
    list(&finder, |list| list.len() == 1).await?;
    finder.stop().await;
    Ok(())
}

#[tokio::test]
async fn a_strip_that_the_home_has_and_that_gets_another_address() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let devices = Announcers::start(ports, vec![shelf("127.0.0.9")])?;
    let mut config = config(&folder, ports);
    config.known = vec![Known {
        id: Some("02:00:5E:AA:00:01".to_owned()),
        addresses: vec!["127.0.0.9".parse()?],
        path: None,
    }];
    let finder = Finder::start(config)?;
    let (_, mut changes) = finder.watch();
    let Change::Came(strip) = change(&mut changes, |_| true).await? else {
        return Err("it comes first".into());
    };
    assert_eq!(strip.standing, Standing::AtHome);
    assert!(!strip.is_new());
    // What is said within a second belongs together, so wait for longer.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    devices.are_now(vec![shelf("127.0.0.77")]).await?;
    let moved = change(&mut changes, |change| matches!(change, Change::Moved { .. })).await?;
    let Change::Moved { found, from } = moved else {
        return Err("a move".into());
    };
    assert_eq!(addresses(&found), ["127.0.0.77:80"]);
    assert_eq!(from, ["127.0.0.9".parse::<std::net::IpAddr>()?]);
    finder.stop().await;
    Ok(())
}

#[tokio::test]
async fn a_hundred_devices_at_once() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let devices = Announcers::start(ports, (1..=100).map(wled).collect())?;
    let finder = Finder::start(config(&folder, ports))?;
    let (_, mut changes) = finder.watch();
    let found = list(&finder, |list| list.len() == 100).await?;
    assert!(found.iter().all(Found::is_new));
    for _ in 0..100 {
        let next = change(&mut changes, |_| true).await?;
        assert!(matches!(next, Change::Came(_)), "each comes once: {next:?}");
    }
    assert!(devices.questions().len() < 20, "{}", devices.questions().len());
    finder.stop().await;
    Ok(())
}

#[tokio::test]
async fn two_hubs_in_one_house_find_the_same() -> TestResult {
    let ports = ports()?;
    let devices = Announcers::start(ports, (1..=10).map(wled).collect())?;
    let (one, two) = (Folder::new()?, Folder::new()?);
    let one = Finder::start(config(&one, ports))?;
    let two = Finder::start(config(&two, ports))?;
    let first = list(&one, |list| list.len() == 10).await?;
    let second = list(&two, |list| list.len() == 10).await?;
    let ids = |list: &[Found]| {
        let mut ids: Vec<_> = list.iter().map(|one| one.id.clone()).collect();
        ids.sort();
        ids
    };
    assert_eq!(ids(&first), ids(&second));
    one.stop().await;
    // The other one goes on.
    devices.say(&wled(1).goodbye().bytes()).await?;
    list(&two, |list| list.len() == 9).await?;
    two.stop().await;
    Ok(())
}

#[tokio::test]
async fn another_program_at_the_same_port_keeps_what_is_sent_to_it() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let other = listen(Ipv4Addr::new(224, 0, 0, 251), Ipv4Addr::LOCALHOST, ports.mdns)?;
    let finder = Finder::start(config(&folder, ports))?;
    let mut buffer = [0; 9000];
    // It hears the first question, so the finder is there.
    other.recv_from(&mut buffer).await?;
    let sender = tokio::net::UdpSocket::bind("127.0.0.1:0").await?;
    let target = SocketAddr::from((Ipv4Addr::LOCALHOST, ports.mdns));
    for number in 0..20_u8 {
        sender.send_to(&[number], target).await?;
    }
    let mut heard = Vec::new();
    while heard.len() < 20 {
        let next = tokio::time::timeout(super::PATIENCE, other.recv_from(&mut buffer));
        let (length, from) = next.await??;
        if from == sender.local_addr()? {
            assert_eq!(length, 1);
            heard.push(buffer[0]);
        }
    }
    assert_eq!(heard, (0..20).collect::<Vec<u8>>());
    finder.stop().await;
    Ok(())
}

#[tokio::test]
async fn an_answer_from_another_port_does_not_count() -> TestResult {
    // RFC 6762, 6: a real one comes from the port of mDNS.
    let (folder, ports) = (Folder::new()?, ports()?);
    let devices = Announcers::start(ports, Vec::new())?;
    let finder = Finder::start(config(&folder, ports))?;
    while devices.questions().is_empty() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let other = listen(Ipv4Addr::new(224, 0, 0, 251), Ipv4Addr::LOCALHOST, 0)?;
    let target = SocketAddr::from((Ipv4Addr::new(224, 0, 0, 251), ports.mdns));
    other.send_to(&shelf("127.0.0.9").bytes(), target).await?;
    devices.say(&wled(1).bytes()).await?;
    let found = list(&finder, |list| !list.is_empty()).await?;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name.as_deref(), Some("Strip 1"));
    finder.stop().await;
    Ok(())
}

#[tokio::test]
async fn messages_that_are_broken_or_too_large_change_nothing() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let devices = Announcers::start(ports, vec![shelf("127.0.0.9")])?;
    let finder = Finder::start(config(&folder, ports))?;
    list(&finder, |list| list.len() == 1).await?;
    // Its goodbye, with more behind it than a message can have.
    let mut large = shelf("127.0.0.9").goodbye().bytes();
    large.resize(9001, 0);
    devices.say(&large).await?;
    for length in 0..30 {
        devices.say(&vec![0xc0; length]).await?;
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(finder.list().len(), 1);
    finder.stop().await;
    Ok(())
}

#[tokio::test]
async fn after_the_stop_nothing_is_asked_any_more() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let devices = Announcers::start(ports, Vec::new())?;
    let finder = Finder::start(config(&folder, ports))?;
    while devices.questions().is_empty() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    finder.stop().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let asked = devices.questions().len();
    tokio::time::sleep(Duration::from_millis(3500)).await;
    assert_eq!(devices.questions().len(), asked);
    Ok(())
}

#[tokio::test]
async fn looking_again_asks_at_once() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let devices = Announcers::start(ports, Vec::new())?;
    let finder = Finder::start(config(&folder, ports))?;
    while devices.questions().len() < 3 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The next one would be in four seconds.
    finder.look_again();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(devices.questions().len() >= 4);
    finder.stop().await;
    Ok(())
}

/// Says to the person at the test what could not be tried on this computer.
pub fn not_here(what: &str) -> std::io::Result<()> {
    // Written past the test runner, which only shows what failing tests print.
    writeln!(std::io::stderr(), "not tried on this computer: {what}")
}

#[tokio::test]
async fn devices_with_only_ipv6_are_found() -> TestResult {
    use socket2::{Domain, Protocol, SockAddr, Socket, Type};
    use std::net::{Ipv6Addr, SocketAddrV6};
    let (folder, ports) = (Folder::new()?, ports()?);
    let links = crate::net::links(&Interfaces::Only(vec!["lo".to_owned(), "lo0".to_owned()]))?;
    let Some(link) = links
        .into_iter()
        .find(|link| link.nets.iter().any(|net| net.address.is_ipv6()))
    else {
        return Ok(not_here("IPv6")?);
    };
    let group = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 0xfb);
    let socket = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_only_v6(true)?;
    socket.set_reuse_address(true)?;
    #[cfg(not(target_os = "linux"))]
    socket.set_reuse_port(true)?;
    socket.bind(&SockAddr::from(SocketAddrV6::new(
        Ipv6Addr::UNSPECIFIED,
        ports.mdns,
        0,
        0,
    )))?;
    socket.set_multicast_if_v6(link.number)?;
    let target = SockAddr::from(SocketAddrV6::new(group, ports.mdns, 0, link.number));
    let strip = shelf("::1").bytes();
    if socket.send_to(&strip, &target).is_err() {
        return Ok(not_here("multicast over IPv6")?);
    }
    let finder = Finder::start(config(&folder, ports))?;
    let found = async {
        while finder.list().is_empty() {
            socket.send_to(&strip, &target)?;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        std::io::Result::Ok(())
    };
    tokio::time::timeout(super::PATIENCE, found).await??;
    assert_eq!(addresses(&finder.list()[0]), ["[::1]:80"]);
    finder.stop().await;
    Ok(())
}
