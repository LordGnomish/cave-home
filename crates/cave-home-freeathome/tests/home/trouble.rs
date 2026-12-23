// SPDX-License-Identifier: Apache-2.0
//! Slow, broken and endless answers.

use crate::house::UUID;
use crate::point::AccessPoint;
use crate::support::{House, TestResult, quick};
use cave_home_freeathome::{FreeAtHomeStatus, Lang};
use serde_json::json;
use std::time::Duration;

#[tokio::test]
async fn a_slow_access_point_is_waited_for() -> TestResult {
    let point = AccessPoint::start().await?;
    point.behave(|manners| manners.slow = Duration::from_secs(2));
    let house = House::with(point, quick()).await?;
    assert_eq!(house.state("light.kitchen_ceiling"), "on");
    house.stop().await
}

#[tokio::test]
async fn an_answer_that_is_none_changes_nothing() -> TestResult {
    let house = House::start().await?;
    let known = house.home.entities().list().len();
    let endless = format!(
        r#"{{ "{UUID}": {{ "devices": {{ }}, "x": "{}" }} }}"#,
        "x".repeat(9 << 20)
    );
    for (status, text) in [
        (200, "no answer at all".to_owned()),
        (200, String::new()),
        (200, "[]".to_owned()),
        (200, "{}".to_owned()),
        (200, format!(r#"{{ "{UUID}": {{}} }}"#)),
        (200, "[".repeat(200_000)),
        (200, endless),
        (404, "Not Found".to_owned()),
        (302, String::new()),
        (500, "{}".to_owned()),
    ] {
        house
            .point
            .behave(|manners| manners.configuration = Some((status, text)));
        house
            .point
            .changes(|house| json!({ "devices": house["devices"] }));
        house.until_it_is(FreeAtHomeStatus::Away).await?;
        assert_eq!(house.state("light.kitchen_ceiling"), "unavailable");
        assert_eq!(house.home.entities().list().len(), known);
        house.point.behave(|manners| manners.configuration = None);
        house.until_state("light.kitchen_ceiling", "on").await?;
    }
    house.stop().await
}

/// Somebody looks at everything when a message is not understood, and the
/// connection stays.
#[tokio::test]
async fn a_message_that_is_none_does_no_harm() -> TestResult {
    let house = House::start().await?;
    let listening = house.point.signed().len();
    for text in [
        "nonsense".to_owned(),
        "[]".to_owned(),
        json!({ UUID: null }).to_string(),
        json!({ UUID: { "datapoints": ["?"], "devicesAdded": 1, "devices": [] } }).to_string(),
        json!({ UUID: { "datapoints": { "ABB7F5000001/ch0000/odp0000/x": "0" } } }).to_string(),
        json!({ UUID: { "datapoints": { "ABB7F5000001/ch0000/odp00ff": "0" } } }).to_string(),
    ] {
        house.point.send(&text);
    }
    house
        .until("somebody looks", || house.point.looks() == 2)
        .await?;
    house.until_heard().await?;
    assert_eq!(house.state("light.kitchen_ceiling"), "on");
    assert_eq!(house.point.signed().len(), listening + 1);
    house.stop().await
}

/// A message without an end is not read to its end.
#[tokio::test]
async fn a_message_that_is_too_long_ends_the_connection() -> TestResult {
    let house = House::start().await?;
    let requests = house.point.signed().len();
    house.point.send(&"x".repeat(3 << 20));
    house
        .until("the connection is made again", || house.point.looks() == 2)
        .await?;
    house.until_heard().await?;
    assert_eq!(house.state("light.kitchen_ceiling"), "on");
    // The WebSocket was opened again, and everything asked for.
    assert_eq!(house.point.signed().len(), requests + 2);
    house.stop().await
}

#[test]
fn a_person_reads_how_it_is() {
    for language in [Lang::En, Lang::De, Lang::Tr] {
        for status in [
            FreeAtHomeStatus::Away,
            FreeAtHomeStatus::NotSignedIn,
            FreeAtHomeStatus::OtherAccessPoint,
        ] {
            let text = status.message(language).unwrap_or_default();
            assert!(text.contains("free@home") && text.ends_with('.'), "{text}");
            for word in [
                "SysAP",
                "HTTP",
                "certificate",
                "Zertifikat",
                "sertifika",
                "401",
            ] {
                assert!(!text.contains(word), "{text}");
            }
        }
        for status in [
            FreeAtHomeStatus::Connecting,
            FreeAtHomeStatus::Connected,
            FreeAtHomeStatus::Stopped,
        ] {
            assert_eq!(status.message(language), None);
        }
    }
}

/// The same in frames that are not too long themselves.
#[tokio::test]
async fn a_message_in_too_many_parts_ends_the_connection() -> TestResult {
    let house = House::start().await?;
    house.point.behave(|manners| manners.says_in_parts = true);
    // One in parts is read like any other.
    house.until_heard().await?;
    assert_eq!(house.point.looks(), 1);
    house.point.send(&"x".repeat(3 << 20));
    house
        .until("the connection is made again", || house.point.looks() == 2)
        .await?;
    // Nobody took it for a message that is not understood.
    let opened = house.point.paths();
    let opened = opened.iter().filter(|path| path.ends_with("/ws")).count();
    assert_eq!(opened, 2);
    house.until_heard().await?;
    house.stop().await
}

/// Nobody follows the access point to another place.
#[tokio::test]
async fn another_place_is_not_asked() -> TestResult {
    let house = House::start().await?;
    let place = "/fhapi/v1/api/rest/another-place";
    house
        .point
        .behave(|manners| manners.configuration = Some((302, place.to_owned())));
    house
        .point
        .changes(|house| json!({ "devices": house["devices"] }));
    house.until_it_is(FreeAtHomeStatus::Away).await?;
    assert!(!house.point.paths().contains(&place.to_owned()));
    house.stop().await
}

/// Whatever has answered there, it was not to the question.
#[tokio::test]
async fn an_answer_to_another_question_opens_nothing() -> TestResult {
    let mut house = House::start().await?;
    house.point.behave(|manners| manners.is_no_websocket = true);
    house.point.comes_back().await?;
    house.until_it_is(FreeAtHomeStatus::Away).await?;
    house
        .point
        .behave(|manners| manners.is_no_websocket = false);
    house.until_it_is(FreeAtHomeStatus::Connected).await?;
    house.stop().await
}
