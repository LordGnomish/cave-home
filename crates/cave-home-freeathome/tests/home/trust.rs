// SPDX-License-Identifier: Apache-2.0
//! Signing in, and the certificate of the access point.

use crate::point::{AccessPoint, Line, PASSWORD, USER};
use crate::support::{House, Scratch, TestResult, config, quick, within};
use cave_home_freeathome::home::FILE_NAME;
use cave_home_freeathome::{Credentials, FreeAtHome, FreeAtHomeStatus, Pace};
use cave_home_hub::{Home, HomeConfig};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

#[tokio::test]
async fn a_wrong_password_is_said() -> TestResult {
    let mut house = House::start().await?;
    house.free_at_home.stop().await;
    let mut config = config(&house.point, house.folder.path(), quick());
    config.credentials = Credentials::new(USER, "another-word");
    house.free_at_home = FreeAtHome::start(&config, &house.home)?;
    house.until_it_is(FreeAtHomeStatus::NotSignedIn).await?;
    assert_eq!(house.state("light.kitchen_ceiling"), "unavailable");
    house.stop().await
}

/// Somebody takes the access away and gives it back.
#[tokio::test]
async fn a_name_that_is_not_known_any_more() -> TestResult {
    let mut house = House::start().await?;
    house.point.behave(|manners| manners.forgets_users = true);
    house.point.comes_back().await?;
    house.until_it_is(FreeAtHomeStatus::NotSignedIn).await?;
    let before = house.point.signed().len();
    tokio::time::sleep(Duration::from_millis(500)).await;
    // Not more often than the longest pause.
    assert!(house.point.signed().len() - before <= 3);
    house.point.behave(|manners| manners.forgets_users = false);
    house.until_it_is(FreeAtHomeStatus::Connected).await?;
    house.until_state("light.kitchen_ceiling", "on").await?;
    house.stop().await
}

/// The certificate of the first connection is remembered, and whoever comes
/// with another one learns neither the name nor the password.
#[tokio::test]
async fn another_access_point_is_not_the_one_of_the_home() -> TestResult {
    let house = House::start().await?;
    let first = house.free_at_home.certificate().ok_or("no certificate")?;
    let path = house.folder.path().join(FILE_NAME);
    let stored: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    assert_eq!(stored, json!({ "certificate": first.to_string() }));
    assert_eq!(
        std::fs::metadata(&path)?.permissions().mode() & 0o777,
        0o600
    );

    let House {
        mut point,
        home,
        free_at_home,
        folder,
    } = house;
    free_at_home.stop().await;
    point.is_replaced().await?;
    let signed = point.signed().len();
    let free_at_home = FreeAtHome::start(&config(&point, folder.path(), quick()), &home)?;
    let mut house = House {
        point,
        home,
        free_at_home,
        folder,
    };
    house
        .until_it_is(FreeAtHomeStatus::OtherAccessPoint)
        .await?;
    assert_eq!(house.point.signed().len(), signed);
    let found = house.free_at_home.certificate().ok_or("no certificate")?;
    assert_ne!(found, first);

    // A person says that it is the right one.
    house.free_at_home.stop().await;
    let mut settings = config(&house.point, house.folder.path(), quick());
    settings.certificate = Some(found);
    house.free_at_home = FreeAtHome::start(&settings, &house.home)?;
    house.until_it_is(FreeAtHomeStatus::Connected).await?;
    let stored: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    assert_eq!(stored, json!({ "certificate": found.to_string() }));
    house.stop().await
}

/// It changes while the home is connected.
#[tokio::test]
async fn an_access_point_that_is_replaced_is_noticed() -> TestResult {
    let mut house = House::start().await?;
    let signed = house.point.signed().len();
    house.point.is_replaced().await?;
    house
        .until_it_is(FreeAtHomeStatus::OtherAccessPoint)
        .await?;
    assert_eq!(house.point.signed().len(), signed);
    house.stop().await
}

/// Somebody has typed the address of another device first. It is not
/// remembered, because it has not taken the name and the password.
#[tokio::test]
async fn only_an_access_point_that_signs_us_in_is_remembered() -> TestResult {
    let mut point = AccessPoint::start().await?;
    point.behave(|manners| manners.forgets_users = true);
    let folder = Scratch::new()?;
    let data_dir = folder.path().to_owned();
    let home = Home::start(HomeConfig { data_dir })?;
    let free_at_home = FreeAtHome::start(&config(&point, folder.path(), quick()), &home)?;
    let mut house = House {
        home,
        free_at_home,
        folder,
        point: AccessPoint::start().await?,
    };
    house.until_it_is(FreeAtHomeStatus::NotSignedIn).await?;
    assert!(!house.folder.path().join(FILE_NAME).exists());
    point.is_replaced().await?;
    point.behave(|manners| manners.forgets_users = false);
    house.point = point;
    house.until_it_is(FreeAtHomeStatus::Connected).await?;
    house.stop().await
}

/// The file about the access point is damaged: nobody signs in anywhere.
#[tokio::test]
async fn a_damaged_file_is_said_at_the_start() -> TestResult {
    let point = AccessPoint::start().await?;
    let folder = Scratch::new()?;
    let data_dir = folder.path().to_owned();
    let home = Home::start(HomeConfig { data_dir })?;
    for text in ["", "{}", r#"{ "certificate": "12" }"#] {
        std::fs::write(folder.path().join(FILE_NAME), text)?;
        let started = FreeAtHome::start(&config(&point, folder.path(), quick()), &home);
        let error = started.err().ok_or("it has started")?.to_string();
        assert!(
            error.contains(FILE_NAME) && error.contains("delete it"),
            "{error}"
        );
    }
    // It is there and cannot be read.
    std::fs::remove_file(folder.path().join(FILE_NAME))?;
    std::fs::create_dir(folder.path().join(FILE_NAME))?;
    let started = FreeAtHome::start(&config(&point, folder.path(), quick()), &home);
    assert!(started.is_err());
    assert_eq!(point.signed(), Vec::<String>::new());
    let mut settings = config(&point, folder.path(), quick());
    std::fs::remove_dir(folder.path().join(FILE_NAME))?;
    settings.address = "no address".to_owned();
    assert!(FreeAtHome::start(&settings, &home).is_err());
    within(home.stop()).await??;
    Ok(())
}

#[tokio::test]
async fn nobody_reads_the_password_in_the_settings() -> TestResult {
    let house = House::start().await?;
    let settings = config(&house.point, house.folder.path(), quick());
    let text = format!("{settings:?} {:?}", house.free_at_home);
    assert!(text.contains(USER) && !text.contains(PASSWORD), "{text}");
    // Also if somebody has typed it in front of the address.
    let mut settings = settings;
    settings.address = format!("https://{USER}:{PASSWORD}@192.0.2.10");
    let refused = FreeAtHome::start(&settings, &house.home);
    let refused = refused.err().ok_or("it has started")?;
    let text = format!("{refused} {refused:?} {settings:?}");
    assert!(text.contains("192.0.2.10"), "{text}");
    assert!(text.contains("settings of their own"), "{text}");
    assert!(!text.contains(PASSWORD), "{text}");
    house.stop().await
}

/// A password does not become right by trying it often.
#[tokio::test]
async fn a_refused_password_is_not_tried_again_soon() -> TestResult {
    let mut house = House::start().await?;
    house.free_at_home.stop().await;
    let pace = Pace {
        longest_pause: Duration::from_secs(60),
        ..quick()
    };
    let mut config = config(&house.point, house.folder.path(), pace);
    config.credentials = Credentials::new(USER, "another-word");
    house.free_at_home = FreeAtHome::start(&config, &house.home)?;
    house.until_it_is(FreeAtHomeStatus::NotSignedIn).await?;
    let before = house.point.signed().len();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(house.point.signed().len(), before);
    house.stop().await
}

/// Another device was at the address, and now nobody is.
#[tokio::test]
async fn nobody_at_the_address_is_not_another_access_point() -> TestResult {
    let mut house = House::start().await?;
    house.point.is_replaced().await?;
    house
        .until_it_is(FreeAtHomeStatus::OtherAccessPoint)
        .await?;
    let found = house.free_at_home.certificate();
    house.point.goes_away().await;
    house.until_it_is(FreeAtHomeStatus::Away).await?;
    // A person can still say that it was the right one.
    assert_eq!(house.free_at_home.certificate(), found);
    house.stop().await
}

/// Reads along with everything that the libraries write into the log.
struct Reader {
    lines: AtomicUsize,
    found: Mutex<Option<String>>,
}

static READER: Reader = Reader {
    lines: AtomicUsize::new(0),
    found: Mutex::new(None),
};

impl log::Log for Reader {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        self.lines.fetch_add(1, Ordering::Relaxed);
        let text = record.args().to_string();
        let encoded = Credentials::new(USER, PASSWORD).basic_auth_header_value();
        if text.contains(PASSWORD) || text.contains(&encoded) {
            *self.found.lock() = Some(text);
        }
    }

    fn flush(&self) {}
}

#[tokio::test]
async fn nobody_reads_the_password_in_the_log() -> TestResult {
    log::set_logger(&READER)?;
    log::set_max_level(log::LevelFilter::Trace);
    let house = House::start().await?;
    house
        .call("light.turn_off", "light.kitchen_ceiling", Value::Null)
        .await?;
    house.until_heard().await?;
    house.stop().await?;
    log::set_max_level(log::LevelFilter::Off);
    assert!(READER.lines.load(Ordering::Relaxed) > 0);
    assert_eq!(*READER.found.lock(), None);
    Ok(())
}

/// Whichever attempt it was that succeeded: every connection shows its
/// certificate, and the access point is remembered.
#[tokio::test]
async fn every_connection_shows_its_certificate() -> TestResult {
    for (line, is_refused) in [
        (Line::Usual, true),
        (Line::Usual, false),
        (Line::HangsUp, true),
        (Line::HangsUp, false),
    ] {
        let point = AccessPoint::start().await?;
        point.behave(|manners| {
            manners.line = line;
            manners.forgets_users = is_refused;
            manners.configuration = Some((503, String::new()));
        });
        let folder = Scratch::new()?;
        let data_dir = folder.path().to_owned();
        let home = Home::start(HomeConfig { data_dir })?;
        let free_at_home = FreeAtHome::start(&config(&point, folder.path(), quick()), &home)?;
        let mut house = House {
            point,
            home,
            free_at_home,
            folder,
        };
        let status = if is_refused {
            FreeAtHomeStatus::NotSignedIn
        } else {
            FreeAtHomeStatus::Away
        };
        house.until_it_is(status).await?;
        house.point.behave(|manners| {
            manners.forgets_users = false;
            manners.configuration = None;
        });
        house.until_it_is(FreeAtHomeStatus::Connected).await?;
        let stored = std::fs::read(house.folder.path().join(FILE_NAME))?;
        let stored: Value = serde_json::from_slice(&stored)?;
        let found = house.free_at_home.certificate().ok_or("no certificate")?;
        assert_eq!(stored, json!({ "certificate": found.to_string() }));
        house.point.goes_away().await;
        let signed = house.point.signed().len();
        house.point.is_replaced().await?;
        house
            .until_it_is(FreeAtHomeStatus::OtherAccessPoint)
            .await?;
        assert_eq!(house.point.signed().len(), signed);
        house.stop().await?;
    }
    Ok(())
}

/// Somebody has changed the password in the app. The connection that is open stays
/// open, and the next question is not answered any more.
#[tokio::test]
async fn a_password_that_was_changed_is_said_at_once() -> TestResult {
    let pace = Pace {
        longest_pause: Duration::from_secs(120),
        ..quick()
    };
    let house = House::with(AccessPoint::start().await?, pace).await?;
    house.point.behave(|manners| manners.forgets_users = true);
    let lamp = "light.kitchen_ceiling";
    house.refused("light.turn_off", lamp, Value::Null).await?;
    house.until_it_is(FreeAtHomeStatus::NotSignedIn).await?;
    assert_eq!(house.state(lamp), "unavailable");
    house.stop().await
}
