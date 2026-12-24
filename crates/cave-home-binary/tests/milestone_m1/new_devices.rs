// SPDX-License-Identifier: Apache-2.0
//! Somebody opens the page about what the home has found.

use crate::address::own_address;
use crate::bridge::{certificate, serve};
use crate::browser::{Phone, tiles};
use crate::light_strip::LightStrip;
use crate::program::{Program, says};
use crate::scratch::Scratch;
use crate::support::{TestError, TestResult, within};
use serde_json::json;
use std::fs;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;
use tokio::net::TcpListener;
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

/// A home that has found the device `id` of this `kind` at `address`, and somebody
/// who is signed in there.
async fn home_that_has_found(
    folder: &Path,
    kind: &str,
    id: &str,
    address: SocketAddr,
) -> Result<(Program, Phone), TestError> {
    fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
    let found = json!({"version": 1, "found": [{
        "id": format!("{kind}:{id}"), "kind": kind, "name": "Hall", "model": null,
        "unique_id": id, "place": {"network": [address]}, "ids": [format!("service:{id}")],
    }]});
    fs::write(folder.join("found-devices.json"), found.to_string())?;
    // It looks where nothing introduces itself.
    let settings = "# ours\nfinder: {interfaces: [lo, lo0]}\n";
    fs::write(folder.join("configuration.yaml"), settings)?;
    let home = Program::run(folder, &[]).await?;
    let mut phone = Phone::new(home.page()?);
    phone.sign_in(&home.for_people()?).await?;
    Ok((home, phone))
}

/// The home takes it in at once, and has it after the next start as well. What the
/// household has written stays as it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_light_strip_is_added_on_the_page() -> TestResult {
    let strip = LightStrip::plug_in().await?;
    let folder = Scratch::new()?;
    let (folder, id) = (folder.path(), "02005eaa0001");
    let (home, mut phone) = home_that_has_found(folder, "wled", id, strip.address).await?;
    let settings = fs::read(folder.join("configuration.yaml"))?;
    let page = phone.add("wled:02005eaa0001").await?;
    assert!(page.contains("It is being added"), "{page}");
    assert!(page.contains("nothing new at home"), "{page}");
    let is_there = async |phone: &mut Phone| {
        let shelf = async {
            while !tiles(&phone.home().await?)
                .iter()
                .any(|one| one.name == "Shelf")
            {
                sleep(Duration::from_millis(100)).await;
            }
            Ok::<_, TestError>(())
        };
        within("the strip on the page", shelf).await?
    };
    is_there(&mut phone).await?;
    home.stop().await?;

    assert_eq!(fs::read(folder.join("configuration.yaml"))?, settings);
    let added = fs::read_to_string(folder.join("added-devices.yaml"))?;
    let line = format!("\nwled {id}: {}\n", strip.address);
    assert!(added.ends_with(&line), "{added}");
    let place = folder.to_string_lossy();
    let checked = says(&["check-config", "--data-dir", &place])?;
    assert!(
        checked.contains(&format!("added-devices.yaml has `wled {id}`")),
        "{checked}"
    );

    let home = Program::run(folder, &[]).await?;
    is_there(&mut Phone::new(home.page()?).signed_in(&home).await?).await?;
    home.stop().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bridge_is_added_once_somebody_has_pressed_its_button() -> TestResult {
    let id = "02005efffeaa0001";
    let listener = TcpListener::bind((own_address(), 0)).await?;
    let address = listener.local_addr()?;
    let acceptor = certificate()?;
    let bridge = tokio::spawn(async move {
        // Somebody presses its button when it has been asked once.
        let asked = Arc::new(AtomicUsize::new(0));
        while let Ok((stream, _)) = listener.accept().await {
            let (acceptor, asked) = (acceptor.clone(), asked.clone());
            tokio::spawn(async move { serve(stream, acceptor, &id.to_uppercase(), &asked).await });
        }
    });
    let folder = Scratch::new()?;
    let folder = folder.path();
    let (home, mut phone) = home_that_has_found(folder, "hue_bridge", id, address).await?;
    let name = format!("hue_bridge:{id}");
    let page = phone.add(&name).await?;
    assert!(page.contains("has not been pressed"), "{page}");
    assert!(!folder.join("hue-bridge.json").exists());
    let page = phone.add(&name).await?;
    assert!(page.contains("It is being added"), "{page}");
    assert!(page.contains("nothing new at home"), "{page}");
    assert!(folder.join("hue-bridge.json").is_file());
    // A bridge has a file of its own.
    assert!(!folder.join("added-devices.yaml").exists());
    home.stop().await?;
    bridge.abort();
    Ok(())
}
