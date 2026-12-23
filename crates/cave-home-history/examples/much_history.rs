// SPDX-License-Identifier: Apache-2.0
//! How long a large history takes, and how much of a disk: by hand, on the
//! disk that is to be measured.
//!
//! ```text
//! cargo run --release -p cave-home-history --example much_history -- FOLDER states 10000000
//! cargo run --release -p cave-home-history --example much_history -- FOLDER seconds 60
//! ```
//!
//! `states` writes so many states of 200 sensors in 30 days, and asks for
//! them. `seconds` writes for so many seconds as a home with 200 sensors does
//! that says another number once a minute each, and says what the kernel had
//! to write for that. `FOLDER` has to be empty or missing, and stays.

use cave_home_history::store::{Change, History, Number, Period, Settings, Value, Zone};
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
    if folder.exists() && folder.read_dir()?.next().is_some() {
        return Err("the folder is not empty".into());
    }
    match what.as_str() {
        "states" => states(folder, count.parse()?),
        "seconds" => seconds(folder, count.parse()?),
        _ => Err("`states` or `seconds`".into()),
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
