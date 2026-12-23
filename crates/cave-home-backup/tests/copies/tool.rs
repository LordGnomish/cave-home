// SPDX-License-Identifier: Apache-2.0
//! The copy without this program: with `age` and `tar`, as docs/backup.md says.
//!
//! The computer that runs the tests may have no `age`
//! (<https://github.com/FiloSottile/age>). Then the test says so and ends.

use crate::support::{TestResult, chosen, file_of, home_tree, small_home, tree, write};
use std::fs;
use std::process::Command;

#[test]
fn the_age_tool_opens_a_copy() -> TestResult {
    if Command::new("age").arg("--version").output().is_err() {
        eprintln!("there is no `age` here: not tested");
        return Ok(());
    }
    let scratch = small_home()?;
    write(&scratch.home().join("ışık/".repeat(40)).join("deep"), "x")?;
    write(&scratch.home().join("large"), vec![3; 3_000_000])?;
    let (backup, key) = chosen(&scratch)?;
    let file = file_of(&backup.make()?);
    let key_file = scratch.path().join("key.txt");
    fs::write(&key_file, key.for_the_age_tool())?;
    let archive = scratch.path().join("copy.tar");
    let opened = Command::new("age")
        .args(["--decrypt", "-i"])
        .arg(&key_file)
        .arg("-o")
        .arg(&archive)
        .arg(&file)
        .output()?;
    assert!(opened.status.success(), "{opened:?}");
    let to = scratch.path().join("unpacked");
    fs::create_dir(&to)?;
    let unpacked = Command::new("tar")
        .arg("-xpf")
        .arg(&archive)
        .arg("-C")
        .arg(&to)
        .output()?;
    assert!(unpacked.status.success(), "{unpacked:?}");
    assert_eq!(tree(&to.join("home"))?, home_tree(&scratch.home())?);
    // The list can be read by a person.
    let list = fs::read_to_string(to.join("contents.json"))?;
    assert!(list.contains("names-and-rooms.json"), "{list}");
    Ok(())
}
