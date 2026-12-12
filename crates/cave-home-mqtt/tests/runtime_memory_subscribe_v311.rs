//! How much memory a SUBSCRIBE from a connected 3.1.1 client can make the
//! listeners take when it is filled with the shortest entry a SUBSCRIBE can
//! repeat: a topic filter of no characters and the requested `QoS` 0, three
//! bytes each (3.1.1 §3.8.3). The listeners take a limited number of topic
//! filters in one packet and decode nothing past it. Compiled only with
//! `--features runtime`, and on Linux; see `memory/mod.rs` for how the
//! memory is measured and why this test has a binary to itself.
#![cfg(all(feature = "runtime", target_os = "linux"))]

mod memory;

use memory::{Scenario, TestResult};

#[tokio::test]
async fn a_v311_subscribe_filled_with_topic_filters_takes_memory_for_its_frame_only() -> TestResult
{
    Scenario {
        // 3.1.1 §3.1: CONNECT with Protocol Name "MQTT", Protocol Level 4,
        // Clean Session, Keep Alive 0 and the client identifier "m".
        prelude: vec![
            0x10, 0x0d, 0x00, 0x04, b'M', b'Q', b'T', b'T', 0x04, 0x02, 0x00, 0x00, 0x00, 0x01,
            b'm',
        ],
        first: 0x82,
        // 3.1.1 §3.8.2: the packet identifier 1.
        head: vec![0x00, 0x01],
        property_block: false,
        unit: &[0x00, 0x00, 0x00],
        tail: Vec::new(),
    }
    .stays_within_the_allowed_growth()
    .await
}
