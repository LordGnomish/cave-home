//! How much memory a 5.0 CONNECT can make the listeners take when its
//! property block is filled with the shortest property a CONNECT may
//! repeat: a User Property with an empty name and an empty value, five
//! bytes each (5.0 §3.1.2.11.8, §1.5.7). The listeners take a limited
//! number of properties in one property block and decode nothing past it.
//! Compiled only with `--features runtime`, and on Linux; see
//! `memory/mod.rs` for how the memory is measured and why this test has a
//! binary to itself.
#![cfg(all(feature = "runtime", target_os = "linux"))]

mod memory;

use memory::{Scenario, TestResult};

#[tokio::test]
async fn a_connect_filled_with_user_properties_takes_memory_for_its_frame_only() -> TestResult {
    Scenario {
        prelude: Vec::new(),
        first: 0x10,
        // 5.0 §3.1.2: Protocol Name, Protocol Version 5, Connect Flags with
        // Clean Start, Keep Alive 0. The property block follows.
        head: vec![0x00, 0x04, b'M', b'Q', b'T', b'T', 0x05, 0x02, 0x00, 0x00],
        property_block: true,
        unit: &[0x26, 0x00, 0x00, 0x00, 0x00],
        // 5.0 §3.1.3.1: the client identifier "m".
        tail: vec![0x00, 0x01, b'm'],
    }
    .stays_within_the_allowed_growth()
    .await
}
