// SPDX-License-Identifier: Apache-2.0
//! Telegrams of a real bus (`tests/recordings`), and what Home Assistant 2026.12.3
//! has made of them.

#![cfg(feature = "runtime")]

use cave_home_knx::Payload;
use cave_home_knx::dpt::dpt1;
use cave_home_knx::value::{Reading, ValueType};
use serde_json::{Value, json};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn a_telegram_says_what_home_assistant_reads_in_it() -> TestResult {
    let text = include_str!("recordings/home-assistant/telegrams.json");
    let telegrams: Vec<Value> = serde_json::from_str(text)?;
    let (mut read, mut bits, mut questions) = (0, 0, 0);
    for telegram in &telegrams {
        if telegram["telegramtype"] == "GroupValueRead" {
            // Somebody asks, and says nothing.
            assert_eq!(telegram["payload"], Value::Null);
            questions += 1;
            continue;
        }
        if let Some(bit) = telegram["payload"].as_u64() {
            assert_eq!(telegram["dpt_name"], "switch");
            let is_on = dpt1::decode(u8::try_from(bit)?)?;
            assert_eq!(json!(if is_on { "on" } else { "off" }), telegram["value"]);
            bits += 1;
            continue;
        }
        let payload = telegram["payload"].as_array().ok_or("no bytes")?;
        let bytes = payload.iter().map(|byte| byte.as_u64().map(u8::try_from));
        let bytes = bytes.collect::<Option<Result<Vec<u8>, _>>>();
        let payload = Payload::Bytes(bytes.ok_or("no bytes")??);
        let name = telegram["dpt_name"].as_str().ok_or("no type")?;
        let kind = ValueType::named(name).ok_or_else(|| name.to_owned())?;
        let number = json!([kind.main, kind.sub]);
        assert_eq!(number, json!([telegram["dpt_main"], telegram["dpt_sub"]]));
        assert_eq!(json!(kind.unit), telegram["unit"], "{telegram}");
        let ours = match kind.read(&payload)? {
            Reading::Whole(value) => json!(value),
            Reading::Decimal(value) => json!(value),
            Reading::Text(value) => json!(value),
        };
        assert_eq!(ours, telegram["value"], "{telegram}");
        read += 1;
    }
    assert_eq!((read, bits, questions), (8, 1, 1));
    Ok(())
}
