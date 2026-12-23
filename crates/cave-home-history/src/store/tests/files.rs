// SPDX-License-Identifier: Apache-2.0
//! The log and the segments, each by itself.

use super::disk::TestDisk;
use super::support::{Dice, TestResult};
use crate::store::disk::Disk;
use crate::store::log::{Log, Op, Reading, read_log};
use crate::store::segment::{About, Entity, Kind, Segment, SegmentWriter, Unreadable};
use crate::store::value::{Description, Entry, Number, Value};
use crate::store::window::{Standing, Window};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

fn state(entity: &str, at: i64, tenths: i64) -> Op {
    Op::State {
        entity: entity.into(),
        at,
        value: Value::Number(Number::decimal(tenths, 1)),
    }
}

fn new_log(disk: &TestDisk) -> Log {
    Log::new(
        Arc::new(disk.clone()),
        Arc::new(AtomicU64::new(1)),
        1 << 20,
        1,
    )
}

/// The operations in the only log on `disk`.
fn operations(disk: &TestDisk) -> Result<(Vec<Op>, Reading), Box<dyn std::error::Error>> {
    let (name, _) = disk.list()?.pop().ok_or("there is no log")?;
    let (frames, reading) = read_log(disk, &name)?;
    Ok((
        frames.into_iter().flat_map(|(_, ops)| ops).collect(),
        reading,
    ))
}

#[test]
fn the_log_says_what_it_was_told() -> TestResult {
    let disk = TestDisk::default();
    let mut log = new_log(&disk);
    let description = Arc::new(Description {
        name: Some("Bath".into()),
        unit: Some("°C".into()),
        ..Description::default()
    });
    let told = vec![
        Op::Describe {
            entity: "sensor.bath".into(),
            at: 5,
            description,
        },
        state("sensor.bath", 1_000, 215),
        Op::State {
            entity: "light.hall".into(),
            at: 900,
            value: Value::Word("on".into()),
        },
        Op::State {
            entity: "light.hall".into(),
            at: 2_000,
            value: Value::Nothing,
        },
        Op::State {
            entity: "sensor.bath".into(),
            at: 2_100,
            value: Value::Number(Number::from(1.0 / 3.0)),
        },
        Op::Shift { first: 1, by: -77 },
    ];
    for op in &told {
        log.tell(op.clone());
        log.write_out(1)?;
    }
    assert_eq!(operations(&disk)?, (told, Reading::Whole));
    Ok(())
}

#[test]
fn a_log_ends_at_the_last_whole_record() -> TestResult {
    let disk = TestDisk::default();
    let mut log = new_log(&disk);
    for at in 0..5 {
        log.tell(state("sensor.bath", at, at));
        log.write_out(1)?;
    }
    let (name, _) = disk.list()?.pop().ok_or("there is no log")?;
    let content = disk.content(&name).ok_or("no content")?;
    let end = content.iter().rposition(|b| *b != 0).ok_or("empty")?;
    let mut torn = content.clone();
    torn[end] ^= 0x10;
    disk.put(&name, &torn);
    let (ops, reading) = operations(&disk)?;
    assert_eq!((ops.len(), reading), (4, Reading::Whole));

    // With records after it, it is damage and not the end.
    let mut damaged = content;
    damaged[end - 40] ^= 0x10;
    disk.put(&name, &damaged);
    let (ops, reading) = operations(&disk)?;
    assert_eq!((ops.len(), reading), (4, Reading::Damaged));
    Ok(())
}

#[test]
fn a_log_that_cannot_be_written_keeps_what_it_was_told() -> TestResult {
    let disk = TestDisk::default();
    let mut log = new_log(&disk);
    log.tell(state("sensor.bath", 1, 1));
    log.write_out(1)?;
    disk.set_broken(Some("log"));
    log.tell(state("sensor.bath", 2, 2));
    assert!(log.write_out(1).is_err());
    assert_eq!(log.waiting(), 1);
    disk.set_broken(None);
    log.write_out(1)?;
    assert_eq!(log.waiting(), 0);
    // In a new file: who knows what is at the end of the other one.
    assert_eq!(disk.names().len(), 2);
    assert_eq!(operations(&disk)?.0, [state("sensor.bath", 2, 2)]);
    Ok(())
}

fn about(number: u64) -> About {
    About {
        kind: Kind::Detail,
        number,
        first_day: 20_000,
        days: 1,
        present: 1,
        level: 1,
        is_sealed: true,
        source: 7,
        written_at: 1_728_000_123_456,
        replaces: vec![3, 4],
    }
}

fn entity(id: &str, dice: &mut Dice) -> Entity {
    let day = 20_000 * 86_400_000;
    let states = (0..3_000).map(|n| Entry {
        at: day + n * 25_000,
        value: Value::Number(Number::decimal(dice.below(100), 1)),
    });
    let states = states.collect();
    let windows = (0..24).map(|hour| Window {
        start: day + hour * 3_600_000,
        covered: 3_600_000,
        changes: 3,
        mean: Number::decimal(dice.below(9_999), 3),
        smallest: Number::decimal(1, 0),
        largest: Number::decimal(2, 0),
        growth: Number::decimal(0, 0),
    });
    let standing = |value| {
        Some(Standing {
            since: day - 5,
            value,
            number: Some(Number::decimal(5, 0)),
        })
    };
    Entity {
        id: id.into(),
        descriptions: vec![(
            day,
            Arc::new(Description {
                unit: Some("%".into()),
                ..Description::default()
            }),
        )],
        opening: standing(Value::Nothing),
        closing: standing(Value::Word("unavailable".into())),
        states,
        windows: windows.collect(),
    }
}

fn written(disk: &TestDisk) -> Result<(Segment, Vec<Entity>), Box<dyn std::error::Error>> {
    let mut dice = Dice::new(1);
    let entities: Vec<_> = ["light.a", "sensor.b", "sensor.c"]
        .map(|id| entity(id, &mut dice))
        .into();
    let mut writer = SegmentWriter::create(disk, about(9))?;
    for entity in &entities {
        writer.add(entity)?;
    }
    Ok((writer.finish()?, entities))
}

#[test]
fn a_segment_has_what_was_put_in() -> TestResult {
    let disk = TestDisk::default();
    let (_, entities) = written(&disk)?;
    assert_eq!(disk.names(), ["detail-20000-1-0000000009"]);
    let segment = Segment::open(&disk, "detail-20000-1-0000000009")?;
    assert_eq!(segment.about, about(9));
    for entity in &entities {
        let listed = segment.entity(&entity.id).ok_or("not there")?;
        assert_eq!(listed.descriptions, entity.descriptions);
        assert_eq!(listed.opening, entity.opening);
        assert_eq!(listed.closing, entity.closing);
        assert_eq!(segment.states(listed, i64::MIN, i64::MAX), entity.states);
        assert_eq!(segment.windows(listed, i64::MIN, i64::MAX), entity.windows);
        // A part of it, without the rest being read.
        let (from, to) = (entity.states[1_500].at, entity.states[1_600].at);
        assert_eq!(
            segment.states(listed, from, to),
            entity.states[1_500..1_600]
        );
        assert_eq!(
            segment.last_state(listed, to - 1),
            entity.states.get(1_599).cloned()
        );
        assert_eq!(segment.last_state(listed, 0), None);
    }
    assert!(segment.entity("sensor.other").is_none());
    assert!(!segment.is_damaged());
    Ok(())
}

#[test]
fn a_damaged_block_costs_itself_and_a_damaged_index_the_file() -> TestResult {
    let disk = TestDisk::default();
    let (_, entities) = written(&disk)?;
    let name = "detail-20000-1-0000000009";
    let whole = disk.content(name).ok_or("no content")?;
    let mut damaged = whole.clone();
    damaged[100] ^= 1;
    disk.put(name, &damaged);
    let segment = Segment::open(&disk, name)?;
    let first = segment.entity("light.a").ok_or("not there")?;
    let states = segment.states(first, i64::MIN, i64::MAX);
    assert_eq!(states, entities[0].states[1_024..]);
    assert!(segment.is_damaged());
    let second = segment.entity("sensor.b").ok_or("not there")?;
    assert_eq!(
        segment.states(second, i64::MIN, i64::MAX),
        entities[1].states
    );

    for at in [2, whole.len() - 40, whole.len() - 3] {
        let mut damaged = whole.clone();
        damaged[at] ^= 1;
        disk.put(name, &damaged);
        assert!(
            matches!(Segment::open(&disk, name), Err(Unreadable::Damaged)),
            "{at}"
        );
    }
    disk.put(name, &whole[..whole.len() - 10]);
    assert!(matches!(
        Segment::open(&disk, name),
        Err(Unreadable::Damaged)
    ));
    disk.put(name, b"");
    assert!(matches!(
        Segment::open(&disk, name),
        Err(Unreadable::Damaged)
    ));
    // The version is the two bytes after the first four, and a newer one is
    // no damage; one that is not what it says in the next two is.
    let mut newer = whole;
    newer[4] ^= 0x40;
    disk.put(name, &newer);
    assert!(matches!(
        Segment::open(&disk, name),
        Err(Unreadable::Damaged)
    ));
    newer[6] ^= 0x40;
    disk.put(name, &newer);
    assert!(matches!(Segment::open(&disk, name), Err(Unreadable::Newer)));
    Ok(())
}
