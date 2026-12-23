// SPDX-License-Identifier: Apache-2.0
//! The network itself: formed once, the same after a restart, and open only
//! when somebody wants it to be.

use crate::support::{Scratch, TestResult, add, config, is_set_up, is_so, start, waiting};
use cave_home_zigbee::mesh::{
    DEVICES_FILE, Eui64, Kind, Mesh, MeshError, MeshEvent, MeshStatus, NETWORK_FILE, Port,
};
use cave_home_zigbee::pairing::InstallCode;
use cave_home_zigbee_stick::devices::Device;
use cave_home_zigbee_stick::stick::{Fault, Stick, WELL_KNOWN};
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

const LAMP: u64 = 0x0200_0000_0000_00a1;
const PLUG: u64 = 0x0200_0000_0000_00a2;

#[tokio::test]
async fn a_new_network_is_formed_once_and_kept() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    let expected = MeshStatus::Running {
        protocol: 14,
        // Where the stick hears the least.
        channel: 20,
    };
    assert_eq!(*mesh.status().borrow(), expected);
    let formed = stick.with(|world| world.network.clone());
    let network = formed.clone().ok_or("no network")?;
    assert_ne!(network.key, [0; 16]);
    assert_ne!(network.extended_pan_id, [0; 8]);
    assert_ne!(network.pan_id, 0xffff);
    assert_eq!(network.link_key, WELL_KNOWN);
    // The network key is there, a link key too, and it is never sent openly.
    assert_eq!(network.options, 0x0b04);
    stick.with(|world| {
        // Nobody joins, and who has been here may come back; each device gets
        // a key of its own, and none for talking to others.
        assert_eq!(world.policy[&0x00], 0x02);
        assert_eq!(world.policy[&0x05], 0x52);
        assert_eq!(world.policy[&0x06], 0x60);
        // Coming back with the key that everybody knows is not possible.
        assert_eq!(world.configuration[&0x38], 0);
        // The stick passes announcements on.
        assert_eq!(world.configuration[&0x2a], 1);
        // Endpoint 1, Home Automation.
        assert_eq!(world.endpoints[..3], [1, 0x04, 0x01]);
    });
    mesh.stop().await?;
    assert_eq!(*mesh.status().borrow(), MeshStatus::Stopped);

    let mesh = start(&stick, &scratch).await?;
    assert_eq!(stick.with(|world| world.network.clone()), formed);
    assert_eq!(stick.with(|world| world.formed), 1);
    mesh.stop().await?;

    // Another home has another network.
    let (other, elsewhere) = (Stick::new(14).await?, Scratch::new()?);
    let mesh = start(&other, &elsewhere).await?;
    let theirs = other.with(|world| world.network.clone());
    let theirs = theirs.ok_or("no network")?;
    assert_ne!(theirs.key, network.key);
    assert_ne!(theirs.extended_pan_id, network.extended_pan_id);
    mesh.stop().await?;
    Ok(())
}

#[tokio::test]
async fn the_key_is_its_owners_alone_and_nowhere_else() -> TestResult {
    let scratch = Scratch::new()?;
    // Left behind by an attempt that was cut short, for all to read.
    let new = scratch.path().join(NETWORK_FILE).with_extension("new");
    std::fs::write(&new, "old")?;
    std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o644))?;
    let stick = Stick::new(13).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::lamp(LAMP)]).await?;
    let said = format!("{mesh:?} {:?} {:?}", mesh.devices(), mesh.status());
    mesh.stop().await?;

    let path = scratch.path().join(NETWORK_FILE);
    assert_eq!(
        std::fs::metadata(&path)?.permissions().mode() & 0o777,
        0o600
    );
    let text = std::fs::read_to_string(&path)?;
    let key = stick.with(|world| world.network.clone().map(|network| network.key));
    let key: [u8; 16] = key.ok_or("no network")?.try_into().map_err(|_| "no key")?;
    let key = format!("{:032x}", u128::from_be_bytes(key));
    assert!(text.contains(&key));
    let devices = scratch.path().join(DEVICES_FILE);
    assert_eq!(
        std::fs::metadata(&devices)?.permissions().mode() & 0o777,
        0o600
    );
    assert!(!std::fs::read_to_string(&devices)?.contains(&key));
    assert!(!said.to_lowercase().contains(&key));
    assert_eq!(std::fs::read_dir(scratch.path())?.count(), 2);

    // An error about the file does not have the key in it either.
    std::fs::write(&path, text.replace("\"version\": 1", "\"version\": \"1\""))?;
    let error = Mesh::start(config(&stick, &scratch))
        .err()
        .ok_or("it starts")?;
    assert!(matches!(error, MeshError::Damaged { .. }));
    assert!(!format!("{error} {error:?}").contains(&key));
    // Written by a program that knows more: it is left as it is.
    let newer = text.replace("\"version\": 1", "\"version\": 2");
    std::fs::write(&path, &newer)?;
    let refused = Mesh::start(config(&stick, &scratch));
    assert!(matches!(refused, Err(MeshError::Damaged { .. })));
    assert_eq!(std::fs::read_to_string(&path)?, newer);
    Ok(())
}

/// The same from the first stick with frames of this form to the newest.
#[tokio::test]
async fn sticks_of_every_version_are_understood() -> TestResult {
    for (protocol, has_radius) in [(8, false), (13, false), (14, false), (14, true), (20, true)] {
        let scratch = Scratch::new()?;
        let stick = Stick::new(protocol).await?;
        stick.with(|world| world.has_radius = has_radius);
        let mesh = start(&stick, &scratch).await?;
        add(&stick, &mesh, vec![Device::lamp(LAMP)]).await?;
        mesh.command(Eui64(LAMP), 11, 6, 1, &[]).await?;
        let on = stick.with(|world| world.device(LAMP).value(11, 6, 0) == Some(&[1]));
        assert!(on, "protocol {protocol}");
        // Nothing was asked that the stick does not know or cannot read. Only
        // the first message tells whether a frame has a radius.
        let unknown = stick.with(|world| world.unknown.clone());
        let expected: &[u16] = if has_radius { &[0x34] } else { &[] };
        assert!(
            unknown.len() <= expected.len() && unknown.iter().all(|id| expected.contains(id)),
            "protocol {protocol}: {unknown:x?}"
        );
        mesh.stop().await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_stick_with_other_software_is_told_so() -> TestResult {
    for protocol in [7, 21] {
        let scratch = Scratch::new()?;
        let stick = Stick::new(protocol).await?;
        let mesh = Mesh::start(config(&stick, &scratch))?;
        let why = waiting(&mesh).await?;
        assert!(why.contains("install the version"), "{why}");
        assert_eq!(stick.with(|world| world.formed), 0);
        mesh.stop().await?;
    }
    Ok(())
}

#[tokio::test]
async fn nobody_joins_unless_somebody_wants_it() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    assert!(!stick.with(|world| world.join(Device::plug(PLUG))));
    for time in [0, 255, 3600] {
        let time = Duration::from_secs(time);
        let refused = mesh.permit_join(time).await;
        assert!(matches!(refused, Err(MeshError::Duration)));
    }

    mesh.permit_join(Duration::from_secs(1)).await?;
    // The routers let devices join as well, and for as long.
    assert_eq!(stick.with(|world| world.told_routers.clone()), [1]);
    assert_eq!(stick.with(|world| world.policy[&0]), 0x03);
    assert!(stick.with(|world| world.join(Device::plug(PLUG))));
    is_so("the plug is set up", || is_set_up(&mesh, PLUG)).await?;
    // It ends by itself, for the stick, its policy and the routers.
    is_so("the time is over", || {
        stick.with(|world| world.policy[&0] == 0x02 && world.told_routers == [1, 0])
    })
    .await?;
    assert!(!stick.with(|world| world.join(Device::lamp(LAMP))));

    // The end of the first time does not end the second.
    mesh.permit_join(Duration::from_secs(1)).await?;
    mesh.permit_join(Duration::from_secs(100)).await?;
    tokio::time::sleep(Duration::from_millis(1300)).await;
    assert!(stick.with(|world| world.join(Device::lamp(LAMP))));
    mesh.stop_joining().await?;
    let other = Device::plug(PLUG + 9);
    assert!(!stick.with(|world| world.join(other)));
    mesh.stop().await?;
    Ok(())
}

/// The code and its key are the example of the Base Device Behavior
/// specification 3.0.1, 10.1.
#[tokio::test]
async fn a_code_lets_one_device_in_and_no_other() -> TestResult {
    let code = InstallCode::from_hex("83FE D340 7A93 9723 A5C6 39B2 6916 D505 C3B5")?;
    let time = Duration::from_secs(100);
    let with_code = |address| Device {
        code_key: Some([
            0x66, 0xb6, 0x90, 0x09, 0x81, 0xe1, 0xee, 0x3c, 0xa4, 0x20, 0x6b, 0x6b, 0x86, 0x1c,
            0x02, 0xbb,
        ]),
        ..Device::lamp(address)
    };
    for protocol in [13, 14] {
        let scratch = Scratch::new()?;
        let stick = Stick::new(protocol).await?;
        let mesh = start(&stick, &scratch).await?;
        mesh.permit_join_with_code(Eui64(LAMP), &code, time).await?;
        assert!(!stick.with(|world| world.join(Device::plug(PLUG))));
        assert!(!stick.with(|world| world.join(with_code(PLUG + 1))));
        assert!(stick.with(|world| world.join(with_code(LAMP))));
        is_so("the lamp is set up", || is_set_up(&mesh, LAMP)).await?;

        let typo = InstallCode::from_hex("83FE D340 7A93 9723 A5C6 39B2 6916 D506 C3B5")?;
        let refused = mesh.permit_join_with_code(Eui64(PLUG), &typo, time).await;
        assert!(matches!(refused, Err(MeshError::Code)));
        mesh.stop().await?;
    }
    // A stick that takes the key and does not keep it. Nobody is told that the
    // device can join, and nothing else is tried at random.
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    stick.with(|world| world.room_for_keys = 0);
    let mesh = start(&stick, &scratch).await?;
    let refused = mesh.permit_join_with_code(Eui64(LAMP), &code, time).await;
    assert!(matches!(refused, Err(MeshError::Stick(_))));
    stick.with(|world| {
        assert!(!world.is_open());
        assert_eq!(world.unknown, [0_u16; 0]);
    });
    mesh.stop().await?;
    // An older stick has another command for this, and says so.
    let scratch = Scratch::new()?;
    let stick = Stick::new(8).await?;
    let mesh = start(&stick, &scratch).await?;
    let refused = mesh.permit_join_with_code(Eui64(LAMP), &code, time).await;
    assert!(matches!(refused, Err(MeshError::CodeNotPossible)));
    assert!(!stick.with(|world| world.is_open()));
    mesh.stop().await?;
    Ok(())
}

#[tokio::test]
async fn devices_are_there_again_after_a_restart() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(
        &stick,
        &mesh,
        vec![Device::lamp(LAMP), Device::climate(PLUG)],
    )
    .await?;
    let before = mesh.devices();
    assert_eq!(before.len(), 2);
    let (lamp, _) = &before[0];
    assert_eq!(lamp.manufacturer.as_deref(), Some("Example"));
    assert_eq!(lamp.model.as_deref(), Some("Colour lamp"));
    assert_eq!(lamp.kind, Kind::Router);
    assert_eq!(before[1].0.kind, Kind::Sleepy);
    mesh.stop().await?;

    // The lamp was switched on by hand meanwhile.
    let asked = stick.with(|world| {
        world.device(LAMP).set(11, 6, 0, &[1]);
        world.device(LAMP).asked
    });
    let mesh = Mesh::start(config(&stick, &scratch))?;
    let (known, mut events) = mesh.subscribe();
    assert_eq!(known.len(), 2);
    assert!(known.iter().all(|(_, available)| !available));
    let on = crate::support::value(&mut events, LAMP, (6, 0)).await?;
    assert_eq!(on.as_u64(), Some(1));
    is_so("both are there", || {
        mesh.devices().iter().all(|(_, available)| *available)
    })
    .await?;
    assert_eq!(
        mesh.devices().iter().map(|(d, _)| d).collect::<Vec<_>>(),
        before.iter().map(|(d, _)| d).collect::<Vec<_>>()
    );
    // It was asked for its values, one question for each of its three
    // clusters, and not again what it is.
    is_so("it has been asked", || {
        stick.with(|world| world.device(LAMP).asked) >= asked + 3
    })
    .await?;
    assert_eq!(stick.with(|world| world.device(LAMP).asked), asked + 3);
    mesh.stop().await?;
    Ok(())
}

#[tokio::test]
async fn a_stick_that_has_forgotten_its_network_gets_it_back() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    let before = stick.with(|world| world.network.clone()).ok_or("none")?;
    // It is asked for its counter soon after the start.
    is_so("the counter is kept", || {
        std::fs::read_to_string(scratch.path().join(NETWORK_FILE))
            .is_ok_and(|text| text.contains("\"frame_counter\": 4096"))
    })
    .await?;
    mesh.stop().await?;
    stick.with(|world| {
        world.network = None;
        world.frame_counter = 0;
    });
    let mesh = start(&stick, &scratch).await?;
    let after = stick.with(|world| world.network.clone()).ok_or("none")?;
    assert_eq!(after.key, before.key);
    assert_eq!(after.extended_pan_id, before.extended_pan_id);
    assert_eq!(after.pan_id, before.pan_id);
    assert_eq!(after.channel, before.channel);
    // Devices take no message with a number they have seen, so it goes on
    // behind it and does not start again.
    assert_eq!(after.options, before.options | 0x1000);
    assert!(stick.with(|world| world.frame_counter) > 4096);
    mesh.stop().await?;
    Ok(())
}

#[tokio::test]
async fn the_network_of_somebody_else_is_not_thrown_away() -> TestResult {
    let stick = Stick::new(14).await?;
    let theirs = Scratch::new()?;
    let mesh = start(&stick, &theirs).await?;
    mesh.stop().await?;
    let before = stick.with(|world| world.network.clone());

    let ours = Scratch::new()?;
    let mesh = Mesh::start(config(&stick, &ours))?;
    let why = waiting(&mesh).await?;
    assert!(why.contains("another Zigbee network"), "{why}");
    mesh.stop().await?;
    assert_eq!(stick.with(|world| world.network.clone()), before);

    // Unless somebody says so, and that is for once. Whoever goes away meanwhile
    // has not said it.
    let mesh = Mesh::start(config(&stick, &ours))?;
    waiting(&mesh).await?;
    tokio::select! {
        biased;
        done = mesh.begin_anew() => return Err(format!("it is quick: {done:?}").into()),
        () = std::future::ready(()) => {}
    }
    let asked = stick.with(|world| world.connections);
    is_so("it is asked again", || {
        stick.with(|world| world.connections) > asked + 2
    })
    .await?;
    assert_eq!(stick.with(|world| world.network.clone()), before);
    mesh.begin_anew().await?;
    let new = stick.with(|world| world.network.clone());
    assert_ne!(new, before);
    let again = mesh.begin_anew().await;
    assert!(matches!(again, Err(MeshError::NothingToReplace)));
    stick.with(|world| {
        world.network = before.clone();
        world.plugged = false;
    });
    waiting(&mesh).await?;
    stick.with(|world| world.plugged = true);
    is_so(
        "it waits for somebody",
        || matches!(&*mesh.status().borrow(), MeshStatus::Waiting(why) if why.contains("another")),
    )
    .await?;
    assert_eq!(stick.with(|world| world.network.clone()), before);
    mesh.stop().await?;
    Ok(())
}

/// A stick may tell a lower number than before. Devices take no message with one
/// they have seen, so the highest is kept.
#[tokio::test]
async fn the_counter_never_goes_back() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let kept = |number: u32| {
        std::fs::read_to_string(scratch.path().join(NETWORK_FILE))
            .is_ok_and(|text| text.contains(&format!("\"frame_counter\": {number}")))
    };
    let mesh = start(&stick, &scratch).await?;
    is_so("the counter is kept", || kept(4096)).await?;
    mesh.stop().await?;
    stick.with(|world| {
        world.frame_counter = 10;
        world.counted = 0;
    });
    let mesh = start(&stick, &scratch).await?;
    is_so("it is asked", || stick.with(|world| world.counted) > 0).await?;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(kept(4096));
    mesh.stop().await?;
    Ok(())
}

/// The devices are there and the key of their network is not. Starting anew
/// would lose them.
#[tokio::test]
async fn a_lost_network_file_is_said_to_be_missing() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::plug(PLUG)]).await?;
    mesh.stop().await?;
    std::fs::remove_file(scratch.path().join(NETWORK_FILE))?;
    let formed = stick.with(|world| world.formed);
    // Also when the stick has forgotten it as well.
    for has_forgotten in [false, true] {
        if has_forgotten {
            stick.with(|world| world.network = None);
        }
        let mesh = Mesh::start(config(&stick, &scratch))?;
        let why = waiting(&mesh).await?;
        assert!(
            why.contains(NETWORK_FILE) && why.contains("saved copy"),
            "{why}"
        );
        assert!(!why.contains("another"), "{why}");
        mesh.stop().await?;
        assert_eq!(stick.with(|world| world.formed), formed);
    }

    // Unless somebody says so, and then the devices are not in the new one.
    let mesh = Mesh::start(config(&stick, &scratch))?;
    let (known, mut events) = mesh.subscribe();
    assert_eq!(known.len(), 1);
    waiting(&mesh).await?;
    mesh.begin_anew().await?;
    assert_eq!(mesh.devices(), []);
    assert_eq!(events.recv().await, Some(MeshEvent::NewNetwork));
    mesh.stop().await?;
    let mesh = start(&stick, &scratch).await?;
    assert_eq!(mesh.devices(), []);
    mesh.stop().await?;
    Ok(())
}

/// It is pulled out after the key of the new network is written down and before
/// the network is there. The devices of the old one are gone all the same.
#[tokio::test]
async fn a_new_network_that_is_interrupted_is_a_new_one() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::plug(PLUG)]).await?;
    mesh.stop().await?;
    std::fs::remove_file(scratch.path().join(NETWORK_FILE))?;
    stick.with(|world| world.fault = Some(Fault::GoesBeforeForming));
    let mesh = Mesh::start(config(&stick, &scratch))?;
    waiting(&mesh).await?;
    let begun = tokio::spawn({
        let mesh = mesh.clone();
        async move { mesh.begin_anew().await }
    });
    is_so("it is pulled out", || stick.with(|world| !world.plugged)).await?;
    begun.abort();
    mesh.stop().await?;
    stick.with(|world| {
        world.fault = None;
        world.plugged = true;
    });
    let mesh = start(&stick, &scratch).await?;
    assert_eq!(mesh.devices(), []);
    mesh.stop().await?;
    Ok(())
}

#[tokio::test]
async fn another_stick_is_not_taken_for_the_one_before() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    mesh.stop().await?;
    let other = Stick::new(14).await?;
    other.with(|world| world.address += 1);
    let mesh = Mesh::start(config(&other, &scratch))?;
    let why = waiting(&mesh).await?;
    assert!(
        why.contains("not the Zigbee stick your devices know"),
        "{why}"
    );
    assert_eq!(other.with(|world| world.formed), 0);
    mesh.stop().await?;

    // It is a new one because the first is broken. Its devices are added again.
    let mesh = Mesh::start(config(&other, &scratch))?;
    waiting(&mesh).await?;
    mesh.begin_anew().await?;
    mesh.stop().await?;
    let mesh = start(&other, &scratch).await?;
    mesh.stop().await?;
    Ok(())
}

#[tokio::test]
async fn a_stick_that_is_not_there_is_looked_for() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mut settings = config(&stick, &scratch);
    settings.port = Port::from_text("/dev/there-is-no-such-port");
    let mesh = Mesh::start(settings)?;
    let why = waiting(&mesh).await?;
    assert!(why.contains("check that it is plugged in"), "{why}");
    let refused = mesh.permit_join(Duration::from_secs(60)).await;
    assert!(matches!(refused, Err(MeshError::NotReady)));
    mesh.stop().await?;
    Ok(())
}

#[test]
fn a_port_is_a_path_or_an_address() {
    let network = |address: &str| Port::Network {
        address: address.to_owned(),
    };
    assert_eq!(
        Port::from_text("tcp://192.0.2.7:6638"),
        network("192.0.2.7:6638")
    );
    assert_eq!(
        Port::from_text("socket://stick.example.net:6638/"),
        network("stick.example.net:6638")
    );
    let serial = Port::from_text("/dev/serial/by-id/usb-example");
    assert!(matches!(
        serial,
        Port::Serial {
            flow_control: false,
            ..
        }
    ));
    assert_eq!(serial.to_string(), "/dev/serial/by-id/usb-example");
}

#[test]
fn an_address_is_written_in_the_usual_ways() -> TestResult {
    let address = Eui64(0x0200_0000_0000_00a1);
    assert_eq!(address.to_string(), "02000000000000a1");
    for text in [
        "02000000000000a1",
        "0x02000000000000A1",
        "02:00:00:00:00:00:00:a1",
        " 02-00-00-00-00-00-00-A1 ",
    ] {
        assert_eq!(text.parse::<Eui64>()?, address);
    }
    for text in ["", "02", "+200000000000a1", "02000000000000g1"] {
        assert!(text.parse::<Eui64>().is_err(), "{text}");
    }
    Ok(())
}
