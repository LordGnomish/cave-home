// SPDX-License-Identifier: Apache-2.0
//! The certificate a home makes for itself.

use crate::support::{DAY, Home, Scratch, TestResult, today};
use std::time::{SystemTime, UNIX_EPOCH};
use x509_parser::prelude::{FromDer, X509Certificate};

const HOME: [&str; 3] = ["hub.local", "192.168.1.20", "127.0.0.1"];

#[tokio::test]
async fn a_phone_that_trusts_the_home_finds_it_by_each_of_its_names() -> TestResult {
    let (folder, other) = (Scratch::new()?, Scratch::new()?);
    let mut home = Home::start(&folder, None, &HOME, SystemTime::now())?;
    for name in HOME {
        home.open_own(name).await?.works().await?;
    }
    assert!(home.open_own("other.local").await.is_err());
    let neighbour = Home::start(&other, None, &HOME, SystemTime::now())?;
    let trusted = neighbour.certificates.authority().der();
    assert!(home.open(trusted, "hub.local").await.is_err());
    assert_eq!(home.said(), [""; 0]);
    assert!(!home.certificates.is_of_the_household());
    Ok(())
}

/// A device can remember the certificate or its key, and goes on after a restart.
#[tokio::test]
async fn it_is_the_same_after_a_restart() -> TestResult {
    let folder = Scratch::new()?;
    let now = SystemTime::now();
    let before = Home::start(&folder, None, &HOME, now)?;
    let before = before.open_own("hub.local").await?.shown()?;
    let after = Home::start(&folder, None, &HOME, now + 200 * DAY)?;
    assert_eq!(after.open_own("hub.local").await?.shown()?, before);
    Ok(())
}

fn key_in(certificate: &[u8]) -> Result<Vec<u8>, crate::support::TestError> {
    let (_, read) = X509Certificate::from_der(certificate)?;
    Ok(read.public_key().raw.to_vec())
}

#[tokio::test]
async fn another_address_makes_another_one_with_the_same_key() -> TestResult {
    let folder = Scratch::new()?;
    let now = SystemTime::now();
    let mut home = Home::start(&folder, None, &HOME, now)?;
    let mut open = home.open_own("192.168.1.20").await?;
    let before = open.shown()?;
    home.look(now);
    assert_eq!(home.open_own("192.168.1.20").await?.shown()?, before);

    home.names[1] = "192.168.1.77".parse()?;
    home.look(now);
    assert!(home.open_own("192.168.1.20").await.is_err());
    let after = home.open_own("192.168.1.77").await?.shown()?;
    assert_eq!(key_in(&after)?, key_in(&before)?);
    // Whoever is connected notices nothing.
    open.works().await?;
    assert_eq!(home.said(), [""; 0]);
    Ok(())
}

/// The first and the last day of a certificate.
fn days(certificate: &[u8]) -> Result<[i64; 2], crate::support::TestError> {
    let (_, read) = X509Certificate::from_der(certificate)?;
    let validity = read.validity();
    Ok([validity.not_before, validity.not_after].map(|time| time.timestamp() / 86_400))
}

#[tokio::test]
async fn it_is_made_anew_a_month_before_its_end() -> TestResult {
    let folder = Scratch::new()?;
    let now = SystemTime::now();
    let mut home = Home::start(&folder, None, &HOME, now)?;
    let first = home.open_own("hub.local").await?.shown()?;
    let [begins, ends] = days(&first)?;
    assert_eq!(ends - begins, 397);
    home.look(now + 365 * DAY);
    assert_eq!(home.open_own("hub.local").await?.shown()?, first);
    home.look(now + 366 * DAY + DAY / 2);
    let next = std::fs::read(folder.kept("home.crt"))?;
    let (_, next) = x509_parser::pem::parse_x509_pem(&next)?;
    let later = days(&next.contents)?[0] - begins;
    assert!((366..=367).contains(&later), "{later} days later");
    Ok(())
}

/// A hub without a battery for its clock, after a power cut.
#[tokio::test]
async fn a_wrong_date_does_no_harm() -> TestResult {
    let folder = Scratch::new()?;
    let shown = |home: &Home| {
        let trusted = home.certificates.authority().der().to_vec();
        (trusted, std::fs::read(folder.kept("home.crt")))
    };
    let mut home = Home::start(&folder, None, &HOME, UNIX_EPOCH)?;
    let (authority, first) = shown(&home);
    let first = first?;
    // It does not make another one with every look.
    home.look(UNIX_EPOCH + DAY);
    assert_eq!(shown(&home).1?, first);
    // The date is right now.
    home.look(SystemTime::now());
    home.open(&authority, "hub.local").await?.works().await?;
    // And it was wrong the other way.
    home.look(SystemTime::now() + 20_000 * DAY);
    home.look(SystemTime::now());
    home.open(&authority, "hub.local").await?.works().await?;
    // The date is lost and found once more: nothing is made anew for that.
    let (_, before) = shown(&home);
    let before = before?;
    drop(home);
    let mut home = Home::start(&folder, None, &HOME, SystemTime::now())?;
    home.look(SystemTime::now());
    assert_eq!(shown(&home).1?, before);
    assert_eq!(home.said(), [""; 0]);
    Ok(())
}

/// A device that remembers the certificate goes on after a power cut, also while the
/// hub does not know the date yet.
#[tokio::test]
async fn a_hub_that_has_lost_the_date_keeps_the_certificate_it_has() -> TestResult {
    let (folder, new) = (Scratch::new()?, Scratch::new()?);
    drop(Home::start(&folder, None, &HOME, SystemTime::now())?);
    let before = std::fs::read(folder.kept("home.crt"))?;
    drop(Home::start(&folder, None, &HOME, UNIX_EPOCH)?);
    assert_eq!(std::fs::read(folder.kept("home.crt"))?, before);
    // Without one it takes the first day on which there was a hub like this, and as
    // long as a phone takes: it may never hear the date.
    drop(Home::start(&new, None, &HOME, UNIX_EPOCH)?);
    let made = std::fs::read(new.kept("home.crt"))?;
    let (_, made) = x509_parser::pem::parse_x509_pem(&made)?;
    assert_eq!(days(&made.contents)?, [20_787, 20_787 + 824]);
    Ok(())
}

/// After a power cut the hub is often there before its router, and has no address yet.
#[tokio::test]
async fn an_address_that_is_missing_for_a_while_changes_nothing() -> TestResult {
    let folder = Scratch::new()?;
    let now = SystemTime::now();
    let mut home = Home::start(&folder, None, &HOME, now)?;
    let before = home.open_own("192.168.1.20").await?.shown()?;
    let all = home.names.clone();
    home.names.truncate(1);
    home.look(now);
    assert_eq!(home.open_own("hub.local").await?.shown()?, before);
    home.names = all;
    home.look(now);
    assert_eq!(home.open_own("192.168.1.20").await?.shown()?, before);
    drop(home);
    let home = Home::start(&folder, None, &HOME[..1], now)?;
    assert_eq!(home.open_own("hub.local").await?.shown()?, before);
    Ok(())
}

/// The household has done what the log says when the key of the authority is gone.
#[tokio::test]
async fn a_new_authority_signs_a_new_certificate() -> TestResult {
    let folder = Scratch::new()?;
    let now = SystemTime::now();
    drop(Home::start(&folder, None, &HOME, now)?);
    for name in ["authority.key", "authority.crt"] {
        std::fs::remove_file(folder.kept(name))?;
    }
    let home = Home::start(&folder, None, &HOME, now)?;
    home.open_own("hub.local").await?.works().await
}

/// Somebody else has a copy of the folder. After the steps for that in
/// docs/devices/https.md nothing in it counts, nor does the key of the hub itself.
#[tokio::test]
async fn after_the_steps_for_a_lost_folder_every_key_is_another_one() -> TestResult {
    let folder = Scratch::new()?;
    let mut keys = Vec::new();
    for is_after in [false, true] {
        if is_after {
            let page = include_str!("../../../../docs/devices/https.md");
            let steps = page.split_once("### When somebody else may have the key");
            let mut lines = steps.ok_or("no steps")?.1.lines().map(str::trim);
            let line = lines.find_map(|line| line.strip_prefix("sudo rm "));
            for path in line.ok_or("nothing is deleted")?.split(' ') {
                if let Some(path) = path.strip_prefix("/var/lib/cave-home/") {
                    let path = folder.path().join(path);
                    std::fs::remove_file(&path).or_else(|_| std::fs::remove_dir_all(&path))?;
                }
            }
        }
        let home = Home::start(&folder, None, &HOME, SystemTime::now())?;
        keys.push(key_in(home.certificates.authority().der())?);
        keys.push(key_in(&home.open_own("hub.local").await?.shown()?)?);
    }
    let (before, after) = keys.split_at(2);
    assert!(before.iter().all(|key| !after.contains(key)));
    Ok(())
}

/// The authority was made for a home that had another name then.
#[tokio::test]
async fn a_name_that_the_phones_would_not_take_is_left_out_and_told_once() -> TestResult {
    let folder = Scratch::new()?;
    drop(Home::start(&folder, None, &HOME, today())?);
    let now = SystemTime::now();
    let called = ["hub.local", "home.example.org", "203.0.113.4"];
    let mut home = Home::start(&folder, None, &called, now)?;
    home.look(now);
    let said = home.said();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].contains("`home.example.org` or `203.0.113.4`"),
        "{said:?}"
    );
    home.open_own("hub.local").await?.works().await?;

    // Behind the name that somebody has written there is a proxy with a certificate of
    // its own.
    home.written.push("home.example.org".parse()?);
    home.names.push("203.0.113.5".parse()?);
    home.look(now);
    let said = home.said().concat();
    assert!(said.contains("203.0.113.5"), "{said}");
    assert!(!said.contains("home.example.org"), "{said}");
    home.names = home.written.clone();
    home.look(now);
    assert_eq!(home.said(), [""; 0]);
    Ok(())
}
