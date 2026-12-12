//! How much memory a SUBSCRIBE from a connected 5.0 client can make the
//! listeners take when it is filled with the shortest entry a SUBSCRIBE can
//! repeat: a topic filter of no characters and the Subscription Options 0,
//! three bytes each (5.0 §3.8.3). The listeners take a limited number of
//! topic filters in one packet and decode nothing past it. Compiled only
//! with `--features runtime`, and on Linux; see `memory/mod.rs` for how the
//! memory is measured and why this test has a binary to itself.
#![cfg(all(feature = "runtime", target_os = "linux"))]

mod memory;

use memory::{Scenario, TestResult};

#[tokio::test]
async fn a_v5_subscribe_filled_with_topic_filters_takes_memory_for_its_frame_only() -> TestResult {
    Scenario {
        // 5.0 §3.1: CONNECT with Protocol Name "MQTT", Protocol Version 5,
        // Clean Start, Keep Alive 0, no properties and the client
        // identifier "m".
        prelude: vec![
            0x10, 0x0e, 0x00, 0x04, b'M', b'Q', b'T', b'T', 0x05, 0x02, 0x00, 0x00, 0x00, 0x00,
            0x01, b'm',
        ],
        first: 0x82,
        // 5.0 §3.8.2: the packet identifier 1 and an empty property block.
        head: vec![0x00, 0x01, 0x00],
        property_block: false,
        unit: &[0x00, 0x00, 0x00],
        tail: Vec::new(),
    }
    .stays_within_the_allowed_growth()
    .await
}
