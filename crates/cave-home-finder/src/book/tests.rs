// SPDX-License-Identifier: Apache-2.0
//! With sightings made for the tests and a clock that they move.

use super::*;
use crate::testing::{TestResult, at};

const SETTLE: Duration = Duration::from_secs(2);

struct Scene {
    book: Book,
    start: Instant,
}

impl Scene {
    fn new() -> Self {
        Self::after_restart(Kept::default())
    }

    fn after_restart(kept: Kept) -> Self {
        let start = Instant::now();
        Self {
            book: Book::new(kept, SETTLE, start),
            start,
        }
    }

    /// What changes when this is seen at `second`.
    fn see(&mut self, second: u64, sightings: &[Sighting]) -> Vec<Change> {
        let now = self.start + Duration::from_secs(second);
        self.book.update(sightings.to_vec(), now)
    }

    /// What is there once everything has settled.
    fn settled(&mut self, sightings: &[Sighting]) -> Vec<Found> {
        self.see(0, sightings);
        self.see(2, sightings);
        self.book.list()
    }
}

fn one(kind: Kind, id: &str, address: &str) -> Sighting {
    let mut one = Sighting::new(kind, id, Instant::now())
        .id("service", &format!("{id}._{kind:?}"))
        .at(vec![SocketAddr::new(at(address), 80)]);
    one.trust = 2;
    one
}

fn wled(mac: &str, address: &str) -> Sighting {
    one(Kind::Wled, mac, address).mac(Some(mac))
}

fn kinds(found: &[Found]) -> Vec<Kind> {
    found.iter().map(|found| found.kind).collect()
}

fn short(changes: &[Change]) -> Vec<String> {
    changes
        .iter()
        .map(|change| match change {
            Change::Came(found) => format!("came {}", found.unique_id),
            Change::Changed(found) => format!("changed {}", found.unique_id),
            Change::Moved { found, from } => format!("moved {} {from:?}", found.unique_id),
            Change::Gone(found) => format!("gone {}", found.unique_id),
            Change::New(found) => format!("new {}", found.unique_id),
            Change::Missed => "missed".to_owned(),
        })
        .collect()
}

const SHELF: &str = "02005eaa0001";
const DESK: &str = "02005eaa0002";

// --- one device, seen in several ways ----------------------------------------

#[test]
fn a_hue_bridge_that_is_seen_in_four_ways_is_one_device() {
    let mut scene = Scene::new();
    let bridge = "02005efffeaa0001";
    let mut by_description = one(Kind::HueBridge, bridge, "192.0.2.9")
        .id("hue", bridge)
        .id("uuid", "1");
    by_description.trust = 1;
    let found = scene.settled(&[
        one(Kind::HomeKit, "11:22:33:44:55:66", "192.0.2.9").name(Some("Hue HK".to_owned())),
        one(Kind::Matter, "a-1", "192.0.2.9"),
        by_description,
        one(Kind::HueBridge, bridge, "192.0.2.9")
            .id("hue", bridge)
            .mac(Some(SHELF))
            .name(Some("Hall".to_owned())),
    ]);
    assert_eq!(kinds(&found), [Kind::HueBridge]);
    assert_eq!(found[0].name.as_deref(), Some("Hall"));
    assert_eq!(found[0].also, [Kind::HomeKit, Kind::Matter]);
    assert_eq!(found[0].id, format!("hue_bridge:{bridge}"));
}

#[test]
fn the_same_id_makes_one_device_of_two_addresses() -> TestResult {
    // One is in the Wi-Fi and at the cable.
    let mut scene = Scene::new();
    let found = scene.settled(&[wled(SHELF, "192.0.2.9"), wled(SHELF, "198.51.100.9")]);
    assert_eq!(found.len(), 1);
    let Place::Network(addresses) = &found[0].place else {
        return Err("it is in the network".into());
    };
    assert_eq!(addresses.len(), 2);
    Ok(())
}

#[test]
fn two_devices_at_one_address_stay_two() {
    // Two programs on one computer, and an accessory that belongs to one of
    // them, nobody knows to which.
    let mut scene = Scene::new();
    let found = scene.settled(&[
        wled(SHELF, "192.0.2.9"),
        wled(DESK, "192.0.2.9"),
        one(Kind::HomeKit, "11:22:33:44:55:66", "192.0.2.9"),
    ]);
    assert_eq!(kinds(&found), [Kind::Wled, Kind::Wled, Kind::HomeKit]);
}

#[test]
fn several_accessories_at_one_address_stay_several() {
    let mut scene = Scene::new();
    let found = scene.settled(&[
        wled(SHELF, "192.0.2.9"),
        one(Kind::HomeKit, "11:22:33:44:55:66", "192.0.2.9").id("homekit", "1"),
        one(Kind::HomeKit, "11:22:33:44:55:77", "192.0.2.9").id("homekit", "2"),
    ]);
    assert_eq!(found.len(), 3);
}

#[test]
fn a_television_with_airplay_and_an_accessory_is_one_device() {
    let mut scene = Scene::new();
    let found = scene.settled(&[
        one(Kind::AirPlay, "a", "192.0.2.9").name(Some("TV".to_owned())),
        one(Kind::HomeKit, "b", "192.0.2.9"),
    ]);
    assert_eq!(kinds(&found), [Kind::HomeKit]);
    assert_eq!(
        found[0].name.as_deref(),
        Some("TV"),
        "from where there is one"
    );
}

#[test]
fn a_console_that_answers_with_two_ids_is_one() {
    let mut scene = Scene::new();
    let mut other = Sighting::new(Kind::UnifiConsole, DESK, Instant::now()).mac(Some(DESK));
    other.addresses = vec![SocketAddr::new(at("192.0.2.1"), 443)];
    let found = scene.settled(&[
        one(Kind::UnifiConsole, SHELF, "192.0.2.1").mac(Some(SHELF)),
        other,
    ]);
    assert_eq!(found.len(), 1);
}

#[test]
fn sticks_are_at_no_address_and_are_never_put_together() {
    let mut scene = Scene::new();
    let stick = |id: &str| {
        let mut one = Sighting::new(Kind::ZigbeeStick, id, Instant::now()).id("usb", id);
        one.path = Some(format!("/dev/{id}").into());
        one
    };
    let found = scene.settled(&[stick("a"), stick("b")]);
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].place, Place::Stick("/dev/a".into()));
}

// --- coming, changing, going -------------------------------------------------

#[test]
fn a_device_comes_once_it_has_had_time_to_say_everything() {
    let mut scene = Scene::new();
    let accessory = one(Kind::HomeKit, "11:22:33:44:55:66", "192.0.2.9");
    assert_eq!(scene.see(0, std::slice::from_ref(&accessory)), []);
    assert_eq!(scene.book.list(), []);
    assert_eq!(scene.book.wake(), Some(scene.start + SETTLE));
    let both = [accessory, one(Kind::HueBridge, "b", "192.0.2.9")];
    assert_eq!(scene.see(1, &both), []);
    let changes = scene.see(2, &both);
    assert_eq!(short(&changes), ["came b"]);
    assert_eq!(scene.see(3, &both), [], "nothing is new any more");
}

#[test]
fn a_device_that_goes_before_it_has_come_is_not_mentioned() {
    let mut scene = Scene::new();
    assert_eq!(scene.see(0, &[wled(SHELF, "192.0.2.9")]), []);
    assert_eq!(scene.see(1, &[]), []);
    assert_eq!(scene.see(9, &[]), []);
}

#[test]
fn a_device_that_gets_another_name_is_still_the_same_one() {
    let mut scene = Scene::new();
    let named = |name: &str, second: u64| {
        let mut one = wled(SHELF, "192.0.2.9")
            .id("service", name)
            .name(Some(name.to_owned()));
        one.heard += Duration::from_secs(second);
        one
    };
    let before = scene.settled(&[named("WLED", 0)]);
    // Without a goodbye the old name is there for a while.
    let changes = scene.see(5, &[named("WLED", 0), named("Shelf", 5)]);
    assert_eq!(short(&changes), [format!("changed {SHELF}")]);
    let after = scene.book.list();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].name.as_deref(), Some("Shelf"));
    assert_eq!(after[0].id, before[0].id);
}

#[test]
fn being_heard_again_is_no_change() {
    let mut scene = Scene::new();
    // Two homes have the same Matter device; both ids are its own.
    let in_home = |id: &str, second: u64| {
        let mut one = one(Kind::Matter, id, "192.0.2.9").id("host", "lamp.local");
        one.heard += Duration::from_secs(second);
        one
    };
    scene.settled(&[in_home("a", 0), in_home("b", 1)]);
    assert_eq!(scene.see(5, &[in_home("a", 5), in_home("b", 1)]), []);
    assert_eq!(scene.see(6, &[in_home("a", 5), in_home("b", 6)]), []);
}

#[test]
fn what_turns_out_to_be_one_device_loses_the_second_entry() {
    let mut scene = Scene::new();
    let shelf = wled(SHELF, "192.0.2.9");
    let page = one(Kind::HomeKit, "11:22:33:44:55:66", "192.0.2.10");
    scene.settled(&[shelf.clone(), page.clone()]);
    let same = page.mac(Some(SHELF));
    let changes = scene.see(5, &[shelf, same]);
    assert_eq!(
        short(&changes),
        [
            "gone 11:22:33:44:55:66".to_owned(),
            format!("changed {SHELF}")
        ]
    );
}

#[test]
fn a_device_that_is_not_seen_any_more_is_gone() {
    let mut scene = Scene::new();
    scene.settled(&[wled(SHELF, "192.0.2.9")]);
    assert_eq!(short(&scene.see(9, &[])), [format!("gone {SHELF}")]);
    assert_eq!(scene.book.list(), []);
}

// --- what the home has already -----------------------------------------------

fn known(id: &str, address: &str) -> Known {
    Known {
        id: Some(id.to_owned()),
        addresses: vec![at(address)],
        ..Known::default()
    }
}

#[test]
fn what_the_home_has_is_known_by_its_id_in_any_notation() {
    for id in ["02005eaa0001", "02:00:5E:AA:00:01", "02-00-5e-aa-00-01"] {
        let mut scene = Scene::new();
        scene.book.set_known(vec![known(id, "192.0.2.9")]);
        let found = scene.settled(&[wled(SHELF, "192.0.2.9"), wled(DESK, "192.0.2.10")]);
        let standing: Vec<_> = found.iter().map(|one| one.standing).collect();
        assert_eq!(standing, [Standing::AtHome, Standing::New], "{id}");
        assert!(!found[0].is_new() && found[1].is_new());
    }
}

#[test]
fn an_address_alone_is_enough_and_an_id_is_better() {
    let mut scene = Scene::new();
    let only_address = Known {
        addresses: vec![at("192.0.2.9")],
        ..Known::default()
    };
    scene.book.set_known(vec![only_address]);
    assert_eq!(
        scene.settled(&[wled(SHELF, "192.0.2.9")])[0].standing,
        Standing::AtHome
    );

    // The router has given the address of a known device to another one.
    let mut scene = Scene::new();
    scene.book.set_known(vec![known(DESK, "192.0.2.9")]);
    assert_eq!(
        scene.settled(&[wled(SHELF, "192.0.2.9")])[0].standing,
        Standing::New
    );
}

#[test]
fn an_id_without_a_letter_or_a_digit_is_none() {
    let mut scene = Scene::new();
    scene.book.set_known(vec![known(" - ", "192.0.2.50")]);
    let page = one(Kind::Tasmota, "tasmota", "192.0.2.9").id("service", "?");
    assert_eq!(scene.settled(&[page])[0].standing, Standing::New);
}

#[test]
fn a_stick_is_known_by_its_path() {
    let mut scene = Scene::new();
    scene.book.set_known(vec![Known {
        path: Some("/dev/ttyUSB0".into()),
        ..Known::default()
    }]);
    let mut stick = Sighting::new(Kind::ZigbeeStick, "a", Instant::now()).id("usb", "a");
    stick.path = Some("/dev/ttyUSB0".into());
    assert_eq!(scene.settled(&[stick])[0].standing, Standing::AtHome);
}

#[test]
fn a_new_address_of_a_known_device_is_said_once() {
    let mut scene = Scene::new();
    scene.book.set_known(vec![known(SHELF, "192.0.2.9")]);
    scene.settled(&[wled(SHELF, "192.0.2.9")]);
    let moved = [wled(SHELF, "192.0.2.77")];
    let changes = scene.see(5, &moved);
    let expected = format!("moved {SHELF} [192.0.2.9]");
    assert_eq!(short(&changes), [format!("changed {SHELF}"), expected]);
    assert_eq!(scene.see(6, &moved), []);
    // The adapter has followed; then it moves on, and back.
    scene.book.set_known(vec![known(SHELF, "192.0.2.77")]);
    assert_eq!(scene.see(7, &moved), []);
    let back = scene.see(8, &[wled(SHELF, "192.0.2.9")]);
    assert_eq!(short(&back)[1], format!("moved {SHELF} [192.0.2.77]"));
}

#[test]
fn a_device_that_has_moved_while_the_hub_was_off_is_told_when_it_has_settled() {
    let mut scene = Scene::new();
    scene.book.set_known(vec![known(SHELF, "192.0.2.9")]);
    let moved = [wled(SHELF, "192.0.2.77")];
    assert_eq!(scene.see(0, &moved), []);
    assert_eq!(
        short(&scene.see(2, &moved)),
        [
            format!("came {SHELF}"),
            format!("moved {SHELF} [192.0.2.9]")
        ]
    );
}

#[test]
fn another_address_beside_the_known_one_is_no_move() {
    let mut scene = Scene::new();
    scene.book.set_known(vec![known(SHELF, "192.0.2.9")]);
    let both = [wled(SHELF, "192.0.2.9"), wled(SHELF, "192.0.2.77")];
    scene.settled(&both);
    // Only the other family is there at the moment.
    let changes = scene.see(5, &[wled(SHELF, "2001:db8::9")]);
    assert_eq!(short(&changes), [format!("changed {SHELF}")]);
}

#[test]
fn the_answer_with_the_better_knowledge_says_where_a_device_is() {
    // The description is still the one from the old address.
    let mut scene = Scene::new();
    scene.book.set_known(vec![known(SHELF, "192.0.2.9")]);
    let mut old = wled(SHELF, "192.0.2.9");
    old.trust = 1;
    scene.settled(&[old.clone(), wled(SHELF, "192.0.2.9")]);
    let changes = scene.see(5, &[old, wled(SHELF, "192.0.2.77")]);
    assert_eq!(short(&changes).len(), 2, "{:?}", short(&changes));
}

#[test]
fn taking_a_device_in_changes_its_standing() {
    let mut scene = Scene::new();
    let shelf = [wled(SHELF, "192.0.2.9")];
    scene.settled(&shelf);
    scene.book.set_known(vec![known(SHELF, "192.0.2.9")]);
    assert_eq!(short(&scene.see(5, &shelf)), [format!("changed {SHELF}")]);
    assert_eq!(scene.book.list()[0].standing, Standing::AtHome);
}

// --- what is of no interest, and the restart ---------------------------------

#[test]
fn an_ignored_device_stays_ignored_when_it_goes_and_comes_and_after_a_restart() {
    let mut scene = Scene::new();
    let shelf = [wled(SHELF, "192.0.2.9")];
    let id = scene.settled(&shelf)[0].id.clone();
    assert!(!scene.book.ignore("somebody else"));
    assert!(scene.book.ignore(&id));
    assert_eq!(short(&scene.see(3, &shelf)), [format!("changed {SHELF}")]);
    scene.see(4, &[]);
    scene.see(5, &shelf);
    scene.see(7, &shelf);
    assert_eq!(scene.book.list()[0].standing, Standing::Ignored);

    let mut scene = Scene::after_restart(scene.book.to_keep());
    // At first it is only seen in another way.
    let other = one(Kind::HomeKit, "x", "192.0.2.50").mac(Some(SHELF));
    assert_eq!(scene.settled(&[other])[0].standing, Standing::Ignored);
    assert!(scene.book.notice_again(&id));
    assert!(!scene.book.notice_again(&id));
    scene.see(9, &shelf);
    assert_eq!(scene.book.list()[0].standing, Standing::New);
}

#[test]
fn after_a_restart_the_devices_are_there_at_once_and_are_no_news() {
    let mut scene = Scene::new();
    let before = scene.settled(&[wled(SHELF, "192.0.2.9"), wled(DESK, "192.0.2.10")]);
    let mut scene = Scene::after_restart(scene.book.to_keep());
    let list = scene.book.list();
    assert_eq!(list.len(), 2);
    assert!(list.iter().all(|one| !one.is_here && !one.is_new()));
    let shelf = [wled(SHELF, "192.0.2.9")];
    assert_eq!(short(&scene.see(1, &shelf)), [format!("changed {SHELF}")]);
    let again = scene.book.list();
    let again: Vec<_> = again.iter().filter(|one| one.is_here).collect();
    assert_eq!(again, [&before[0]], "the same as before in everything");
    // The other one has ten minutes.
    assert_eq!(scene.see(599, &shelf), []);
    assert_eq!(short(&scene.see(600, &shelf)), [format!("gone {DESK}")]);
}

#[test]
fn what_is_kept_only_changes_when_something_does() {
    let mut scene = Scene::new();
    let shelf = [wled(SHELF, "192.0.2.9")];
    scene.settled(&shelf);
    let kept = scene.book.to_keep();
    let mut again = shelf;
    again[0].heard += Duration::from_secs(50);
    scene.see(50, &again);
    assert_eq!(scene.book.to_keep(), kept);
}

#[test]
fn a_thousand_devices_are_put_in_order_in_no_time() {
    let mut scene = Scene::new();
    let sightings: Vec<_> = (0..1000_u32)
        .flat_map(|number| {
            let address = std::net::Ipv4Addr::from_bits(0xc633_6400 + number);
            let mac = format!("02005e{number:06x}");
            [
                wled(&mac, &address.to_string()),
                one(Kind::HomeKit, &format!("h{number}"), &address.to_string()),
            ]
        })
        .collect();
    let begin = Instant::now();
    let found = scene.settled(&sightings);
    assert_eq!(found.len(), 1000);
    assert!(
        begin.elapsed() < Duration::from_secs(5),
        "{:?}",
        begin.elapsed()
    );
}

// --- news --------------------------------------------------------------------

fn news(scene: &mut Scene) -> Vec<String> {
    let news = scene.book.take_news();
    news.into_iter().map(|one| one.unique_id).collect()
}

#[test]
fn a_new_device_is_news_once_whatever_happens_later() {
    let mut scene = Scene::new();
    let shelf = [wled(SHELF, "192.0.2.9")];
    scene.see(0, &shelf);
    assert_eq!(news(&mut scene), [""; 0], "it has not settled yet");
    scene.see(2, &shelf);
    assert_eq!(news(&mut scene), [SHELF]);
    // It is switched off for a day, has another name and address, and the hub
    // begins again.
    scene.see(3, &[]);
    scene.see(4, &[]);
    let mut scene = Scene::after_restart(scene.book.to_keep());
    scene.settled(&[wled(SHELF, "192.0.2.77").id("service", "other")]);
    assert_eq!(news(&mut scene), [""; 0]);
}

#[test]
fn what_the_home_has_or_ignores_or_only_sees_is_no_news() {
    let mut scene = Scene::new();
    scene.book.set_known(vec![known(SHELF, "192.0.2.9")]);
    let all = [
        wled(SHELF, "192.0.2.9"),
        one(Kind::Printer, "p", "192.0.2.10"),
    ];
    scene.settled(&all);
    assert_eq!(news(&mut scene), [""; 0]);
    // Somebody takes the strip out of the home, and it is still there.
    scene.book.set_known(Vec::new());
    scene.see(5, &all);
    assert_eq!(news(&mut scene), [SHELF]);
}

// --- known by its kind -------------------------------------------------------

#[test]
fn a_kind_alone_is_enough_and_with_an_address_both_count() {
    let gateways = [
        one(Kind::KnxGateway, "a", "192.0.2.9"),
        one(Kind::KnxGateway, "b", "192.0.2.10"),
        wled(SHELF, "192.0.2.11"),
    ];
    let at_home = |known: Known| {
        let mut scene = Scene::new();
        scene.book.set_known(vec![known]);
        let found = scene.settled(&gateways).into_iter();
        let at_home = found.filter(|one| one.standing == Standing::AtHome);
        at_home.map(|one| one.unique_id).collect::<Vec<_>>()
    };
    let kind = Some(Kind::KnxGateway);
    let only_kind = Known {
        kind,
        ..Known::default()
    };
    assert_eq!(at_home(only_kind), ["a", "b"]);
    for (address, expected) in [("192.0.2.9", vec!["a"]), ("192.0.2.11", vec![])] {
        let with_address = Known {
            kind,
            addresses: vec![at(address)],
            ..Known::default()
        };
        assert_eq!(at_home(with_address), expected);
    }
    assert_eq!(at_home(Known::default()), [""; 0], "nothing is nothing");
}

#[test]
fn an_ignored_device_can_be_said_from_outside() {
    let mut scene = Scene::new();
    let shelf = [wled(SHELF, "192.0.2.9")];
    let id = scene.settled(&shelf)[0].id.clone();
    scene.book.ignore(&id);
    let ignored = scene.book.ignored().to_vec();
    scene.book.set_ignored(Vec::new());
    scene.see(5, &shelf);
    assert_eq!(scene.book.list()[0].standing, Standing::New);
    scene.book.set_ignored(ignored);
    scene.see(6, &shelf);
    assert_eq!(scene.book.list()[0].standing, Standing::Ignored);
}

// --- the word for a device ---------------------------------------------------

#[test]
fn a_device_has_one_word_for_a_name_in_the_list() {
    let mut scene = Scene::new();
    let named = |id: &str, address: &str| one(Kind::Tasmota, id, address);
    let found = scene.settled(&[
        named("my plug `1`\u{1b}\n#", "192.0.2.9"),
        named("my-plug  1", "192.0.2.10"),
        named("my/plug--1", "192.0.2.11"),
        named("b\u{fc}ro_1.a@b:c", "192.0.2.12"),
    ]);
    let ids: Vec<_> = found.iter().map(|one| one.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "tasmota:my-plug--1----",
            "tasmota:my-plug--1",
            // Another device with the same word has a number behind it.
            "tasmota:my-plug--1-2",
            "tasmota:b\u{fc}ro_1.a@b:c"
        ]
    );
    let last = ids[2].to_owned();
    assert!(scene.book.ignore(&last));
}

#[test]
fn what_is_still_there_is_no_news_again_however_many_others_there_were() {
    let shelf = wled(SHELF, "192.0.2.9");
    // All it is known by was told before everything else.
    let mut told: Vec<String> = shelf.ids.iter().cloned().collect();
    let others = MOST_TOLD - told.len();
    told.extend((1..=others).map(|number| format!("mac:02005e{number:06}")));
    let mut scene = Scene::after_restart(Kept {
        told,
        ..Kept::default()
    });
    let both = [shelf, wled(DESK, "192.0.2.10")];
    scene.settled(&both);
    assert_eq!(news(&mut scene), [DESK]);
    for second in 3..6 {
        scene.see(second, &both);
        assert_eq!(news(&mut scene), [""; 0]);
    }
    let told = scene.book.to_keep().told;
    assert_eq!(told.len(), MOST_TOLD);
    assert!(told.contains(&format!("mac:{SHELF}")));
    let oldest = "02005e000001";
    assert!(!told.contains(&format!("mac:{oldest}")));
    // That one is as good as new, and once.
    let all = [&both[..], &[wled(oldest, "192.0.2.11")]].concat();
    for (second, expected) in [(6, vec![]), (8, vec![oldest]), (9, vec![])] {
        scene.see(second, &all);
        assert_eq!(news(&mut scene), expected);
    }
}

#[test]
fn a_large_home_and_a_large_network_are_put_in_order_in_no_time() {
    let mut scene = Scene::new();
    let address = |number: u32| std::net::Ipv4Addr::from_bits(0xc633_6400 + number).to_string();
    let sightings: Vec<_> = (0..1000)
        .map(|number| {
            let mut one = wled(&format!("02005e{number:06x}"), &address(number));
            for other in 0..50 {
                one = one.id("host", &format!("{number}-{other}.local"));
            }
            one
        })
        .collect();
    let at_home = |number| {
        known(
            &format!("02:00:5E:FF:{:02X}:{:02X}", number / 256, number % 256),
            "",
        )
    };
    let mut all: Vec<_> = (0..5000_u32).map(at_home).collect();
    all.push(known("02:00:5e:00:00:07", &address(7)));
    scene.book.set_known(all);
    let begin = Instant::now();
    let found = scene.settled(&sightings);
    for second in 3..6 {
        assert_eq!(scene.see(second, &sightings), []);
    }
    // Two seconds, or more where many tests run at a time. Without the order it
    // does not end within a minute.
    let took = begin.elapsed();
    let at_home = found.iter().filter(|one| one.standing == Standing::AtHome);
    let at_home: Vec<_> = at_home.map(|one| one.unique_id.as_str()).collect();
    assert_eq!(at_home, ["02005e000007"]);
    assert!(took < Duration::from_secs(60), "{took:?}");
}

#[test]
fn the_first_one_the_home_names_says_where_a_device_was() {
    let other_id = "02005eaa0009";
    for ids in [[other_id, SHELF], [SHELF, other_id]] {
        let mut scene = Scene::new();
        let [first, second] = ids;
        scene.book.set_known(vec![
            known(first, "192.0.2.50"),
            known(second, "192.0.2.51"),
        ]);
        let shelf = [wled(SHELF, "192.0.2.9").mac(Some(other_id))];
        scene.see(0, &shelf);
        let expected = format!("moved {SHELF} [192.0.2.50]");
        assert_eq!(short(&scene.see(2, &shelf))[1], expected);
    }
}

#[test]
fn an_id_with_a_kind_is_only_that_of_a_device_of_this_kind() {
    for (kind, expected) in [
        (Kind::Wled, Standing::AtHome),
        (Kind::Tasmota, Standing::New),
    ] {
        let mut scene = Scene::new();
        scene.book.set_known(vec![Known {
            kind: Some(kind),
            ..known(SHELF, "192.0.2.9")
        }]);
        let found = scene.settled(&[wled(SHELF, "192.0.2.9")]);
        assert_eq!(found[0].standing, expected);
    }
}
