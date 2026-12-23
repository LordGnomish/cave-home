// SPDX-License-Identifier: Apache-2.0
//! Devices that only answer when somebody searches: SSDP, KNX, `UniFi`, and
//! sticks.

use super::devices::{Announcers, Neighbour, Page, listen};
use super::{change, config, list, ports};
use crate::testing::{Answer, Folder, TestResult};
use crate::{Change, Finder, Kind, Place, Ports, StickPlaces};
use std::net::{Ipv4Addr, SocketAddrV4};

const BRIDGE: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 20);

const DESCRIPTION: &str = "<root xmlns=\"urn:schemas-upnp-org:device-1-0\"><device>\
    <deviceType>urn:schemas-upnp-org:device:Basic:1</deviceType>\
    <friendlyName>Hue Bridge</friendlyName><manufacturer>Signify</manufacturer>\
    <modelName>Philips hue bridge 2015</modelName><modelNumber>BSB002</modelNumber>\
    <serialNumber>02005eaa0020</serialNumber></device></root>";

fn ssdp(ports: Ports) -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), ports.ssdp)
}

fn says(page: &Page) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=100\r\nLOCATION: http://{}/description.xml\r\n\
         ST: upnp:rootdevice\r\nUSN: uuid:0a000000-0000-4000-8000-02005eaa0020::upnp:rootdevice\
         \r\n\r\n",
        page.place
    )
}

#[tokio::test]
async fn a_hue_bridge_that_answers_in_three_ways_is_one_device() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let page = Page::start(BRIDGE, DESCRIPTION).await?;
    let answer = says(&page).into_bytes();
    let _bridge = Neighbour::start(BRIDGE, ssdp(ports), move |question| {
        question.starts_with(b"M-SEARCH").then(|| answer.clone())
    })?;
    // It would answer here as well, and nobody has a reason to ask.
    let other = Page::start(BRIDGE, "").await?;
    let hue = Answer::new("_hue._tcp.local", "Hall", "hue.local", 443)
        .txt(&["bridgeid=02005efffeaa0020", "modelid=BSB002"])
        .address("127.0.0.20");
    let port = other.place.port();
    let accessory = Answer::new("_hap._tcp.local", "Hue HK", "hue.local", port)
        .txt(&["id=11:22:33:44:55:66", "md=BSB002", "sf=1"])
        .address("127.0.0.20");
    let _devices = Announcers::start(ports, vec![hue, accessory])?;
    let finder = Finder::start(config(&folder, ports))?;
    let is_done = |list: &[crate::Found]| {
        list.iter().any(|one| one.also == [Kind::HomeKit]) && !page.visits.lock().is_empty()
    };
    let found = list(&finder, is_done).await?;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].kind, Kind::HueBridge);
    assert_eq!(found[0].unique_id, "02005efffeaa0020");
    assert_eq!(
        found[0].place,
        Place::Network(vec!["127.0.0.20:443".parse()?])
    );
    finder.stop().await;
    assert_eq!(*page.visits.lock(), ["GET /description.xml HTTP/1.1"]);
    assert_eq!(*other.visits.lock(), [""; 0], "nobody has connected to it");
    Ok(())
}

#[tokio::test]
async fn a_bridge_is_found_by_its_description_alone_and_leaves_with_a_goodbye() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let page = Page::start(BRIDGE, DESCRIPTION).await?;
    let finder = Finder::start(config(&folder, ports))?;
    let (_, mut changes) = finder.watch();
    // It announces itself, as a device does when it gets its power.
    let mouth = std::net::UdpSocket::bind((BRIDGE, 0))?;
    let announce = |what: &str| {
        let text = says(&page)
            .replace("HTTP/1.1 200 OK", "NOTIFY * HTTP/1.1")
            .replace(
                "ST: upnp:rootdevice",
                &format!("NT: upnp:rootdevice\r\nNTS: ssdp:{what}"),
            );
        mouth.send_to(text.as_bytes(), ssdp(ports))
    };
    while finder.list().is_empty() {
        announce("alive")?;
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let came = change(&mut changes, |_| true).await?;
    assert!(
        matches!(&came, Change::Came(one) if one.kind == Kind::HueBridge),
        "{came:?}"
    );
    announce("byebye")?;
    let gone = change(&mut changes, |_| true).await?;
    assert!(
        matches!(&gone, Change::Gone(one) if one.kind == Kind::HueBridge),
        "{gone:?}"
    );
    finder.stop().await;
    Ok(())
}

#[tokio::test]
async fn a_knx_gateway_and_a_doorbell_answer() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let group = SocketAddrV4::new(Ipv4Addr::new(224, 0, 23, 12), ports.knx);
    let _gateway = Neighbour::start(Ipv4Addr::new(127, 0, 0, 30), group, |question| {
        let is_search = question.get(..4) == Some(&[6, 16, 2, 1]);
        is_search.then(|| crate::knx::tests::answer(3671, [0, 0xfa, 1, 2, 3, 4], "Office"))
    })?;
    let group = SocketAddrV4::new(Ipv4Addr::new(233, 89, 188, 1), ports.unifi);
    let _doorbell = Neighbour::start(Ipv4Addr::new(127, 0, 0, 31), group, |question| {
        let fields: [(u8, &[u8]); 3] = [
            (1, &[2, 0, 0x5e, 0xaa, 0, 0x40]),
            (11, b"Front door"),
            (12, b"UVC G4 Doorbell"),
        ];
        (question == [1, 0, 0, 0]).then(|| crate::unifi::tests::answer([1, 0], &fields))
    })?;
    let finder = Finder::start(config(&folder, ports))?;
    let mut found = list(&finder, |list| list.len() == 2).await?;
    found.sort_by_key(|one| one.kind);
    assert_eq!(found[0].kind, Kind::KnxGateway);
    assert_eq!(
        found[0].place,
        Place::Network(vec!["127.0.0.30:3671".parse()?])
    );
    assert_eq!(found[1].kind, Kind::UnifiDoorbell);
    assert_eq!(found[1].name.as_deref(), Some("Front door"));
    finder.stop().await;
    Ok(())
}

#[tokio::test]
async fn one_address_has_ten_gateways_at_most() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let group = SocketAddrV4::new(Ipv4Addr::new(224, 0, 23, 12), ports.knx);
    let finder = Finder::start(config(&folder, ports))?;
    // It answers with another serial number each time, and is asked often.
    let count = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
    let number = std::sync::Arc::clone(&count);
    let _gateway = Neighbour::start(Ipv4Addr::new(127, 0, 0, 30), group, move |_| {
        let number = number.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Some(crate::knx::tests::answer(
            3671,
            [0, 0xfa, 0, 0, 0, number],
            "Office",
        ))
    })?;
    super::until(|| {
        finder.look_again();
        count.load(std::sync::atomic::Ordering::SeqCst) >= 15
    })
    .await?;
    list(&finder, |list| list.len() == 10).await?;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert_eq!(finder.list().len(), 10);
    finder.stop().await;
    Ok(())
}

#[tokio::test]
async fn the_searches_are_few() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let ears = listen(*ssdp(ports).ip(), Ipv4Addr::LOCALHOST, ports.ssdp)?;
    let finder = Finder::start(config(&folder, ports))?;
    let mut buffer = [0; 2048];
    let mut count = 0;
    let end = tokio::time::Instant::now() + std::time::Duration::from_secs(8);
    while let Ok(heard) = tokio::time::timeout_at(end, ears.recv_from(&mut buffer)).await {
        let (length, _) = heard?;
        assert!(buffer[..length].starts_with(b"M-SEARCH * HTTP/1.1\r\n"));
        count += 1;
    }
    // At once and after three seconds; the next one is six seconds later.
    assert_eq!(count, 2);
    finder.stop().await;
    Ok(())
}

#[tokio::test]
async fn a_stick_is_there_as_long_as_it_is_plugged_in() -> TestResult {
    let (folder, ports) = (Folder::new()?, ports()?);
    let computer = Folder::new()?;
    let mut config = config(&folder, ports);
    config.sticks = Some(StickPlaces {
        ports: computer.path().join("sys/class/tty"),
        files: computer.path().join("dev"),
    });
    let finder = Finder::start(config)?;
    crate::sticks::tests::plug_in(&computer, "ttyUSB0", "SONOFF ZWave Dongle", Some("usb-1"))?;
    let found = list(&finder, |list| list.len() == 1).await?;
    assert_eq!(found[0].kind, Kind::ZWaveStick);
    let path = computer.path().join("dev/serial/by-id/usb-1");
    assert_eq!(found[0].place, Place::Stick(path));
    std::fs::remove_dir_all(computer.path().join("sys"))?;
    std::fs::remove_dir_all(computer.path().join("dev"))?;
    list(&finder, <[_]>::is_empty).await?;
    finder.stop().await;
    Ok(())
}
