// SPDX-License-Identifier: Apache-2.0
//! The console is known by its certificate.

use crate::console::{Console, Identity, NETWORK};
use crate::house::{House, config, fingerprint, things};
use crate::support::{Scratch, TestError, TestResult, until, until_it_is, within};
use cave_home_unifi::home::{FILE_NAME, LineStatus, StartError, Trouble, Unifi, UnifiConfig};

const PHONE: &str = "device_tracker.mira_s_phone";

fn only_phones(config: &mut UnifiConfig) {
    config.protect = false;
    config.access = None;
}

/// Wait until the status is `Away` for this reason.
async fn is_away(unifi: &Unifi, wanted: Trouble) -> TestResult {
    within("the status", async {
        while unifi.status().network != Some(LineStatus::Away(wanted)) {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .map_err(|error| format!("{error}: {:?}", unifi.status()).into())
}

/// The hub may lose its power, so this does not wait for the end.
#[tokio::test]
async fn the_certificate_is_in_the_file_at_once() -> TestResult {
    let parts: [fn(&mut UnifiConfig); 3] = [
        only_phones,
        |config| {
            config.network = None;
            config.access = None;
        },
        |config| {
            config.network = None;
            config.protect = false;
        },
    ];
    for part in parts {
        let house = House::with(things(), part).await?;
        let file = house.scratch.path().join(FILE_NAME);
        let certificate = fingerprint(&house.console.identity).to_string();
        within("the certificate in the file", async {
            while !std::fs::read_to_string(&file).is_ok_and(|text| text.contains(&certificate)) {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await?;
        house.stop().await?;
    }
    Ok(())
}

#[tokio::test]
async fn the_first_certificate_is_remembered_and_no_other_is_accepted() -> TestResult {
    let house = House::with(things(), only_phones).await?;
    let home = house.home.clone();
    until_it_is(&home, PHONE, "home").await?;
    let first = fingerprint(&house.console.identity);
    house.unifi.stop().await;
    let file = house.scratch.path().join(FILE_NAME);
    let text = std::fs::read_to_string(&file)?;
    assert!(text.contains(&first.to_string()), "{text}");
    assert!(
        !text.contains("a-password") && !text.contains("a-secret"),
        "{text}"
    );

    // Something else answers at the address of the console.
    let (mind, _, address) = house.console.stop().await?;
    let asked = mind.asked("/").len();
    let other = Identity::new()?;
    let second = fingerprint(&other);
    let console = Console::again(mind.clone(), other, address).await?;
    let mut settings = config(&house.scratch, &console);
    only_phones(&mut settings);
    let unifi = Unifi::start(settings.clone(), &home)?;
    is_away(&unifi, Trouble::OtherCertificate(second)).await?;
    assert_eq!(mind.asked("/").len(), asked, "it was told nothing");
    unifi.stop().await;

    // The household says that it is a new console.
    std::fs::remove_file(&file)?;
    let unifi = Unifi::start(settings, &home)?;
    until_it_is(&home, PHONE, "home").await?;
    unifi.stop().await;
    assert!(std::fs::read_to_string(&file)?.contains(&second.to_string()));
    home.stop().await?;
    console.stop().await?;
    Ok(())
}

/// It changes while the home is connected.
#[tokio::test]
async fn a_console_that_comes_back_with_another_certificate_is_not_listened_to() -> TestResult {
    let house = House::with(things(), only_phones).await?;
    let home = house.home.clone();
    until_it_is(&home, PHONE, "home").await?;
    let (mind, _, address) = house.console.stop().await?;
    let other = Identity::new()?;
    let console = Console::again(mind.clone(), other.clone(), address).await?;
    is_away(&house.unifi, Trouble::OtherCertificate(fingerprint(&other))).await?;
    until(&home, "nobody knows", || {
        crate::support::state(&home, PHONE).as_deref() == Some("unavailable")
    })
    .await?;
    assert_eq!(mind.asked(NETWORK).len(), 1, "it was told nothing");
    within("the stop", house.unifi.stop()).await?;
    home.stop().await?;
    console.stop().await?;
    Ok(())
}

#[tokio::test]
async fn a_certificate_that_was_given_is_the_only_one() -> TestResult {
    let scratch = Scratch::new()?;
    let console = Console::start(things()).await?;
    let home = scratch.home()?;
    let mut settings = config(&scratch, &console);
    only_phones(&mut settings);
    settings.certificate = Some(fingerprint(&Identity::new()?));
    let unifi = Unifi::start(settings.clone(), &home)?;
    let found = fingerprint(&console.identity);
    is_away(&unifi, Trouble::OtherCertificate(found)).await?;
    unifi.stop().await;
    settings.certificate = Some(found);
    let unifi = Unifi::start(settings, &home)?;
    until_it_is(&home, PHONE, "home").await?;
    unifi.stop().await;
    // There is nothing to remember.
    let text = std::fs::read_to_string(scratch.path().join(FILE_NAME))?;
    assert!(!text.contains(&found.to_string()), "{text}");
    home.stop().await?;
    console.stop().await?;
    Ok(())
}

/// It says whom the home follows. And a hub that has lost its power in the
/// middle of writing has left something behind, which holds up nobody.
#[tokio::test]
async fn the_file_is_for_its_owner_only() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new()?;
    let console = Console::start(things()).await?;
    let file = scratch.path().join(FILE_NAME);
    std::fs::write(file.with_extension("json.new"), "{\"certificates\":")?;
    let home = scratch.home()?;
    let mut settings = config(&scratch, &console);
    only_phones(&mut settings);
    let unifi = Unifi::start(settings, &home)?;
    until_it_is(&home, PHONE, "home").await?;
    within("the stop", unifi.stop()).await?;
    let mode = std::fs::metadata(&file)?.permissions().mode();
    assert_eq!(format!("{:o}", mode & 0o777), "600");
    let left = std::fs::read_dir(scratch.path())?;
    let left: Vec<_> = left
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .collect();
    assert!(!left.iter().any(|name| name.ends_with("new")), "{left:?}");
    home.stop().await?;
    console.stop().await?;
    Ok(())
}

/// Without the file any console would be taken for the right one.
#[tokio::test]
async fn a_damaged_file_is_not_taken_for_a_new_home() -> TestResult {
    let scratch = Scratch::new()?;
    let console = Console::start(things()).await?;
    let home = scratch.home()?;
    let settings = config(&scratch, &console);
    let address = console.address.to_string();
    let wrong = format!("{{\"certificates\":{{\"{address}\":\"no fingerprint\"}}}}");
    for text in ["{\"certificates\":", &wrong] {
        std::fs::write(scratch.path().join(FILE_NAME), text)?;
        let refused = Unifi::start(settings.clone(), &home);
        assert!(matches!(refused, Err(StartError::Memory { .. })), "{text}");
    }
    assert_eq!(console.mind.asked("/"), []);
    home.stop().await?;
    console.stop().await?;
    Ok::<(), TestError>(())
}
