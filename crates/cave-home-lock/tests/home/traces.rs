// SPDX-License-Identifier: Apache-2.0
//! What real devices have said, through the broker or a bridge and the adapter
//! into the home (ADR-016).
//!
//! People have shown these answers in the forum of Nuki, and every one names its
//! source. Values, their order, spaces and line ends are those of the device, with
//! straight quotation marks where the forum has made curly ones of them.
//! Every number of a device, name, address and time is one of ours: a time is as
//! far from the next one as it was. Where a trace needs more than it shows, the
//! simulated devices of these tests say it, and the test says so.

use crate::bridge::{Behind, Bridge, FRONT, OPENER, front_door, opener};
use crate::calls::quiet;
use crate::lock::{ID, Lock};
use crate::support::{Events, FRONT_DOOR, Hub, Scratch, TestError, TestResult, pace};
use cave_home_lock::home::{NukiConfig, Pace};
use serde_json::{Value, json};
use std::time::Duration;

const STREET: &str = "lock.street";
const BELL: &str = "event.street_doorbell";

/// A topic, what a lock says on it, and whether it asks the broker to keep that.
type Line = (&'static str, &'static str, bool);

/// A Smart Lock 3.0 Pro with the firmware 3.9.5 that was locked is told to
/// unlock on `lockAction`: <https://developer.nuki.io/t/28227/6>, from the log of
/// a broker. Replaced: the number of the lock and the times.
const UNLOCKS: [Line; 6] = [
    ("state", "2", true),
    ("lockActionEvent", "1,172,0,0,0", false),
    ("timestamp", "2026-12-23T18:00:36Z", true),
    ("commandResponse", "0", false),
    ("state", "3", true),
    ("timestamp", "2026-12-23T18:00:38Z", true),
];

/// The same command again, 30 seconds later: same post, same replacements. It is
/// unlocked already, so there is no state.
const IS_UNLOCKED_ALREADY: [Line; 5] = [
    ("commandResponse", "0", false),
    ("lockActionEvent", "1,172,0,0,0", false),
    ("timestamp", "2026-12-23T18:01:07Z", true),
    ("serverConnected", "true", true),
    ("timestamp", "2026-12-23T18:01:34Z", true),
];

/// Two days before, somebody else tells the same lock to unlock, on `unlock`:
/// <https://developer.nuki.io/t/28227/7>, same replacements.
const UNLOCKS_FOR_ANOTHER: [Line; 8] = [
    ("state", "2", true),
    ("lockActionEvent", "1,172,0,0,0", false),
    ("timestamp", "2026-12-21T18:02:23Z", true),
    ("commandResponse", "0", false),
    ("timestamp", "2026-12-21T18:02:27Z", true),
    ("state", "3", true),
    ("timestamp", "2026-12-21T18:02:28Z", true),
    // Not in the trace: the home shows this when it has heard all of the above.
    ("batteryChargeState", "73", true),
];

/// And once more on `lockAction`: same post, same replacements. This time the
/// event comes last.
const IS_UNLOCKED_ONCE_MORE: [Line; 4] = [
    ("commandResponse", "0", false),
    ("timestamp", "2026-12-21T18:04:23Z", true),
    ("lockActionEvent", "1,172,0,0,0", false),
    ("timestamp", "2026-12-21T18:04:24Z", true),
];

impl Lock {
    async fn replays(&mut self, trace: &[Line]) -> TestResult {
        for (name, value, is_kept) in trace {
            if *is_kept {
                self.says(name, value).await?;
            } else {
                self.tells(name, value).await?;
            }
        }
        Ok(())
    }
}

/// The states of the front door until now, each one once.
fn states(changes: &mut Events) -> Vec<String> {
    let mut states = changes.states_of(FRONT_DOOR);
    states.dedup();
    states
}

/// The trace begins with a lock that the home knows. That it is locked and what
/// it is called is not in it.
#[tokio::test]
async fn a_lock_at_the_broker_unlocks_and_is_unlocked_already() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::start(&scratch).await?;
    let mut lock = Lock::at(&hub).await?;
    let mut changes = Events::of(&hub.home, "state_changed");
    let asked = hub.asks("lock.unlock", json!({}));
    assert_eq!(lock.is_told().await?, "1");
    lock.replays(&UNLOCKS).await?;
    asked.await??;
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    assert_eq!(states(&mut changes), ["unlocking", "unlocked"]);
    assert_eq!(hub.has("changed_by"), "Your home");

    for trace in [&IS_UNLOCKED_ALREADY[..], &IS_UNLOCKED_ONCE_MORE] {
        let asked = hub.asks("lock.unlock", json!({}));
        assert_eq!(lock.is_told().await?, "1");
        lock.replays(trace).await?;
        asked.await??;
    }
    lock.says("batteryChargeState", "73").await?;
    hub.until_it_is("sensor.front_door_battery", "73").await?;
    assert_eq!(hub.state(FRONT_DOOR).as_deref(), Some("unlocked"));
    assert!(!states(&mut changes).iter().any(|state| state != "unlocked"));

    // The broker has kept what it was asked to keep.
    hub.stop_listening().await?;
    hub.until_it_is(FRONT_DOOR, "unavailable").await?;
    hub.listen(NukiConfig::default()).await?;
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    hub.stop().await
}

/// The broker has lost the lock, which connects again, says that it is there and
/// nothing else, listens, and is told something by somebody else a minute and a
/// half later: <https://developer.nuki.io/t/28227/7>.
#[tokio::test]
async fn a_lock_that_is_back_says_how_it_is_when_it_moves() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let lock = Lock::at(&hub).await?;
    let mut changes = Events::of(&hub.home, "state_changed");
    lock.loses_connection();
    hub.until_it_is(FRONT_DOOR, "unavailable").await?;
    let mut lock = Lock::arrive(&hub, ID, true).await?;
    lock.replays(&[("connected", "true", true)]).await?;
    lock.listen().await?;
    hub.until_it_is(FRONT_DOOR, "unknown").await?;

    hub.says(&format!("nuki/{ID}/unlock"), "true", false)
        .await?;
    assert_eq!(lock.hears().await?.payload, "true");
    lock.replays(&UNLOCKS_FOR_ANOTHER).await?;
    hub.until_it_is("sensor.front_door_battery", "73").await?;
    let expected = ["unavailable", "unknown", "unlocking", "unlocked"];
    assert_eq!(states(&mut changes), expected);
    assert_ne!(hub.has("changed_by"), "Your home");
    hub.stop().await
}

/// A Smart Lock 3.0, <https://developer.nuki.io/t/12842/12>. Replaced: the
/// numbers of the lock, its name and the times.
const LOCK_3: &str = r#"[{"deviceType": 4, "nukiId": 721482180, "name": "Front door", "firmwareVersion": "3.0.40", "lastKnownState": {"mode": 2, "state": 3, "stateName": "unlocked", "batteryCritical": false, "batteryCharging": false, "batteryChargeState": 100, "timestamp": "2026-12-23T18:00:18+00:00"}}]"#;

/// What the same bridge says of itself, same post. Replaced as well: the numbers
/// of the bridge. The lock has another type and name here, and is not paired.
const LOCK_3_INFO: &str = r#"{"bridgeType": 1, "ids": {"hardwareId": 100000001, "serverId": 100000002}, "versions": {"firmwareVersion": "2.10.4", "wifiFirmwareVersion": "2.2.0"}, "uptime": 224345, "currentTime": "2026-12-23T18:03:44+00:00", "wlanConnected": true, "serverConnected": true, "scanResults": [{"deviceType": 0, "nukiId": 721482180, "name": "Nuki_2B00F1C4", "rssi": -44, "paired": false}]}"#;

/// A bridge with `locks` behind it that answers `says`. A question about one
/// lock is answered by the simulated bridge: the traces do not have that.
async fn bridge(
    locks: &[(u64, Behind)],
    says: &[(&'static str, &str)],
) -> Result<Bridge, TestError> {
    let bridge = Bridge::start(locks).await?;
    let says = says
        .iter()
        .map(|(about, body)| (*about, (*body).to_owned()));
    bridge.state().says.extend(says);
    Ok(bridge)
}

/// A lock that is unlocked, for a bridge that is asked about it.
fn unlocked() -> Behind {
    let mut lock = front_door();
    lock.is["state"] = json!(3);
    lock
}

#[tokio::test]
async fn a_lock_that_a_bridge_calls_by_two_types_is_the_one_in_its_list() -> TestResult {
    let scratch = Scratch::new()?;
    let mut lock = unlocked();
    lock.is["batteryChargeState"] = json!(100);
    let says = [("list", LOCK_3), ("info", LOCK_3_INFO)];
    let bridge = bridge(&[(FRONT, lock)], &says).await?;
    let hub = Hub::with(&scratch, bridge.config()).await?;
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    assert_eq!(
        hub.state("sensor.front_door_battery").as_deref(),
        Some("100")
    );
    bridge.is_asked("info", 2).await?;
    // It is in range, and is asked by the type that it has.
    assert_eq!(hub.state(FRONT_DOOR).as_deref(), Some("unlocked"));
    let asked = bridge.asked("lockState");
    assert!(asked.iter().all(|with| with["deviceType"] == "4"));
    assert_eq!(asked.len(), 1);
    let devices = hub.home.devices().list();
    assert_eq!(devices.len(), 1);
    assert_eq!(
        devices[0].model.as_deref(),
        Some("Smart Lock (3rd or 4th generation)")
    );
    hub.stop().await
}

/// A Smart Lock 2.0 with a sensor and an Opener behind one bridge,
/// <https://developer.nuki.io/t/12244/1>. Replaced: numbers, names and times.
const LOCK_AND_OPENER: &str = r#"[{"deviceType": 0, "nukiId": 721482180, "name": "Front door", "firmwareVersion": "2.11.9", "lastKnownState": {"mode": 2, "state": 3, "stateName": "unlocked", "batteryCritical": false, "batteryCharging": false, "batteryChargeState": 70, "keypadBatteryCritical": false, "doorsensorState": 2, "doorsensorStateName": "door closed", "timestamp": "2026-12-23T18:02:41+00:00"}}, {"deviceType": 2, "nukiId": 805306369, "name": "Street", "firmwareVersion": "1.6.4", "lastKnownState": {"mode": 2, "state": 1, "stateName": "online", "batteryCritical": false, "timestamp": "2026-12-23T18:02:42+00:00"}}]"#;

/// Same post, and the numbers of the bridge are replaced as well.
const LOCK_AND_OPENER_INFO: &str = r#"{"bridgeType": 1, "ids": {"hardwareId": 100000001, "serverId": 100000002}, "versions": {"firmwareVersion": "2.10.4", "wifiFirmwareVersion": "2.2.0"}, "uptime": 132, "currentTime": "2026-12-23T18:04:42+00:00", "wlanConnected": true, "serverConnected": true, "scanResults": [{"deviceType": 0, "nukiId": 721482180, "name": "Nuki_2B00F1C4", "rssi": -44, "paired": true}, {"deviceType": 2, "nukiId": 805306369, "name": "Nuki_Opener_30000001", "rssi": -55, "paired": true}]}"#;

#[tokio::test]
async fn a_lock_with_a_sensor_and_an_opener_are_in_the_home() -> TestResult {
    let scratch = Scratch::new()?;
    let mut lock = unlocked();
    lock.device_type = 0;
    let mut opener = opener();
    opener.is = json!({ "mode": 2, "state": 1, "batteryCritical": false });
    let says = [("list", LOCK_AND_OPENER), ("info", LOCK_AND_OPENER_INFO)];
    let bridge = bridge(&[(FRONT, lock), (OPENER, opener)], &says).await?;
    let hub = Hub::with(&scratch, bridge.config()).await?;
    hub.until_it_is(STREET, "locked").await?;
    hub.until_it_is("sensor.front_door_battery", "70").await?;
    let mut shown = hub.shown();
    shown.sort();
    let expected = [
        ("binary_sensor.front_door", "off"),
        ("binary_sensor.front_door_battery", "off"),
        ("binary_sensor.front_door_battery_charging", "off"),
        ("binary_sensor.street_battery", "off"),
        (BELL, "unknown"),
        (FRONT_DOOR, "unlocked"),
        (STREET, "locked"),
        ("sensor.front_door_battery", "70"),
    ];
    let expected = expected.map(|(id, state)| (id.to_owned(), state.to_owned()));
    assert_eq!(shown, expected);
    hub.stop().await
}

/// A lock that was paired with its bridge once more, and that the bridge has
/// twice since: <https://developer.nuki.io/t/1739/1>. Replaced: number, name and
/// time.
const LOCK_TWICE: &str = r#"[
	{
		"deviceType": 16,
		"nukiId": 721482180,
		"name": "Front door"
	},
	{
		"deviceType": 0,
		"nukiId": 721482180,
		"name": "Front door",
		"firmwareVersion": "1.7.3",
		"lastKnownState": {
			"mode": 2,
			"state": 1,
			"stateName": "locked",
			"batteryCritical": false,
			"timestamp": "2026-12-23T18:02:22+00:00"
		}
	}
]"#;

#[tokio::test]
async fn a_lock_that_a_bridge_has_twice_is_in_the_home_once() -> TestResult {
    let scratch = Scratch::new()?;
    let lock = Behind {
        device_type: 0,
        name: "Front door",
        is: json!({ "mode": 2, "state": 1, "batteryCritical": false }),
        is_reached: true,
    };
    let bridge = bridge(&[(FRONT, lock)], &[("list", LOCK_TWICE)]).await?;
    let hub = Hub::with(&scratch, bridge.config()).await?;
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    let mut changes = Events::of(&hub.home, "state_changed");
    bridge.is_asked("list", 3).await?;
    assert_eq!(changes.so_far(), Vec::<serde_json::Value>::new());
    let mut shown = hub.shown();
    shown.sort();
    let expected = [
        ("binary_sensor.front_door_battery", "off"),
        (FRONT_DOOR, "locked"),
    ];
    let expected = expected.map(|(id, state)| (id.to_owned(), state.to_owned()));
    assert_eq!(shown, expected);
    hub.stop().await
}

/// The answer to `/callback/list` of a bridge with the firmware 2.18.0 that calls
/// `url`: <https://developer.nuki.io/t/41440/1>. The post has the bytes from `url`
/// up to the address, and where they stand: the first `%` has become another sign.
/// The address is ours, and the rest is as the documentation has it.
fn calls(url: &str) -> String {
    let url = url.replace(':', "%3A").replace('/', "%2F");
    let url = url.replacen('%', "\u{5}", 1);
    format!("{{\"callbacks\": [{{\"id\": 0, \"url\": \"{url}\"}}]}}")
}

#[tokio::test]
async fn a_bridge_that_writes_its_calls_badly_calls_all_the_same() -> TestResult {
    let scratch = Scratch::new()?;
    let bridge = Bridge::start(&[(FRONT, front_door())]).await?;
    let often = Pace {
        poll: Duration::from_millis(50),
        calls: Duration::from_millis(100),
        ..pace()
    };
    let config = NukiConfig {
        pace: often,
        ..quiet(&bridge)?
    };
    let hub = Hub::with(&scratch, config).await?;
    bridge
        .until("the bridge calls", |bridge| {
            let mut state = bridge.state();
            let says = state.calls.first().map(|(_, url)| calls(url));
            let is_so = says.is_some();
            state.says.extend(says.map(|says| ("callback/list", says)));
            is_so
        })
        .await?;
    let says = bridge.state().says["callback/list"].clone();
    assert_eq!(
        says.as_bytes()[..39],
        *b"{\"callbacks\": [{\"id\": 0, \"url\": \"http\x053"
    );
    // The home knows its address in there, and leaves it where it is.
    bridge.is_asked("callback/list", 3).await?;
    assert_eq!(bridge.asked("callback/add").len(), 1);
    assert_eq!(bridge.asked("callback/remove").len(), 0);
    hub.stop().await?;
    let asked = bridge.asked("callback/remove");
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["id"], "0");
    Ok(())
}

/// An Opener after an update to the firmware 1.5.3, which has lost its name:
/// <https://developer.nuki.io/t/7694/1>. Replaced: number and times.
const OPENER_WITHOUT_A_NAME: &str = r#"[{"deviceType": 2, "nukiId": 805306369, "name": "", "firmwareVersion": "1.5.3", "lastKnownState": {"mode": 2, "state": 1, "stateName": "online", "batteryCritical": false, "ringactionTimestamp": "2026-12-23T17:37:59+00:00", "ringactionState": false, "timestamp": "2026-12-23T17:37:59+00:00"}}]"#;

/// Same post, and the numbers of the bridge are replaced as well.
const OPENER_WITHOUT_A_NAME_INFO: &str = r#"{"bridgeType": 1, "ids": {"hardwareId": 100000001, "serverId": 100000002}, "versions": {"firmwareVersion": "2.7.0", "wifiFirmwareVersion": "2.1.17"}, "uptime": 1337, "currentTime": "2026-12-23T17:58:16+00:00", "wlanConnected": true, "serverConnected": true, "scanResults": [{"deviceType": 2, "nukiId": 805306369, "name": "Nuki_Opener_30000001", "rssi": -51, "paired": true}]}"#;

/// What a bridge with the firmware 2.7.0 says about an Opener with 1.5.3 when it
/// is asked about that one: <https://developer.nuki.io/t/7646/1>. Nothing is
/// replaced. It says nothing about a ring.
const OPENER_WITHOUT_A_RING: &str =
    r#"{"mode": 2, "state": 1, "stateName": "online", "batteryCritical": false, "success": true}"#;

#[tokio::test]
async fn an_opener_without_a_name_is_called_by_its_number() -> TestResult {
    let scratch = Scratch::new()?;
    let says = [
        ("list", OPENER_WITHOUT_A_NAME),
        ("info", OPENER_WITHOUT_A_NAME_INFO),
        ("lockState", OPENER_WITHOUT_A_RING),
    ];
    let bridge = bridge(&[(OPENER, opener())], &says).await?;
    let hub = Hub::with(&scratch, bridge.config()).await?;
    let mut rings = Events::of(&hub.home, "nuki_event");
    hub.until_it_is("lock.nuki_30000001", "locked").await?;
    bridge.is_asked("list", 3).await?;
    assert_eq!(bridge.asked("lockState").len(), 1);
    assert!(rings.so_far().is_empty(), "the ring is from before");
    assert_eq!(
        hub.state("event.nuki_30000001_doorbell").as_deref(),
        Some("unknown")
    );
    hub.stop().await
}

/// The calls for an Opener: ring to open is switched on, somebody rings, the
/// door has been opened, and somebody rings once more while it is off:
/// <https://developer.nuki.io/t/29916/1>. Replaced: the number (the post has 0)
/// and the times.
const RINGS: [&str; 4] = [
    r#"{
  "deviceType": 2,
  "nukiId": 805306369,
  "mode": 2,
  "state": 3,
  "stateName": "rto active",
  "batteryCritical": false,
  "ringactionTimestamp": "2026-12-23T18:10:21+00:00",
  "ringactionState": false
}"#,
    r#"{
  "deviceType": 2,
  "nukiId": 805306369,
  "mode": 2,
  "state": 7,
  "stateName": "opening",
  "batteryCritical": false,
  "ringactionTimestamp": "2026-12-23T18:10:21+00:00",
  "ringactionState": false
}"#,
    r#"{
  "deviceType": 2,
  "nukiId": 805306369,
  "mode": 2,
  "state": 1,
  "stateName": "online",
  "batteryCritical": false,
  "ringactionTimestamp": "2026-12-23T18:12:30+00:00",
  "ringactionState": true
}"#,
    r#"{
  "deviceType": 2,
  "nukiId": 805306369,
  "mode": 2,
  "state": 1,
  "stateName": "online",
  "batteryCritical": false,
  "ringactionTimestamp": "2026-12-23T18:12:48+00:00",
  "ringactionState": true
}"#,
];

/// The list of a bridge that has made this `call`.
fn list_of(call: &Value) -> String {
    let mut state = call.clone();
    state["timestamp"] = json!("2026-12-23T18:13:00+00:00");
    json!([{ "deviceType": 2, "nukiId": OPENER, "name": "Street", "lastKnownState": state }])
        .to_string()
}

#[tokio::test]
async fn whoever_rings_while_the_opener_opens_is_heard_as_well() -> TestResult {
    let calls = RINGS.map(serde_json::from_str::<Value>);
    let [active, opening, opened, rung] = calls;
    let (active, opening, opened, rung) = (active?, opening?, opened?, rung?);
    let scratch = Scratch::new()?;
    let bridge = bridge(&[(OPENER, opener())], &[("list", &list_of(&active))]).await?;
    let hub = Hub::with(&scratch, quiet(&bridge)?).await?;
    let mut rings = Events::of(&hub.home, "nuki_event");
    bridge
        .until("the bridge calls", |bridge| {
            !bridge.state().calls.is_empty()
        })
        .await?;
    for (call, state, is_ring) in [
        (&active, "unlocked", false),
        (&opening, "opening", false),
        (&opened, "locked", true),
        (&rung, "locked", true),
    ] {
        let looks = bridge.asked("list").len();
        bridge.state().says.insert("list", list_of(call));
        assert_eq!(bridge.calls(call).await?, [200]);
        hub.until_it_is(STREET, state).await?;
        if is_ring {
            let expected = json!({ "entity_id": STREET, "type": "ring" });
            assert_eq!(rings.next().await?, expected);
        }
        bridge
            .until("a look", |bridge| bridge.asked("list").len() > looks)
            .await?;
        assert!(rings.so_far().is_empty(), "{state}");
    }
    assert_eq!(hub.attributes(BELL)["event_type"], "ring");
    hub.stop().await
}
