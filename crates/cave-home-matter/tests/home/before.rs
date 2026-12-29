// SPDX-License-Identifier: Apache-2.0
//! A hub and a device that an earlier program made members of one home.
//!
//! The files in `tests/written-2026-12-29` are those of an invented home. The
//! program of that day wrote them, and they are never written again: with each
//! later one the two have to know each other. `matter-home.json` is the file of
//! the hub. `device.txt` has the certificates that the device was given. Every
//! key is one number again and again. How they were made stands in the
//! `README.md` of that folder in `cave-home-kine-rs`.

use crate::TestResult;
use crate::support::Folder;
use cave_home_matter::case::{Answer, Established, Initiator, Responder, Resumption};
use cave_home_matter::cert::Member;
use cave_home_matter::crypto::KeyPair;
use cave_home_matter::identity::Membership;
use cave_home_matter::store::{FILE_NAME, Known, Remembered, Store};
use std::fs;

const OF_THE_HUB: &str = include_str!("../written-2026-12-29/matter-home.json");
const OF_THE_DEVICE: &str = include_str!("../written-2026-12-29/device.txt");

const FABRIC: u64 = 3;
const HUB: u64 = 4;
const DEVICE: u64 = 5;

/// The hub, with what it knows of its only device.
fn hub() -> TestResult<(Membership, Known)> {
    let folder = Folder::new()?;
    fs::write(folder.path().join(FILE_NAME), OF_THE_HUB)?;
    let store = Store::open(folder.path())?;
    // By this name the device says that it is there.
    let name = store.authority().instance(DEVICE)?;
    assert_eq!(name, "A47902CC87BFCFB8-0000000000000005");
    let known = store.devices().first().ok_or("no device")?.clone();
    Ok((store.authority().hub()?, known))
}

fn device() -> TestResult<Membership> {
    let given = |name| {
        let line = OF_THE_DEVICE
            .lines()
            .find_map(|line| line.strip_prefix(name));
        hex::decode(line.unwrap_or_default().trim())
    };
    let key = KeyPair::from_secret(&[6; 32])?;
    let (root, certificate) = (given("root")?, given("certificate")?);
    Ok(Membership::new(&root, certificate, None, key, &[2; 16])?)
}

fn know_each_other(of_hub: &Established, of_device: &Established) {
    assert_eq!(of_hub.keys, of_device.keys);
    let of = |node| Member {
        node,
        fabric: FABRIC,
        tags: vec![],
    };
    assert_eq!((&of_hub.peer, &of_device.peer), (&of(DEVICE), &of(HUB)));
}

/// The case to avoid: a device that was paired with the version of today and has
/// to be paired again.
#[test]
fn a_device_that_an_earlier_program_added_is_still_a_member() -> TestResult {
    let ((hub, known), device) = (hub()?, device()?);
    let expected = Known {
        node: DEVICE,
        maker: 0xFFF1,
        product: 0x8000,
        address: Some(([127, 0, 0, 1], 5540).into()),
        last_event: Some(7),
        last_session: Some(Remembered {
            id: [7; 16],
            secret: [8; 32],
        }),
    };
    assert_eq!(known, expected);
    let (call, sigma1) = Initiator::begin(&hub, DEVICE, 1, None)?;
    let Answer::Full(answer, sigma2) = Responder::on_sigma1(&device, 2, &sigma1, |_| None)? else {
        return Err("there was nothing to go on from".into());
    };
    let (of_hub, sigma3) = call.on_sigma2(&hub, &sigma2)?;
    know_each_other(&of_hub, &answer.on_sigma3(&device, &sigma3)?);
    Ok(())
}

/// The usual way after a restart of the hub.
#[test]
fn the_last_session_with_an_earlier_program_goes_on() -> TestResult {
    let ((hub, known), device) = (hub()?, device()?);
    let last = known.last_session.ok_or("no session")?;
    let with = |node| Resumption {
        id: last.id,
        secret: last.secret,
        peer: Member {
            node,
            fabric: FABRIC,
            tags: vec![],
        },
    };
    let (call, sigma1) = Initiator::begin(&hub, DEVICE, 1, Some(&with(DEVICE)))?;
    let remembers = |id: &[u8; 16]| (*id == last.id).then(|| with(HUB));
    let Answer::Resumed(of_device, sigma2) = Responder::on_sigma1(&device, 2, &sigma1, remembers)?
    else {
        return Err("the device does not know the last session".into());
    };
    know_each_other(&call.on_sigma2_resume(&sigma2)?, &of_device);
    Ok(())
}
