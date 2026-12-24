// SPDX-License-Identifier: Apache-2.0
//! A household that has chosen its names and its passwords itself.

use crate::browser::Phone;
use crate::program::Program;
use crate::scratch::Scratch;
use crate::support::TestResult;
use crate::tasmota::reading_lamp;
use std::fs;
use std::os::unix::fs::PermissionsExt;

/// The lamp comes from another home and has a name and a password already, and
/// the family wants one that it can keep in mind. Somebody has written both into
/// the files before the start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lamp_and_a_family_have_names_and_passwords_already() -> TestResult {
    let folder = Scratch::new()?;
    for (file, name, password) in [
        ("device-sign-in.txt", "workshop", "since.2019.in.every.lamp"),
        ("portal-sign-in.txt", "linden7", "two-Lindens-and-a-pear"),
    ] {
        let path = folder.path().join(file);
        fs::write(&path, format!("name: {name}\npassword: {password}\n"))?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    }
    let home = Program::run(folder.path(), &[]).await?;
    // The page has the name of the family in its field, and that of the devices
    // where it says how to add the first one.
    let mut phone = Phone::new(home.page()?);
    let entrance = phone.open("/sign-in").await?.body;
    assert!(entrance.contains("value=\"linden7\""), "{entrance}");
    phone.sign_in(&home.for_people()?).await?;
    let page = phone.home().await?;
    assert!(page.contains(">workshop<"), "{page}");

    // The log names the same one, which is what a person enters.
    let access = home.for_devices()?;
    assert_eq!(access.sign_in.name, "workshop");
    let mut page = phone.leave_open().await?;
    let _lamp = reading_lamp().plug_in(&access).await?;
    phone.sees(&mut page, "Reading lamp", "Off").await?;
    for line in home.stop().await? {
        assert!(
            !line.contains("2019") && !line.contains("Lindens"),
            "{line}"
        );
    }
    Ok(())
}
