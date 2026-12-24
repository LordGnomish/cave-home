// SPDX-License-Identifier: Apache-2.0
//! Before anything runs: the files in the data folder.

use crate::support::{Scratch, TestResult, besides, settings};
use cave_home_portal_server::{PortalError, PreparedPortal};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const SIGN_IN: &str = "portal-sign-in.txt";

/// What stops the start, as the person at the hub reads it.
fn refusal(folder: &Path) -> Result<String, &'static str> {
    PreparedPortal::prepare(settings(folder).0)
        .err()
        .map(|error: PortalError| error.to_string())
        .ok_or("the Portal is ready to start")
}

#[test]
fn the_first_start_makes_up_a_sign_in_for_the_people() -> TestResult {
    let folder = Scratch::new()?;
    let portal = PreparedPortal::prepare(settings(folder.path()).0)?;
    let sign_in = portal.sign_in();
    assert!(sign_in.is_new());
    assert_eq!(sign_in.path(), folder.path().join(SIGN_IN));
    let mode = fs::metadata(sign_in.path())?.permissions().mode() & 0o7777;
    assert_eq!(mode, 0o600);

    let text = fs::read_to_string(sign_in.path())?;
    assert!(text.lines().any(|line| line == "name: family"), "{text}");
    let password = format!("password: {}", sign_in.password());
    assert!(text.lines().any(|line| line == password), "{text}");
    Ok(())
}

/// Typed on a phone, and tried a few times a minute at most: 12 characters,
/// each one of 19.
#[test]
fn the_password_for_people_is_short_enough_to_be_typed() -> TestResult {
    let folder = Scratch::new()?;
    let portal = PreparedPortal::prepare(settings(folder.path()).0)?;
    let groups: Vec<&str> = portal.sign_in().password().split('-').collect();
    assert_eq!(groups.len(), 3);
    for group in groups {
        assert_eq!(group.len(), 4, "{group}");
    }
    Ok(())
}

#[test]
fn a_later_start_has_the_same_sign_in() -> TestResult {
    let folder = Scratch::new()?;
    let first = PreparedPortal::prepare(settings(folder.path()).0)?;
    let before = fs::read(first.sign_in().path())?;
    let second = PreparedPortal::prepare(settings(folder.path()).0)?;
    assert!(!second.sign_in().is_new());
    assert_eq!(second.sign_in().password(), first.sign_in().password());
    assert_eq!(fs::read(second.sign_in().path())?, before);
    Ok(())
}

#[test]
fn a_sign_in_that_cannot_be_used_is_known_before_anything_runs() -> TestResult {
    let folder = Scratch::new()?;
    let path = folder.path().join(SIGN_IN);
    fs::write(&path, "name: family\n")?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    let damaged = refusal(folder.path())?;
    assert!(damaged.contains("the sign-in for your family"), "{damaged}");
    assert!(damaged.contains("is damaged"), "{damaged}");

    fs::write(&path, "name: family\npassword: acde-fhjk\n")?;
    let short = refusal(folder.path())?;
    assert!(short.contains("the password for your family"), "{short}");
    assert!(short.contains("is too short"), "{short}");
    assert!(!short.contains("acde"), "{short}");

    fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
    let open = refusal(folder.path())?;
    assert!(open.contains("other users of this computer"), "{open}");
    for message in [damaged, short, open] {
        let says = besides(&path, &message);
        for word in ["http", "server", "portal is", "session", "cookie", "token"] {
            assert!(!says.contains(word), "`{word}` in: {message}");
        }
    }
    Ok(())
}

#[test]
fn the_password_is_not_in_what_a_developer_sees() -> TestResult {
    let folder = Scratch::new()?;
    let (config, _) = settings(folder.path());
    let settings = format!("{config:?}");
    assert!(settings.contains("192.0.2.7"), "{settings}");
    let portal = PreparedPortal::prepare(config)?;
    let printed = format!("{portal:?} {portal:#?}");
    assert!(printed.contains(SIGN_IN), "{printed}");
    assert!(!printed.contains(portal.sign_in().password()), "{printed}");
    Ok(())
}
