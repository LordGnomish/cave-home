// SPDX-License-Identifier: Apache-2.0
//! The code that a household has chosen for unlocking from the home.

use crate::lock::Lock;
use crate::log::Log;
use crate::support::{FRONT_DOOR, Hub, Scratch, TestError, TestResult, error};
use cave_home_lock::LockCode;
use cave_home_lock::home::{NukiConfig, Unlocking};
use serde_json::json;

async fn house(scratch: &Scratch) -> Result<(Hub, Lock), TestError> {
    let config = NukiConfig {
        unlocking: Unlocking::WithCode(LockCode::parse("4711")?),
        ..NukiConfig::default()
    };
    let hub = Hub::with(scratch, config).await?;
    let lock = Lock::at(&hub).await?;
    Ok((hub, lock))
}

#[tokio::test]
async fn nobody_unlocks_without_the_code() -> TestResult {
    let scratch = Scratch::new()?;
    let (hub, mut lock) = house(&scratch).await?;
    assert_eq!(hub.has("code_format"), "^(?:[0-9]{4,12})?$");
    for service in ["lock.unlock", "lock.open", "nuki.lock_n_go"] {
        let said = error(hub.call(service, FRONT_DOOR, json!({})).await);
        assert!(
            said.contains("needs the code of your household"),
            "{service}: {said}"
        );
    }
    let said = error(
        hub.call("lock.unlock", FRONT_DOOR, json!({ "code": "0815" }))
            .await,
    );
    assert!(said.contains("not the code of your household"), "{said}");
    assert!(!said.contains("0815") && !said.contains("4711"), "{said}");
    // It has heard nothing of all that: this is the first thing it hears.
    let asked = hub.asks("lock.lock", json!({}));
    assert_eq!(lock.is_told().await?, "2", "nobody needs a code for that");
    lock.tells("commandResponse", "0").await?;
    asked.await??;
    for (service, action) in [
        ("lock.unlock", "1"),
        ("lock.open", "3"),
        ("nuki.lock_n_go", "4"),
    ] {
        let asked = hub.asks(service, json!({ "code": "4711" }));
        assert_eq!(lock.is_told().await?, action);
        lock.tells("commandResponse", "0").await?;
        asked.await??;
    }
    hub.stop().await
}

#[tokio::test]
async fn whoever_tries_codes_has_to_wait() -> TestResult {
    let scratch = Scratch::new()?;
    let (hub, _lock) = house(&scratch).await?;
    for _ in 0..5 {
        error(
            hub.call("lock.unlock", FRONT_DOOR, json!({ "code": "0815" }))
                .await,
        );
    }
    let said = error(
        hub.call("lock.unlock", FRONT_DOOR, json!({ "code": "4711" }))
            .await,
    );
    assert!(said.contains("wait 5 min"), "{said}");
    hub.stop().await
}

#[tokio::test]
async fn a_door_can_be_locked_where_nobody_unlocks_it() -> TestResult {
    let scratch = Scratch::new()?;
    let config = NukiConfig {
        unlocking: Unlocking::Never,
        ..NukiConfig::default()
    };
    let hub = Hub::with(&scratch, config).await?;
    let mut lock = Lock::at(&hub).await?;
    let (log, _listening) = Log::new();
    for service in ["lock.unlock", "lock.open", "nuki.lock_n_go"] {
        let said = error(
            hub.call(service, FRONT_DOOR, json!({ "code": "4711" }))
                .await,
        );
        assert!(said.ends_with("the device cannot do that"), "{said}");
    }
    // Where to change that is in the log.
    let hint = "your home does not unlock this door — look into the settings of your locks";
    assert_eq!(log.lines(), [hint; 3]);
    let asked = hub.asks("lock.lock", json!({}));
    assert_eq!(lock.is_told().await?, "2");
    lock.tells("commandResponse", "0").await?;
    asked.await??;
    hub.stop().await
}
