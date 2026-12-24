// SPDX-License-Identifier: Apache-2.0
//! Phones that come and go, the Wi-Fi for guests, and a tablet that is paused.

use crate::console::{Console, Fault, NAME, NETWORK, PASSWORD, seconds_ago};
use crate::house::{EDDA, FAMILY, House, JONAS, MIRA, TELEVISION, VISITOR};
use crate::house::{config, named, phone, things};
use crate::support::{
    Changes, Scratch, TestResult, call, ids, shown, state, until, until_it_is, within,
};
use cave_home_hub::Home;
use cave_home_unifi::Credentials;
use cave_home_unifi::home::{FILE_NAME, NetworkSettings, Unifi, UnifiConfig};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const MIRAS: &str = "device_tracker.mira_s_phone";
const JONASS: &str = "device_tracker.jonas_s_phone";

/// Only the network, and phones that leave after `seconds`.
fn quick(seconds: u64) -> impl FnOnce(&mut UnifiConfig) {
    move |config: &mut UnifiConfig| {
        config.protect = false;
        config.access = None;
        if let Some(network) = &mut config.network {
            network.away_after = Duration::from_secs(seconds);
        }
    }
}

/// The settings name this one as well.
fn and(name: &'static str, address: &'static str) -> impl FnOnce(&mut UnifiConfig) {
    move |config: &mut UnifiConfig| {
        quick(300)(config);
        if let Some(network) = &mut config.network {
            network.follow.extend(named(&[(name, address)]));
        }
    }
}

/// Wait until the home has heard everything that was said until now: the
/// console has another name for Jonas's phone, and no other than this.
async fn has_heard_it(house: &House) -> TestResult {
    let (home, name) = (&house.home, "The phone of J.");
    let renamed = json!({"mac": JONAS, "name": name});
    house.console.mind.network("user:sync", &renamed);
    until(home, "the console has another name for it", || {
        shown(home, JONASS)["name"] == name
    })
    .await
}

/// Everybody whom the home follows.
fn followed(home: &Home) -> Vec<String> {
    let mut ids = ids(home);
    ids.retain(|id| id.starts_with("device_tracker."));
    ids
}

/// To have a phone in the house is not to agree to that.
#[tokio::test]
async fn nobody_is_followed_until_the_settings_name_a_phone() -> TestResult {
    let scratch = Scratch::new()?;
    let console = Console::start(things()).await?;
    let home = scratch.home()?;
    // As a household has it that has said nothing about its phones.
    let sign_in = Credentials::password(NAME, PASSWORD);
    let settings = UnifiConfig::new(scratch.path(), console.address.to_string(), sign_in);
    let unifi = Unifi::start(settings, &home)?;
    let guests = "switch.kestrel_guests";
    until_it_is(&home, guests, "on").await?;
    // Nor is anybody who comes later.
    let another = "00:00:5e:00:53:09";
    let mind = &console.mind;
    mind.network("sta:sync", &phone(another, "Another"));
    mind.network("user:sync", &phone(another, "Another"));
    mind.network("events", &json!({"key": "EVT_WU_Connected", "user": MIRA}));
    let off = json!({"_id": "wifi-2", "enabled": false});
    mind.network("wlanconf:sync", &off);
    until_it_is(&home, guests, "off").await?;
    assert_eq!(followed(&home), [""; 0]);
    within("the stop", unifi.stop()).await?;
    let kept = std::fs::read_to_string(scratch.path().join(FILE_NAME))?;
    for address in [MIRA, JONAS, EDDA, TELEVISION, VISITOR, another] {
        assert!(!kept.contains(address), "{kept}");
    }
    home.stop().await?;
    console.stop().await?;
    Ok(())
}

/// Hundreds of phones have been here, each for an evening.
#[tokio::test]
async fn many_guests_leave_no_trace_and_take_nobodys_place() -> TestResult {
    let mut things = things();
    let guests = (0..1500).map(|number| {
        let address = format!("00:00:5e:00:{:02x}:{:02x}", number / 256, number % 256);
        phone(&address, "Somebody")
    });
    let family = std::mem::take(&mut things.known);
    things.known = guests.chain(family).collect();
    let house = House::with(things, quick(300)).await?;
    until_it_is(&house.home, MIRAS, "home").await?;
    until_it_is(&house.home, JONASS, "home").await?;
    let file = house.scratch.path().join(FILE_NAME);
    let home = house.home.clone();
    within("the stop", house.unifi.stop()).await?;
    let kept = std::fs::read_to_string(file)?;
    assert!(kept.contains(MIRA), "{kept}");
    assert_eq!(kept.matches("00:00:5e:00:0").count(), 0, "{kept}");
    home.stop().await?;
    house.console.stop().await?;
    Ok(())
}

#[tokio::test]
async fn the_family_is_at_home_by_its_phones() -> TestResult {
    let house = House::start().await?;
    house.is_ready().await?;
    let home = &house.home;
    assert_eq!(
        shown(home, MIRAS),
        json!({
            "friendly_name": "Mira's phone", "source_type": "router", "mac": MIRA,
            "ip": "192.0.2.51", "host_name": "mira-s-phone", "essid": "Kestrel",
            "ap_mac": "00:00:5e:00:53:f0", "is_guest": false, "authorized": true, "vlan": 0,
            "name": "Mira's phone", "oui": "Example Phones",
        })
    );
    // A television and a guest are there as well, and nobody has named them.
    assert_eq!(
        followed(home),
        [
            "device_tracker.edda_s_tablet",
            "device_tracker.jonas_s_phone",
            "device_tracker.mira_s_phone"
        ]
    );
    let entity = home.entities().get(MIRAS).ok_or("no entity")?;
    assert_eq!(
        (entity.platform.as_str(), entity.unique_id),
        ("unifi", format!("default-{MIRA}"))
    );
    let device = entity.device_id.and_then(|id| home.devices().get(&id));
    let device = device.ok_or("no device")?;
    assert_eq!(device.name.as_deref(), Some("Mira's phone"));
    assert_eq!(device.manufacturer.as_deref(), Some("Example Phones"));
    let mac = ("mac".to_owned(), MIRA.to_owned());
    assert!(device.connections.contains(&mac), "{device:?}");
    house.stop().await
}

#[tokio::test]
async fn a_phone_that_is_silent_for_long_has_left_and_comes_back_at_once() -> TestResult {
    let house = House::with(things(), quick(6)).await?;
    let (home, mind) = (&house.home, &house.console.mind);
    until_it_is(home, MIRAS, "home").await?;
    // The console goes on talking about it, and it was heard last long ago.
    let mut silent = phone(MIRA, "Mira's phone");
    silent["last_seen"] = json!(seconds_ago(600));
    mind.network("sta:sync", &silent);
    until_it_is(home, MIRAS, "not_home").await?;
    let away = shown(home, MIRAS);
    assert_eq!(
        (&away["essid"], &away["ip"]),
        (&Value::Null, &json!("192.0.2.51"))
    );

    let looks = mind.asked("/proxy/network/").len();
    mind.network("sta:sync", &phone(MIRA, "Mira's phone"));
    until_it_is(home, MIRAS, "home").await?;
    assert_eq!(
        mind.asked("/proxy/network/").len(),
        looks,
        "the console has said it by itself"
    );
    house.stop().await
}

/// A phone disconnects to save its battery, and connects again.
#[tokio::test]
async fn a_phone_that_sleeps_does_not_leave_the_house() -> TestResult {
    let house = House::with(things(), quick(300)).await?;
    let (home, mind) = (&house.home, &house.console.mind);
    until_it_is(home, MIRAS, "home").await?;
    until_it_is(home, JONASS, "home").await?;
    let mut changes = Changes::of(home);
    let happens = |key: &str, address: &str| {
        mind.network("events", &json!({"key": key, "user": address}));
    };
    happens("EVT_WU_Disconnected", MIRA);
    let mut silent = phone(MIRA, "Mira's phone");
    silent["last_seen"] = json!(seconds_ago(200));
    mind.network("sta:sync", &silent);
    happens("EVT_WU_Connected", MIRA);
    // One that has gone may be listed as if it had a cable.
    let mut mistaken = phone(JONAS, "Jonas's phone");
    mistaken["is_wired"] = json!(true);
    mind.network("sta:sync", &mistaken);
    // What comes after all that has been heard.
    mind.network("sta:sync", &phone(EDDA, "Edda's new tablet"));
    until(home, "the tablet has another name there", || {
        shown(home, "device_tracker.edda_s_tablet")["name"] == "Edda's new tablet"
    })
    .await?;
    for id in [MIRAS, JONASS] {
        assert_eq!(changes.so_far(id), ["home"; 0]);
        assert_eq!(state(home, id).as_deref(), Some("home"));
    }
    house.stop().await
}

/// Somebody has written down a delay that has no end.
#[tokio::test]
async fn however_long_the_delay_is_the_family_is_there() -> TestResult {
    let house = House::with(things(), |config| {
        quick(0)(config);
        if let Some(network) = &mut config.network {
            network.away_after = Duration::MAX;
        }
    })
    .await?;
    until_it_is(&house.home, MIRAS, "home").await?;
    until_it_is(&house.home, "switch.kestrel_guests", "on").await?;
    house.stop().await
}

/// Its clock is ten minutes behind or ahead, and nobody has noticed. When it has
/// heard of a phone last it says by that clock.
#[tokio::test]
async fn a_console_whose_clock_is_wrong_knows_who_is_there() -> TestResult {
    for ahead in [600_i64, -600] {
        let by_its_clock =
            |silent: i64| json!(seconds_ago(0).saturating_add_signed(ahead - silent));
        let mut things = things();
        for client in &mut things.active {
            let is_jonas = client["mac"] == JONAS;
            client["last_seen"] = by_its_clock(if is_jonas { 100 } else { 1 });
        }
        let scratch = Scratch::new()?;
        let console = Console::start(things).await?;
        let mind = &console.mind;
        *mind.ahead.lock() = ahead;
        let home = scratch.home()?;
        let mut settings = config(&scratch, &console);
        quick(30)(&mut settings);
        let unifi = Unifi::start(settings, &home)?;
        until_it_is(&home, MIRAS, "home").await?;
        if ahead < 0 {
            // Jonas has left before, and not ten minutes later.
            until_it_is(&home, JONASS, "not_home").await?;
        }
        // Somebody puts the clock right.
        *mind.ahead.lock() = 0;
        mind.network("sta:sync", &phone(JONAS, "Jonas's phone"));
        until_it_is(&home, JONASS, "home").await?;
        assert_eq!(state(&home, MIRAS).as_deref(), Some("home"));
        within("the stop", unifi.stop()).await?;
        home.stop().await?;
        console.stop().await?;
    }
    Ok(())
}

/// It has left in the middle of the conversation: the console thinks that it
/// has a cable now, and that it was active a moment ago.
#[tokio::test]
async fn a_phone_that_seems_to_have_a_cable_has_left() -> TestResult {
    let house = House::with(things(), quick(6)).await?;
    let (home, mind) = (&house.home, &house.console.mind);
    until_it_is(home, JONASS, "home").await?;
    let gone = async {
        loop {
            let mut mistaken = phone(JONAS, "Jonas's phone");
            mistaken["is_wired"] = json!(true);
            mind.network("sta:sync", &mistaken);
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    tokio::select! {
        left = until_it_is(home, JONASS, "not_home") => left?,
        () = gone => {}
    }
    house.stop().await
}

/// The settings name it, so it is in the home before the console has ever seen
/// it, and also when the console has forgotten it: it is not here then.
#[tokio::test]
async fn a_phone_that_the_console_does_not_know_is_not_at_home() -> TestResult {
    let (new, grandmas) = ("00:00:5e:00:53:09", "device_tracker.grandma_s_phone");
    let house = House::with(things(), and("Grandma's phone", new)).await?;
    let (home, mind) = (&house.home, &house.console.mind);
    until_it_is(home, grandmas, "not_home").await?;
    let mut nameless = phone(new, "");
    nameless["hostname"] = Value::Null;
    mind.network("sta:sync", &nameless);
    until_it_is(home, grandmas, "home").await?;
    // Somebody tidies up the list of the console.
    mind.network("user:delete", &json!({"mac": new}));
    until_it_is(home, grandmas, "not_home").await?;
    mind.network("sta:sync", &phone(new, "Somebody's phone"));
    until_it_is(home, grandmas, "home").await?;
    // The name is that of the household.
    let shown = shown(home, grandmas);
    assert_eq!(
        (&shown["friendly_name"], &shown["name"]),
        (&json!("Grandma's phone"), &json!("Somebody's phone"))
    );
    house.stop().await
}

/// The tablet was never on the Wi-Fi, and somebody enters it at the console and
/// pauses it at once.
#[tokio::test]
async fn a_device_that_is_entered_at_the_console_is_known() -> TestResult {
    let mut things = things();
    for list in [&mut things.active, &mut things.known] {
        list.retain(|client| client["mac"] != EDDA);
    }
    let house = House::with(things, quick(300)).await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let access = "switch.edda_s_tablet_network_access";
    until_it_is(home, access, "on").await?;
    let mut new = phone(EDDA, "Edda's tablet");
    new["blocked"] = json!(true);
    mind.network("user:add", &new);
    until_it_is(home, access, "off").await?;
    house.stop().await
}

#[tokio::test]
async fn only_the_phones_that_the_household_has_named() -> TestResult {
    let miras = MIRA.to_uppercase().replace(':', "-");
    let house = House::with(things(), |config| {
        quick(300)(config);
        config.network = Some(NetworkSettings {
            // One with a cable may say it as well.
            follow: named(&[("Mira", miras.as_str()), ("Living room", TELEVISION)]),
            ..NetworkSettings::default()
        });
    })
    .await?;
    until_it_is(&house.home, "device_tracker.mira", "home").await?;
    until_it_is(&house.home, "device_tracker.living_room", "home").await?;
    until_it_is(&house.home, "switch.kestrel_guests", "on").await?;
    assert_eq!(
        ids(&house.home),
        [
            "device_tracker.living_room",
            "device_tracker.mira",
            "switch.kestrel_guests"
        ]
    );
    house.stop().await
}

/// Jonas has taken the Wi-Fi for guests. He is at home all the same.
#[tokio::test]
async fn a_phone_that_the_settings_name_is_at_home_on_any_wifi() -> TestResult {
    let mut things = things();
    for client in &mut things.active {
        if client["mac"] == JONAS {
            client["essid"] = json!("Kestrel guests");
            client["is_guest"] = json!(true);
        }
    }
    let house = House::with(things, quick(300)).await?;
    until_it_is(&house.home, JONASS, "home").await?;
    assert_eq!(shown(&house.home, JONASS)["essid"], "Kestrel guests");
    house.stop().await
}

#[tokio::test]
async fn the_wifi_for_guests_is_switched_and_no_other() -> TestResult {
    let house = House::with(things(), quick(300)).await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let guests = "switch.kestrel_guests";
    until_it_is(home, guests, "on").await?;
    assert_eq!(state(home, "switch.kestrel"), None);
    call(home, "switch.turn_off", guests, json!({})).await?;
    until_it_is(home, guests, "off").await?;
    let asked = mind
        .is_asked("/proxy/network/api/s/default/rest/wlanconf/wifi-2", 1)
        .await?;
    assert_eq!(
        (asked.method.as_str(), asked.body),
        ("PUT", json!({"enabled": false}))
    );
    // Somebody switches it on in the app.
    let on = json!({"_id": "wifi-2", "name": "Kestrel guests", "enabled": true, "is_guest": true});
    mind.network("wlanconf:sync", &on);
    until_it_is(home, guests, "on").await?;
    mind.network("wlanconf:delete", &on);
    until(home, "it is gone", || state(home, guests).is_none()).await?;
    house.stop().await
}

/// The family has taken it for itself. What is for the family has no switch.
#[tokio::test]
async fn a_wifi_that_is_for_guests_no_more_has_no_switch() -> TestResult {
    let house = House::with(things(), quick(300)).await?;
    let (home, mind) = (house.home.clone(), house.console.mind.clone());
    let guests = "switch.kestrel_guests";
    until_it_is(&home, guests, "on").await?;
    let is_guest = |is: bool| {
        if let Some(wifi) = mind.things.lock().wifi.last_mut() {
            wifi["is_guest"] = json!(is);
        }
        json!({"_id": "wifi-2", "is_guest": is})
    };
    mind.network("wlanconf:sync", &is_guest(false));
    until(&home, "the switch is gone", || {
        !ids(&home).contains(&guests.to_owned())
    })
    .await?;
    mind.network("wlanconf:sync", &is_guest(true));
    until_it_is(&home, guests, "on").await?;

    // The same while the hub does not listen.
    within("the stop", house.unifi.stop()).await?;
    is_guest(false);
    let mut settings = config(&house.scratch, &house.console);
    quick(300)(&mut settings);
    let unifi = Unifi::start(settings, &home)?;
    until_it_is(&home, MIRAS, "home").await?;
    until(&home, "the switch is gone", || {
        !ids(&home).contains(&guests.to_owned())
    })
    .await?;
    within("the stop", unifi.stop()).await?;
    home.stop().await?;
    house.console.stop().await?;
    Ok(())
}

#[tokio::test]
async fn a_wifi_that_the_console_does_not_mark_is_for_guests_if_the_household_says_so() -> TestResult
{
    let mut things = things();
    if let Some(wifi) = things.wifi.last_mut() {
        wifi["is_guest"] = Value::Null;
    }
    let house = House::with(things, |config| {
        quick(300)(config);
        if let Some(network) = &mut config.network {
            network.guest_wifi = Some(vec!["Kestrel guests".to_owned()]);
        }
    })
    .await?;
    until_it_is(&house.home, "switch.kestrel_guests", "on").await?;
    house.stop().await
}

/// The list of them has the passwords of every Wi-Fi. A home that does not
/// need it does not ask for it.
#[tokio::test]
async fn a_wifi_for_guests_has_a_switch_only_if_somebody_wants_one() -> TestResult {
    let guests = "switch.kestrel_guests";
    let house = House::with(things(), quick(300)).await?;
    let (home, mind) = (house.home.clone(), house.console.mind.clone());
    until_it_is(&home, guests, "on").await?;
    within("the stop", house.unifi.stop()).await?;

    let list = "/proxy/network/api/s/default/rest/wlanconf";
    let looks = mind.asked(list).len();
    let mut settings = config(&house.scratch, &house.console);
    quick(300)(&mut settings);
    if let Some(network) = &mut settings.network {
        network.guest_wifi = None;
    }
    let unifi = Unifi::start(settings, &home)?;
    assert_eq!(state(&home, guests), None);
    until_it_is(&home, MIRAS, "home").await?;
    let on = json!({"_id": "wifi-2", "name": "Kestrel guests", "enabled": true, "is_guest": true});
    mind.network("wlanconf:sync", &on);
    let house = House { unifi, ..house };
    has_heard_it(&house).await?;
    assert_eq!(state(&home, guests), None);
    assert_eq!(mind.asked(list).len(), looks);
    house.stop().await
}

/// A switch for the guests needs no list of who is there.
#[tokio::test]
async fn a_home_that_follows_nobody_does_not_ask_who_is_there() -> TestResult {
    let house = House::with(things(), |config| {
        quick(300)(config);
        if let Some(network) = &mut config.network {
            network.follow.clear();
            network.pausable.clear();
        }
    })
    .await?;
    until_it_is(&house.home, "switch.kestrel_guests", "on").await?;
    for list in ["stat/sta", "rest/user"] {
        let path = format!("/proxy/network/api/s/default/{list}");
        assert_eq!(house.console.mind.asked(&path), [], "{list}");
    }
    house.stop().await
}

#[tokio::test]
async fn the_tablet_of_a_child_is_paused_and_may_go_on() -> TestResult {
    let house = House::with(things(), quick(300)).await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let tablet = "switch.edda_s_tablet_network_access";
    until_it_is(home, tablet, "on").await?;
    let entity = home.entities().get(tablet).ok_or("no entity")?;
    assert_eq!(entity.unique_id, format!("block-{EDDA}"));
    // The switch and the tablet itself are one device.
    let tracker = home.entities().get("device_tracker.edda_s_tablet");
    assert_eq!(tracker.ok_or("no tracker")?.device_id, entity.device_id);

    for (service, state, command) in [
        ("switch.turn_off", "off", "block-sta"),
        ("switch.turn_on", "on", "unblock-sta"),
    ] {
        call(home, service, tablet, json!({})).await?;
        until_it_is(home, tablet, state).await?;
        let asked = mind.asked("/proxy/network/api/s/default/cmd/stamgr");
        let asked = asked.last().ok_or("nothing asked")?;
        assert_eq!(asked.body, json!({"cmd": command, "mac": EDDA}));
    }
    // Paused in the app, which older consoles tell as an event.
    mind.network("events", &json!({"key": "EVT_WC_Blocked", "client": EDDA}));
    until_it_is(home, tablet, "off").await?;
    mind.network("user:sync", &json!({"mac": EDDA, "blocked": false}));
    until_it_is(home, tablet, "on").await?;
    house.stop().await
}

/// The switch shows what the console says and not what somebody wants.
#[tokio::test]
async fn a_console_that_does_not_do_it_changes_nothing() -> TestResult {
    let house = House::with(things(), quick(300)).await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let tablet = "switch.edda_s_tablet_network_access";
    until_it_is(home, tablet, "on").await?;
    let mut changes = Changes::of(home);
    *mind.obeys.lock() = false;
    let looks = mind.asked("/proxy/network/api/s/default/rest/user").len();
    call(home, "switch.turn_off", tablet, json!({})).await?;
    mind.is_asked("/proxy/network/api/s/default/rest/user", looks + 1)
        .await?;
    has_heard_it(&house).await?;
    assert_eq!(changes.so_far(tablet), ["on"; 0]);
    house.stop().await
}

/// The console starts, and does not know yet who is there.
#[tokio::test]
async fn the_restart_of_a_console_does_not_empty_the_house() -> TestResult {
    let house = House::with(things(), quick(300)).await?;
    let home = house.home.clone();
    until_it_is(&home, MIRAS, "home").await?;
    let (mind, identity, address) = house.console.stop().await?;
    until_it_is(&home, MIRAS, "unavailable").await?;
    let mut changes = Changes::of(&home);
    {
        let mut things = mind.things.lock();
        things.active.clear();
        for client in &mut things.known {
            client["last_seen"] = json!(seconds_ago(900));
        }
    }
    let console = Console::again(mind, identity, address).await?;
    until_it_is(&home, MIRAS, "home").await?;
    until_it_is(&home, "switch.kestrel_guests", "on").await?;
    assert_eq!(changes.so_far(MIRAS), ["home"]);
    let house = House { console, ..house };
    house.stop().await
}

/// It was away for longer than a phone may be silent.
#[tokio::test]
async fn after_a_long_restart_everybody_has_time_to_be_heard_of() -> TestResult {
    let house = House::with(things(), quick(6)).await?;
    let home = house.home.clone();
    until_it_is(&home, MIRAS, "home").await?;
    let (mind, identity, address) = house.console.stop().await?;
    until_it_is(&home, MIRAS, "unavailable").await?;
    // The home has kept the states for five seconds.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut changes = Changes::of(&home);
    mind.things.lock().active.clear();
    let console = Console::again(mind, identity, address).await?;
    until_it_is(&home, MIRAS, "home").await?;
    let back = Instant::now();
    until_it_is(&home, MIRAS, "not_home").await?;
    assert!(back.elapsed() > Duration::from_secs(1));
    assert_eq!(changes.so_far(MIRAS), ["home", "not_home"]);
    let house = House { console, ..house };
    house.stop().await
}

/// While the home looks at the lists once more, the console says what has
/// changed. The lists are older than that.
#[tokio::test]
async fn an_old_list_does_not_undo_what_was_said_after_it() -> TestResult {
    let mut things = things();
    let garden =
        json!({"_id": "wifi-3", "name": "Garden guests", "enabled": true, "is_guest": true});
    things.wifi.push(garden.clone());
    let (added, grandmas) = ("00:00:5e:00:53:22", "device_tracker.grandma_s_phone");
    let house = House::with(things, and("Grandma's phone", added)).await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let (guests, gardens) = ("switch.kestrel_guests", "switch.garden_guests");
    let tablet = "switch.edda_s_tablet_network_access";
    for id in [guests, gardens, tablet] {
        until_it_is(home, id, "on").await?;
    }
    until_it_is(home, JONASS, "home").await?;

    // The next one is there when the lists are.
    let new = json!({"_id": "wifi-4", "name": "Cellar guests", "enabled": true, "is_guest": true});
    mind.things.lock().wifi.push(new);
    let list = "/proxy/network/api/s/default/stat/sta";
    let looks = mind.asked(list).len();
    mind.fails(list, Some(Fault::Late));
    call(home, "switch.turn_off", tablet, json!({})).await?;
    mind.is_asked(list, looks + 1).await?;
    // Edda's tablet: paused and given back by somebody else.
    for key in ["EVT_WC_Blocked", "EVT_WC_Unblocked"] {
        mind.network("events", &json!({"key": key, "client": EDDA}));
    }
    let mut miras = phone(MIRA, "Mira's phone");
    miras["ip"] = json!("192.0.2.77");
    mind.network("sta:sync", &miras);
    mind.network("sta:sync", &phone(added, "A new phone"));
    let renamed = json!({"mac": EDDA, "name": "The tablet"});
    mind.network("user:sync", &renamed);
    mind.network("user:delete", &json!({"mac": JONAS}));
    mind.network("wlanconf:delete", &garden);
    let shed = json!({"_id": "wifi-5", "name": "Shed guests", "enabled": true, "is_guest": true});
    mind.network("wlanconf:add", &shed);
    mind.network("wlanconf:sync", &json!({"_id": "wifi-2", "enabled": false}));
    until_it_is(home, guests, "off").await?;
    until_it_is(home, tablet, "on").await?;
    until_it_is(home, JONASS, "not_home").await?;
    until_it_is(home, grandmas, "home").await?;
    assert_eq!(state(home, gardens), None);

    let mut changes = Changes::of(home);
    mind.fails(list, None);
    until(home, "the lists are there", || {
        state(home, "switch.cellar_guests").is_some()
    })
    .await?;
    assert_eq!(state(home, guests).as_deref(), Some("off"));
    assert_eq!(state(home, tablet).as_deref(), Some("on"));
    assert_eq!(state(home, JONASS).as_deref(), Some("not_home"));
    assert_eq!(state(home, gardens), None);
    assert_eq!(shown(home, MIRAS)["ip"], "192.0.2.77");
    assert_eq!(
        shown(home, "device_tracker.edda_s_tablet")["name"],
        "The tablet"
    );
    let shed = "switch.shed_guests";
    for id in [guests, gardens, tablet, JONASS, grandmas, shed] {
        assert_eq!(changes.so_far(id), [""; 0], "{id}");
    }
    house.stop().await
}

/// Which devices have been on the Wi-Fi is known also after the hub has lost
/// its power.
#[tokio::test]
async fn a_new_phone_is_in_the_file_at_once() -> TestResult {
    let address = "00:00:5e:00:53:21";
    let house = House::with(things(), and("Grandma's phone", address)).await?;
    let home = &house.home;
    until_it_is(home, MIRAS, "home").await?;
    let file = house.scratch.path().join(FILE_NAME);
    let is_in_it =
        |text: &str| std::fs::read_to_string(&file).is_ok_and(|found| found.contains(text));
    within("the phones in the file", async {
        while !is_in_it(MIRA) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    let new = phone(address, "Another phone");
    house.console.mind.things.lock().active.push(new.clone());
    house.console.mind.network("sta:sync", &new);
    until_it_is(home, "device_tracker.grandma_s_phone", "home").await?;
    within("the new phone in the file", async {
        while !is_in_it(address) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    house.stop().await
}

/// The hub starts anew while Jonas is away. He is still one of the family.
#[tokio::test]
async fn somebody_who_is_away_is_known_after_a_restart_of_the_hub() -> TestResult {
    let scratch = Scratch::new()?;
    let console = Console::start(things()).await?;
    let settings = |scratch: &Scratch| {
        let mut config = config(scratch, &console);
        quick(300)(&mut config);
        config
    };
    let home = scratch.home()?;
    let unifi = Unifi::start(settings(&scratch), &home)?;
    until_it_is(&home, JONASS, "home").await?;
    unifi.stop().await;
    assert_eq!(state(&home, JONASS).as_deref(), Some("unavailable"));
    home.stop().await?;

    {
        let mut things = console.mind.things.lock();
        things.active.retain(|client| client["mac"] != JONAS);
        // The console has forgotten that it was on the Wi-Fi, and on which.
        for client in &mut things.known {
            client["is_wired"] = json!(true);
            client["essid"] = Value::Null;
        }
    }
    let home = scratch.home()?;
    let unifi = Unifi::start(settings(&scratch), &home)?;
    until_it_is(&home, JONASS, "not_home").await?;
    until_it_is(&home, MIRAS, "home").await?;
    let mut mistaken = phone(JONAS, "Jonas's phone");
    mistaken["is_wired"] = json!(true);
    console.mind.network("sta:sync", &mistaken);
    console
        .mind
        .network("sta:sync", &phone(EDDA, "Edda's new tablet"));
    until(&home, "the tablet has another name there", || {
        shown(&home, "device_tracker.edda_s_tablet")["name"] == "Edda's new tablet"
    })
    .await?;
    assert_eq!(state(&home, JONASS).as_deref(), Some("not_home"));
    within("the stop", unifi.stop()).await?;
    home.stop().await?;
    console.stop().await?;
    Ok(())
}

/// Jonas does not want to be followed any more, and the tablet is given away.
/// Nothing of them is left, whether the console is there or not.
#[tokio::test]
async fn whoever_is_taken_out_of_the_settings_is_gone() -> TestResult {
    let tablet = "switch.edda_s_tablet_network_access";
    let house = House::with(things(), quick(300)).await?;
    let home = house.home.clone();
    until_it_is(&home, JONASS, "home").await?;
    until_it_is(&home, tablet, "on").await?;
    within("the stop", house.unifi.stop()).await?;
    let mut settings = config(&house.scratch, &house.console);
    quick(300)(&mut settings);
    if let Some(network) = &mut settings.network {
        network.follow = named(&FAMILY[..1]);
        network.pausable.clear();
    }
    let (mind, identity, address) = house.console.stop().await?;
    let unifi = Unifi::start(settings.clone(), &home)?;
    assert_eq!(followed(&home), [MIRAS]);
    assert_eq!(state(&home, tablet), None);
    let console = Console::again(mind, identity, address).await?;
    until_it_is(&home, MIRAS, "home").await?;
    within("the stop", unifi.stop()).await?;
    let kept = std::fs::read_to_string(house.scratch.path().join(FILE_NAME))?;
    assert!(kept.contains(MIRA), "{kept}");
    assert!(!kept.contains(JONAS) && !kept.contains(EDDA), "{kept}");

    // In the end the home is to know nothing of the network.
    settings.network = None;
    let unifi = Unifi::start(settings, &home)?;
    assert_eq!(followed(&home), [""; 0]);
    within("the stop", unifi.stop()).await?;
    let kept = std::fs::read_to_string(house.scratch.path().join(FILE_NAME))?;
    assert!(!kept.contains(MIRA), "{kept}");
    home.stop().await?;
    // The home remembers a lamp that is gone, for the day it comes back.
    for file in std::fs::read_dir(house.scratch.path())? {
        let kept = std::fs::read_to_string(file?.path())?.to_lowercase();
        for word in [MIRA, JONAS, EDDA, "mira", "jonas", "edda"] {
            assert!(!kept.contains(word), "{word}: {kept}");
        }
    }
    console.stop().await?;
    Ok(())
}

/// Messages that are none, or about nobody.
#[tokio::test]
async fn what_cannot_be_understood_changes_nothing() -> TestResult {
    let house = House::with(things(), quick(300)).await?;
    let (home, mind) = (&house.home, &house.console.mind);
    until_it_is(home, MIRAS, "home").await?;
    let mut changes = Changes::of(home);
    for text in [
        "",
        "{",
        "[]",
        "{\"meta\":3}",
        "{\"meta\":{\"message\":\"sta:sync\"},\"data\":{}}",
    ] {
        let message = tokio_tungstenite::tungstenite::Message::text(text);
        mind.says(NETWORK, &message);
    }
    for (about, data) in [
        ("sta:sync", json!({"mac": 7})),
        ("sta:sync", json!({"mac": "nobody"})),
        ("sta:sync", json!([])),
        ("events", json!({"key": "EVT_WU_Connected"})),
        ("events", json!({"key": 1, "user": VISITOR})),
        ("wlanconf:sync", json!({"_id": ""})),
        ("something:else", json!({"mac": MIRA})),
    ] {
        mind.network(about, &data);
    }
    has_heard_it(&house).await?;
    assert_eq!(changes.so_far(MIRAS), ["home"; 0]);
    assert_eq!(mind.asked("/api/auth/login").len(), 1);
    house.stop().await
}
