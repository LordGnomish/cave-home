// SPDX-License-Identifier: Apache-2.0
//! How many connections there may be, altogether and from one address, and what
//! the ones above that are told.

use super::{Device, Home, PINGREQ, TestError, TestResult, VERSIONS, Version, log, open_broker};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{
    DEFAULT_MAX_CONNECTIONS, DEFAULT_MAX_CONNECTIONS_PER_ADDRESS, Server,
};
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use tokio::io::BufReader;
use tokio::net::TcpSocket;

fn server() -> Server {
    Server::new(open_broker())
}

/// A network connection to `server` from another address of the loopback
/// network, on which nothing has been sent.
async fn from(address: [u8; 4], server: SocketAddr) -> Result<Device, TestError> {
    let socket = TcpSocket::new_v4()?;
    socket.bind(SocketAddr::new(IpAddr::from(address), 0))?;
    let stream = socket.connect(server).await?;
    stream.set_nodelay(true)?;
    Ok(Device(BufReader::new(stream)))
}

const HERE: [u8; 4] = [127, 0, 0, 1];
const THERE: [u8; 4] = [127, 0, 0, 2];

/// Reason Code of the CONNACK that answers `client_id`, `None` when the
/// connection is closed without one.
async fn answer(
    mut device: Device,
    version: Version,
    client_id: &str,
) -> Result<(Device, Option<u8>), TestError> {
    device.send(&version.connect(client_id)).await?;
    let connack = device.next().await?;
    let code = connack.and_then(|connack| connack.get(3).copied());
    Ok((device, code))
}

/// 0x89, Server busy (5.0 §3.2.2.2); 3.1.1 has 0x03, Server unavailable
/// (§3.2.2.3).
const fn busy(version: Version) -> u8 {
    match version {
        Version::V5 => 0x89,
        Version::V311 => 0x03,
    }
}

/// 0x97, Quota exceeded: it is about this client's address and will not be
/// better for waiting.
const fn too_many_from_there(version: Version) -> u8 {
    match version {
        Version::V5 => 0x97,
        Version::V311 => 0x03,
    }
}

#[tokio::test]
async fn the_defaults() {
    let server = server();
    assert_eq!(server.max_connections(), DEFAULT_MAX_CONNECTIONS);
    assert_eq!(server.max_connections(), 512);
    let per_address = server.max_connections_per_address();
    assert_eq!(per_address, DEFAULT_MAX_CONNECTIONS_PER_ADDRESS);
    assert_eq!(per_address, 256);
    let server = server.with_max_connections(0);
    let server = server.with_max_connections_per_address(0);
    assert_eq!(server.max_connections(), 1);
    assert_eq!(server.max_connections_per_address(), 1);
}

#[tokio::test]
async fn a_device_too_many_is_told_so_and_the_others_stay() -> TestResult {
    for version in VERSIONS {
        let home = Home::of(server().with_max_connections(3)).await?;
        let mut there = Vec::new();
        for (client_id, address) in [("a", HERE), ("b", THERE), ("c", HERE)] {
            let device = from(address, home.address).await?;
            let (device, code) = answer(device, version, client_id).await?;
            assert_eq!(code, Some(0), "{client_id}");
            there.push(device);
        }
        for address in [HERE, THERE] {
            let device = from(address, home.address).await?;
            let (mut device, code) = answer(device, version, "d").await?;
            assert_eq!(code, Some(busy(version)));
            assert_eq!(device.next().await?, None);
        }
        for device in &mut there {
            device.expect_nothing().await?;
        }
        // One leaves, and there is room. That the socket is closed is all the
        // client sees of it, and the server is done a moment later.
        there.remove(0).lost().await?;
        super::within("room for another one", async {
            loop {
                let device = from(HERE, home.address).await?;
                let (device, code) = answer(device, version, "d").await?;
                if code == Some(0) {
                    return Ok::<_, TestError>(device);
                }
            }
        })
        .await??;
    }
    Ok(())
}

#[tokio::test]
async fn one_address_does_not_take_all_the_room() -> TestResult {
    for version in VERSIONS {
        let server = server().with_max_connections(10);
        let home = Home::of(server.with_max_connections_per_address(2)).await?;
        let mut there = Vec::new();
        for (client_id, address, expected) in [
            ("a", HERE, Some(0)),
            ("b", HERE, Some(0)),
            ("c", HERE, Some(too_many_from_there(version))),
            ("d", THERE, Some(0)),
            ("e", HERE, Some(too_many_from_there(version))),
        ] {
            let device = from(address, home.address).await?;
            let (device, code) = answer(device, version, client_id).await?;
            assert_eq!(code, expected, "{version:?} {client_id}");
            if code == Some(0) {
                there.push(device);
            }
        }
        for device in &mut there {
            device.expect_nothing().await?;
        }
    }
    Ok(())
}

/// The connection of a device was lost, and the server has not noticed. When it
/// connects again it takes the place of that one, and is one more only for a
/// moment.
#[tokio::test]
async fn a_device_that_comes_back_finds_its_place() -> TestResult {
    for version in VERSIONS {
        let home = Home::of(server().with_max_connections(2)).await?;
        let mut before = Vec::new();
        for client_id in ["a", "b"] {
            let device = from(HERE, home.address).await?;
            before.push(answer(device, version, client_id).await?.0);
        }
        let device = from(HERE, home.address).await?;
        let (mut device, code) = answer(device, version, "a").await?;
        assert_eq!(code, Some(0), "{version:?}");
        device.expect_nothing().await?;
        // The other one is where it was.
        for device in &mut before[1..] {
            device.expect_nothing().await?;
        }
    }
    Ok(())
}

/// Connections that say nothing take room as well, and only so many of those
/// that are above the limit are waited for: the next ones are closed at once.
#[tokio::test]
async fn silent_connections_are_counted() -> TestResult {
    // Nobody is closed for having said nothing.
    let server = server().with_connect_timeout(Duration::from_secs(24 * 3600));
    let home = Home::of(server.with_max_connections(2)).await?;
    let mut silent = Vec::new();
    for _ in 0..2 + 32 {
        silent.push(from(HERE, home.address).await?);
    }
    let mut one_more = from(HERE, home.address).await?;
    assert_eq!(one_more.next().await?, None);
    drop(silent);
    // They are gone, and so is what they took.
    super::within("room again", async {
        loop {
            let device = from(HERE, home.address).await?;
            if let Ok((_, Some(0))) = answer(device, Version::V5, "a").await {
                return Ok::<_, TestError>(());
            }
        }
    })
    .await?
}

/// One line, and not one for each device that is turned away.
#[tokio::test]
async fn the_log_says_that_there_are_too_many() -> TestResult {
    let text = "WARN as many devices are connected as your home takes: \
                others are turned away until some leave limit=";
    let log = log::installed();
    let home = Home::of(server().with_max_connections(5)).await?;
    let mut there = Vec::new();
    for number in 0..9 {
        let device = from(HERE, home.address).await?;
        there.push(
            answer(device, Version::V5, &format!("app-{number}"))
                .await?
                .0,
        );
    }
    assert_eq!(log.lines(&format!("{text}5")).len(), 1);
    let home = Home::of(server().with_max_connections_per_address(4)).await?;
    for number in 0..9 {
        let device = from(HERE, home.address).await?;
        there.push(
            answer(device, Version::V5, &format!("app-{number}"))
                .await?
                .0,
        );
    }
    let text = "WARN as many devices are connected from one address as your home takes: \
                others from there are turned away until some leave address=127.0.0.1 limit=4";
    assert_eq!(log.lines(text).len(), 1);
    assert_eq!(there.len(), 18);
    Ok(())
}

/// The numbers of the other two limits come from the server as well: 5.0 §3.9.3
/// and 3.1.1 §3.9.3 for a subscription too many, 5.0 §3.3.4 for a message at
/// `QoS` 2 too many. 3.1.1 has nothing to say the second with (§4.8).
#[tokio::test]
async fn subscriptions_and_unreleased_messages_are_limited() -> TestResult {
    for version in VERSIONS {
        let server = server().with_max_subscriptions(1).with_receive_maximum(1);
        assert_eq!(
            (server.max_subscriptions(), server.receive_maximum()),
            (1, 1)
        );
        let home = Home::of(server).await?;
        let device = from(HERE, home.address).await?;
        let mut device = answer(device, version, "app").await?.0;
        device.subscribe(version, "a", 1).await?;
        let (subscribe, _) = version.subscribe("b", 1);
        device.send(&subscribe).await?;
        let refused: &[u8] = match version {
            Version::V5 => &[0x90, 4, 0, 1, 0, 0x97],
            Version::V311 => &[0x90, 3, 0, 1, 0x80],
        };
        device.expect(refused).await?;
        device
            .send(&version.publish(super::QOS_2, "b", Some(1), b"1"))
            .await?;
        assert!(device.next().await?.is_some());
        device
            .send(&version.publish(super::QOS_2, "b", Some(2), b"1"))
            .await?;
        if version == Version::V5 {
            device.expect(&[0xe0, 2, 0x93, 0]).await?;
        }
        assert_eq!(device.next().await?, None);
    }
    Ok(())
}

/// 5.0 §3.2.2.3.3: Receive Maximum (0x21), behind the Maximum Packet Size of 8
/// MiB (0x27). "If the Receive Maximum value is absent, then its value defaults to
/// 65,535."
#[tokio::test]
async fn a_client_is_told_how_many_messages_it_may_leave_unreleased() -> TestResult {
    for (receive_maximum, told) in [
        (None, &[][..]),
        (Some(1000), &[0x21, 0x03, 0xe8]),
        (Some(7), &[0x21, 0x00, 0x07]),
        // 0 would be a Protocol Error.
        (Some(0), &[0x21, 0x00, 0x01]),
        (Some(u16::MAX), &[]),
    ] {
        let mut server = server();
        if let Some(count) = receive_maximum {
            server = server.with_receive_maximum(count);
        }
        let home = Home::of(server).await?;
        for version in VERSIONS {
            let mut device = from(HERE, home.address).await?;
            device
                .send(&version.connect(&format!("{version:?}")))
                .await?;
            let properties = [&[0x27, 0x00, 0x80, 0x00, 0x00][..], told].concat();
            let expected = match version {
                Version::V5 => {
                    let length = u8::try_from(properties.len())?;
                    [&[0x20, length + 3, 0, 0, length][..], &properties].concat()
                }
                Version::V311 => vec![0x20, 2, 0, 0],
            };
            device.expect(&expected).await?;
        }
    }
    Ok(())
}

/// 3.1.1 has no DISCONNECT from the server, and a client that is served is not
/// touched by any of this.
#[tokio::test]
async fn the_connections_of_a_home_are_no_concern_of_these_limits() -> TestResult {
    let home = Home::new().await?;
    let mut devices = Vec::new();
    for number in 0..200 {
        let version = VERSIONS[number % 2];
        let device = from(HERE, home.address).await?;
        let (device, code) = answer(device, version, &format!("device-{number}")).await?;
        assert_eq!(code, Some(0));
        devices.push(device);
    }
    for device in &mut devices {
        device.send(&PINGREQ).await?;
        device.expect(&super::PINGRESP).await?;
    }
    Ok(())
}

/// The router starts again, and all devices of the home come back before the
/// server has noticed that they were gone. Each finds its own place, however many
/// they are, and there is no more room for others than before.
#[tokio::test]
async fn a_whole_home_that_comes_back_finds_its_places() -> TestResult {
    const DEVICES: usize = 64;
    for (altogether, per_address) in [(DEVICES, 2 * DEVICES), (2 * DEVICES, DEVICES)] {
        for version in VERSIONS {
            let server = server().with_max_connections(altogether);
            let home = Home::of(server.with_max_connections_per_address(per_address)).await?;
            let mut rounds = Vec::new();
            for round in 0..3 {
                let mut devices = Vec::new();
                for number in 0..DEVICES {
                    let device = from(HERE, home.address).await?;
                    let client_id = format!("device-{number}");
                    let (device, code) = answer(device, version, &client_id).await?;
                    assert_eq!(code, Some(0), "{version:?} {round} {number}");
                    devices.push(device);
                }
                // The connections before are still open on their side.
                rounds.push(devices);
            }
            for device in rounds.last_mut().ok_or("no devices")? {
                device.expect_nothing().await?;
            }
            let device = from(HERE, home.address).await?;
            let (_, code) = answer(device, version, "one-more").await?;
            assert!(code.is_some_and(|code| code != 0), "{version:?} {code:?}");
        }
    }
    Ok(())
}

/// A connection whose place another one has taken takes a while to close when
/// nobody reads from it. There are only so many of these at a time.
#[tokio::test]
async fn connections_that_are_being_closed_have_a_limit_as_well() -> TestResult {
    for (altogether, per_address) in [(1, 100), (100, 1)] {
        let server = server()
            .with_max_connections(altogether)
            .with_max_connections_per_address(per_address)
            .with_close_timeout(Duration::from_secs(24 * 3600));
        let home = Home::of(server).await?;
        // Far more than the system takes for a client that does not read.
        let publisher = home.hub.publisher();
        publisher
            .publish_retained("picture", vec![0x5a; 8_000_000], QoS::AtLeastOnce)
            .await?;
        let mut there = Vec::new();
        for _ in 0..50 {
            let device = from(HERE, home.address).await?;
            let Ok((mut device, Some(0))) = answer(device, Version::V5, "app").await else {
                break;
            };
            device.subscribe(Version::V5, "picture", 0).await?;
            there.push(device);
        }
        // Twice the limit, and those that are heard out.
        assert_eq!(there.len(), 2 + 32, "{altogether} {per_address}");
    }
    Ok(())
}
