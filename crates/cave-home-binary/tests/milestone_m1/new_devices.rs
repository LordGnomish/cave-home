// SPDX-License-Identifier: Apache-2.0
//! Somebody opens the page about what the home has found.

use crate::browser::Phone;
use crate::program::Program;
use crate::scratch::Scratch;
use crate::support::{TestError, TestResult, within};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;
use tokio::time::sleep;

/// What was found before the start. It is in the list for ten minutes more, and
/// nothing in this test introduces itself.
const FOUND: &str = r#"{"version": 1, "found": [{"id": "wled:02005eaa0001", "kind": "wled",
    "name": "Shelf", "model": null, "unique_id": "02005eaa0001",
    "place": {"network": ["192.0.2.32:80"]}, "ids": ["mac:02005eaa0001"]}]}"#;

/// The page about new devices of a home with these settings, as soon as it says
/// `expected`. The finder writes down within seconds what the home has.
async fn page_with(settings: &str, expected: &str) -> Result<String, TestError> {
    let folder = Scratch::new()?;
    fs::set_permissions(folder.path(), fs::Permissions::from_mode(0o700))?;
    fs::write(folder.path().join("found-devices.json"), FOUND)?;
    fs::write(folder.path().join("configuration.yaml"), settings)?;
    let home = Program::run(folder.path(), &[]).await?;
    let mut phone = Phone::new(home.page()?);
    phone.sign_in(&home.for_people()?).await?;
    assert!(phone.home().await?.contains("href=\"/new-devices\""));
    let page = within(expected, async {
        loop {
            let page = phone.open("/new-devices").await?;
            assert_eq!(page.status, 200);
            if page.body.contains(expected) {
                break Ok::<_, TestError>(page);
            }
            sleep(Duration::from_millis(200)).await;
        }
    });
    let page = page.await??;
    home.stop().await?;
    Ok(page.body)
}

#[tokio::test]
async fn the_page_shows_what_the_home_has_found() -> TestResult {
    let page = page_with("finder: {interfaces: [lo, lo0]}\n", "Shelf").await?;
    assert!(page.contains("LED strip"), "{page}");
    // One that is in the settings is no news.
    let settings = "finder: {interfaces: [lo, lo0]}\nwled: 192.0.2.32\n";
    let page = page_with(settings, "nothing new at home").await?;
    assert!(!page.contains("Shelf"), "{page}");
    Ok(())
}

#[tokio::test]
async fn a_home_that_does_not_look_says_so() -> TestResult {
    let page = page_with("finder: false\n", "does not look for new devices").await?;
    assert!(!page.contains("Shelf"), "{page}");
    Ok(())
}
