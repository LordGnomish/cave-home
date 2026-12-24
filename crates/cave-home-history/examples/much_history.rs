// SPDX-License-Identifier: Apache-2.0
//! How long a large history takes, and how much of a disk: by hand, on the
//! disk that is to be measured.
//!
//! ```text
//! cargo run --release -p cave-home-history --example much_history -- FOLDER states 10000000
//! cargo run --release -p cave-home-history --example much_history -- FOLDER seconds 60
//! cargo run --release -p cave-home-history --example much_history -- FOLDER year 200
//! cargo run --release -p cave-home-history --example much_history -- FOLDER ask 3
//! ```
//!
//! `year` writes a year of so many sensors, half as many lamps and a tenth as
//! many doors: a number every ten minutes, and every minute in the last twelve
//! days, from which on there are details; and somebody walks past one sensor
//! each time. `ask` opens a folder with that and
//! asks what the pages ask, so many times, and says the longest of each; it
//! can run where the processor is slow. `recent` in it is what the page of a
//! device asks.
//!
//! `states` writes so many states of 200 sensors in 30 days, and asks for
//! them. `seconds` writes for so many seconds as a home with 200 sensors does
//! that says another number once a minute each, and says what the kernel had
//! to write for that. `FOLDER` has to be empty or missing, and stays.

use cave_home_history::store::{
    Change, Description, History, Number, Period, Settings, Span, Value, Zone,
};
use std::error::Error;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const DAY: i64 = 86_400_000;
const START: i64 = 20_440 * DAY;
const SENSORS: i64 = 200;

fn main() -> Result<(), Box<dyn Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [folder, what, count] = &arguments[..] else {
        return Err("FOLDER states COUNT, or FOLDER seconds COUNT".into());
    };
    let folder = Path::new(folder);
    if what == "ask" {
        return ask(folder, count.parse()?);
    }
    if folder.exists() && folder.read_dir()?.next().is_some() {
        return Err("the folder is not empty".into());
    }
    match what.as_str() {
        "states" => states(folder, count.parse()?),
        "seconds" => seconds(folder, count.parse()?),
        "year" => year(folder, count.parse()?),
        _ => Err("`states`, `seconds`, `year` or `ask`".into()),
    }
}

/// The number of the sensor `sensor` after `n` steps: it goes up and down.
fn change(ids: &[Arc<str>], sensor: usize, n: i64, at: i64) -> Change {
    let place = i64::try_from(sensor).unwrap_or(0);
    let tenths = 200 + ((n + place) % 60 - 30).abs() + (n * 7 + place) % 3;
    Change {
        entity_id: ids[sensor].clone(),
        at,
        value: Value::Number(Number::decimal(tenths, 1)),
        description: None,
    }
}

fn ids() -> Vec<Arc<str>> {
    let id = |n| Arc::from(format!("sensor.number_{n:03}"));
    (0..SENSORS).map(id).collect()
}

fn size(folder: &Path) -> Result<(u64, usize), Box<dyn Error>> {
    let (mut bytes, mut files) = (0, 0);
    for file in std::fs::read_dir(folder.join("history"))? {
        bytes += file?.metadata()?.len();
        files += 1;
    }
    Ok((bytes, files))
}

/// What the kernel says that this process has written to disks.
fn written() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/io").ok()?;
    let line = text.lines().find_map(|l| l.strip_prefix("write_bytes: "))?;
    line.parse().ok()
}

fn states(folder: &Path, count: i64) -> Result<(), Box<dyn Error>> {
    let settings = Settings::default();
    let history = History::open(folder, &settings)?;
    let ids = ids();
    let rounds = count / SENSORS;
    let every = 30 * DAY / rounds.max(1);
    let begin = Instant::now();
    let (mut longest, mut day) = (Duration::ZERO, 0);
    for round in 0..rounds {
        let at = START + round * every;
        let sensors = 0..ids.len();
        let place = |sensor: usize| i64::try_from(sensor).unwrap_or(0);
        let changes = sensors.map(|s| change(&ids, s, round, at + place(s) * every / SENSORS));
        if history.record(&changes.collect::<Vec<_>>()) > 0 {
            return Err("some were lost".into());
        }
        if round % 20 == 0 {
            history.save()?;
        }
        if round % 300 == 0 || (at - START) / DAY > day {
            day = (at - START) / DAY;
            let tidy = Instant::now();
            history.tidy(at, true)?;
            longest = longest.max(tidy.elapsed());
        }
    }
    let end = START + 30 * DAY;
    history.save()?;
    history.tidy(end + DAY / 24, true)?;
    println!(
        "written: {:?}, the longest tidying {longest:?}",
        begin.elapsed()
    );
    let (bytes, files) = size(folder)?;
    println!("on the disk: {bytes} bytes in {files} files");
    drop(history);

    let begin = Instant::now();
    let history = History::open(folder, &settings)?;
    println!("opened: {:?}", begin.elapsed());
    history.know_until(end);
    let id = &*ids[17];
    let all: Vec<&str> = ids.iter().map(|id| &**id).collect();
    let zone = Zone::named("Europe/Istanbul").ok_or("no such zone")?;
    let time = |what: &str, ask: &dyn Fn() -> usize| {
        let begin = Instant::now();
        let found = ask();
        println!("{what}: {:?}, {found} found", begin.elapsed());
    };
    let last = |days: i64| end - days * DAY;
    time("a line of a day", &|| {
        history.line(id, last(1), end, 500).len()
    });
    time("a line of a week", &|| {
        history.line(id, last(7), end, 500).len()
    });
    time("a line of 30 days", &|| {
        history.line(id, last(30), end, 500).len()
    });
    time("the days of 30 days", &|| {
        let days = history.statistics(&[id], last(30), end, Period::Day, &zone);
        days[0].1.len()
    });
    time("the days of 30 days of all sensors", &|| {
        let days = history.statistics(&all, last(30), end, Period::Day, &zone);
        days.iter().map(|(_, days)| days.len()).sum()
    });
    time("a state three days ago", &|| {
        usize::from(history.state_at(id, last(3) + 12_345).is_some())
    });
    time("the states of a day", &|| {
        history.states(&[id], last(1), end)[0].changes.len()
    });
    Ok(())
}

fn seconds(folder: &Path, count: i64) -> Result<(), Box<dyn Error>> {
    let history = History::open(folder, &Settings::default())?;
    let ids = ids();
    // The first log is made.
    history.record(&[change(&ids, 0, 0, START)]);
    history.save()?;
    let before = written().ok_or("the kernel does not say what was written")?;
    let (begin, mut longest) = (Instant::now(), Duration::ZERO);
    let mut states = 0;
    for second in 0..count {
        // Each sensor has its second of the minute.
        let sensors = (0..ids.len())
            .filter(|sensor| i64::try_from(*sensor).is_ok_and(|sensor| sensor % 60 == second % 60));
        let changes = sensors.map(|s| change(&ids, s, second / 60, START + second * 1_000));
        let changes: Vec<_> = changes.collect();
        states += changes.len();
        history.record(&changes);
        let save = Instant::now();
        history.save()?;
        longest = longest.max(save.elapsed());
    }
    let after = written().ok_or("the kernel does not say what was written")?;
    let bytes = after - before;
    println!(
        "{states} states in {count} seconds of a home: {bytes} bytes, which is {} a day",
        bytes / u64::try_from(count)? * 86_400
    );
    println!(
        "it took {:?}, the longest save {longest:?}",
        begin.elapsed()
    );
    Ok(())
}

const YEAR: i64 = 365;
const MINUTE: i64 = 60_000;

fn word(id: &str, at: i64, state: &str) -> Change {
    Change {
        entity_id: id.into(),
        at,
        value: Value::Word(state.into()),
        description: None,
    }
}

fn year(folder: &Path, sensors: i64) -> Result<(), Box<dyn Error>> {
    let history = History::open(folder, &Settings::default())?;
    let ids: Vec<Arc<str>> = (0..sensors)
        .map(|n| Arc::from(format!("sensor.number_{n:03}")))
        .collect();
    let meter = Arc::new(Description {
        unit: Some("kWh".into()),
        state_class: Some("total_increasing".into()),
        ..Description::default()
    });
    let begin = Instant::now();
    let mut longest = Duration::ZERO;
    for day in 0..YEAR {
        let from = START + day * DAY;
        let every = if day < YEAR - 12 { 10 } else { 1 };
        for minute in (0..24 * 60).step_by(every) {
            let at = from + i64::from(minute) * MINUTE;
            let n = (at - START) / MINUTE;
            let mut changes: Vec<Change> = Vec::new();
            for sensor in 0..ids.len() {
                changes.push(change(&ids, sensor, n, at + i64::try_from(sensor)? * 137));
            }
            changes.push(Change {
                entity_id: "sensor.energy".into(),
                at,
                value: Value::Number(Number::decimal(n, 2)),
                description: Some(meter.clone()),
            });
            for (after, state) in [(0, "on"), (20_000, "off")] {
                changes.push(word("binary_sensor.motion", at + after, state));
            }
            if minute % 180 == 0 {
                let state = if minute % 360 == 0 { "on" } else { "off" };
                for lamp in 0..sensors / 2 {
                    changes.push(word(&format!("light.lamp_{lamp:03}"), at + lamp, state));
                }
                for door in 0..sensors / 10 {
                    changes.push(word(
                        &format!("binary_sensor.door_{door:02}"),
                        at + door,
                        state,
                    ));
                }
            }
            if history.record(&changes) > 0 {
                return Err("some were lost".into());
            }
            if minute % 240 == 0 {
                history.save()?;
                let tidy = Instant::now();
                history.tidy(at, true)?;
                longest = longest.max(tidy.elapsed());
            }
        }
    }
    // One door was opened long ago and never since.
    history.record(&[word("binary_sensor.cellar", START + YEAR * DAY - 1, "off")]);
    history.save()?;
    let (bytes, files) = size(folder)?;
    println!(
        "a year: {:?}, the longest tidying {longest:?}, {bytes} bytes in {files} files",
        begin.elapsed()
    );
    Ok(())
}

/// Something that takes a fixed amount of work, to compare computers by.
fn work() -> Duration {
    let begin = Instant::now();
    let mut sum = 1_u64;
    for n in 0..50_000_000_u64 {
        sum = std::hint::black_box(sum.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(n));
    }
    begin.elapsed()
}

/// What the kernel says about the memory of this process.
fn memory(what: &str) -> Option<String> {
    let text = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = text.lines().find_map(|line| line.strip_prefix(what))?;
    Some(line.trim().to_owned())
}

fn ask(folder: &Path, times: u32) -> Result<(), Box<dyn Error>> {
    println!("a fixed amount of work: {:?}", work());
    let begin = Instant::now();
    let history = History::open(folder, &Settings::default())?;
    println!("opened: {:?}", begin.elapsed());
    let now = START + YEAR * DAY;
    history.know_until(now);
    let entities = history.entities();
    let sensors: Vec<&str> = entities
        .iter()
        .map(|entity| &*entity.entity_id)
        .filter(|id| id.starts_with("sensor.number"))
        .collect();
    let utc = Zone::utc();
    let time = |what: &str, ask: &dyn Fn() -> usize| {
        let (mut longest, mut found) = (Duration::ZERO, 0);
        for _ in 0..times {
            let begin = Instant::now();
            found = ask();
            longest = longest.max(begin.elapsed());
        }
        println!("{what}: {longest:?}, {found}");
    };
    for (name, span) in [
        ("hours", Span::Hours),
        ("day", Span::Day),
        ("week", Span::Week),
        ("month", Span::Month),
        ("year", Span::Year),
    ] {
        for id in ["sensor.number_017", "sensor.energy", "light.lamp_003"] {
            time(&format!("page, {name}, {id}"), &|| {
                let page = history.page(id, span, now);
                page.map_or(0, |page| page.to_json().len())
            });
        }
    }
    let before = memory("VmHWM:");
    for (name, span) in [
        ("day", Span::Day),
        ("week", Span::Week),
        ("month", Span::Month),
        ("year", Span::Year),
    ] {
        for id in [
            "sensor.number_017",
            "sensor.energy",
            "light.lamp_003",
            "binary_sensor.motion",
        ] {
            let is_on = |state: &str| Some(state == "on");
            time(&format!("recent, {name}, {id}"), &|| {
                let recent = history.recent(id, None, span, now, &is_on);
                recent.map_or(0, |recent| recent.parts.len())
            });
        }
    }
    println!(
        "memory, the most until then: {}, and with these: {}",
        before.unwrap_or_default(),
        memory("VmHWM:").unwrap_or_default()
    );
    time("a door that was never opened", &|| {
        usize::from(
            history
                .last_change("binary_sensor.cellar", Some("on"), now)
                .is_some(),
        )
    });
    time("the last 100 events of a day", &|| {
        history.events(&[], now - DAY, now, 100).len()
    });
    time("yesterday's averages of all sensors", &|| {
        let days = history.statistics(&sensors, now - DAY, now, Period::Day, &utc);
        days.iter().map(|(_, days)| days.len()).sum()
    });
    time("a state half a year ago", &|| {
        usize::from(
            history
                .state_at("sensor.number_017", now - 180 * DAY)
                .is_some(),
        )
    });
    let begin = Instant::now();
    history.record(&[word("light.lamp_000", now + 1, "on")]);
    history.tidy(now + DAY / 24, true)?;
    println!("the tidying after a day: {:?}", begin.elapsed());
    Ok(())
}
