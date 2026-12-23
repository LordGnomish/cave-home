// SPDX-License-Identifier: Apache-2.0
//! The session of two members of a home (Matter core specification, 4.14.2).

use crate::TestResult;
use cave_home_matter::case::{Answer, Initiator, Responder, Resumption, Second};
use cave_home_matter::cert::Certificate;
use cave_home_matter::crypto::KeyPair;
use cave_home_matter::identity::Membership;

const FABRIC: u64 = 0xFAB1;

/// A home that makes members.
struct Home {
    key: KeyPair,
    root: Certificate,
    epoch: [u8; 16],
}

impl Home {
    fn new() -> TestResult<Self> {
        let key = KeyPair::generate();
        let root = Certificate::of_home(&key, 1)?;
        Ok(Self {
            key,
            root,
            epoch: [4; 16],
        })
    }

    fn member(&self, node: u64) -> TestResult<Membership> {
        let own = KeyPair::generate();
        let certificate =
            Certificate::of_member(&self.key, &self.root, FABRIC, node, own.public())?;
        let (certificate, root) = (certificate.to_bytes(), self.root.to_bytes());
        Ok(Membership::new(&root, certificate, None, own, &self.epoch)?)
    }
}

type Both = (cave_home_matter::case::Established, cave_home_matter::case::Established);

/// Have `hub` call `device`, with what they remember of the last time.
fn meet(
    hub: &Membership,
    device: &Membership,
    node: u64,
    of_hub: Option<&Resumption>,
    of_device: Option<&Resumption>,
) -> TestResult<(Both, bool)> {
    let (first, sigma1) = Initiator::begin(hub, node, 0x1111, of_hub)?;
    let remembers = |id: &[u8; 16]| of_device.filter(|known| known.id == *id).cloned();
    match Responder::on_sigma1(device, 0x2222, &sigma1, remembers)? {
        Answer::Full(second, sigma2) => {
            let Second::Full(of_hub, sigma3) = first.on_sigma2(hub, &sigma2)? else {
                return Err("a full answer was taken for a short one".into());
            };
            Ok(((of_hub, second.on_sigma3(device, &sigma3)?), false))
        }
        Answer::Resumed(of_device, sigma2) => {
            let of_hub = first.on_sigma2_resume(&sigma2)?;
            Ok(((of_hub, of_device), true))
        }
    }
}

#[test]
fn two_members_of_a_home_have_the_same_keys_in_the_end() -> TestResult {
    let home = Home::new()?;
    let (hub, device) = (home.member(1)?, home.member(2)?);
    let ((of_hub, of_device), is_resumed) = meet(&hub, &device, 2, None, None)?;
    assert!(!is_resumed);
    assert_eq!(of_hub.keys, of_device.keys);
    assert_eq!((of_hub.peer.node, of_device.peer.node), (2, 1));
    assert_eq!((of_hub.peer_session, of_device.peer_session), (0x2222, 0x1111));
    Ok(())
}

#[test]
fn a_session_goes_on_without_certificates() -> TestResult {
    let home = Home::new()?;
    let (hub, device) = (home.member(1)?, home.member(2)?);
    let ((one, other), _) = meet(&hub, &device, 2, None, None)?;
    let known = (one.resumption.clone(), other.resumption.clone());
    let ((of_hub, of_device), is_resumed) =
        meet(&hub, &device, 2, Some(&known.0), Some(&known.1))?;
    assert!(is_resumed);
    assert_eq!(of_hub.keys, of_device.keys);
    assert_ne!(of_hub.keys, one.keys);
    assert_eq!((of_hub.peer.node, of_device.peer.node), (2, 1));
    // The next time they go by another name, and that works as well.
    assert_ne!(of_hub.resumption.id, known.0.id);
    let (again, new) = (of_hub.resumption, of_device.resumption);
    assert!(meet(&hub, &device, 2, Some(&again), Some(&new))?.1);
    Ok(())
}

#[test]
fn a_device_that_has_forgotten_the_last_session_makes_a_new_one() -> TestResult {
    let home = Home::new()?;
    let (hub, device) = (home.member(1)?, home.member(2)?);
    let ((one, _), _) = meet(&hub, &device, 2, None, None)?;
    let ((of_hub, of_device), is_resumed) = meet(&hub, &device, 2, Some(&one.resumption), None)?;
    assert!(!is_resumed);
    assert_eq!(of_hub.keys, of_device.keys);
    // One that remembers something else does so as well.
    let other = Resumption {
        secret: [1; 32],
        ..one.resumption.clone()
    };
    let (_, is_resumed) = meet(&hub, &device, 2, Some(&one.resumption), Some(&other))?;
    assert!(!is_resumed);
    Ok(())
}

#[test]
fn a_device_answers_only_when_it_is_meant() -> TestResult {
    let home = Home::new()?;
    let (hub, device) = (home.member(1)?, home.member(2)?);
    assert!(meet(&hub, &device, 3, None, None).is_err());
    let neighbour = Home::new()?.member(2)?;
    assert!(meet(&hub, &neighbour, 2, None, None).is_err());
    Ok(())
}

/// Somebody who listens to the call and knows the key of the group, as every
/// member does, still is not the member that was called.
#[test]
fn another_member_cannot_answer_for_a_device() -> TestResult {
    let home = Home::new()?;
    let (hub, other) = (home.member(1)?, home.member(3)?);
    let (first, _) = Initiator::begin(&hub, 2, 0x1111, None)?;
    let (_, for_other) = Initiator::begin(&hub, 3, 0x1111, None)?;
    let Answer::Full(_, sigma2) = Responder::on_sigma1(&other, 9, &for_other, |_| None)? else {
        return Err("there was nothing to resume".into());
    };
    assert!(first.on_sigma2(&hub, &sigma2).is_err());
    Ok(())
}

#[test]
fn a_changed_message_ends_the_conversation() -> TestResult {
    let home = Home::new()?;
    let (hub, device) = (home.member(1)?, home.member(2)?);
    let (first, sigma1) = Initiator::begin(&hub, 2, 0x1111, None)?;
    let Answer::Full(second, mut sigma2) = Responder::on_sigma1(&device, 9, &sigma1, |_| None)?
    else {
        return Err("there was nothing to resume".into());
    };
    let Second::Full(_, mut sigma3) = first.clone().on_sigma2(&hub, &sigma2)? else {
        return Err("there was nothing to resume".into());
    };
    if let Some(byte) = sigma3.iter_mut().nth_back(9) {
        *byte ^= 1;
    }
    assert!(second.on_sigma3(&device, &sigma3).is_err());
    let place = sigma2.len() - 40;
    if let Some(byte) = sigma2.get_mut(place) {
        *byte ^= 1;
    }
    assert!(first.on_sigma2(&hub, &sigma2).is_err());
    Ok(())
}

#[test]
fn a_certificate_of_another_key_is_no_membership() -> TestResult {
    let home = Home::new()?;
    let own = KeyPair::generate();
    let certificate = Certificate::of_member(&home.key, &home.root, FABRIC, 5, own.public())?;
    let root = home.root.to_bytes();
    let made = |key: KeyPair| {
        Membership::new(&root, certificate.to_bytes(), None, key, &home.epoch).is_ok()
    };
    assert!(made(own));
    assert!(!made(KeyPair::generate()));
    Ok(())
}
