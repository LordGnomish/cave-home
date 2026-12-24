// SPDX-License-Identifier: Apache-2.0
//! The code of an alarm.

use crate::support::{HOUSE, House, ID, TestResult};
use serde_json::json;
use tokio::time::Instant;

#[tokio::test(start_paused = true)]
async fn a_wrong_code_is_told_without_the_code() -> TestResult {
    let house = House::new(HOUSE)?;
    house.heard();
    let said = house.refuses("arm_away", Some("1379")).await?;
    assert!(
        said.contains("a `code` that suits it") && !said.contains("1379"),
        "{said}"
    );
    let said = house.refuses("disarm", None).await?;
    assert!(said.contains("needs a `code`"), "{said}");
    let (states, events) = house.heard();
    assert_eq!(states, [json!(null); 0]);
    let event = |target| json!({"entity_id": ID, "user_id": null, "target_state": target});
    assert_eq!(events, [event("armed_away"), event("disarmed")]);

    // Nothing of it is written down.
    house.ask("arm_away", Some("2580")).await?;
    let (_, scratch) = house.leave().await?;
    for file in std::fs::read_dir(scratch.path())? {
        let content = std::fs::read(file?.path())?;
        let content = String::from_utf8_lossy(&content);
        assert!(!content.contains("2580") && !content.contains("1379"));
    }
    Ok(())
}

/// Whoever tries all codes needs years, and the household gets in all the same.
#[tokio::test(start_paused = true)]
async fn wrong_codes_wait_longer_and_the_right_one_counts() -> TestResult {
    let house = House::new(HOUSE)?;
    house.ask("arm_away", Some("2580")).await?;
    assert_eq!(house.after(40).await, "armed_away");
    let mut waits = Vec::new();
    for _ in 0..11 {
        let begun = Instant::now();
        house.refuses("disarm", Some("0000")).await?;
        waits.push(begun.elapsed().as_secs());
    }
    assert_eq!(waits, [0, 0, 0, 0, 0, 1, 2, 4, 8, 10, 10]);
    // Whoever wants help does not wait.
    let begun = Instant::now();
    house.ask("trigger", None).await?;
    assert_eq!(begun.elapsed().as_secs(), 0);
    house.ask("disarm", Some("2580")).await?;
    assert_eq!(house.state(), "disarmed");
    house.stop().await
}

#[tokio::test(start_paused = true)]
async fn the_page_knows_which_keys_a_code_needs() -> TestResult {
    for (code, format) in [
        ("\"0815\"", "number"),
        ("tulip 7", "text"),
        ("0815", "number"),
    ] {
        let house = House::new(&HOUSE.replace("\"2580\"", code))?;
        assert_eq!(house.attribute("code_format"), json!(format));
        house.ask("arm_home", Some(code.trim_matches('"'))).await?;
        house.stop().await?;
    }
    Ok(())
}
