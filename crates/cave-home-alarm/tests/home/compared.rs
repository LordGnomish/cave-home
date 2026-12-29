// SPDX-License-Identifier: Apache-2.0
//! The same alarms in Home Assistant, which `tools/compare.py` has asked, and here.

use crate::support::{House, TestResult, pause};
use serde_json::{Value, json};
use std::time::Duration;

/// `told` without what the home shows besides, and without what is as it was.
fn news(told: &[Value], before: &mut Value) -> Vec<Value> {
    let mut news = Vec::new();
    for state in told {
        let mut state = state.clone();
        if let Some(attributes) = state[1].as_object_mut() {
            attributes.remove("friendly_name");
        }
        if state != *before {
            before.clone_from(&state);
            news.push(state);
        }
    }
    news
}

#[tokio::test(start_paused = true)]
async fn an_alarm_does_what_it_does_in_home_assistant() -> TestResult {
    let all: Value = serde_json::from_str(include_str!("../compared/alarms.json"))?;
    let cases = all["cases"].as_array().ok_or("no cases")?;
    assert!(cases.len() >= 150);
    for (number, case) in cases.iter().enumerate() {
        let mut item = case["config"].clone();
        item["platform"] = json!("manual");
        // Every JSON is YAML as well.
        let house = House::new(&json!({ "alarm_control_panel": [item] }).to_string())?;
        let (first, _) = house.heard();
        let mut here = Value::Null;
        news(&first, &mut here);
        assert_eq!(here[0], json!("disarmed"));
        let mut there = here.clone();
        for step in case["steps"].as_array().ok_or("no steps")? {
            let what = step["step"].as_array().ok_or("no step")?;
            let service = what[0].as_str().ok_or("no service")?;
            if service == "wait" {
                let seconds = what[1].as_f64().ok_or("no time")?;
                // The pause itself is a little longer.
                pause(Duration::from_secs_f64(seconds - 0.001)).await;
            } else {
                let done = house.ask(service, what[1].as_str()).await;
                assert_eq!(json!(done.is_ok()), what[2], "case {number}: {step}");
            }
            let (states, events) = house.heard();
            let expected = step["told"].as_array().ok_or("no states")?;
            assert_eq!(
                news(&states, &mut here),
                news(expected, &mut there),
                "case {number}: {step} of {}",
                case["config"]
            );
            let expected = step["events"].as_array().ok_or("no events")?;
            let expected = expected.iter().map(|event| event[1].clone());
            assert_eq!(
                events,
                expected.collect::<Vec<_>>(),
                "case {number}: {step}"
            );
        }
        house.stop().await?;
    }
    Ok(())
}
