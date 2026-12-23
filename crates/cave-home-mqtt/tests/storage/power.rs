// SPDX-License-Identifier: Apache-2.0
//! The power fails at any moment, and the disk fails.

use super::card::{Card, Torn};
use super::{
    Home, SECOND, TestResult, at, hello, kept_on, message, pubrec, state, subscribe, unsubscribe,
    with_will,
};
use cave_home_mqtt::broker::kept::Kept;
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::storage::{Found, Storage, StorageError};
use std::io;

/// Things that happen in a home, one after the other. After each it is saved.
const STEPS: [fn(&mut Home); 9] = [
    |home| {
        home.connect("hub", 0);
        home.publish("hub", state("lamp/name", "Küche"));
        home.publish("hub", state("lamp/state", "on"));
    },
    |home| {
        home.connect("valve", 3600);
        home.broker
            .handle("valve", subscribe("valve/#", QoS::ExactlyOnce));
    },
    |home| {
        home.publish("hub", at(QoS::ExactlyOnce, 1, message("valve/set", "1")));
        home.publish("hub", at(QoS::AtLeastOnce, 2, message("valve/set", "2")));
        home.broker.handle("valve", pubrec(1));
    },
    |home| {
        home.broker.network_disconnect("valve");
        home.publish("hub", at(QoS::AtLeastOnce, 3, message("valve/set", "3")));
    },
    |home| {
        home.publish("hub", state("lamp/state", ""));
        home.publish("hub", state("door", "open"));
        home.broker
            .connect(with_will(hello("door", 60), "door", 20));
        home.broker.network_disconnect("door");
    },
    // Nothing.
    |_| {},
    |home| {
        let mut anew = hello("valve", 3600);
        anew.clean_start = true;
        home.broker.connect(anew);
        home.broker
            .handle("valve", subscribe("other", QoS::ExactlyOnce));
        home.broker.handle("valve", unsubscribe("other"));
    },
    // The calendar is set, and everything is written into a new file.
    |home| home.clock.calendar += 3_600_000,
    |home| {
        home.publish("hub", state("door", "shut"));
    },
];

/// Live through all of it, up to the first error. Returns how many steps have
/// been saved.
fn live(home: &mut Home) -> usize {
    let mut saved = 0;
    for step in STEPS {
        home.wait(SECOND);
        step(home);
        if home.save().is_err() {
            break;
        }
        saved += 1;
    }
    saved
}

/// What is on disk after each step, and before the first one.
fn states() -> TestResult<Vec<Kept>> {
    let mut states = vec![Kept::default()];
    for steps in 1..=STEPS.len() {
        let mut home = Home::new()?;
        for step in &STEPS[..steps] {
            home.wait(SECOND);
            step(&mut home);
            home.save()?;
        }
        states.push(kept_on(home.disk)?);
    }
    Ok(states)
}

#[test]
fn a_power_cut_at_any_byte_leaves_the_state_before_or_the_one_after() -> TestResult {
    let states = states()?;
    for torn in [Torn::Short, Torn::Zeros, Torn::Other] {
        let mut after = 0;
        for steps in 0.. {
            let mut home = Home::new()?;
            home.disk.power_fails_after(steps, torn);
            let saved = live(&mut home);
            if saved == STEPS.len() {
                // So many it takes.
                assert!(steps > 1000, "{steps}");
                break;
            }
            let card = home.disk.after_power_cut();
            let kept = kept_on(card.clone())?;
            let is_after = kept == states[saved + 1];
            assert!(is_after || kept == states[saved], "{torn:?} {steps}");
            after += usize::from(is_after && kept != states[saved]);

            // The home goes on with it, and with what comes then.
            let clock = home.clock;
            let mut home = Home::at(card, clock)?;
            home.connect("hub", 0);
            home.publish("hub", state("new", "1"));
            home.save()?;
            let known = home.known();
            let (_, kept, found) = Storage::open(home.disk.clone())?;
            assert!(matches!(found, Found::Whole), "{torn:?} {steps} {found:?}");
            assert_eq!(kept.retained, known.retained);
            assert_eq!(kept.clients, known.clients);
            assert!(kept.retained.contains_key("new"));
        }
        // It has been written, and the power fails before anybody knows.
        assert!(after >= STEPS.len() - 1, "{torn:?} {after}");
    }
    Ok(())
}

/// Any byte of the file is another one. Nobody can tell what is behind it.
#[test]
fn a_damaged_file_is_good_up_to_the_damage() -> TestResult {
    let mut home = Home::new()?;
    live(&mut home);
    // Everything there is, written at once.
    home.clock.calendar += 3_600_000;
    home.save()?;
    // And more, one behind the other.
    let mut states = vec![Kept::default(), kept_on(home.disk.clone())?];
    let mut ends = vec![0, home.disk.file().len()];
    for number in 0..5 {
        home.publish("hub", state("counter", &number.to_string()));
        home.save()?;
        states.push(kept_on(home.disk.clone())?);
        ends.push(home.disk.file().len());
    }
    let whole = home.disk.file();
    // The head of 22 bytes is another matter.
    for place in 22..whole.len() {
        let mut file = whole.clone();
        file[place] ^= 0x10;
        let good = ends.iter().filter(|&&end| end <= place).count() - 1;
        let (_, kept, found) = Storage::open(Card::with(file))?;
        assert!(matches!(found, Found::CutOff), "{place} {found:?}");
        assert_eq!(kept, states[good], "{place}");
    }
    // It is cut off, too.
    for length in 22..whole.len() {
        let (_, kept, found) = Storage::open(Card::with(whole[..length].to_vec()))?;
        let good = ends.iter().filter(|&&end| end <= length).count() - 1;
        assert_eq!(kept, states[good], "{length}");
        assert_eq!(matches!(found, Found::Whole), ends[1..].contains(&length));
    }
    Ok(())
}

/// A file with nothing to be read in it is somebody's all the same.
#[test]
fn a_file_that_cannot_be_read_is_put_aside() -> TestResult {
    let mut home = Home::new()?;
    live(&mut home);
    let whole = home.disk.file();
    let mut files: Vec<Vec<u8>> = (0..22)
        .map(|place| {
            let mut file = whole.clone();
            file[place] ^= 1;
            file
        })
        .collect();
    files.extend([vec![], b"shopping list".to_vec(), vec![0; 5000]]);
    for file in files {
        let card = Card::with(file.clone());
        let mut home = Home::on(card.clone())?;
        let Found::Unreadable { kept_as, .. } = &home.found else {
            return Err(format!("{:?} for {:02x?}", home.found, &file[..22]).into());
        };
        assert_eq!(kept_as.as_deref(), Some("card/messages.unreadable"));
        assert_eq!(home.known(), Kept::default());
        home.connect("hub", 0);
        home.publish("hub", state("new", "1"));
        home.save()?;
        assert_eq!(card.contents().aside.as_ref(), Some(&file));
        assert_eq!(kept_on(card)?.retained.len(), 1);
    }
    Ok(())
}

/// The version is the number in front of the last four bytes of the head, which
/// are its checksum.
#[test]
fn a_file_from_a_newer_version_is_left_alone() -> TestResult {
    // CRC-32 of the sixteen bytes and the version, computed elsewhere.
    for (version, crc) in [(2_u16, 0x4705_8011_u32), (513, 0xec3a_b329)] {
        let head = [
            &b"cave-home mqtt\0\n"[..],
            &version.to_be_bytes(),
            &crc.to_be_bytes(),
            b"whatever it has then",
        ]
        .concat();
        let card = Card::with(head.clone());
        let Err(error) = Storage::open(card.clone()) else {
            return Err("it was opened".into());
        };
        let file = "card/messages".to_owned();
        assert_eq!(error, StorageError::Newer { file, version });
        let text = error.to_string();
        assert!(text.starts_with("card/messages was written by a newer version"));
        assert_eq!(card.file(), head);
        assert_eq!(card.contents().writes, 0);
    }
    Ok(())
}

#[test]
fn a_disk_that_fails_costs_nothing_that_the_broker_knows() -> TestResult {
    let mut home = Home::new()?;
    home.connect("hub", 0);
    home.publish("hub", state("before", "1"));
    home.publish("hub", state("removed", "1"));
    home.save()?;
    let before = kept_on(home.disk.clone())?;
    home.disk.break_down(true);
    for number in 0..5 {
        home.publish("hub", state("during", &number.to_string()));
        home.publish("hub", state("removed", ""));
        home.connect("valve", 3600);
        home.broker.network_disconnect("valve");
        let error = home.save().err().ok_or("the disk is full")?;
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        // The file is as good as it was.
        assert_eq!(kept_on(home.disk.clone())?, before);
    }
    home.disk.break_down(false);
    assert!(home.save()?);
    let kept = kept_on(home.disk.clone())?;
    let topics: Vec<&String> = kept.retained.keys().collect();
    assert_eq!(topics, ["before", "during"]);
    assert_eq!(kept.clients.len(), 1);
    let known = home.known();
    assert_eq!(
        (kept.retained, kept.clients),
        (known.retained, known.clients)
    );
    Ok(())
}

/// A card that has given up entirely.
#[test]
fn a_disk_that_cannot_be_read_or_written_does_not_keep_the_home_from_starting() -> TestResult {
    let card = Card::with(b"what was here".to_vec());
    card.contents().is_unreadable = true;
    card.break_down(true);
    let mut home = Home::on(card)?;
    assert!(matches!(
        home.found,
        Found::Unreadable { kept_as: None, .. }
    ));
    home.connect("hub", 0);
    home.publish("hub", state("lamp", "on"));
    assert!(home.save().is_err());
    assert_eq!(home.retained("#").len(), 1);
    Ok(())
}

/// After the last one nothing more is written: whoever starts next can rely on
/// what is said there.
#[test]
fn after_a_stop_nothing_is_written_any_more() -> TestResult {
    let mut home = Home::new()?;
    home.connect("hub", 0);
    home.publish("hub", state("lamp", "on"));
    home.save()?;
    assert!(!kept_on(home.disk.clone())?.stopped);
    // Nothing has changed but that.
    assert!(home.save_as(true)?);
    assert!(kept_on(home.disk.clone())?.stopped);
    let file = home.disk.file();
    home.publish("hub", state("lamp", "off"));
    assert!(!home.save()?);
    assert_eq!(home.disk.file(), file);
    // The next broker says that it is there, although nothing has happened yet.
    let mut home = home.power_cut(SECOND)?;
    assert!(home.save()?);
    assert!(!kept_on(home.disk.clone())?.stopped);
    assert!(!home.save()?);
    Ok(())
}
