// SPDX-License-Identifier: Apache-2.0
//! How long a home with much history takes, and how much memory.
//!
//! `cargo run --release -p cave-home-backup --example much -- <folder> <megabytes>`
//! makes a home of that size in a new folder in `<folder>`, copies and restores
//! it, and removes everything again.

use cave_home_backup::{About, Backup, Restore};
use std::error::Error;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::time::Instant;

/// The most memory this program has had, as Linux counts it.
fn most_memory() -> Result<String, Box<dyn Error>> {
    let status = fs::read_to_string("/proc/self/status")?;
    let line = status.lines().find_map(|line| line.strip_prefix("VmHWM:"));
    Ok(line.ok_or("Linux does not say it")?.trim().to_owned())
}

fn try_with(folder: &Path, megabytes: u64) -> Result<(), Box<dyn Error>> {
    let (home, stick) = (folder.join("home"), folder.join("stick"));
    fs::create_dir_all(home.join("history"))?;
    fs::create_dir(&stick)?;
    let mut number = 1_u64;
    for day in 0..megabytes.div_ceil(50) {
        let mut file = File::create(home.join(format!("history/detail-{day}")))?;
        for _ in 0..50.min(megabytes - day * 50) {
            let mut content = Vec::with_capacity(1_000_000);
            while content.len() < 1_000_000 {
                number = number
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                content.extend(number.to_le_bytes());
            }
            file.write_all(&content)?;
        }
    }
    println!("at the start: {}", most_memory()?);
    let about = About {
        program: "1.0.0".to_owned(),
        home: "Our home".to_owned(),
    };
    let backup = Backup::new(&home, about);
    let key = backup.choose(&stick)?.key.ok_or("there was a key before")?;
    let begun = Instant::now();
    let made = backup.make()?;
    println!(
        "copied and read again: {:?}, {}",
        begun.elapsed(),
        most_memory()?
    );
    let begun = Instant::now();
    let restore = Restore {
        file: &made.folder.join(&made.name),
        key: &key,
        data_dir: &folder.join("new"),
        replace: false,
        program: "1.0.0",
    };
    let restored = restore.run()?;
    println!("restored: {:?}, {}", begun.elapsed(), most_memory()?);
    println!("{} bytes", restored.contents.bytes());
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut words = std::env::args().skip(1);
    let usage = "say a folder and how many megabytes";
    let folder = words.next().ok_or(usage)?;
    let megabytes = words.next().ok_or(usage)?.parse()?;
    let folder = Path::new(&folder).join("cave-home-much");
    fs::create_dir(&folder)?;
    let result = try_with(&folder, megabytes);
    fs::remove_dir_all(&folder)?;
    result
}
