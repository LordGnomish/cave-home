// SPDX-License-Identifier: Apache-2.0
//! What a person reads about a device: plain sentences, and no secret.

use crate::TestResult;
use crate::device::{DIGITS, Device, Memory};
use crate::support::House;

/// `None` if there is nothing to say.
async fn warning(maker: u16) -> TestResult<Option<String>> {
    let house = House::new().await?;
    let _device = Device::start(Memory::new(maker, 0x8000)?, &house.network).await?;
    Ok(house.matter.add(DIGITS).await?.warning)
}

/// Home Assistant says so as well, and takes the device all the same.
#[tokio::test]
async fn somebody_is_told_when_nobody_knows_the_maker() -> TestResult {
    let text = warning(0x1234).await?.ok_or("nothing was said")?;
    let words = ["certificate", "attestation", "PAA", "fabric", "node", "0x"];
    assert!(words.iter().all(|word| !text.contains(word)), "{text}");
    let text = warning(0xFFF1).await?.ok_or("nothing was said")?;
    assert!(text.contains("test"), "{text}");
    Ok(())
}
