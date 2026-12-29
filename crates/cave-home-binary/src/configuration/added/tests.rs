// SPDX-License-Identifier: Apache-2.0
//! The devices that somebody has added on the page.

use super::*;
use crate::configuration::testing::{home_of, told};
use crate::configuration::{Reading, Section};
use cave_home_configuration::Expected;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

const BY_HAND: &str = "configuration.yaml";
const BEFORE: &str = "configuration.last-good.yaml";

/// The addresses of strips. One with a letter in it is none.
fn addresses(section: &Section<'_>) -> Vec<String> {
    let address = |node: &Node| {
        let text = node.to_text()?;
        let is_one = !text.contains(char::is_alphabetic);
        is_one
            .then(|| text.to_owned())
            .ok_or(Expected::Said("an address"))
    };
    let items = section.items();
    let read = items.filter_map(|item| section.found.value("wled", item, address));
    read.collect()
}

/// The strips of a home with these files, and what there is to say.
fn strips(files: &[(&str, &str)]) -> io::Result<(Option<Vec<String>>, Vec<String>)> {
    let mut reading: Reading = home_of(files)?;
    let strips = reading.section("wled", |section| Some(addresses(section)));
    Ok((strips, told(reading)))
}

fn some<const N: usize>(addresses: &[&str; N]) -> Option<Vec<String>> {
    let addresses = addresses.map(str::to_owned);
    (N > 0).then(|| addresses.to_vec())
}

#[test]
fn what_was_added_is_in_the_home_beside_what_is_written_by_hand() -> io::Result<()> {
    let added = (FILE_NAME, "wled shelf: 192.0.2.32\n");
    let (found, told) = strips(&[added])?;
    assert_eq!(found, some(&["192.0.2.32"]));
    assert_eq!(
        told,
        ["added-devices.yaml has `wled shelf`, added on the page of your home"]
    );
    let (found, _) = strips(&[(BY_HAND, "wled: 192.0.2.30\n"), added])?;
    assert_eq!(found, some(&["192.0.2.30", "192.0.2.32"]));
    Ok(())
}

/// Whoever has moved a line, or has written the same device, is right.
#[test]
fn the_same_device_counts_as_it_is_written_by_hand() -> io::Result<()> {
    for (by_hand, added) in [
        ("wled shelf: 192.0.2.33\n", "wled shelf: 192.0.2.32\n"),
        ("wled: 192.0.2.32\n", "wled shelf: 192.0.2.32\n"),
        ("wled: [192.0.2.32]\n", "wled shelf: 192.0.2.32:80\n"),
        ("wled: 192.0.2.32:80\n", "wled shelf: \"192.0.2.32\"\n"),
        ("wled: http://192.0.2.32/\n", "wled shelf: 192.0.2.32\n"),
    ] {
        let mut reading = home_of(&[(BY_HAND, by_hand), (FILE_NAME, added)])?;
        let found = reading.section("wled", |section| Some(section.items().count()));
        assert_eq!(found, Some(1), "{by_hand}");
        let told = told(reading);
        // `told` leaves out the name of the usual file.
        let expected = "added-devices.yaml, line 1: this device stands in line 1 as well, and what \
                        you have written there counts";
        assert_eq!(told, [expected], "{by_hand}");
    }
    Ok(())
}

/// Neither takes the other along.
#[test]
fn a_mistake_in_one_file_leaves_the_other_as_it_is() -> io::Result<()> {
    let by_hand = (BY_HAND, "wled: 192.0.2.30\n");
    let wrong = (FILE_NAME, "wled shelf: here\n");
    let (found, told) = strips(&[by_hand, wrong])?;
    assert_eq!(found, some(&["192.0.2.30"]));
    assert!(
        told[0].starts_with("added-devices.yaml, line 1: `wled` needs an address"),
        "{told:?}"
    );

    let added = (FILE_NAME, "wled shelf: 192.0.2.32\n");
    let (found, told) = strips(&[(BY_HAND, "wled: here\n"), added])?;
    assert_eq!(found, some(&["192.0.2.32"]));
    assert!(
        told[0].starts_with("line 1: `wled` needs an address"),
        "{told:?}"
    );
    // First what the household has written.
    let (found, told) = strips(&[(BY_HAND, "wled: here\n"), wrong])?;
    assert_eq!(found, None);
    assert!(told[0].starts_with("line 1: "), "{told:?}");
    assert!(
        told[1].starts_with("added-devices.yaml, line 1: "),
        "{told:?}"
    );
    // What was right before counts, and what was added beside it.
    let before = (BEFORE, "wled: 192.0.2.30\n");
    let (found, _) = strips(&[(BY_HAND, "wled: here\n"), before, added])?;
    assert_eq!(found, some(&["192.0.2.30", "192.0.2.32"]));
    Ok(())
}

/// Each is right by itself, and there cannot be both.
#[test]
fn what_does_not_go_with_the_other_file_is_left_out() -> io::Result<()> {
    let by_hand = (BY_HAND, "wled: 192.0.2.30\n");
    let mut reading = home_of(&[by_hand, (FILE_NAME, "wled shelf: 192.0.2.32\n")])?;
    let found = reading.section("wled", |section| {
        let all = addresses(section);
        if let [_, more, ..] = section.nodes.as_slice() {
            section.found.problem(&more.place, "one is enough");
        }
        Some(all)
    });
    assert_eq!(found, some(&["192.0.2.30"]));
    let told = told(reading);
    assert!(told[0].contains("one is enough"), "{told:?}");
    Ok(())
}

#[test]
fn a_file_that_nobody_can_read_is_told_and_the_home_has_the_rest() -> io::Result<()> {
    let files = [
        (BY_HAND, "wled: 192.0.2.30\n"),
        (FILE_NAME, "wled shelf: [\n"),
    ];
    let (found, told) = strips(&files)?;
    assert_eq!(found, some(&["192.0.2.30"]));
    assert!(told[0].starts_with("added-devices.yaml, line "), "{told:?}");
    assert_eq!(home_of(&files)?.finish().left_out, [FILE_NAME]);
    Ok(())
}

/// It is for devices. What a home does stands in the file of the household.
#[test]
fn nothing_else_counts_there() -> io::Result<()> {
    let (_, told) = strips(&[(FILE_NAME, "homeassistant:\n  name: Ours\nautomation: []\n")])?;
    let expected = |line: u8, name: &str| {
        format!(
            "added-devices.yaml, line {line}: `{name}` does not count in this file; write it into \
             configuration.yaml"
        )
    };
    assert_eq!(
        told,
        [expected(1, "homeassistant"), expected(3, "automation")]
    );
    Ok(())
}

/// The copy is for what somebody can write wrong by hand. A device that somebody
/// has taken out again would come back with it.
#[test]
fn what_was_added_is_not_in_the_copy_of_the_other_file() -> io::Result<()> {
    let files = [
        (BY_HAND, "wled: 192.0.2.30\n"),
        (FILE_NAME, "wled shelf: 192.0.2.32\n"),
    ];
    let mut reading = home_of(&files)?;
    reading.section("wled", |section| Some(addresses(section)));
    let good: Vec<String> = reading.finish().good.into_iter().map(|one| one.0).collect();
    assert_eq!(good, ["wled"]);
    Ok(())
}

#[test]
fn a_secret_in_it_is_in_no_line() -> io::Result<()> {
    let files = [
        ("secrets.yaml", "place: here-it-is\n"),
        (FILE_NAME, "wled shelf: !secret place\n"),
    ];
    let mut reading = home_of(&files)?;
    reading.section("wled", |section| {
        let node = section.nodes.first()?;
        let text = node.to_text().ok()?;
        section
            .found
            .problem(&node.place, format!("no strip at {text}"));
        Some(())
    });
    let told = told(reading).join("\n");
    assert!(told.contains("no strip at"), "{told}");
    assert!(!told.contains("here-it-is"), "{told}");
    Ok(())
}

// ---- writing it -------------------------------------------------------------

/// A folder of its own, removed with it.
struct Folder(PathBuf);

impl Folder {
    fn new() -> io::Result<Self> {
        /// Tells the folders of one test process apart.
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-added-{}-{number}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder)?;
        Ok(Self(folder))
    }

    fn text(&self) -> io::Result<String> {
        fs::read_to_string(self.0.join(FILE_NAME))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_device_goes_to_the_end_and_the_rest_stays_as_it_is() -> io::Result<()> {
    let folder = Folder::new()?;
    add(&folder.0, "wled a: 192.0.2.32")?;
    let mode = fs::metadata(folder.0.join(FILE_NAME))?.permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let first = folder.text()?;
    assert!(first.starts_with("# "), "{first}");
    assert!(first.ends_with("\nwled a: 192.0.2.32\n"), "{first}");
    // Somebody has written into it, and has left out the last end of line.
    let theirs = format!("{first}# the one in the hall\nwled b: 192.0.2.33");
    fs::write(folder.0.join(FILE_NAME), &theirs)?;
    add(&folder.0, "wled c: 192.0.2.34")?;
    assert_eq!(folder.text()?, format!("{theirs}\nwled c: 192.0.2.34\n"));
    Ok(())
}

#[test]
fn a_device_that_is_there_already_gets_the_new_line() -> io::Result<()> {
    let folder = Folder::new()?;
    add(&folder.0, "wled a: 192.0.2.32")?;
    add(&folder.0, "wled b: 192.0.2.33")?;
    // The router has given it another address.
    add(&folder.0, "wled a: 192.0.2.40")?;
    let text = folder.text()?;
    assert!(!text.contains("192.0.2.32"), "{text}");
    assert!(
        text.ends_with("\nwled b: 192.0.2.33\nwled a: 192.0.2.40\n"),
        "{text}"
    );
    Ok(())
}

/// What a person has entered is never thrown away (ADR-041).
#[test]
fn a_file_with_a_mistake_is_left_as_it_is() -> io::Result<()> {
    let folder = Folder::new()?;
    let theirs = "wled a: [\n";
    fs::write(folder.0.join(FILE_NAME), theirs)?;
    let refused = add(&folder.0, "wled b: 192.0.2.33");
    let error = refused
        .err()
        .ok_or_else(|| io::Error::other("it was written"))?;
    assert!(error.to_string().contains("added-devices.yaml"), "{error}");
    assert_eq!(folder.text()?, theirs);
    Ok(())
}

/// Whatever a device calls itself: one line stays one device.
#[test]
fn a_line_that_is_no_single_device_is_not_written() -> io::Result<()> {
    let folder = Folder::new()?;
    for line in [
        "",
        "wled a: 192.0.2.32\nautomation: []",
        "automation: []",
        "wled a",
        "wled a:",
        "wled a: 192.0.2.32\n",
        "wled a: [",
        "# wled a: 192.0.2.32",
    ] {
        assert!(add(&folder.0, line).is_err(), "{line:?}");
    }
    assert!(!folder.0.join(FILE_NAME).exists());
    Ok(())
}

/// Somebody has written more about it than the page would.
#[test]
fn a_device_of_several_lines_is_left_as_it_is() -> io::Result<()> {
    let folder = Folder::new()?;
    let theirs = "wled a:\n  host: 192.0.2.32\nwled b: 192.0.2.33\n";
    fs::write(folder.0.join(FILE_NAME), theirs)?;
    assert!(add(&folder.0, "wled a: 192.0.2.40").is_err());
    assert_eq!(folder.text()?, theirs);
    Ok(())
}

/// Whoever can write into it brings devices into the home, as with the other files.
#[test]
fn a_file_that_others_can_change_is_told() -> io::Result<()> {
    let folder = Folder::new()?;
    add(&folder.0, "wled a: 192.0.2.32")?;
    let says = || told(Reading::of(&folder.0)).join("\n");
    let warns = |told: &str| told.contains("added-devices.yaml can be changed by other users");
    assert!(!warns(&says()));
    let open = fs::Permissions::from_mode(0o622);
    fs::set_permissions(folder.0.join(FILE_NAME), open)?;
    let told = says();
    assert!(warns(&told), "{told}");
    Ok(())
}
