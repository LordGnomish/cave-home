// SPDX-License-Identifier: Apache-2.0
//! The token, and the certificate of the box.

use crate::devices::{AWNING, as_awning, awning};
use crate::support::{House, Scratch, TestError, TestResult, config, home_in, quick, within};
use crate::tahoma::{TOKEN, Tahoma};
use cave_home_cover::somfy::{FILE_NAME, Somfy, SomfyError, SomfyStatus, Token};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

const ID: &str = "cover.terrace_awning";

/// The box answers a wrong token with the token itself, and nobody is to read
/// that. It is asked again after a long pause and not after a short one.
#[tokio::test]
async fn a_token_that_is_no_longer_good_is_said() -> TestResult {
    let house = House::set_up(vec![awning()], |config| {
        config.pace.refused_pause = Duration::from_secs(1);
    })
    .await?;
    house.tahoma.behave(|manners| manners.forgets_token = true);
    house.until_it_is(SomfyStatus::NotSignedIn).await?;
    house.until_state(ID, "unavailable").await?;
    let before = house.tahoma.signed();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(house.tahoma.signed(), before);
    house.tahoma.behave(|manners| manners.forgets_token = false);
    house.until_state(ID, "open").await?;
    house.stop().await
}

/// A box that has just started can refuse a good token for a while. It is tried
/// again soon, and nobody is told to make a new one.
#[tokio::test]
async fn a_token_that_was_good_is_tried_again_soon() -> TestResult {
    let mut house = House::set_up(vec![awning()], |config| {
        config.pace.refused_patience = Duration::from_secs(3600);
        config.pace.refused_pause = Duration::from_secs(3600);
    })
    .await?;
    house.tahoma.behave(|manners| manners.forgets_token = true);
    house.until_it_is(SomfyStatus::NotYet).await?;
    house.until_state(ID, "unavailable").await?;
    let before = house.tahoma.signed();
    house
        .until("it was tried again", || house.tahoma.signed() > before + 2)
        .await?;
    assert_eq!(house.somfy.status(), SomfyStatus::NotYet);
    let said = SomfyStatus::NotYet.message().unwrap_or_default();
    assert!(said.contains("tries it again"), "{said}");
    house.tahoma.behave(|manners| manners.forgets_token = false);
    house.until_state(ID, "open").await?;
    // The home has started anew as well.
    house.tahoma.behave(|manners| manners.forgets_token = true);
    house.somfy.stop().await;
    let mut settings = config(&house.tahoma, &house.folder, quick())?;
    settings.pace.refused_patience = Duration::from_secs(3600);
    settings.pace.refused_pause = Duration::from_secs(3600);
    house.somfy = Somfy::start(&settings, &house.home)?;
    house.until_it_is(SomfyStatus::NotYet).await?;
    house.tahoma.behave(|manners| manners.forgets_token = false);
    house.until_state(ID, "open").await?;
    house.stop().await
}

/// One that this box has never taken is wrong, and somebody is told at once.
#[tokio::test]
async fn a_token_that_was_never_good_is_wrong() -> TestResult {
    let tahoma = Tahoma::start(vec![awning()]).await?;
    tahoma.behave(|manners| manners.forgets_token = true);
    let folder = Scratch::new()?;
    let home = home_in(&folder)?;
    let mut settings = config(&tahoma, &folder, quick())?;
    settings.pace.refused_patience = Duration::from_secs(3600);
    let somfy = Somfy::start(&settings, &home)?;
    let house = House {
        tahoma,
        home,
        somfy,
        folder,
    };
    house.until_it_is(SomfyStatus::NotSignedIn).await?;
    house.stop().await
}

/// The certificate of the first connection is remembered, and whoever comes
/// with another one does not learn the token.
#[tokio::test]
async fn another_box_gets_no_token() -> TestResult {
    let mut house = House::with(vec![awning()]).await?;
    let path = house.folder.path().join(FILE_NAME);
    let stored: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    assert_eq!(stored["certificate"].as_str().map(str::len), Some(64));
    assert_eq!(
        std::fs::metadata(&path)?.permissions().mode() & 0o777,
        0o600
    );
    let signed = house.tahoma.signed();
    house.tahoma.is_replaced().await?;
    house.until_it_is(SomfyStatus::OtherBox).await?;
    // Also after the home has started anew.
    house.somfy.stop().await;
    let settings = config(&house.tahoma, &house.folder, quick())?;
    house.somfy = Somfy::start(&settings, &house.home)?;
    house.until_it_is(SomfyStatus::OtherBox).await?;
    // It may have been asked a last time before it was replaced.
    assert!(house.tahoma.signed() <= signed + 1);
    // A person says that it is the right one.
    house.somfy.stop().await;
    std::fs::remove_file(&path)?;
    house.somfy = Somfy::start(&settings, &house.home)?;
    house.until_state(ID, "open").await?;
    let now: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    assert_ne!(now, stored);
    house.stop().await
}

/// Most begin without a word about their devices and write it later, and some
/// give a device its name while the home runs. Both are remembered.
#[tokio::test]
async fn a_name_that_comes_later_is_remembered_as_well() -> TestResult {
    let mut house = House::with(vec![awning()]).await?;
    let path = house.folder.path().join(FILE_NAME);
    let names = || -> Result<Value, TestError> {
        let stored: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        Ok(stored["names"].clone())
    };
    assert_eq!(names()?, json!({}));
    house.somfy.stop().await;
    let mut settings = config(&house.tahoma, &house.folder, quick())?;
    as_awning(&mut settings, "Terrace awning");
    as_awning(&mut settings, "Balcony");
    house.somfy = Somfy::start(&settings, &house.home)?;
    house.until_state(ID, "open").await?;
    assert_eq!(names()?, json!({ AWNING: "Terrace awning" }));
    let mut renamed = awning();
    renamed["label"] = json!("Balcony");
    house.tahoma.has(vec![renamed]);
    house
        .tahoma
        .happens(&json!({ "name": "DeviceUpdatedEvent" }));
    let expected = json!({ AWNING: "Balcony" });
    house
        .until("it is in the file", || {
            names().is_ok_and(|names| names == expected)
        })
        .await?;
    house.stop().await
}

/// Somebody has typed the address of a printer. It gets no token, and is not
/// remembered as the box of this home.
#[tokio::test]
async fn something_else_gets_no_token() -> TestResult {
    let tahoma = Tahoma::start(vec![]).await?;
    tahoma.behave(|manners| manners.says = Some(("", 200, "<html>a printer".to_owned())));
    let folder = Scratch::new()?;
    let home = home_in(&folder)?;
    let somfy = Somfy::start(&config(&tahoma, &folder, quick())?, &home)?;
    let house = House {
        tahoma,
        home,
        somfy,
        folder,
    };
    house.until_it_is(SomfyStatus::NoBox).await?;
    house
        .until("it was asked again", || house.tahoma.asked("") > 2)
        .await?;
    assert_eq!(house.tahoma.signed(), 0);
    assert!(!house.folder.path().join(FILE_NAME).exists());
    house.stop().await
}

#[tokio::test]
async fn what_cannot_be_read_is_said_at_the_start() -> TestResult {
    let tahoma = Tahoma::start(vec![]).await?;
    let folder = Scratch::new()?;
    let home = home_in(&folder)?;
    let settings = config(&tahoma, &folder, quick())?;
    for text in ["", "{}", r#"{ "certificate": "12" }"#] {
        std::fs::write(folder.path().join(FILE_NAME), text)?;
        let error = Somfy::start(&settings, &home).err().ok_or("it runs")?;
        assert!(matches!(error, SomfyError::Stored { .. }), "{error}");
        assert!(error.to_string().contains("delete it"), "{error}");
    }
    std::fs::remove_file(folder.path().join(FILE_NAME))?;
    let mut odd = settings;
    odd.host = "me@example.com/x".to_owned();
    let error = Somfy::start(&odd, &home).err().ok_or("it runs")?;
    assert!(matches!(error, SomfyError::Address(_)), "{error}");
    assert_eq!(tahoma.asked(""), 0);
    within(home.stop()).await??;
    Ok(())
}

#[tokio::test]
async fn nobody_reads_the_token_in_the_settings() -> TestResult {
    let token = Token::new(TOKEN).ok_or("no token")?;
    let config = cave_home_cover::somfy::SomfyConfig::new("192.0.2.30", token, "/x");
    assert!(!format!("{config:?}").contains(TOKEN));
    Ok(())
}
