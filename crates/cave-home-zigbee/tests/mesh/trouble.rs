// SPDX-License-Identifier: Apache-2.0
//! What goes wrong in a home: a stick that is pulled out, a bad line, devices
//! that sleep, are slow, move, leave or have no power.

use crate::devices::Device;
use crate::stick::{Noise, Stick};
use crate::support::{
    Scratch, TestResult, add, config, hear, is_set_up, is_so, running, start, value, waiting,
};
use cave_home_zigbee::mesh::{Eui64, Mesh, MeshError, MeshEvent, Stage};
use std::collections::HashMap;
use std::time::Duration;
use tokio::time::Instant;

const LAMP: u64 = 0x0200_0000_0000_00a1;
const PLUG: u64 = 0x0200_0000_0000_00a2;
const CLIMATE: u64 = 0x0200_0000_0000_00b1;
const DOOR: u64 = 0x0200_0000_0000_00b2;

fn is_available(mesh: &Mesh, address: u64) -> bool {
    mesh.devices()
        .iter()
        .any(|(device, available)| device.address == Eui64(address) && *available)
}

#[tokio::test]
async fn a_stick_that_is_pulled_out_and_put_back() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(
        &stick,
        &mesh,
        vec![Device::lamp(LAMP), Device::climate(CLIMATE)],
    )
    .await?;
    let network = stick.with(|world| world.network.clone());

    stick.with(|world| world.plugged = false);
    let why = waiting(&mesh).await?;
    assert!(why.contains("Zigbee stick"), "{why}");
    is_so("nothing can be reached", || {
        mesh.devices().iter().all(|(_, available)| !available)
    })
    .await?;
    let refused = mesh.command(Eui64(LAMP), 11, 6, 1, &[]).await;
    assert!(matches!(refused, Err(MeshError::NotReady)));

    stick.with(|world| world.plugged = true);
    running(&mesh).await?;
    assert_eq!(stick.with(|world| world.network.clone()), network);
    is_so("both are there", || {
        is_available(&mesh, LAMP) && is_available(&mesh, CLIMATE)
    })
    .await?;
    mesh.command(Eui64(LAMP), 11, 6, 1, &[]).await?;
    assert_eq!(stick.with(|world| world.formed), 1);
    mesh.stop().await?;
    Ok(())
}

/// One frame in twelve is lost, doubled or damaged, in both directions.
#[tokio::test]
async fn a_bad_line_loses_nothing() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    stick.with(|world| {
        world.noise = Noise { one_in: Some(12) };
    });
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::climate(CLIMATE)]).await?;
    let connections = stick.with(|world| world.connections);
    let (_, mut events) = mesh.subscribe();
    let sent: Vec<i16> = (0..150).map(|step| 1000 + step).collect();
    for value in &sent {
        let count = stick.with(|world| {
            world.act(CLIMATE, |device| {
                device.set(1, 0x402, 0, &value.to_le_bytes())
            })
        });
        assert_eq!(count, 1);
    }
    let mut heard = Vec::new();
    while heard.len() < sent.len() {
        let value = value(&mut events, CLIMATE, (0x402, 0)).await?;
        heard.push(value.as_i64().ok_or("no number")?);
    }
    // All of them, once, and in order.
    let sent: Vec<i64> = sent.into_iter().map(i64::from).collect();
    assert_eq!(heard, sent);
    // And without a fresh start.
    assert_eq!(stick.with(|world| world.connections), connections);
    mesh.stop().await?;
    Ok(())
}

#[tokio::test]
async fn eighty_devices_report_at_once() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    let addresses: Vec<u64> = (0..80)
        .map(|number| 0x0200_0000_0001_0000 + number)
        .collect();
    let devices = addresses.iter().map(|address| Device::plug(*address));
    add(&stick, &mesh, devices.collect()).await?;
    let (_, mut events) = mesh.subscribe();
    stick.with(|world| {
        for address in &addresses {
            for state in [1, 0, 1] {
                world.act(*address, |device| device.set(1, 6, 0, &[state]));
            }
        }
    });
    let mut heard: HashMap<Eui64, Vec<u64>> = HashMap::new();
    while heard.values().map(Vec::len).sum::<usize>() < 240 {
        let (address, value) = hear(&mut events, |event| match event {
            MeshEvent::Value {
                address,
                cluster: 6,
                value,
                ..
            } => Some((address, value)),
            _ => None,
        })
        .await?;
        let value = value.as_u64().ok_or("no number")?;
        heard.entry(address).or_default().push(value);
    }
    assert_eq!(heard.len(), 80);
    assert!(heard.values().all(|values| *values == [1, 0, 1]));
    mesh.stop().await?;
    Ok(())
}

#[tokio::test]
async fn a_question_waits_until_a_sleeping_device_wakes_up() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(
        &stick,
        &mesh,
        vec![Device::climate(CLIMATE), Device::lamp(LAMP)],
    )
    .await?;
    let asked = stick.with(|world| {
        let device = world.device(CLIMATE);
        device.listens = false;
        device.asked
    });
    let reader = mesh.clone();
    let reading = tokio::spawn(async move { reader.read(Eui64(CLIMATE), 1, 0x405, &[0]).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!reading.is_finished());
    assert_eq!(stick.with(|world| world.device(CLIMATE).asked), asked);
    // It is still taken to be there, and nobody else waits for it.
    assert!(is_available(&mesh, CLIMATE));
    mesh.command(Eui64(LAMP), 11, 6, 1, &[]).await?;

    // It wakes up to say how warm it is.
    stick.with(|world| {
        world.act(CLIMATE, |device| {
            device.listens = true;
            device.set(1, 0x402, 0, &[0, 8])
        })
    });
    let values = tokio::time::timeout(crate::support::WAIT, reading).await???;
    assert_eq!(values[0].1.as_u64(), Some(4560));
    mesh.stop().await?;
    Ok(())
}

#[tokio::test]
async fn a_slow_device_keeps_nobody_waiting() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::lamp(LAMP), Device::plug(PLUG)]).await?;
    stick.with(|world| world.device(LAMP).delay = Duration::from_millis(1500));
    let reader = mesh.clone();
    let slow = tokio::spawn(async move { reader.read(Eui64(LAMP), 11, 6, &[0]).await });
    for _ in 0..5 {
        mesh.read(Eui64(PLUG), 1, 6, &[0]).await?;
    }
    assert!(!slow.is_finished());
    let values = slow.await??;
    assert_eq!(values[0].1.as_u64(), Some(0));
    mesh.stop().await?;
    Ok(())
}

#[tokio::test]
async fn a_stick_without_room_is_asked_again() -> TestResult {
    let scratch = Scratch::new()?;
    for protocol in [13, 14] {
        let stick = Stick::new(protocol).await?;
        let folder = scratch.path().join(protocol.to_string());
        let mut settings = config(&stick, &scratch);
        settings.data_dir = folder;
        let mesh = Mesh::start(settings)?;
        running(&mesh).await?;
        add(&stick, &mesh, vec![Device::plug(PLUG)]).await?;
        stick.with(|world| world.no_room = 5);
        mesh.command(Eui64(PLUG), 1, 6, 1, &[]).await?;
        assert_eq!(stick.with(|world| world.no_room), 0);
        mesh.stop().await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_device_with_another_short_address_is_the_same_one() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::climate(CLIMATE)]).await?;
    let (known, mut events) = mesh.subscribe();
    let before = known[0].0.clone();
    let asked = stick.with(|world| world.device(CLIMATE).asked);
    stick.with(|world| world.rejoin(CLIMATE));
    is_so("the address is known", || {
        mesh.devices()[0].0.short != before.short
    })
    .await?;
    let now = stick.with(|world| world.device(CLIMATE).short);
    let devices = mesh.devices();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].0.short, now);
    stick.with(|world| world.act(CLIMATE, |device| device.set(1, 0x402, 0, &[1, 2])));
    let warm = value(&mut events, CLIMATE, (0x402, 0)).await?;
    assert_eq!(warm.as_i64(), Some(0x0201));
    // It has kept what it was told, so nothing of that is said again.
    assert_eq!(stick.with(|world| world.device(CLIMATE).asked), asked);

    // One that was set back has to be told everything again.
    mesh.permit_join(Duration::from_secs(100)).await?;
    let again = stick.with(|world| {
        world.device(CLIMATE).reset();
        let device = world.device(CLIMATE).clone();
        world.join(device)
    });
    assert!(again);
    is_so("it reports again", || {
        stick.with(|world| world.device(CLIMATE).reporting.len() == 4) && is_set_up(&mesh, CLIMATE)
    })
    .await?;
    assert_eq!(mesh.devices().len(), 1);
    mesh.stop().await?;
    Ok(())
}

#[tokio::test]
async fn a_device_that_leaves_is_not_available() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::plug(PLUG)]).await?;
    stick.with(|world| world.leave(PLUG));
    is_so("it is gone", || !is_available(&mesh, PLUG)).await?;
    mesh.stop().await?;
    // Also after a restart, until it is back.
    let mesh = start(&stick, &scratch).await?;
    assert_eq!(mesh.devices().len(), 1);
    assert!(mesh.devices()[0].0.left);
    assert!(!is_available(&mesh, PLUG));
    mesh.permit_join(Duration::from_secs(100)).await?;
    let device = stick.with(|world| {
        world.device(PLUG).reset();
        world.device(PLUG).clone()
    });
    assert!(stick.with(|world| world.join(device)));
    is_so("it is back", || is_set_up(&mesh, PLUG)).await?;
    mesh.stop().await?;
    Ok(())
}

#[tokio::test]
async fn a_device_without_power_is_noticed() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mut settings = config(&stick, &scratch);
    settings.timing.look = Duration::from_millis(50);
    settings.timing.silence = Duration::from_millis(200);
    settings.timing.sleeper_silence = Duration::from_secs(3);
    let mesh = Mesh::start(settings)?;
    running(&mesh).await?;
    add(
        &stick,
        &mesh,
        vec![Device::plug(PLUG), Device::climate(CLIMATE)],
    )
    .await?;
    stick.with(|world| world.device(CLIMATE).listens = false);
    // A device that is there answers, however long it says nothing by itself.
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(is_available(&mesh, PLUG));
    let start = Instant::now();
    stick.with(|world| world.device(PLUG).listens = false);
    is_so("the plug is gone", || !is_available(&mesh, PLUG)).await?;
    is_so("the sensor is gone", || !is_available(&mesh, CLIMATE)).await?;
    assert!(start.elapsed() >= Duration::from_secs(1));

    // Each is back as soon as it says something, and is asked how it is.
    let (_, mut events) = mesh.subscribe();
    stick.with(|world| {
        world.device(PLUG).listens = true;
        world.act(PLUG, |device| device.set(1, 6, 0, &[1]));
    });
    let on = value(&mut events, PLUG, (6, 0)).await?;
    assert_eq!(on.as_u64(), Some(1));
    assert!(is_available(&mesh, PLUG));
    mesh.stop().await?;
    Ok(())
}

#[tokio::test]
async fn a_command_that_does_not_arrive_is_an_error() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::plug(PLUG)]).await?;
    stick.with(|world| world.device(PLUG).listens = false);
    let sent = mesh.command(Eui64(PLUG), 1, 6, 1, &[]).await;
    assert!(matches!(sent, Err(MeshError::NoAnswer)));
    assert!(!is_available(&mesh, PLUG));
    let sent = mesh.command(Eui64(LAMP), 1, 6, 1, &[]).await;
    assert!(matches!(sent, Err(MeshError::NoDevice)));
    mesh.stop().await?;
    Ok(())
}

/// The list of devices was lost, and the stick only tells a short address.
#[tokio::test]
async fn a_device_nobody_knows_is_asked_who_it_is() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::plug(PLUG)]).await?;
    mesh.stop().await?;
    std::fs::remove_file(scratch.path().join("zigbee-devices.json"))?;
    let mesh = start(&stick, &scratch).await?;
    assert!(mesh.devices().is_empty());
    let (_, mut events) = mesh.subscribe();
    stick.with(|world| {
        world.act(PLUG, |device| device.set(1, 6, 0, &[1]));
    });
    // What it said is not lost.
    let on = value(&mut events, PLUG, (6, 0)).await?;
    assert_eq!(on.as_u64(), Some(1));
    is_so("it is known", || is_set_up(&mesh, PLUG)).await?;
    mesh.stop().await?;
    Ok(())
}

#[tokio::test]
async fn getting_to_know_a_device_goes_on_where_it_stopped() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    mesh.permit_join(Duration::from_secs(100)).await?;
    // It falls asleep before anybody has asked it anything.
    let mut device = Device::zone(DOOR, 0x0015);
    device.listens = false;
    assert!(stick.with(|world| world.join(device)));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(mesh.devices().is_empty());
    mesh.stop().await?;

    let mesh = start(&stick, &scratch).await?;
    stick.with(|world| world.rejoin(DOOR));
    is_so("it is set up", || is_set_up(&mesh, DOOR)).await?;
    let devices = mesh.devices();
    assert_eq!(devices[0].0.stage, Stage::Configured);
    let zone = devices[0].0.endpoints[0].zone.ok_or("no zone")?;
    assert_eq!(zone.kind, 0x0015);
    assert_eq!(
        stick.with(|world| world.device(DOOR).zone),
        Some(zone.number)
    );
    mesh.stop().await?;
    Ok(())
}

#[tokio::test]
async fn a_device_that_is_removed_leaves() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::plug(PLUG), Device::lamp(LAMP)]).await?;
    let (_, mut events) = mesh.subscribe();
    assert!(mesh.remove(Eui64(PLUG)).await?);
    assert_eq!(
        stick.with(|world| world.device(PLUG).short),
        crate::devices::NOWHERE
    );
    let removed = hear(&mut events, |event| match event {
        MeshEvent::Removed(address) => Some(address),
        _ => None,
    })
    .await?;
    assert_eq!(removed, Eui64(PLUG));
    stick.with(|world| world.device(LAMP).listens = false);
    assert!(!mesh.remove(Eui64(LAMP)).await?);
    assert!(mesh.devices().is_empty());
    let again = mesh.remove(Eui64(LAMP)).await;
    assert!(matches!(again, Err(MeshError::NoDevice)));
    mesh.stop().await?;
    let mesh = start(&stick, &scratch).await?;
    assert!(mesh.devices().is_empty());
    mesh.stop().await?;
    Ok(())
}
