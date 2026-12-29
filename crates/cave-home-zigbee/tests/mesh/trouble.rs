// SPDX-License-Identifier: Apache-2.0
//! What goes wrong in a home: a stick that is pulled out, a bad line, devices
//! that sleep, are slow, move, leave or have no power.

use crate::support::{
    Scratch, TestResult, add, config, hear, is_set_up, is_so, running, start, until, value, waiting,
};
use cave_home_zigbee::ezsp::ncp::{Callback, Ncp};
use cave_home_zigbee::mesh::{Eui64, Mesh, MeshError, MeshEvent, Port, Stage};
use cave_home_zigbee_stick::captured;
use cave_home_zigbee_stick::devices::Device;
use cave_home_zigbee_stick::stick::{Fault, Noise, Stick, World};
use std::collections::HashMap;
use std::time::Duration;
use tokio::time::Instant;

const LAMP: u64 = 0x0200_0000_0000_00a1;
const PLUG: u64 = 0x0200_0000_0000_00a2;
const BUTTON: u64 = 0x0200_0000_0000_00a3;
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

/// Up to protocol 13 a message is told from others by one byte.
#[tokio::test]
async fn more_messages_than_there_are_tags() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(13).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::plug(PLUG)]).await?;
    let asked = stick.with(|world| world.device(PLUG).asked);
    let mut questions = tokio::task::JoinSet::new();
    for _ in 0..300 {
        let mesh = mesh.clone();
        questions.spawn(async move { mesh.read(Eui64(PLUG), 1, 6, &[0]).await });
    }
    while let Some(answer) = questions.join_next().await {
        assert_eq!(answer??.len(), 1);
    }
    // Each of them once.
    assert_eq!(stick.with(|world| world.device(PLUG).asked), asked + 300);
    mesh.stop().await?;
    Ok(())
}

/// A stick keeps a message for a sleeping device for many seconds.
#[tokio::test]
async fn a_lamp_does_not_wait_for_those_that_sleep() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    let sleepers: Vec<u64> = (0..12).map(|number| CLIMATE + 0x100 + number).collect();
    let mut devices: Vec<Device> = sleepers.iter().map(|a| Device::climate(*a)).collect();
    devices.push(Device::lamp(LAMP));
    add(&stick, &mesh, devices).await?;
    stick.with(|world| {
        world.patience = Duration::from_secs(10);
        for address in &sleepers {
            world.device(*address).listens = false;
        }
    });
    let mut questions = tokio::task::JoinSet::new();
    for address in sleepers {
        let mesh = mesh.clone();
        questions.spawn(async move { mesh.read(Eui64(address), 1, 0x402, &[0]).await });
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let start = Instant::now();
    mesh.command(Eui64(LAMP), 11, 6, 1, &[]).await?;
    assert!(start.elapsed() < Duration::from_secs(5));
    mesh.stop().await?;
    Ok(())
}

/// Whoever asks may stop waiting at any moment, as a home does that ends.
#[tokio::test]
async fn questions_nobody_waits_for_any_more_leave_nothing_behind() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(13).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::plug(PLUG)]).await?;
    stick.with(|world| world.device(PLUG).listens = false);
    for _ in 0..40 {
        let mut questions = tokio::task::JoinSet::new();
        for _ in 0..8 {
            let mesh = mesh.clone();
            questions.spawn(async move { mesh.read(Eui64(PLUG), 1, 6, &[0]).await });
        }
        // They are on their way, and the plug does not take them.
        tokio::time::sleep(Duration::from_millis(15)).await;
        questions.shutdown().await;
    }
    stick.with(|world| world.device(PLUG).listens = true);
    let read = mesh.read(Eui64(PLUG), 1, 6, &[0]);
    let values = tokio::time::timeout(crate::support::WAIT, read).await??;
    assert_eq!(values.len(), 1);
    mesh.stop().await?;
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

    // The stick alone has noticed that it is back.
    stick.with(|world| {
        world.announcements_are_lost = true;
        world.rejoin(CLIMATE);
        world.announcements_are_lost = false;
    });
    is_so("the address is known", || {
        mesh.devices()[0].0.short == stick.with(|world| world.device(CLIMATE).short)
    })
    .await?;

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

    // Each is back as soon as it says something, and is asked how it is: here
    // it has only said that it is there.
    let (_, mut events) = mesh.subscribe();
    stick.with(|world| {
        let kept = world.device(PLUG).attributes.get_mut(&(1, 6, 0));
        if let Some((_, state)) = kept {
            *state = vec![1];
        }
        world.rejoin(PLUG);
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

/// The next command of a device.
async fn command(
    events: &mut tokio::sync::mpsc::UnboundedReceiver<MeshEvent>,
) -> Result<(Eui64, u8), crate::support::TestError> {
    hear(events, |event| match event {
        MeshEvent::Command {
            address, command, ..
        } => Some((address, command)),
        _ => None,
    })
    .await
}

/// The list of devices was lost, and the stick only tells a short address.
#[tokio::test]
async fn a_device_nobody_knows_is_asked_who_it_is() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::button(BUTTON)]).await?;
    mesh.stop().await?;
    std::fs::remove_file(scratch.path().join("zigbee-devices.json"))?;
    let mesh = start(&stick, &scratch).await?;
    assert_eq!(mesh.devices(), []);
    let (_, mut events) = mesh.subscribe();
    stick.with(|world| {
        world.act(BUTTON, |device| device.press(6, 1, &[]));
        world.act(BUTTON, |device| device.press(6, 0, &[]));
    });
    // What it said is not lost, although nobody knew who it was.
    assert_eq!(command(&mut events).await?, (Eui64(BUTTON), 1));
    assert_eq!(command(&mut events).await?, (Eui64(BUTTON), 0));
    is_so("it is known", || is_set_up(&mesh, BUTTON)).await?;
    mesh.stop().await?;
    Ok(())
}

/// Short addresses are given anew. Who had one before has nothing to do with
/// what is said from there now.
#[tokio::test]
async fn an_old_short_address_is_nobodys() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::climate(CLIMATE)]).await?;
    let before = stick.with(|world| world.device(CLIMATE).short);
    stick.with(|world| world.rejoin(CLIMATE));
    is_so("it has another one", || mesh.devices()[0].0.short != before).await?;
    let (_, mut events) = mesh.subscribe();
    let button = Device {
        short: before,
        bindings: [(1, 6)].into(),
        ..Device::button(BUTTON)
    };
    stick.with(|world| {
        world.devices.push(button);
        world.act(BUTTON, |device| device.press(6, 1, &[]));
    });
    assert_eq!(command(&mut events).await?, (Eui64(BUTTON), 1));
    mesh.stop().await?;
    Ok(())
}

/// The same message can arrive on two ways. It has the same number then.
#[tokio::test]
async fn a_button_is_pressed_once_however_often_that_arrives() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::button(BUTTON)]).await?;
    let (_, mut events) = mesh.subscribe();
    stick.with(|world| {
        world.act(BUTTON, |device| {
            let mut said = device.press(6, 2, &[]);
            said.extend(said.clone());
            // And then really pressed twice.
            said.extend(device.press(6, 2, &[]));
            said.extend(device.press(6, 1, &[]));
            said
        });
    });
    let mut heard = Vec::new();
    while heard.last() != Some(&1) {
        heard.push(command(&mut events).await?.1);
    }
    assert_eq!(heard, [2, 2, 1]);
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
    assert_eq!(mesh.devices(), []);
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

/// It is there as soon as it has told what it is, and that is said once.
#[tokio::test]
async fn a_new_device_is_told_in_order() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    let (known, mut events) = mesh.subscribe();
    assert_eq!(known.len(), 0);
    add(&stick, &mesh, vec![Device::lamp(LAMP)]).await?;
    mesh.stop().await?;
    let mut told = Vec::new();
    while let Some(event) = events.recv().await {
        match event {
            MeshEvent::Device(device) => told.push(format!("{:?}", device.stage)),
            MeshEvent::Available { available, .. } => told.push(available.to_string()),
            _ => {}
        }
    }
    assert_eq!(told, ["Described", "true", "Configured"]);
    Ok(())
}

/// The hub was switched off in the middle of it. The plug says nothing by
/// itself.
#[tokio::test]
async fn what_was_begun_before_a_restart_is_finished_after_it() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::plug(PLUG)]).await?;
    mesh.stop().await?;
    let file = scratch.path().join("zigbee-devices.json");
    let text = std::fs::read_to_string(&file)?;
    assert!(text.contains("\"stage\": \"configured\""));
    std::fs::write(&file, text.replace("\"configured\"", "\"new\""))?;
    stick.with(|world| world.device(PLUG).reporting.clear());
    let mesh = start(&stick, &scratch).await?;
    is_so("it is set up", || is_set_up(&mesh, PLUG)).await?;
    assert_eq!(stick.with(|world| world.device(PLUG).reporting.len()), 1);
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
    let file = scratch.path().join("zigbee-devices.json");
    let is_kept = |address: u64| -> std::io::Result<bool> {
        Ok(std::fs::read_to_string(&file)?
            .contains(&format!("\"address\": \"{}\"", Eui64(address))))
    };
    is_so("both are kept", || {
        is_kept(PLUG).is_ok_and(|kept| kept) && is_kept(LAMP).is_ok_and(|kept| kept)
    })
    .await?;
    assert!(mesh.remove(Eui64(PLUG)).await?);
    assert!(!is_kept(PLUG)? && is_kept(LAMP)?);
    assert_eq!(
        stick.with(|world| world.device(PLUG).short),
        cave_home_zigbee_stick::devices::NOWHERE
    );
    let removed = hear(&mut events, |event| match event {
        MeshEvent::Removed(address) => Some(address),
        _ => None,
    })
    .await?;
    assert_eq!(removed, Eui64(PLUG));
    stick.with(|world| world.device(LAMP).listens = false);
    assert!(!mesh.remove(Eui64(LAMP)).await?);
    assert_eq!(mesh.devices(), []);
    let again = mesh.remove(Eui64(LAMP)).await;
    assert!(matches!(again, Err(MeshError::NoDevice)));
    mesh.stop().await?;
    let mesh = start(&stick, &scratch).await?;
    assert_eq!(mesh.devices(), []);
    mesh.stop().await?;
    Ok(())
}

/// It takes the question for its reports and says nothing. That is no reason
/// not to give it its number, nor to ask it for ever.
#[tokio::test]
async fn a_device_that_ignores_a_question_is_set_up_all_the_same() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mut settings = config(&stick, &scratch);
    settings.timing.answer = Duration::from_millis(100);
    let mesh = Mesh::start(settings)?;
    running(&mesh).await?;
    let ignorant = |device: Device| Device {
        ignores: vec![0x06],
        ..device
    };
    let devices = vec![
        ignorant(Device::zone(DOOR, 0x0015)),
        ignorant(Device::plug(PLUG)),
    ];
    mesh.permit_join(Duration::from_secs(100)).await?;
    for device in devices {
        assert!(stick.with(|world| world.join(device)));
    }
    let start = Instant::now();
    while !(is_set_up(&mesh, DOOR) && is_set_up(&mesh, PLUG)) {
        assert!(start.elapsed() < crate::support::WAIT, "never set up");
        // The sensor says something now and then, as they do.
        stick.with(|world| world.act(DOOR, Device::ask_for_zone));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(stick.with(|world| world.device(DOOR).zone).is_some());
    mesh.stop().await?;
    Ok(())
}

/// Somebody presses the button for a reset once more, while the hub is still
/// at it.
#[tokio::test]
async fn a_device_that_is_set_back_meanwhile_is_told_again() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    mesh.permit_join(Duration::from_secs(100)).await?;
    let climate = Device {
        delay: Duration::from_millis(20),
        ..Device::climate(CLIMATE)
    };
    assert!(stick.with(|world| world.join(climate)));
    is_so("the first reports are set up", || {
        stick.with(|world| world.device(CLIMATE).reporting.len() == 2)
    })
    .await?;
    let again = stick.with(|world| {
        world.device(CLIMATE).reset();
        let device = world.device(CLIMATE).clone();
        world.join(device)
    });
    assert!(again);
    is_so("all reports are set up", || {
        stick.with(|world| world.device(CLIMATE).reporting.len() == 4)
    })
    .await?;
    is_so("it is set up", || is_set_up(&mesh, CLIMATE)).await?;
    mesh.stop().await?;
    Ok(())
}

/// "DATA Frame Flow Control": what the hub cannot take yet stays in the stick,
/// and commands are answered all the same.
#[tokio::test]
async fn a_hub_that_is_busy_holds_the_stick_back() -> TestResult {
    let stick = Stick::new(14).await?;
    let port = Port::Network {
        address: stick.port.to_string(),
    };
    let (ncp, mut callbacks) = Ncp::connect(port.open().await?).await?;
    let sent: Vec<i8> = (0..3).flat_map(|_| i8::MIN..=i8::MAX).collect();
    stick.with(|world| {
        for number in &sent {
            world.chatter(*number);
        }
    });
    is_so("the stick is held back", || {
        stick.with(|world| world.held) > 1
    })
    .await?;
    assert_eq!(ncp.eui64().await?, stick.with(|world| world.address));
    let mut heard = Vec::new();
    while heard.len() < sent.len() {
        let callback = tokio::time::timeout(crate::support::WAIT, callbacks.recv()).await?;
        if let Some(Callback::Energy { rssi, .. }) = callback {
            heard.push(rssi);
        }
    }
    assert_eq!(heard, sent);
    Ok(())
}

/// Frame control of an answer to the client of a cluster and to its server,
/// which want no answer themselves.
const TO_CLIENT: u8 = 0x18;
const TO_SERVER: u8 = 0x10;

/// ZCL revision 8, 2.5.12.2: what a device says to the hub alone is confirmed
/// if it wants that, or if the hub cannot do it.
#[tokio::test]
async fn what_a_device_says_is_confirmed() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::button(BUTTON)]).await?;
    for (cluster, message, expected) in [
        // On, and wants to be confirmed.
        (6, vec![0x01, 77, 1], (TO_CLIENT, 0x0b, vec![1, 0])),
        // A report that wants to be confirmed.
        (
            1,
            vec![0x08, 78, 0x0a, 0x21, 0, 0x20, 100],
            (TO_SERVER, 0x0b, vec![0x0a, 0]),
        ),
        // What time is it? The hub has no such attribute.
        (
            0x0a,
            vec![0x00, 79, 0x00, 0, 0],
            (TO_CLIENT, 0x01, vec![0, 0, 0x86]),
        ),
        // Something of its maker, which is told so in any case.
        (
            6,
            vec![0x15, 0xff, 0xff, 80, 0x44],
            (TO_CLIENT | 4, 0x0b, vec![0x44, 0x81]),
        ),
        // A cluster the hub does not have.
        (0x0502, vec![0x11, 81, 0], (TO_CLIENT, 0x0b, vec![0, 0x81])),
    ] {
        let place = message.clone();
        stick.with(|world| {
            world.act(BUTTON, |device| {
                device.answers.clear();
                vec![(0x0104, cluster, 1, message)]
            })
        });
        let answer = until("an answer", || {
            stick.with(|world| world.device(BUTTON).answers.first().cloned())
        })
        .await?;
        assert_eq!(answer, expected, "{place:x?}");
    }
    // On, and needs no confirmation: the next one is that of Off.
    stick.with(|world| {
        world.act(BUTTON, |device| {
            device.answers.clear();
            vec![
                (0x0104, 6, 1, vec![0x11, 90, 1]),
                (0x0104, 6, 1, vec![0x01, 91, 0]),
            ]
        })
    });
    let answer = until("an answer", || {
        stick.with(|world| world.device(BUTTON).answers.first().cloned())
    })
    .await?;
    assert_eq!(answer, (TO_CLIENT, 0x0b, vec![0, 0]));
    mesh.stop().await?;
    Ok(())
}

fn is_on(stick: &Stick, address: u64) -> bool {
    stick.with(|world| world.device(address).value(1, 6, 0) == Some(&[1]))
}

/// Somebody presses "on" and then "off". The first one has to be repeated, and
/// must not arrive after the second.
#[tokio::test]
async fn the_last_command_counts() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::plug(PLUG)]).await?;
    stick.with(|world| world.device(PLUG).listens = false);
    let first = tokio::spawn({
        let mesh = mesh.clone();
        async move { mesh.command(Eui64(PLUG), 1, 6, 1, &[]).await }
    });
    is_so("the first one is lost", || {
        stick.with(|world| world.lost) == 1
    })
    .await?;
    // The stick gives it up after 40 ms, and the hub waits for half a second
    // then.
    tokio::time::sleep(Duration::from_millis(150)).await;
    stick.with(|world| world.device(PLUG).listens = true);
    mesh.command(Eui64(PLUG), 1, 6, 0, &[]).await?;
    first.await??;
    let commands: Vec<u8> = stick.with(|world| {
        let commands = &world.device(PLUG).commands;
        commands.iter().map(|(_, command, _)| *command).collect()
    });
    assert_eq!(commands, [1, 0]);
    assert!(!is_on(&stick, PLUG));
    mesh.stop().await?;
    Ok(())
}

/// Thirty lamps are switched off at the wall, and it takes the stick two seconds
/// to give up on each message to one of them.
#[tokio::test]
async fn those_without_power_hold_up_nobody() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    let dark = (0..30).map(|number| 0x0300 + number);
    let plugs = dark.clone().chain([PLUG]).map(Device::plug).collect();
    add(&stick, &mesh, plugs).await?;
    mesh.stop().await?;
    stick.with(|world| {
        for address in dark.clone() {
            world.device(address).listens = false;
        }
        world.patience = Duration::from_secs(2);
        world.lost = 0;
    });
    let mesh = start(&stick, &scratch).await?;
    is_so("some are being asked", || {
        stick.with(|world| world.lost) > 0
    })
    .await?;
    let begin = Instant::now();
    mesh.command(Eui64(PLUG), 1, 6, 1, &[]).await?;
    assert!(begin.elapsed() < Duration::from_millis(1500));
    assert!(is_on(&stick, PLUG));
    // Nor do commands to them.
    for address in dark {
        let mesh = mesh.clone();
        tokio::spawn(async move { mesh.command(Eui64(address), 1, 6, 1, &[]).await });
    }
    is_so("the first are on their way", || {
        stick.with(|world| world.lost) > 5
    })
    .await?;
    let begin = Instant::now();
    mesh.command(Eui64(PLUG), 1, 6, 0, &[]).await?;
    assert!(begin.elapsed() < Duration::from_millis(1500));
    mesh.stop().await?;
    Ok(())
}

/// It is asked once at a time, and less and less often.
#[tokio::test]
async fn one_without_power_is_not_asked_all_the_time() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::plug(PLUG)]).await?;
    mesh.stop().await?;
    let mut settings = config(&stick, &scratch);
    settings.timing.silence = Duration::ZERO;
    settings.timing.look = Duration::from_millis(20);
    for (patience, most) in [(Duration::from_secs(20), 1), (Duration::ZERO, 8)] {
        stick.with(|world| {
            world.device(PLUG).listens = false;
            world.patience = patience;
            world.lost = 0;
        });
        let mesh = Mesh::start(settings.clone())?;
        running(&mesh).await?;
        tokio::time::sleep(Duration::from_secs(1)).await;
        // 50 looks in this time.
        let asked = stick.with(|world| world.lost);
        assert!((1..=most).contains(&asked), "{asked} questions");
        if patience.is_zero() {
            // It is asked again some time, without having said a word.
            assert!(asked > 2, "{asked} questions");
            stick.with(|world| world.device(PLUG).listens = true);
            is_so("it is found", || is_available(&mesh, PLUG)).await?;
            // It is gone again, and that is a new beginning.
            stick.with(|world| {
                world.device(PLUG).listens = false;
                world.lost = 0;
            });
            is_so("it is missed", || !is_available(&mesh, PLUG)).await?;
            tokio::time::sleep(Duration::from_millis(400)).await;
            assert!(stick.with(|world| world.lost) > 2);
            // And nobody asks while a question is open.
            stick.with(|world| world.device(PLUG).listens = true);
            is_so("it is found", || is_available(&mesh, PLUG)).await?;
            stick.with(|world| {
                world.patience = Duration::from_secs(20);
                world.device(PLUG).listens = false;
                world.lost = 0;
            });
            is_so("it is asked", || stick.with(|world| world.lost) == 1).await?;
            tokio::time::sleep(Duration::from_millis(400)).await;
            assert_eq!(stick.with(|world| world.lost), 1);
        }
        mesh.stop().await?;
    }
    Ok(())
}

#[tokio::test]
async fn devices_removed_at_the_same_time_are_all_gone() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    let plugs: Vec<u64> = (0..40).map(|number| 0x0300 + number).collect();
    add(
        &stick,
        &mesh,
        plugs.iter().copied().map(Device::plug).collect(),
    )
    .await?;
    let file = scratch.path().join("zigbee-devices.json");
    for pair in plugs.chunks_exact(2) {
        let [first, second] = [pair[0], pair[1]].map(Eui64);
        let (one, other) = tokio::join!(mesh.remove(first), mesh.remove(second));
        assert!(one? && other?);
        let kept = std::fs::read_to_string(&file)?;
        for address in [first, second] {
            let one = format!("\"address\": \"{address}\"");
            assert!(!kept.contains(&one), "{address} is kept");
        }
    }
    mesh.stop().await?;
    Ok(())
}

/// It has confirmed that it leaves, and has something to say all the same.
#[tokio::test]
async fn a_removed_device_does_not_come_back_by_talking() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::plug(PLUG)]).await?;
    let short = stick.with(|world| world.device(PLUG).short);
    assert!(mesh.remove(Eui64(PLUG)).await?);
    let (_, mut events) = mesh.subscribe();
    let asked = stick.with(|world| {
        world.device(PLUG).short = short;
        world.act(PLUG, |device| device.set(1, 6, 0, &[1]));
        world.device(PLUG).asked
    });
    // It is asked who it is, which nobody wants to know then.
    is_so("it has answered", || {
        stick.with(|world| world.device(PLUG).asked) > asked
    })
    .await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    stick.with(|world| world.rejoin(PLUG));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(mesh.devices(), []);
    assert!(events.try_recv().is_err());

    // When somebody adds it again it is welcome at once.
    mesh.permit_join(Duration::from_secs(100)).await?;
    let is_in = stick.with(|world| {
        world.device(PLUG).reset();
        let device = world.device(PLUG).clone();
        world.join(device)
    });
    assert!(is_in);
    is_so("it is set up", || is_set_up(&mesh, PLUG)).await?;
    mesh.stop().await?;
    Ok(())
}

/// A plug without power has lost its short address to a lamp, which does not
/// get what is meant for the plug.
#[tokio::test]
async fn a_command_goes_to_nobody_else() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    let other = PLUG + 0x100;
    add(&stick, &mesh, vec![Device::plug(PLUG), Device::plug(other)]).await?;
    let short = stick.with(|world| {
        world.device(PLUG).listens = false;
        world.rejoin_as(other, PLUG);
        world.device(other).short
    });
    let has = |address: u64| {
        let devices = mesh.devices();
        let device = devices
            .iter()
            .find(|(device, _)| device.address.0 == address);
        device.map(|(device, _)| device.short)
    };
    is_so("it is known", || has(other) == Some(short)).await?;
    assert!(!is_available(&mesh, PLUG));
    let lost = stick.with(|world| world.lost);
    let told = mesh.command(Eui64(PLUG), 1, 6, 1, &[]).await;
    assert!(matches!(told, Err(MeshError::NoAnswer)));
    assert!(!mesh.remove(Eui64(PLUG)).await?);
    // Not even tried: there is no address to send it to.
    assert_eq!(stick.with(|world| world.lost), lost);
    assert!(!is_on(&stick, other));
    // The removed one has taken nothing with it.
    mesh.command(Eui64(other), 1, 6, 1, &[]).await?;
    assert!(is_on(&stick, other));
    // And a device without an address is found when it has one again.
    mesh.stop().await?;
    let mesh = start(&stick, &scratch).await?;
    is_so("it is there", || is_available(&mesh, other)).await?;
    mesh.stop().await?;
    Ok(())
}

/// The first eight things are kept that somebody says who is being asked who it
/// is.
#[tokio::test]
async fn one_who_talks_a_lot_is_not_listened_to_for_ever() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::button(BUTTON)]).await?;
    let (_, mut events) = mesh.subscribe();
    stick.with(|world| {
        let device = world.device(BUTTON);
        device.short = 0x7777;
        for number in 0..12 {
            world.act(BUTTON, |device| device.press(6, number % 2, &[]));
        }
        // It takes its time to say who it is.
        world.device(BUTTON).delay = Duration::from_millis(300);
    });
    for number in 0..8 {
        assert_eq!(command(&mut events).await?, (Eui64(BUTTON), number % 2));
    }
    stick.with(|world| {
        world.device(BUTTON).delay = Duration::ZERO;
        world.act(BUTTON, |device| device.press(6, 2, &[]));
    });
    assert_eq!(command(&mut events).await?, (Eui64(BUTTON), 2));
    mesh.stop().await?;
    Ok(())
}

/// Settings with a look at the devices every 50 ms.
fn attentive(stick: &Stick, scratch: &Scratch) -> cave_home_zigbee::mesh::MeshConfig {
    let mut settings = config(stick, scratch);
    settings.timing.look = Duration::from_millis(50);
    settings
}

/// It was lost on the way, and the plug itself is fine and has nothing to say.
#[tokio::test]
async fn a_device_that_missed_a_message_is_looked_for() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = Mesh::start(attentive(&stick, &scratch))?;
    running(&mesh).await?;
    add(&stick, &mesh, vec![Device::plug(PLUG)]).await?;
    stick.with(|world| world.device(PLUG).listens = false);
    let told = mesh.command(Eui64(PLUG), 1, 6, 1, &[]).await;
    assert!(matches!(told, Err(MeshError::NoAnswer)));
    assert!(!is_available(&mesh, PLUG));
    stick.with(|world| world.device(PLUG).listens = true);
    is_so("it is found", || is_available(&mesh, PLUG)).await?;

    // Whoever wanted it has lost patience before it was clear that it is gone.
    stick.with(|world| {
        world.device(PLUG).listens = false;
        world.patience = Duration::from_millis(300);
    });
    let command = mesh.command(Eui64(PLUG), 1, 6, 1, &[]);
    let told = tokio::time::timeout(Duration::from_millis(900), command).await;
    assert!(told.is_err());
    is_so("it is missed", || !is_available(&mesh, PLUG)).await?;
    mesh.stop().await?;

    // The first question after a start is lost.
    stick.with(|world| world.lost = 0);
    let mesh = Mesh::start(attentive(&stick, &scratch))?;
    running(&mesh).await?;
    is_so("it is asked", || stick.with(|world| world.lost) > 0).await?;
    stick.with(|world| world.device(PLUG).listens = true);
    is_so("it is found", || is_available(&mesh, PLUG)).await?;
    mesh.stop().await?;
    Ok(())
}

/// It was away for long, so it was asked less and less often. Once it is heard
/// that is over, also for the next time.
#[tokio::test]
async fn the_pauses_begin_anew() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mut settings = attentive(&stick, &scratch);
    settings.timing.look = Duration::from_millis(100);
    let mesh = Mesh::start(settings)?;
    running(&mesh).await?;
    add(&stick, &mesh, vec![Device::plug(PLUG)]).await?;
    stick.with(|world| {
        world.device(PLUG).listens = false;
        world.lost = 0;
    });
    let told = mesh.command(Eui64(PLUG), 1, 6, 1, &[]).await;
    assert!(told.is_err());
    // The command was tried twice, and since the first time it is looked for: at
    // about 0.1, 0.3, 0.7, 1.5 and 3.1 seconds, and then not before 6.3.
    is_so("it is asked five times", || {
        stick.with(|world| world.lost) >= 2 + 5
    })
    .await?;
    stick.with(|world| {
        world.device(PLUG).listens = true;
        world.act(PLUG, |device| device.set(1, 6, 0, &[0]));
    });
    is_so("it is back", || is_available(&mesh, PLUG)).await?;
    // Let what it is asked now be answered.
    tokio::time::sleep(Duration::from_millis(100)).await;
    stick.with(|world| world.device(PLUG).listens = false);
    let told = mesh.command(Eui64(PLUG), 1, 6, 1, &[]).await;
    assert!(told.is_err());
    stick.with(|world| world.device(PLUG).listens = true);
    let begin = Instant::now();
    is_so("it is found", || is_available(&mesh, PLUG)).await?;
    assert!(begin.elapsed() < Duration::from_millis(1200));
    mesh.stop().await?;
    Ok(())
}

/// The stick has seen it join, and that is all that is heard.
#[tokio::test]
async fn one_that_joins_without_a_word_is_asked() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    for (address, is_deaf) in [(PLUG, false), (LAMP, true)] {
        let mut settings = attentive(&stick, &scratch);
        if !is_deaf {
            // It is asked soon, and not at the next look.
            settings.timing.look = Duration::from_secs(3600);
        }
        let mesh = Mesh::start(settings)?;
        running(&mesh).await?;
        mesh.permit_join(Duration::from_secs(100)).await?;
        let is_in = stick.with(|world| {
            world.announcements_are_lost = true;
            world.lost = 0;
            world.join(Device {
                listens: !is_deaf,
                ..Device::plug(address)
            })
        });
        assert!(is_in);
        if is_deaf {
            // What it is asked is lost as well, and it is asked again.
            is_so("it has missed them all", || {
                stick.with(|world| world.lost) >= 3
            })
            .await?;
            stick.with(|world| world.device(address).listens = true);
        }
        is_so("it is set up", || is_set_up(&mesh, address)).await?;
        mesh.stop().await?;
    }
    Ok(())
}

/// A question about addresses, say: it is there.
#[tokio::test]
async fn a_device_that_asks_something_is_heard() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::plug(PLUG)]).await?;
    stick.with(|world| world.device(PLUG).listens = false);
    let told = mesh.command(Eui64(PLUG), 1, 6, 1, &[]).await;
    assert!(told.is_err() && !is_available(&mesh, PLUG));
    stick.with(|world| {
        world.device(PLUG).listens = true;
        // IEEE_addr_req
        world.act(PLUG, |_| vec![(0, 0x0001, 0, vec![1, 0, 0, 0, 0])]);
    });
    is_so("it is there", || is_available(&mesh, PLUG)).await?;
    mesh.stop().await?;
    Ok(())
}

/// Somebody pulls a slider. It is asked what it has made of that once, and not
/// after each step.
#[tokio::test]
async fn many_commands_bring_one_look() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mut settings = config(&stick, &scratch);
    settings.timing.settle = Duration::from_millis(500);
    let mesh = Mesh::start(settings)?;
    running(&mesh).await?;
    add(&stick, &mesh, vec![Device::lamp(LAMP)]).await?;
    let before = stick.with(|world| world.device(LAMP).asked);
    for level in 0..20 {
        let level = [100 + level, 0, 0];
        mesh.command(Eui64(LAMP), 11, 8, 4, &level).await?;
    }
    let asked = || stick.with(|world| world.device(LAMP).asked) - before - 20;
    // On/Off, Level Control and Color Control.
    is_so("it is asked", || asked() >= 3).await?;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(asked(), 3);
    mesh.stop().await?;
    Ok(())
}

/// A stick on the network whose cable is out: the connection does not end by
/// itself.
#[tokio::test]
async fn a_stick_that_falls_silent_is_missed() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = Mesh::start(attentive(&stick, &scratch))?;
    running(&mesh).await?;
    // Nothing is under way any more: not the question for the counter, which is
    // asked after the start and then every ten minutes.
    is_so("it is asked", || stick.with(|world| world.counted) > 0).await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    stick.with(|world| world.fault = Some(Fault::CutOff));
    let why = waiting(&mesh).await?;
    assert!(why.contains("does not work"), "{why}");
    stick.with(|world| world.fault = None);
    running(&mesh).await?;
    mesh.stop().await?;
    Ok(())
}

/// The hub keeps what it is told until it can take it, but not without end.
#[tokio::test]
async fn a_stick_that_never_waits_is_left() -> TestResult {
    let stick = Stick::new(14).await?;
    let port = Port::Network {
        address: stick.port.to_string(),
    };
    let (_ncp, mut callbacks) = Ncp::connect(port.open().await?).await?;
    stick.with(|world| {
        world.fault = Some(Fault::NeverWaits);
        for _ in 0..3000 {
            world.chatter(1);
        }
    });
    // Nobody listens for a while.
    is_so("it is left", || stick.with(|world| world.ended) == 1).await?;
    let mut heard = 0;
    let end = loop {
        match callbacks.recv().await {
            Some(Callback::Gone(error)) => break error.to_string(),
            Some(_) => heard += 1,
            None => return Err("it ended without a word".into()),
        }
    };
    assert!((1000..1200).contains(&heard), "{heard}");
    assert!(end.contains("faster"), "{end}");
    Ok(())
}

/// Whoever wanted it has given up while the stick was still trying for the
/// first time.
#[tokio::test]
async fn a_device_is_looked_for_also_if_nobody_waits() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = Mesh::start(attentive(&stick, &scratch))?;
    running(&mesh).await?;
    add(&stick, &mesh, vec![Device::plug(PLUG)]).await?;
    // One that gets its messages is not asked for that.
    mesh.command(Eui64(PLUG), 1, 6, 1, &[]).await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let asked = stick.with(|world| world.device(PLUG).asked);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(stick.with(|world| world.device(PLUG).asked), asked);

    stick.with(|world| {
        world.device(PLUG).listens = false;
        world.patience = Duration::from_millis(900);
    });
    let command = mesh.command(Eui64(PLUG), 1, 6, 1, &[]);
    let told = tokio::time::timeout(Duration::from_millis(300), command).await;
    assert!(told.is_err());
    is_so("it is missed", || !is_available(&mesh, PLUG)).await?;
    mesh.stop().await?;
    Ok(())
}

/// The stick has seen it come back, and what it said itself is lost.
#[tokio::test]
async fn a_device_that_is_back_is_there() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::plug(PLUG)]).await?;
    stick.with(|world| world.device(PLUG).listens = false);
    let told = mesh.command(Eui64(PLUG), 1, 6, 1, &[]).await;
    assert!(told.is_err() && !is_available(&mesh, PLUG));
    stick.with(|world| {
        world.announcements_are_lost = true;
        world.rejoin(PLUG);
    });
    is_so("it is there", || is_available(&mesh, PLUG)).await?;
    mesh.stop().await?;
    Ok(())
}

/// It had no power when somebody removed it, and is back later. It is told once
/// more to leave, and is a device of the home only when somebody adds it again.
#[tokio::test]
async fn a_removed_device_does_not_come_back_when_it_has_power() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    add(&stick, &mesh, vec![Device::plug(PLUG)]).await?;
    stick.with(|world| world.device(PLUG).listens = false);
    assert!(!mesh.remove(Eui64(PLUG)).await?);
    // Much later: nothing is remembered of the moment.
    mesh.stop().await?;
    let mesh = start(&stick, &scratch).await?;
    stick.with(|world| world.rejoin(PLUG));
    let has_left =
        |world: &mut World| world.device(PLUG).short == cave_home_zigbee_stick::devices::NOWHERE;
    is_so("it has left", || stick.with(has_left)).await?;
    assert_eq!(mesh.devices(), []);
    assert_eq!(mesh.newcomers(), []);

    let plug = stick.with(|world| {
        world.device(PLUG).reset();
        world.device(PLUG).clone()
    });
    add(&stick, &mesh, vec![plug]).await?;
    mesh.stop().await?;
    Ok(())
}

/// One that says nothing after it has joined is known by its address, and can be
/// removed.
#[tokio::test]
async fn a_newcomer_without_a_word_is_known_by_its_address() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    mesh.permit_join(Duration::from_secs(100)).await?;
    let silent = Device {
        listens: false,
        ..Device::plug(PLUG)
    };
    assert!(stick.with(|world| world.join(silent)));
    is_so("it is there", || mesh.newcomers() == [Eui64(PLUG)]).await?;
    assert_eq!(mesh.devices(), []);
    assert!(!mesh.remove(Eui64(PLUG)).await?);
    assert_eq!(mesh.newcomers(), []);
    mesh.stop().await?;
    Ok(())
}

/// Whoever goes away while the network is being opened leaves it closed.
#[tokio::test]
async fn a_network_that_nobody_waits_for_is_closed() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    let before = stick.with(|world| world.policy.get(&0).copied());
    // Whoever waits goes away after so many steps, later and later, until the
    // network is open before that.
    let mut steps = 1;
    let mut is_done = false;
    while !is_done {
        {
            let mut opening = std::pin::pin!(mesh.permit_join(Duration::from_secs(200)));
            for _ in 0..steps {
                tokio::select! {
                    biased;
                    opened = &mut opening => {
                        opened?;
                        is_done = true;
                        break;
                    }
                    () = tokio::task::yield_now() => {}
                }
            }
        }
        if is_done {
            mesh.stop_joining().await?;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        is_so("it is closed", || {
            stick.with(|world| !world.is_open() && world.policy.get(&0).copied() == before)
        })
        .await?;
        steps *= 2;
    }
    assert!(steps > 2, "it was open at once");

    // Closed while it is being opened, and opened again right after that.
    let (opened, closed) = tokio::join!(
        mesh.permit_join(Duration::from_secs(200)),
        mesh.stop_joining()
    );
    assert!(opened.is_err() && closed.is_ok());
    assert!(!stick.with(|world| world.is_open()));
    let (closed, opened) = tokio::join!(
        mesh.stop_joining(),
        mesh.permit_join(Duration::from_secs(200))
    );
    assert!(opened.is_ok() && closed.is_ok());
    assert!(stick.with(|world| world.is_open()));
    mesh.stop().await?;
    Ok(())
}

/// Whoever waits has gone when the network is open, and has not heard that it is.
#[tokio::test]
async fn a_network_of_which_nobody_hears_is_closed() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    {
        let mut opening = std::pin::pin!(mesh.permit_join(Duration::from_secs(200)));
        tokio::select! {
            biased;
            opened = &mut opening => return Err(format!("it is quick: {opened:?}").into()),
            () = std::future::ready(()) => {}
        }
        is_so("it is open", || stick.with(|world| world.is_open())).await?;
        // The stick has said so by now, and nobody has listened.
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    is_so("it is closed", || !stick.with(|world| world.is_open())).await?;
    mesh.stop().await?;
    Ok(())
}

/// Somebody locks a door at its keypad and opens it again while the hub asks what
/// has happened. The hub asks once more.
#[tokio::test]
async fn what_happens_while_a_lock_is_asked_is_not_missed() -> TestResult {
    const DOOR: u64 = 0x0200_0000_0000_00e1;
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    let lock = Device {
        reports: false,
        ..Device::lock(DOOR, false)
    };
    add(&stick, &mesh, vec![lock]).await?;
    let (_, mut events) = mesh.subscribe();
    let happens = |state: u8, delay: u64| {
        stick.with(|world| {
            world.device(DOOR).delay = Duration::ZERO;
            world.act(DOOR, |lock| {
                lock.attributes.insert((1, 0x101, 0), (0x30, vec![state]));
                let event = vec![0x09, 0x70 + state, 0x20, 0, state, 0, 0, 0, 0, 0, 0, 0];
                vec![(0x0104, 0x101, 1, event)]
            });
            world.device(DOOR).delay = Duration::from_millis(delay);
        });
    };
    let asked = stick.with(|world| world.device(DOOR).asked);
    happens(1, 400);
    // It is asked, and its answer takes its time.
    is_so("it is asked", || {
        stick.with(|world| world.device(DOOR).asked) >= asked + 2
    })
    .await?;
    happens(2, 0);
    until_value(&mut events, DOOR, 2).await?;
    mesh.stop().await?;
    Ok(())
}

/// A device that sleeps asks now and then whether the hub is there, in one of two
/// ways. Without an answer it would look for another network.
#[tokio::test]
async fn a_device_that_asks_for_the_hub_gets_an_answer() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    let lock = captured::locks(LAMP).swap_remove(0);
    let (address, endpoint) = (lock.device.address, lock.endpoint);
    add(&stick, &mesh, vec![lock.device]).await?;
    let is_bound = stick.with(|world| world.device(address).bindings.contains(&(endpoint, 0x20)));
    assert!(is_bound);
    stick.with(|world| {
        world.act(address, |device| {
            device.answers.clear();
            let check_in = (0x0104, 0x0020, endpoint, vec![0x09, 0x51, 0x00]);
            // Both attributes of Keep Alive, and one that there is not.
            let read = vec![0x00, 0x52, 0x00, 0, 0, 1, 0, 2, 0];
            vec![check_in, (0x0104, 0x0025, endpoint, read)]
        })
    });
    is_so("both are answered", || {
        stick.with(|world| {
            let device = world.device(address);
            let is_checked = device.commands.contains(&(0x20, 0x00, vec![0, 0, 0]));
            is_checked && !device.answers.is_empty()
        })
    })
    .await?;
    let device = stick.with(|world| world.device(address).clone());
    let expected = [0, 0, 0, 0x20, 10, 1, 0, 0, 0x21, 0x2c, 0x01, 2, 0, 0x86];
    let (_, command, payload) = &device.answers[0];
    assert_eq!((*command, payload.as_slice()), (0x01, &expected[..]));
    assert_eq!(device.open_messages, 0);
    mesh.stop().await?;
    Ok(())
}

/// The commands of Poll Control that a device has got.
fn about_polling(stick: &Stick, address: u64) -> Vec<(u8, Vec<u8>)> {
    let commands = stick.with(|world| world.device(address).commands.clone());
    let commands = commands
        .into_iter()
        .filter(|(cluster, ..)| *cluster == 0x20);
    commands.map(|(_, id, payload)| (id, payload)).collect()
}

/// While a question waits for it, a device that asks for the hub is to look for its
/// messages often, and no longer than that.
#[tokio::test]
async fn a_device_stays_awake_while_something_waits_for_it() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    let mut radiator = Device::radiator(LAMP);
    radiator.endpoints[0].inputs.push(0x20);
    add(&stick, &mesh, vec![radiator]).await?;
    stick.with(|world| world.device(LAMP).listens = false);
    let asking = tokio::spawn({
        let mesh = mesh.clone();
        async move { mesh.read(Eui64(LAMP), 1, 0x201, &[0]).await }
    });
    let lost = stick.with(|world| world.lost);
    is_so("it was tried", || stick.with(|world| world.lost > lost)).await?;
    // It speaks, and takes a while with its answers.
    stick.with(|world| {
        world.act(LAMP, |device| {
            device.listens = true;
            device.delay = Duration::from_millis(1200);
            vec![(0x0104, 0x0020, 1, vec![0x09, 0x51, 0x00])]
        })
    });
    // Ten seconds, in quarters of one.
    let begins = (0x00, vec![1, 40, 0]);
    is_so("it is to stay awake", || {
        about_polling(&stick, LAMP) == [begins.clone()]
    })
    .await?;
    assert!(!asking.is_finished());
    let values = tokio::time::timeout(crate::support::WAIT, asking).await???;
    assert_eq!(values.len(), 1);
    assert_eq!(about_polling(&stick, LAMP).len(), 1, "not before");
    let ends = (0x01, Vec::new());
    is_so("it may sleep again", || {
        about_polling(&stick, LAMP) == [begins.clone(), ends.clone()]
    })
    .await?;
    // Now nothing waits.
    stick.with(|world| world.act(LAMP, |_| vec![(0x0104, 0x0020, 1, vec![0x09, 0x52, 0x00])]));
    let sleeps_on = (0x00, vec![0, 0, 0]);
    is_so("it need not", || {
        about_polling(&stick, LAMP).last() == Some(&sleeps_on)
    })
    .await?;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(about_polling(&stick, LAMP), [begins, ends, sleeps_on]);
    mesh.stop().await?;
    Ok(())
}

/// A device from before the hub knew of Poll Control is told once where to ask for
/// it, and not at every start.
#[tokio::test]
async fn a_device_from_before_asks_for_the_hub_as_well() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    let mut radiator = Device::radiator(LAMP);
    radiator.endpoints[0].inputs.push(0x20);
    add(&stick, &mesh, vec![radiator]).await?;
    mesh.stop().await?;

    let file = scratch.path().join("zigbee-devices.json");
    let kept = std::fs::read_to_string(&file)?;
    assert!(kept.contains("\"checks_in\": true"), "{kept}");
    std::fs::write(
        &file,
        kept.replace("\"checks_in\": true", "\"earlier\": true"),
    )?;
    let place = (1, 0x20);
    stick.with(|world| world.device(LAMP).bindings.clear());
    for is_bound in [true, false] {
        let mesh = start(&stick, &scratch).await?;
        let is_there = || stick.with(|world| world.device(LAMP).bindings.contains(&place));
        if is_bound {
            is_so("it is bound", is_there).await?;
        } else {
            let asked = stick.with(|world| world.device(LAMP).asked);
            is_so("it is asked", || {
                stick.with(|world| world.device(LAMP).asked > asked)
            })
            .await?;
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert!(!is_there());
        }
        // The other bindings are not made again.
        let count = stick.with(|world| world.device(LAMP).bindings.len());
        assert_eq!(count, usize::from(is_bound));
        tokio::time::sleep(Duration::from_millis(50)).await;
        mesh.stop().await?;
        stick.with(|world| world.device(LAMP).bindings.clear());
    }
    Ok(())
}

/// Wait until a lock says this state.
async fn until_value(
    events: &mut tokio::sync::mpsc::UnboundedReceiver<MeshEvent>,
    from: u64,
    wanted: u64,
) -> TestResult {
    while value(events, from, (0x101, 0)).await?.as_u64() != Some(wanted) {}
    Ok(())
}

/// How many devices are in the file, whatever is known of them.
fn kept(scratch: &Scratch) -> usize {
    let text = std::fs::read_to_string(scratch.path().join("zigbee-devices.json"));
    text.unwrap_or_default().matches("\"stage\"").count()
}

#[tokio::test]
async fn one_that_was_not_let_in_is_not_kept() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mesh = start(&stick, &scratch).await?;
    stick.with(|world| world.refuse(Device::plug(PLUG)));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(stick.with(|world| world.device(PLUG).asked), 0);
    mesh.stop().await?;
    assert_eq!(kept(&scratch), 0);
    Ok(())
}

/// Those that join and never say what they are take the place of nobody, and
/// their number has an end.
#[tokio::test]
async fn silent_newcomers_hold_up_nobody() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mut settings = config(&stick, &scratch);
    settings.timing.look = Duration::from_millis(50);
    let mesh = Mesh::start(settings)?;
    running(&mesh).await?;
    add(&stick, &mesh, vec![Device::plug(PLUG)]).await?;
    mesh.permit_join(Duration::from_secs(200)).await?;
    stick.with(|world| {
        world.patience = Duration::from_millis(700);
        for number in 0..150 {
            assert!(world.join(Device {
                listens: false,
                ..Device::plug(0x0500 + number)
            }));
        }
        world.lost = 0;
    });
    // They are asked again and again by now.
    is_so("all were asked", || stick.with(|world| world.lost) > 40).await?;
    let (_, mut events) = mesh.subscribe();
    let begin = Instant::now();
    mesh.command(Eui64(PLUG), 1, 6, 1, &[]).await?;
    value(&mut events, PLUG, (6, 0)).await?;
    assert!(begin.elapsed() < Duration::from_millis(600));
    mesh.stop().await?;
    assert_eq!(kept(&scratch), 1 + 100);
    Ok(())
}
