// SPDX-License-Identifier: Apache-2.0
//! Signing in, and the certificate of the access point.

use crate::point::{AccessPoint, PASSWORD, USER};
use crate::support::{House, Scratch, TestResult, config, quick, within};
use cave_home_freeathome::home::FILE_NAME;
use cave_home_freeathome::{Credentials, FreeAtHome, FreeAtHomeStatus};
use cave_home_hub::{Home, HomeConfig};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt as _;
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
    house.stop().await
}
