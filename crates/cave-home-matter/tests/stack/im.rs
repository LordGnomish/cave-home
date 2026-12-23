// SPDX-License-Identifier: Apache-2.0
//! What is asked of a device and what it answers (Matter core specification,
//! chapters 8 and 10.6). The bytes are put together by hand from the numbers in
//! the specification.

use crate::{TestResult, hex};
use cave_home_matter::im::{
    Attribute, AttributePath, Command, EventPath, Report, SubscribeRequest, command_response,
    invoke_request, read_request, status_of, status_response, subscribe_request,
    subscribe_response, timed_request, write_request, write_response,
};
use cave_home_matter::tlv::Value;

const ON_OFF: Attribute = Attribute {
    endpoint: 1,
    cluster: 6,
    attribute: 0,
};

#[test]
fn a_question_for_attributes_is_written_as_specified() -> TestResult {
    let paths = [
        AttributePath::from(ON_OFF),
        AttributePath {
            endpoint: Some(0),
            cluster: Some(0x28),
            attribute: None,
        },
    ];
    assert_eq!(
        read_request(&paths),
        hex(
            "15 36 00  17 24 02 01 24 03 06 24 04 00 18  17 24 02 00 24 03 28 18  18
             28 03 24 ff 0b 18"
        )?
    );
    Ok(())
}

#[test]
fn a_command_is_written_as_specified() -> TestResult {
    let on = Command {
        endpoint: 1,
        cluster: 6,
        command: 1,
    };
    assert_eq!(
        invoke_request(on, Value::Struct(vec![]), false),
        hex(
            "15 28 00 28 01 36 02  15 37 00 24 00 01 24 01 06 24 02 01 18 35 01 18 18  18
             24 ff 0b 18"
        )?
    );
    assert_eq!(timed_request(10_000), hex("15 25 00 10 27 24 ff 0b 18")?);
    assert_eq!(status_response(0), hex("15 24 00 00 24 ff 0b 18")?);
    Ok(())
}

#[test]
fn a_change_is_written_as_specified() -> TestResult {
    assert_eq!(
        write_request(ON_OFF, Value::Bool(true), true),
        hex(
            "15 28 00 29 01 36 02  15 37 01 24 02 01 24 03 06 24 04 00 18 29 02 18  18
             28 03 24 ff 0b 18"
        )?
    );
    Ok(())
}

#[test]
fn a_subscription_is_written_as_specified() -> TestResult {
    let request = SubscribeRequest {
        soonest: 0,
        latest: 60,
        attributes: vec![AttributePath::ALL],
        events: vec![EventPath {
            endpoint: None,
            cluster: Some(0x3B),
        }],
        first_event: Some(7),
    };
    assert_eq!(
        subscribe_request(&request),
        hex(
            "15 28 00 24 01 00 24 02 3c 36 03 17 18 18  36 04 17 24 02 3b 29 04 18 18
             36 05 15 24 01 07 18 18  29 07 24 ff 0b 18"
        )?
    );
    let (id, latest) = subscribe_response(&hex("15 26 00 78 56 34 12 25 02 2c 01 24 ff 0b 18")?)?;
    assert_eq!((id, latest), (0x1234_5678, 300));
    Ok(())
}

#[test]
fn a_report_says_what_has_changed() -> TestResult {
    let report = Report::from_bytes(&hex("15 24 00 05 36 01
           15 35 01 24 00 09 37 01 24 02 01 24 03 06 24 04 00 18 29 02 18 18
           15 35 00 37 00 24 02 01 24 03 07 24 04 00 18 35 01 24 00 c3 18 18 18
         18 36 02
           15 35 01 37 00 24 01 01 24 02 3b 24 03 01 18 24 01 2a 24 02 01 24 04 09
              35 07 24 00 01 18 18 18
         18 29 03 24 ff 0b 18")?)?;
    assert_eq!(report.subscription, Some(5));
    assert!(report.has_more);
    assert!(report.wants_answer);
    let [on, other] = report.attributes.as_slice() else {
        return Err("two attributes".into());
    };
    assert_eq!((on.at, on.is_added), (ON_OFF, false));
    assert_eq!(on.value, Ok(Value::Bool(true)));
    assert_eq!(other.at.cluster, 7);
    assert_eq!(other.value, Err(0xC3));
    let [event] = report.events.as_slice() else {
        return Err("one event".into());
    };
    assert_eq!((event.endpoint, event.cluster, event.event), (1, 0x3B, 1));
    assert_eq!(event.number, 42);
    assert_eq!(event.data.get(0).and_then(Value::number::<u8>), Some(1));
    Ok(())
}

/// 10.6.4.3.1: a list that is too long for one message comes in parts.
#[test]
fn a_part_of_a_list_is_told_from_the_whole() -> TestResult {
    let report = Report::from_bytes(&hex("15 36 01
           15 35 01 37 01 24 02 00 24 03 1d 24 04 03 18 36 02 18 18 18
           15 35 01 37 01 24 02 00 24 03 1d 24 04 03 34 05 18 24 02 07 18 18
         18 29 04 24 ff 0b 18")?)?;
    assert_eq!(report.subscription, None);
    assert!(!report.has_more);
    assert!(!report.wants_answer);
    let added: Vec<_> = report.attributes.iter().map(|one| one.is_added).collect();
    assert_eq!(added, [false, true]);
    Ok(())
}

#[test]
fn the_answer_to_a_command_is_a_status_or_values() -> TestResult {
    let status = |code: &str| {
        hex(&format!(
            "15 28 00 36 01 15 35 01 37 00 24 00 01 24 01 06 24 02 01 18 35 01 {code} 18 18 18 18
             24 ff 0b 18"
        ))
    };
    assert_eq!(command_response(&status("24 00 00")?)?, None);
    let refused = command_response(&status("24 00 81")?);
    assert!(refused.is_err());
    let own_reason = command_response(&status("24 00 01 24 01 02")?);
    assert!(own_reason.is_err());
    let values = hex("15 28 00 36 01 15 35 00 37 00 24 00 00 24 01 30 24 02 01 18
             35 01 24 00 00 2c 01 00 18 18 18 18 24 ff 0b 18")?;
    let values = command_response(&values)?.ok_or("there are values")?;
    assert_eq!(values.get(0).and_then(Value::number::<u8>), Some(0));
    Ok(())
}

#[test]
fn the_answer_to_a_change_says_whether_it_was_made() -> TestResult {
    let answer = |code: &str| {
        hex(&format!(
            "15 36 00 15 37 00 24 02 01 24 03 06 24 04 00 18 35 01 {code} 18 18 18 24 ff 0b 18"
        ))
    };
    assert!(write_response(&answer("24 00 00")?).is_ok());
    assert!(write_response(&answer("24 00 88")?).is_err());
    assert_eq!(status_of(&status_response(0x9C))?, 0x9C);
    Ok(())
}

#[test]
fn what_makes_no_sense_is_refused() -> TestResult {
    for bytes in ["15 18", "16 18", "00"] {
        let bytes = hex(bytes)?;
        assert!(command_response(&bytes).is_err());
        assert!(write_response(&bytes).is_err());
        assert!(subscribe_response(&bytes).is_err());
        assert!(status_of(&bytes).is_err());
    }
    // A report without anything in it is one that says that the device is there.
    let report = Report::from_bytes(&hex("15 24 00 05 24 ff 0b 18")?)?;
    assert!(report.attributes.is_empty() && report.events.is_empty());
    Ok(())
}
