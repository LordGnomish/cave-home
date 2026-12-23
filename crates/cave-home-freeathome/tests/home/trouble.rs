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

/// A message that nobody understands ends the connection, which is made again.
#[tokio::test]
async fn a_message_that_is_none_does_no_harm() -> TestResult {
    let house = House::start().await?;
    for text in [
        "nonsense".to_owned(),
        "[]".to_owned(),
        json!({ UUID: null }).to_string(),
        json!({ UUID: { "datapoints": ["?"], "devicesAdded": 1, "devices": [] } }).to_string(),
        json!({ UUID: { "datapoints": { "ABB7F5000001/ch0000/odp0000/x": "0" } } }).to_string(),
        json!({ UUID: { "datapoints": { "ABB7F5000001/ch0000/odp00ff": "0" } } }).to_string(),
        "x".repeat(3 << 20),
    ] {
        house.point.send(&text);
    }
    house
        .until("somebody listens", || house.point.listeners() == 1)
        .await?;
    house.until_state("light.kitchen_ceiling", "on").await?;
    house
        .point
        .changes(|house| json!({ "devices": house["devices"] }));
    house.point.is_silently("Kitchen ceiling", 256, "0")?;
    house
        .until("the home follows", || {
            let _ = house.point.says("Kitchen ceiling", 256, "0");
            house.state("light.kitchen_ceiling") == "off"
        })
        .await?;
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
