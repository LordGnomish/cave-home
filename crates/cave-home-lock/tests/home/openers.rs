// SPDX-License-Identifier: Apache-2.0
//! The Opener at the intercom.

use crate::bridge::{Bridge, Does, FRONT, OPENER, front_door, opener};
use crate::lock::{Lock, but};
use crate::support::{Events, FRONT_DOOR, Hub, Scratch, TestResult, ago, error};
use serde_json::json;

const STREET: &str = "lock.street";
const BELL: &str = "event.street_doorbell";

#[tokio::test]
async fn an_opener_opens_for_the_next_one_or_for_everybody() -> TestResult {
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&[(OPENER, opener())]).await?;
    let hub = Hub::with(&scratch, bridge.config()).await?;
    hub.until_it_is(STREET, "locked").await?;
    let expected = json!({ "supported_features": 1, "continuous_mode": false });
    assert_eq!(hub.attributes(STREET), expected);

    let told = |hub_state: &str, action: &str| -> TestResult {
        let asked = bridge.asked("lockAction").pop().ok_or("no command")?;
        assert_eq!(asked["action"], action, "{hub_state}");
        assert_eq!(asked["deviceType"], "2");
        Ok(())
    };
    bridge.state().does = Does::Its(3);
    hub.call("lock.unlock", STREET, json!({})).await?;
    hub.until_it_is(STREET, "unlocked").await?;
    told("unlocked", "1")?;
    bridge.state().does = Does::Its(1);
    hub.call("lock.lock", STREET, json!({})).await?;
    hub.until_it_is(STREET, "locked").await?;
    told("locked", "2")?;
    bridge.state().does = Does::Its(5);
    hub.call("lock.open", STREET, json!({})).await?;
    hub.until_it_is(STREET, "open").await?;
    told("open", "3")?;

    bridge.state().does = Does::Its(1);
    hub.call(
        "nuki.set_continuous_mode",
        STREET,
        json!({ "enable": true }),
    )
    .await?;
    told("continuous", "4")?;
    bridge.happens(OPENER, "mode", 3);
    hub.until_it_is(STREET, "unlocked").await?;
    assert_eq!(hub.attributes(STREET)["continuous_mode"], true);
    // Locking ends that as well.
    hub.call("lock.lock", STREET, json!({})).await?;
    told("locked", "5")?;
    bridge.happens(OPENER, "mode", 2);
    hub.until_it_is(STREET, "locked").await?;
    hub.call(
        "nuki.set_continuous_mode",
        STREET,
        json!({ "enable": false }),
    )
    .await?;
    told("locked", "5")?;
    hub.stop().await
}

#[tokio::test]
async fn a_ring_is_an_event_and_only_once() -> TestResult {
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&[(OPENER, opener())]).await?;
    let hub = Hub::with(&scratch, bridge.config()).await?;
    let mut rings = Events::of(&hub.home, "nuki_event");
    hub.until_it_is(STREET, "locked").await?;
    assert_eq!(
        hub.state(BELL).as_deref(),
        Some("unknown"),
        "nobody has rung since"
    );
    let expected =
        json!({ "device_class": "doorbell", "event_types": ["ring"], "event_type": null });
    assert_eq!(hub.attributes(BELL), expected);

    bridge.is_rung(OPENER, &ago(1)?, Some(true));
    assert_eq!(
        rings.next().await?,
        json!({ "entity_id": STREET, "type": "ring" })
    );
    let first = hub.state(BELL).ok_or("no bell")?;
    assert!(
        first.starts_with("20") && first.ends_with("+00:00"),
        "{first}"
    );
    assert_eq!(hub.attributes(BELL)["event_type"], "ring");
    // The same ring again, and an older one.
    bridge.is_asked("list", 3).await?;
    bridge.happens(OPENER, "ringactionTimestamp", ago(3600)?);
    bridge.is_asked("list", 3).await?;
    assert_eq!(rings.so_far(), Vec::<serde_json::Value>::new());
    assert_eq!(hub.state(BELL), Some(first));
    hub.stop().await
}

/// The home has not heard of it in time.
#[tokio::test]
async fn a_ring_that_is_over_is_no_event() -> TestResult {
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&[(OPENER, opener())]).await?;
    let hub = Hub::with(&scratch, bridge.config()).await?;
    let mut rings = Events::of(&hub.home, "nuki_event");
    hub.until_it_is(STREET, "locked").await?;
    // The bridge says that it is over. An old bridge says nothing about that,
    // so it is the time that counts.
    for (seconds, flag) in [(7200, Some(false)), (3600, None), (20, Some(false))] {
        bridge.is_rung(OPENER, &ago(seconds)?, flag);
        bridge.is_asked("list", 3).await?;
        assert!(rings.so_far().is_empty(), "{seconds} seconds, {flag:?}");
        assert_eq!(hub.state(BELL).as_deref(), Some("unknown"));
    }
    for (seconds, flag) in [(10, None), (5, Some(true))] {
        bridge.is_rung(OPENER, &ago(seconds)?, flag);
        assert_eq!(rings.next().await?["type"], "ring", "{flag:?}");
    }
    assert_eq!(rings.so_far(), Vec::<serde_json::Value>::new());
    hub.stop().await
}

#[tokio::test]
async fn a_lock_is_no_opener_and_an_opener_is_no_lock() -> TestResult {
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&[(FRONT, front_door()), (OPENER, opener())]).await?;
    let hub = Hub::with(&scratch, bridge.config()).await?;
    hub.until_it_is(STREET, "locked").await?;
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    let data = json!({ "enable": true });
    for (service, entity, data) in [
        ("nuki.set_continuous_mode", FRONT_DOOR, data),
        ("nuki.lock_n_go", STREET, json!({})),
    ] {
        let said = error(hub.call(service, entity, data).await);
        assert!(said.contains("cannot"), "{said}");
    }
    let said = error(
        hub.call("nuki.set_continuous_mode", STREET, json!({}))
            .await,
    );
    assert!(said.contains("enable"), "{said}");
    assert_eq!(bridge.asked("lockAction").len(), 0);
    hub.stop().await
}

/// No Opener does that today, and the documentation has the topic for it.
#[tokio::test]
async fn an_opener_that_is_connected_itself_rings_as_well() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut rings = Events::of(&hub.home, "nuki_event");
    let first = "2026-12-01T10:00:00+00:00";
    let says = [
        ("deviceType", "2"),
        ("name", "Street"),
        ("mode", "2"),
        ("state", "1"),
        ("ringactionTimestamp", first),
    ];
    let says = says.map(|(name, value)| (name, value.to_owned())).to_vec();
    let mut opener = Lock::connect(&hub, &says).await?;
    hub.until_it_is(STREET, "locked").await?;
    let ring = ago(1)?;
    // It does not say that one of them is old.
    for time in [first, &ago(3600)?, &ring, &ring, first] {
        opener.says("ringactionTimestamp", time).await?;
    }
    opener.says("state", "3").await?;
    hub.until_it_is(STREET, "unlocked").await?;
    let expected = [json!({ "entity_id": STREET, "type": "ring" })];
    assert_eq!(rings.so_far(), expected);
    // It opens for everybody, and somebody ends that.
    opener.says("state", "1").await?;
    hub.until_it_is(STREET, "locked").await?;
    opener.says("mode", "3").await?;
    hub.until_it_is(STREET, "unlocked").await?;
    let home = hub.home.clone();
    let asked = tokio::spawn(async move {
        let data = json!({ "entity_id": STREET });
        let services = home.services();
        let call = services.call("lock", "lock", Some(data), None, false);
        call.await.map(drop)
    });
    assert_eq!(opener.is_told().await?, "5");
    opener.tells("commandResponse", "0").await?;
    asked.await??;
    opener.says("mode", "2").await?;
    hub.until_it_is(STREET, "locked").await?;
    // It is away for a while. Whoever has rung meanwhile is gone.
    opener.loses_connection();
    hub.until_it_is(STREET, "unavailable").await?;
    let later = ago(0)?;
    let later = [("ringactionTimestamp", later.as_str())];
    let _opener = Lock::connect(&hub, &but(says, &later)).await?;
    hub.until_it_is(STREET, "locked").await?;
    assert_eq!(rings.so_far(), Vec::<serde_json::Value>::new());
    hub.stop().await
}
