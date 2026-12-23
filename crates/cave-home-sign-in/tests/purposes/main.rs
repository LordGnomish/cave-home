// SPDX-License-Identifier: Apache-2.0
//! What one sign-in of a home has in common with another, and what not.
//!
//! The sign-in of the devices has tests of its own in cave-home-binary
//! (`tests/device_sign_in.rs`): permissions, damage, starts at the same moment.
//! It is made by this crate, so they hold for every purpose.

mod scratch;

use cave_home_sign_in::{Purpose, SignIn, SignInError, random};
use scratch::Scratch;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The boats of a household: a short password.
#[derive(Debug)]
struct Boats;

impl Purpose for Boats {
    const FILE_NAME: &'static str = "boat-sign-in.txt";
    const USER_NAME: &'static str = "harbour";
    const GROUPS: usize = 2;
    const REMARK: &'static str = "The sign-in for the boats.\n\nKeep it dry.";
    const WHOSE: &'static str = "your boats";
    const WHO_NEEDS_IT: &'static str = "your boats then need";
}

/// Its kites: the name of the boats, and a longer password.
#[derive(Debug)]
struct Kites;

impl Purpose for Kites {
    const FILE_NAME: &'static str = "kite-sign-in.txt";
    const USER_NAME: &'static str = Boats::USER_NAME;
    const GROUPS: usize = 5;
    const REMARK: &'static str = "The sign-in for the kites.";
    const WHOSE: &'static str = "your kites";
    const WHO_NEEDS_IT: &'static str = "every kite then needs";
}

/// Its sledges: a name of their own, and a password like that of the boats.
#[derive(Debug)]
struct Sledges;

impl Purpose for Sledges {
    const FILE_NAME: &'static str = "sledge-sign-in.txt";
    const USER_NAME: &'static str = "hill";
    const GROUPS: usize = Boats::GROUPS;
    const REMARK: &'static str = "The sign-in for the sledges.";
    const WHOSE: &'static str = "your sledges";
    const WHO_NEEDS_IT: &'static str = "your sledges then need";
}

/// Its letters: a password of 200,000 characters.
#[derive(Debug)]
struct Letters;

impl Purpose for Letters {
    const FILE_NAME: &'static str = "letter-sign-in.txt";
    const USER_NAME: &'static str = "desk";
    const GROUPS: usize = 50_000;
    const REMARK: &'static str = "The sign-in for the letters.";
    const WHOSE: &'static str = "your letters";
    const WHO_NEEDS_IT: &'static str = "your letters then need";
}

/// What stops a start, as the person at the hub reads it.
fn refusal<P: Purpose>(folder: &Path) -> Result<String, &'static str> {
    SignIn::<P>::load_or_create(folder)
        .err()
        .map(|error| error.to_string())
        .ok_or("the sign-in was accepted")
}

/// Put `content` into the place of the file of `P`, for its owner only.
fn put<P: Purpose>(folder: &Path, content: &[u8]) -> std::io::Result<()> {
    let path = folder.join(P::FILE_NAME);
    fs::write(&path, content)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
}

#[test]
fn each_purpose_has_a_sign_in_of_its_own() -> TestResult {
    let folder = Scratch::new()?;
    let boats = SignIn::<Boats>::load_or_create(folder.path())?;
    let kites = SignIn::<Kites>::load_or_create(folder.path())?;
    assert!(boats.is_new() && kites.is_new());
    assert_eq!(boats.path(), folder.path().join("boat-sign-in.txt"));
    assert_eq!(kites.path(), folder.path().join("kite-sign-in.txt"));
    assert_ne!(boats.password(), kites.password());
    for path in [boats.path(), kites.path()] {
        let mode = fs::metadata(path)?.permissions().mode() & 0o7777;
        assert_eq!(mode, 0o600, "{}", path.display());
    }

    let again = SignIn::<Boats>::load_or_create(folder.path())?;
    assert!(!again.is_new());
    assert_eq!(again.password(), boats.password());
    let mut names = Vec::new();
    for entry in fs::read_dir(folder.path())? {
        names.push(entry?.file_name());
    }
    names.sort();
    assert_eq!(names, ["boat-sign-in.txt", "kite-sign-in.txt"]);
    Ok(())
}

#[test]
fn the_file_says_what_its_purpose_has_to_say() -> TestResult {
    let folder = Scratch::new()?;
    let boats = SignIn::<Boats>::load_or_create(folder.path())?;
    let expected = format!(
        "# The sign-in for the boats.\n\
         #\n\
         # Keep it dry.\n\
         \n\
         name: harbour\n\
         password: {}\n",
        boats.password()
    );
    assert_eq!(fs::read_to_string(boats.path())?, expected);
    Ok(())
}

#[test]
fn a_password_is_as_long_as_its_purpose_wants_it() -> TestResult {
    // Characters that are mistaken for one another on paper.
    const LOOK_ALIKES: &str = "0oO1lIi|2zZ5sS6bG8B9gqQuUvV";
    fn groups<P: Purpose>(folder: &Path) -> Result<Vec<String>, SignInError> {
        let sign_in = SignIn::<P>::load_or_create(folder)?;
        Ok(sign_in.password().split('-').map(str::to_owned).collect())
    }
    let mut used = BTreeSet::new();
    for _ in 0..200 {
        let folder = Scratch::new()?;
        let boats = groups::<Boats>(folder.path())?;
        let kites = groups::<Kites>(folder.path())?;
        assert_eq!((boats.len(), kites.len()), (2, 5));
        for group in boats.iter().chain(&kites) {
            assert_eq!(group.len(), 4, "{group}");
            used.extend(group.chars());
        }
    }
    // 5600 characters show every one there is.
    assert_eq!(used.len(), 19, "{used:?}");
    for character in used {
        assert!(!LOOK_ALIKES.contains(character), "{character:?}");
        assert!(character.is_ascii_lowercase() || character.is_ascii_digit());
    }
    Ok(())
}

#[test]
fn every_character_is_as_likely_as_any_other() -> TestResult {
    let folder = Scratch::new()?;
    let letters = SignIn::<Letters>::load_or_create(folder.path())?;
    let mut counts = BTreeMap::new();
    for character in letters.password().chars().filter(|one| *one != '-') {
        *counts.entry(character).or_insert(0_u32) += 1;
    }
    assert_eq!(counts.values().sum::<u32>(), 200_000);
    let expected = 200_000.0 / 19.0;
    let distance = |count: &u32| (f64::from(*count) - expected).powi(2) / expected;
    let distances: f64 = counts.values().map(distance).sum();
    // Pearson's chi-squared test with 18 degrees of freedom: with even chances
    // it is above 120 less than once in 10^16 times. With the bytes that are
    // left out it would be about 290.
    assert!(distances < 120.0, "{distances}: {counts:?}");
    Ok(())
}

#[test]
fn the_file_of_one_purpose_is_damage_in_the_place_of_another() -> TestResult {
    let folder = Scratch::new()?;
    let boats = SignIn::<Boats>::load_or_create(folder.path())?;
    let content = fs::read(boats.path())?;
    // The same name and a password of another length; the same length and
    // another name.
    put::<Kites>(folder.path(), &content)?;
    put::<Sledges>(folder.path(), &content)?;
    for message in [
        refusal::<Kites>(folder.path())?,
        refusal::<Sledges>(folder.path())?,
    ] {
        assert!(message.contains("is damaged"), "{message}");
        assert!(!message.contains(boats.password()), "{message}");
    }
    assert_eq!(fs::read(folder.path().join(Kites::FILE_NAME))?, content);
    Ok(())
}

#[test]
fn a_whole_sign_in_with_something_else_is_damage_as_well() -> TestResult {
    let folder = Scratch::new()?;
    let boats = SignIn::<Boats>::load_or_create(folder.path())?;
    let whole = fs::read_to_string(boats.path())?;
    let is_damaged = || {
        let message = refusal::<Boats>(folder.path())?;
        assert!(message.contains("is damaged"), "{message}");
        Ok::<_, &str>(())
    };
    // A line that no sign-in has, and one so far down that nobody reads it.
    let far_down = "\n".repeat(4096) + &whole;
    for content in [whole.clone() + "colour: blue\n", far_down] {
        put::<Boats>(folder.path(), content.as_bytes())?;
        is_damaged()?;
    }
    put::<Boats>(folder.path(), whole.as_bytes())?;
    let again = SignIn::<Boats>::load_or_create(folder.path())?;
    assert_eq!(again.password(), boats.password());

    // Something that is no file is not opened, because that might not end.
    fs::remove_file(boats.path())?;
    fs::create_dir(boats.path())?;
    fs::set_permissions(boats.path(), fs::Permissions::from_mode(0o700))?;
    is_damaged()?;
    Ok(())
}

#[test]
fn every_message_says_whose_sign_in_it_is_about() -> TestResult {
    let damaged = Scratch::new()?;
    put::<Kites>(damaged.path(), b"")?;
    let message = refusal::<Kites>(damaged.path())?;
    let path = damaged.path().join("kite-sign-in.txt");
    let expected = format!(
        "the sign-in for your kites in `{}` is damaged — put a saved copy back, or delete the \
         file: the next start makes a new sign-in, which every kite then needs",
        path.display()
    );
    assert_eq!(message, expected);

    let open = Scratch::new()?;
    let sign_in = SignIn::<Kites>::load_or_create(open.path())?;
    fs::set_permissions(sign_in.path(), fs::Permissions::from_mode(0o644))?;
    let message = refusal::<Kites>(open.path())?;
    assert!(message.contains("the sign-in for your kites"), "{message}");
    assert!(message.contains("chmod 600"), "{message}");

    // A name that leads to itself cannot be read, not even by the
    // administrator, as whom tests may run.
    let unreadable = Scratch::new()?;
    let path = unreadable.path().join(Kites::FILE_NAME);
    symlink(&path, &path)?;
    let message = refusal::<Kites>(unreadable.path())?;
    assert!(message.contains("the sign-in for your kites"), "{message}");
    assert!(message.contains("cannot be read"), "{message}");

    let reason = std::io::Error::from(std::io::ErrorKind::UnexpectedEof);
    let whose = Kites::WHOSE;
    let message = SignInError::NoRandomness { whose, reason }.to_string();
    assert!(message.contains("password for your kites"), "{message}");
    Ok(())
}

#[test]
fn the_password_is_not_in_what_a_developer_sees() -> TestResult {
    let folder = Scratch::new()?;
    let boats = SignIn::<Boats>::load_or_create(folder.path())?;
    let printed = format!("{boats:?} {boats:#?}");
    assert!(printed.contains("boat-sign-in.txt"), "{printed}");
    assert!(!printed.contains(boats.password()));
    Ok(())
}

#[test]
fn random_bytes_fill_what_they_are_for_and_never_come_twice() -> TestResult {
    let many = random::<65536>()?;
    // One value is missing with a chance of 256 * (255/256)^65536, below
    // 10^-108.
    let values: BTreeSet<u8> = many.iter().copied().collect();
    assert_eq!(values.len(), 256);
    let mut drawn = BTreeSet::new();
    for _ in 0..100 {
        drawn.insert(random::<32>()?);
    }
    assert_eq!(drawn.len(), 100);
    Ok(())
}
