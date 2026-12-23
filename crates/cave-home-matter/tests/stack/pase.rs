// SPDX-License-Identifier: Apache-2.0
//! The first session with a device, which only the code on its box opens
//! (Matter core specification, 4.14.1).

use crate::TestResult;
use cave_home_matter::pase::{Commissioner, Device, PbkdfParameters};
use cave_home_matter::session::Timing;
use cave_home_matter::spake2p::Knowledge;
use cave_home_matter::tlv::Value;

const PASSCODE: u32 = 20_202_021;

fn parameters() -> PbkdfParameters {
    PbkdfParameters {
        iterations: 1000,
        salt: b"SPAKE2P Key Salt".to_vec(),
    }
}

fn device() -> TestResult<Device> {
    let parameters = parameters();
    let knowledge = Knowledge::from_passcode(PASSCODE, &parameters.salt, parameters.iterations)?;
    Ok(Device::new(knowledge.verifier(), parameters, 0x2222))
}

#[test]
fn both_sides_have_the_same_keys_in_the_end() -> TestResult {
    let (hub, request) = Commissioner::begin(PASSCODE, 0x1111);
    let (device, response) = device()?.on_request(&request, Some(Timing::default()))?;
    let (hub, pake1) = hub.on_response(&response)?;
    let (device, pake2) = device.on_pake1(&pake1)?;
    let (of_hub, pake3) = hub.on_pake2(&pake2)?;
    let of_device = device.on_pake3(&pake3)?;
    assert_eq!(of_hub.keys, of_device.keys);
    assert_ne!(of_hub.keys.i2r_key, of_hub.keys.r2i_key);
    // Each of them calls the session by the number of the other one.
    assert_eq!(
        (of_hub.peer_session, of_device.peer_session),
        (0x2222, 0x1111)
    );
    Ok(())
}

#[test]
fn a_device_with_another_code_is_noticed_before_it_learns_anything() -> TestResult {
    let (hub, request) = Commissioner::begin(PASSCODE + 1, 1);
    let (device, response) = device()?.on_request(&request, None)?;
    let (hub, pake1) = hub.on_response(&response)?;
    let (_, pake2) = device.on_pake1(&pake1)?;
    assert!(hub.on_pake2(&pake2).is_err());
    Ok(())
}

#[test]
fn a_hub_with_another_code_is_not_let_in() -> TestResult {
    let (hub, request) = Commissioner::begin(PASSCODE, 1);
    let (device, response) = device()?.on_request(&request, None)?;
    let (_, pake1) = hub.on_response(&response)?;
    let (device, _) = device.on_pake1(&pake1)?;
    let wrong = Value::structure([(1, Some(Value::Bytes(vec![0; 32])))]).to_bytes();
    assert!(device.on_pake3(&wrong).is_err());
    Ok(())
}

/// What the device says is a part of the key: it cannot be changed on the way.
#[test]
fn an_answer_to_another_question_is_refused() -> TestResult {
    let (hub, _) = Commissioner::begin(PASSCODE, 1);
    let (_, request) = Commissioner::begin(PASSCODE, 1);
    let (_, response) = device()?.on_request(&request, None)?;
    assert!(hub.on_response(&response).is_err());
    let (hub, _) = Commissioner::begin(PASSCODE, 1);
    assert!(hub.on_response(b"nothing").is_err());
    Ok(())
}

/// A device could ask for so many rounds that the hub is busy for hours.
#[test]
fn the_rounds_have_a_limit() -> TestResult {
    for (iterations, salt) in [(100_001, 16), (999, 16), (1000, 15), (1000, 33)] {
        let parameters = PbkdfParameters {
            iterations,
            salt: vec![1; salt],
        };
        assert!(parameters.validate().is_err(), "{iterations} {salt}");
        let verifier = Knowledge::from_passcode(PASSCODE, &[1; 16], 1000)?.verifier();
        let device = Device::new(verifier, parameters, 1);
        let (hub, request) = Commissioner::begin(PASSCODE, 1);
        let (_, response) = device.on_request(&request, None)?;
        assert!(hub.on_response(&response).is_err(), "{iterations} {salt}");
    }
    Ok(())
}

#[test]
fn the_device_says_how_fast_it_answers() -> TestResult {
    let (hub, request) = Commissioner::begin(PASSCODE, 1);
    let slow = Timing {
        idle_ms: 5000,
        active_ms: 2000,
        threshold_ms: 1000,
    };
    let (device, response) = device()?.on_request(&request, Some(slow))?;
    let (hub, pake1) = hub.on_response(&response)?;
    let (_, pake2) = device.on_pake1(&pake1)?;
    assert_eq!(hub.on_pake2(&pake2)?.0.timing, Some(slow));
    Ok(())
}
