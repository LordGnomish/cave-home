//! How much memory a 5.0 CONNECT can make the listeners take when its
//! property block is filled with a property that does not belong to a
//! CONNECT: Subscription Identifier (0x0B) with the value 1, two bytes each.
//! Table 2-4 lists that identifier for PUBLISH and SUBSCRIBE (5.0 §2.2.2.2),
//! so the packet is refused at the first of them and nothing is built from
//! the rest. Compiled only with `--features runtime`, and on Linux; see
//! `memory/mod.rs` for how the memory is measured and why this test has a
//! binary to itself.
#![cfg(all(feature = "runtime", target_os = "linux"))]

mod memory;

use memory::{Scenario, TestResult};

#[tokio::test]
async fn a_connect_filled_with_a_property_of_another_packet_takes_memory_for_its_frame_only()
-> TestResult {
    Scenario {
        prelude: Vec::new(),
        first: 0x10,
        // 5.0 §3.1.2: Protocol Name, Protocol Version 5, Connect Flags with
        // Clean Start, Keep Alive 0. The property block follows.
        head: vec![0x00, 0x04, b'M', b'Q', b'T', b'T', 0x05, 0x02, 0x00, 0x00],
        property_block: true,
        unit: &[0x0b, 0x01],
        // 5.0 §3.1.3.1: the client identifier "m".
        tail: vec![0x00, 0x01, b'm'],
    }
    .stays_within_the_allowed_growth()
    .await
}
