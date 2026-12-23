// SPDX-License-Identifier: Apache-2.0
//! A hub and a device that are two computers for the system: network
//! namespaces of Linux, with a cable between them. This is where the ports and
//! the choice of the networks are the real ones, and where a cable can be
//! pulled.
//!
//! The test starts itself again inside a namespace of its own. That needs
//! `unshare` and `ip` and the right to use them; where one is missing the test
//! says so and is over.

use super::devices::Announcers;
use super::finding::not_here;
use super::{change, list};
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
        .args(["--exact", "--nocapture", &format!("tests::namespaces::{name}")])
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
            .args(["ip", "link", "add", "a", "type", "veth", "peer", "name", "b"])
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
        sticks: None,
        ..Config::new(folder.join("data"))
    })?;
    while finder.troubles() != [Trouble::NoNetwork] {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Somebody plugs in the cable. `docker0` is the network of containers.
    ip("link add home0 type veth peer name device0")?;
    ip("link add docker0 type veth peer name device1")?;
    let mut device = inside("the_device", &["--net"], &folder)?;
    while !folder.join("ready").exists() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    for (name, address) in [("home0", "192.0.2.1/24"), ("docker0", "198.51.100.1/24")] {
        let other = name.replace("home", "device").replace("docker0", "device1");
        ip(&format!("link set {other} netns {}", device.id()))?;
        ip(&format!("addr add {address} dev {name}"))?;
        ip(&format!("link set {name} up"))?;
    }
    let (_, mut changes) = finder.watch();
    let found = list(&finder, |list| !list.is_empty()).await?;
    assert_eq!(found[0].name.as_deref(), Some("Shelf"));
    assert_eq!(found[0].place, Place::Network(vec!["192.0.2.9:80".parse()?]));
    assert_eq!(finder.troubles(), []);

    // The cable is out for a moment: nothing is lost.
    ip("link set home0 down")?;
    while finder.troubles() != [Trouble::NoNetwork] {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    ip("link set home0 up")?;
    while !finder.troubles().is_empty() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(finder.list().len(), 1);
    std::fs::write(folder.join("goodbye"), "")?;
    change(&mut changes, |change| matches!(change, Change::Gone(_))).await?;
    // What is in the network of the containers was never there.
    assert_eq!(finder.list(), []);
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
        while ip(&format!("addr add {address}/24 dev {name}")).is_err() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        ip(&format!("link set {name} up"))?;
        let answer = Answer::new("_wled._tcp.local", strip, &format!("{strip}.local"), 80)
            .address(&address.to_string());
        let announcers = Announcers::start_at(address, Ports::default(), vec![answer.clone()])?;
        devices.push((announcers, answer));
    }
    loop {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if folder.join("goodbye").exists() {
            for (announcers, answer) in &devices {
                announcers.say(&answer.goodbye().bytes()).await?;
            }
        }
    }
}
