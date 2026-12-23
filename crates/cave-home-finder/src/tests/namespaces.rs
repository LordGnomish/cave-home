// SPDX-License-Identifier: Apache-2.0
//! A hub and a device that are two computers for the system: network
//! namespaces of Linux, with a cable between them. This is where the ports and
//! the choice of the networks are the real ones, and where a cable can be
//! pulled.
//!
//! The test starts itself again inside a namespace of its own. That needs
//! `unshare` and `ip` and the right to use them; where one is missing the test
//! says so and is over.

use super::devices::{Announcers, Neighbour, Page, listen};
use super::finding::not_here;
use super::{PATIENCE, change, list, until};
use crate::testing::{Answer, Folder, TestResult};
use crate::{Change, Config, Finder, Place, Ports, Trouble};
use std::io;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// The folder that both have in common. Its presence says that this is one of
/// the two inside.
const FOLDER: &str = "CAVE_HOME_FINDER_NAMESPACE";

fn ip(arguments: &str) -> io::Result<()> {
    let status = Command::new("ip").args(arguments.split(' ')).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("ip {arguments}")))
    }
}

/// Run the test `name` of this program in a namespace of its own.
fn inside(name: &str, options: &[&str], folder: &Path) -> io::Result<Child> {
    Command::new("unshare")
        .args(options)
        .arg(std::env::current_exe()?)
        .args([
            "--exact",
            "--nocapture",
            &format!("tests::namespaces::{name}"),
        ])
        .env(FOLDER, folder)
        .stdout(Stdio::null())
        .spawn()
}

fn common_folder() -> Option<PathBuf> {
    std::env::var_os(FOLDER).map(PathBuf::from)
}

/// Options with which `unshare` works here, or none.
fn way_in() -> Option<&'static [&'static str]> {
    let ways: [&[&str]; 2] = [&["--net"], &["--net", "--map-root-user"]];
    ways.into_iter().find(|options| {
        // The script makes a cable, as the test does.
        let works = Command::new("unshare")
            .args(*options)
            .args(["ip", "link", "add", "name", "end0", "type", "veth"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        works.is_ok_and(|status| status.success())
    })
}

#[test]
fn a_hub_and_a_device_on_two_computers() -> TestResult {
    let Some(way_in) = way_in() else {
        return Ok(not_here("two computers with a cable between them")?);
    };
    let folder = Folder::new()?;
    let status = inside("the_hub", way_in, folder.path())?.wait()?;
    assert!(status.success());
    // A program without a test of that name would be a success as well.
    assert!(folder.path().join("done").exists());
    Ok(())
}

#[tokio::test]
async fn the_hub() -> TestResult {
    let Some(folder) = common_folder() else {
        return Ok(());
    };
    let finder = Finder::start(Config {
        settle: Duration::from_millis(300),
        away: Duration::from_secs(9),
        sticks: None,
        ..Config::new(folder.join("data"))
    })?;
    until(|| finder.troubles() == [Trouble::NoNetwork]).await?;
    // Somebody plugs in the cable. `docker0` is the network of containers.
    ip("link add name home0 type veth peer name device0")?;
    ip("link add name docker0 type veth peer name device1")?;
    let mut device = inside("the_device", &["--net"], &folder)?;
    until(|| folder.join("ready").exists()).await?;
    for (name, address) in [("home0", "192.0.2.1/24"), ("docker0", "198.51.100.1/24")] {
        let other = name.replace("home", "device").replace("docker0", "device1");
        ip(&format!("link set {other} netns {}", device.id()))?;
        ip(&format!("addr add {address} dev {name}"))?;
        ip(&format!("link set {name} up"))?;
    }
    // Another program listens to the containers. What it hears is not for the
    // finder.
    let containers = Ipv4Addr::new(198, 51, 100, 1);
    let other = listen(Ipv4Addr::new(224, 0, 0, 251), containers, 5353)?;
    let (_, mut changes) = finder.watch();
    let found = list(&finder, |list| list.len() == 3).await?;
    let place = |name: &str| {
        let device = found.iter().find(|one| one.name.as_deref() == Some(name));
        device.map(|one| one.place.clone())
    };
    let strip = Place::Network(vec!["192.0.2.9:80".parse()?]);
    assert_eq!(place("Shelf"), Some(strip));
    let gateway = Place::Network(vec!["192.0.2.9:3671".parse()?]);
    assert_eq!(place("Near"), Some(gateway));
    assert!(place("Box").is_some());
    assert_eq!(finder.troubles(), []);

    let mut buffer = [0; 9000];
    loop {
        let (length, _) = tokio::time::timeout(PATIENCE, other.recv_from(&mut buffer)).await??;
        let heard = String::from_utf8_lossy(&buffer[..length]);
        if heard.contains("Container") {
            break;
        }
    }

    // The cable is out for a moment: nothing is lost.
    ip("link set home0 down")?;
    until(|| finder.troubles() == [Trouble::NoNetwork]).await?;
    ip("link set home0 up")?;
    until(|| finder.troubles().is_empty()).await?;
    assert_eq!(finder.list().len(), 3);
    std::fs::write(folder.join("goodbye"), "")?;
    change(&mut changes, |change| matches!(change, Change::Gone(_))).await?;
    // What is in the network of the containers was never there, and neither
    // was the gateway that answers from a network the hub is not in.
    let names: Vec<_> = finder.list().into_iter().map(|one| one.name).collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(!names.contains(&Some("Far".to_owned())));

    // The strip is back, and then the cable is out for good.
    std::fs::remove_file(folder.join("goodbye"))?;
    list(&finder, |list| list.len() == 3).await?;
    ip("link del home0")?;
    list(&finder, <[_]>::is_empty).await?;
    finder.stop().await;
    device.kill()?;
    device.wait()?;
    std::fs::write(folder.join("done"), "")?;
    Ok(())
}

#[tokio::test]
async fn the_device() -> TestResult {
    let Some(folder) = common_folder() else {
        return Ok(());
    };
    std::fs::write(folder.join("ready"), "")?;
    let mut devices = Vec::new();
    for (name, address, strip) in [
        ("device0", Ipv4Addr::new(192, 0, 2, 9), "Shelf"),
        ("device1", Ipv4Addr::new(198, 51, 100, 9), "Container"),
    ] {
        while folder.exists() && ip(&format!("addr add {address}/24 dev {name}")).is_err() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        ip(&format!("link set {name} up"))?;
        let answer = Answer::new("_wled._tcp.local", strip, &format!("{strip}.local"), 80)
            .address(&address.to_string());
        let announcers = Announcers::start_at(address, Ports::default(), vec![answer.clone()])?;
        devices.push((announcers, answer));
    }
    // Two gateways, the second with an address of another network.
    ip("addr add 203.0.113.9/32 dev device0")?;
    let own = Ipv4Addr::new(192, 0, 2, 9);
    let gateway = |address, number, name| {
        let answer = crate::knx::tests::answer(3671, [0, 0xfa, 0, 0, 0, number], name);
        Neighbour::start_in(own, address, crate::knx::GROUP, move |question| {
            let is_search = question.get(..4) == Some(&[6, 16, 2, 1]);
            is_search.then(|| answer.clone())
        })
    };
    let _near = gateway(own, 1, "Near")?;
    let _far = gateway(Ipv4Addr::new(203, 0, 113, 9), 2, "Far")?;
    ip("addr add 192.0.2.10/24 dev device0")?;
    let router = Ipv4Addr::new(192, 0, 2, 10);
    let page = Page::start(
        router,
        "<root><device><deviceType>urn:schemas-upnp-org:device:InternetGatewayDevice:1\
         </deviceType><friendlyName>Box</friendlyName></device></root>",
    )
    .await?;
    let answer = format!(
        "HTTP/1.1 200 OK\r\nLOCATION: http://{}/\r\nUSN: uuid:1::upnp:rootdevice\r\n\r\n",
        page.place
    );
    let _router = Neighbour::start_in(own, router, crate::ssdp::GROUP, move |question| {
        let is_search = question.starts_with(b"M-SEARCH");
        is_search.then(|| answer.clone().into_bytes())
    })?;
    // The hub ends this program. If the hub has failed, the folder is gone.
    while folder.exists() {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let is_leaving = folder.join("goodbye").exists();
        for (announcers, answer) in &devices {
            if is_leaving {
                announcers.leave(&answer.name).await;
            } else {
                announcers.are_now(vec![answer.clone()]).await;
            }
        }
    }
    Ok(())
}
