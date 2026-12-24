// SPDX-License-Identifier: Apache-2.0
//! The certificate a household brings.

use crate::support::{DAY, Giver, Home, Scratch, TestResult, write};
use cave_home_tls::{Files, Pair};
use rcgen::KeyPair;
use std::time::SystemTime;

const HOME: [&str; 1] = ["hub.local"];
const DOMAIN: &str = "home.example.org";

#[tokio::test]
async fn it_is_shown_and_a_new_one_is_taken_without_a_restart() -> TestResult {
    let (folder, giver) = (Scratch::new()?, Giver::new()?);
    let now = SystemTime::now();
    let first = giver.give(&[DOMAIN, "*.home.example.org"], now + 40 * DAY)?;
    let files = write(&folder, &first)?;
    let mut home = Home::start(&folder, Some(&files), &HOME, now)?;
    let said = home.said();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("fullchain.pem"), "{said:?}");
    assert!(home.certificates.is_of_the_household());
    let names = home.certificates.names_of_the_household();
    assert!(names.contains(&DOMAIN.parse()?), "{names:?}");
    let mut open = home.open(giver.der(), DOMAIN).await?;
    home.look(now);
    assert!(home.certificates.is_of_the_household());

    write(&folder, &giver.give(&[DOMAIN], now + 80 * DAY)?)?;
    home.look(now);
    let after = home.open(giver.der(), DOMAIN).await?.shown()?;
    assert_ne!(after, open.shown()?);
    // Whoever is connected notices nothing.
    open.works().await?;
    home.look(now);
    assert_eq!(home.said().len(), 1);
    Ok(())
}

/// A device has been set up with the certificate of the authority, and a phone opens
/// the address of the hub. Both find what they know, whatever the household brings.
#[tokio::test]
async fn whoever_asks_for_another_name_is_shown_the_one_of_the_home() -> TestResult {
    let (folder, giver) = (Scratch::new()?, Giver::new()?);
    let now = SystemTime::now();
    let called = ["hub.local", "192.168.1.20", DOMAIN];
    let files = write(&folder, &giver.give(&[DOMAIN], now + 40 * DAY)?)?;
    let mut home = Home::start(&folder, Some(&files), &called, now)?;
    for name in ["hub.local", "192.168.1.20"] {
        home.open_own(name).await?.works().await?;
    }
    // Both are for this one, and every phone knows that of the household.
    home.open(giver.der(), DOMAIN).await?.works().await?;

    // The router gives the hub another address.
    home.names.push("192.168.1.21".parse()?);
    home.look(now);
    home.open_own("192.168.1.21").await?.works().await?;
    home.open(giver.der(), DOMAIN).await?.works().await?;

    // One can be for an address as well.
    write(
        &folder,
        &giver.give(&[DOMAIN, "192.168.1.20"], now + 50 * DAY)?,
    )?;
    home.look(now);
    home.open(giver.der(), "192.168.1.20")
        .await?
        .works()
        .await?;
    home.open_own("hub.local").await?.works().await?;
    Ok(())
}

/// Somebody has made one by hand, with a name only where no browser looks. The log says
/// that it is shown, and a device can be set up with it all the same.
#[tokio::test]
async fn one_that_names_nobody_is_shown_to_whoever_asks() -> TestResult {
    let (folder, giver) = (Scratch::new()?, Giver::new()?);
    let now = SystemTime::now();
    let files = write(&folder, &giver.give(&[], now + 40 * DAY)?)?;
    let home = Home::start(&folder, Some(&files), &HOME, now)?;
    assert!(home.certificates.is_of_the_household());
    for name in [DOMAIN, "hub.local", "192.168.1.20"] {
        let refused = home.open(giver.der(), name).await.err().ok_or("taken")?;
        // Another one would be from somebody that this phone does not know.
        let refused = refused.to_string();
        assert!(refused.contains("not valid for name"), "{refused}");
    }
    Ok(())
}

/// The two files are written one after the other.
#[tokio::test]
async fn half_a_renewal_is_waited_out() -> TestResult {
    let (folder, giver) = (Scratch::new()?, Giver::new()?);
    let now = SystemTime::now();
    let first = giver.give(&[DOMAIN], now + 40 * DAY)?;
    let next = giver.give(&[DOMAIN], now + 80 * DAY)?;
    let files = write(&folder, &first)?;
    let mut home = Home::start(&folder, Some(&files), &HOME, now)?;
    home.said();
    let before = home.open(giver.der(), DOMAIN).await?.shown()?;

    std::fs::write(&files.certificate, &next[0])?;
    home.look(now);
    assert_eq!(home.said(), [""; 0]);
    assert_eq!(home.open(giver.der(), DOMAIN).await?.shown()?, before);
    // It stays like that: now somebody has to know, once.
    home.look(now);
    home.look(now);
    let said = home.said();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("does not belong to"), "{said:?}");
    assert!(said[0].contains("goes on with the one from before"));
    assert_eq!(home.open(giver.der(), DOMAIN).await?.shown()?, before);

    std::fs::write(&files.key, &next[1])?;
    home.look(now);
    assert_ne!(home.open(giver.der(), DOMAIN).await?.shown()?, before);
    assert_eq!(home.said().len(), 1);
    Ok(())
}

#[tokio::test]
async fn one_that_has_ended_makes_room_for_that_of_the_home() -> TestResult {
    let (folder, giver) = (Scratch::new()?, Giver::new()?);
    // It is the last day of the story now, so that a phone takes what is shown then.
    let now = SystemTime::now() - 21 * DAY;
    let files = write(&folder, &giver.give(&[DOMAIN], now + 20 * DAY)?)?;
    let mut home = Home::start(&folder, Some(&files), &HOME, now)?;
    assert!(!home.said().concat().contains("renew"));
    home.look(now + 7 * DAY);
    let said = home.said();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].ends_with("it is time to renew it"), "{said:?}");

    for _ in 0..3 {
        home.look(now + 21 * DAY);
    }
    let said = home.said();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains(" ended on "), "{said:?}");
    assert!(said[0].contains("a certificate of its own"), "{said:?}");
    assert!(!home.certificates.is_of_the_household());
    home.open_own("hub.local").await?.works().await?;

    write(&folder, &giver.give(&[DOMAIN], now + 100 * DAY)?)?;
    home.look(now + 21 * DAY);
    assert!(home.certificates.is_of_the_household());
    home.open(giver.der(), DOMAIN).await?.works().await?;
    Ok(())
}

/// Whatever is wrong with them, the home starts, and one sentence names the file.
#[tokio::test]
async fn a_home_starts_whatever_the_files_are() -> TestResult {
    let (folder, giver) = (Scratch::new()?, Giver::new()?);
    let now = SystemTime::now();
    let [certificate, key] = giver.give(&[DOMAIN], now + 40 * DAY)?;
    let other_key = KeyPair::generate()?.serialize_pem();
    let locked = "-----BEGIN ENCRYPTED PRIVATE KEY-----\nAAAA\n-----END ENCRYPTED PRIVATE KEY-----";
    let old = giver.give(&[DOMAIN], now - DAY)?;
    for (certificate, key, expected) in [
        ("", &*key, "there is no certificate in `<certificate>`"),
        (&*key, &key, "there is no certificate in `<certificate>`"),
        (&certificate, "", "there is no key in `<key>`"),
        (&certificate, &certificate, "there is no key in `<key>`"),
        (&certificate, locked, "the key in `<key>` is locked"),
        (
            &certificate,
            &other_key,
            "the key in `<key>` does not belong to the certificate in `<certificate>`",
        ),
        (&old[0], &old[1], "the certificate in `<certificate>` ended"),
        (
            "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----",
            &key,
            "the certificate in `<certificate>` cannot be used",
        ),
    ] {
        let files = write(&folder, &[certificate.to_owned(), key.to_owned()])?;
        let mut home = Home::start(&folder, Some(&files), &HOME, now)?;
        let said = home.said();
        let expected = expected
            .replace("<certificate>", &files.certificate.display().to_string())
            .replace("<key>", &files.key.display().to_string());
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].starts_with(&expected), "{said:?}\n{expected}");
        // Nothing of the key is in it.
        let mut lines = key.lines().filter(|line| !line.starts_with("-----"));
        assert!(lines.all(|line| !said[0].contains(line)), "{said:?}");
        home.open_own("hub.local").await?.works().await?;
    }
    Ok(())
}

#[tokio::test]
async fn files_that_are_not_there_or_are_none_are_told() -> TestResult {
    let folder = Scratch::new()?;
    for name in ["nothing.pem", ""] {
        let files = Files {
            certificate: folder.path().join(name),
            key: folder.path().join("privkey.pem"),
        };
        let mut home = Home::start(&folder, Some(&files), &HOME, SystemTime::now())?;
        let said = home.said();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].contains("cannot be read"), "{said:?}");
        home.open_own("hub.local").await?.works().await?;
    }
    Ok(())
}

#[test]
fn nothing_shows_the_key() -> TestResult {
    let (folder, giver) = (Scratch::new()?, Giver::new()?);
    let files = write(&folder, &giver.give(&[DOMAIN], SystemTime::now() + DAY)?)?;
    let shown = format!("{:?}", Pair::read(&files)?);
    assert!(shown.contains(DOMAIN), "{shown}");
    assert!(shown.len() < 400, "{shown}");
    Ok(())
}
