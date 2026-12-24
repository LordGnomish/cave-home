// SPDX-License-Identifier: Apache-2.0
//! Somebody chooses the phones that the home is to follow.

use crate::console::{Console, Fault, Identity, PASSWORD};
use crate::house::{EDDA, JONAS, MIRA, config, fingerprint, named, phone, things};
use crate::support::{Scratch, TestError, TestResult, within};
use cave_home_unifi::home::{Device, FILE_NAME, UnifiConfig, on_the_wifi};
use serde_json::json;

/// The settings of somebody who has not named anybody yet.
fn nobody(scratch: &Scratch, console: &Console) -> UnifiConfig {
    let mut settings = config(scratch, console);
    settings.network = None;
    settings
}

async fn asked(settings: UnifiConfig) -> Result<Result<Vec<Device>, String>, TestError> {
    within("the list", on_the_wifi(settings)).await
}

/// A guest is nobody's family, and a television is not carried around.
#[tokio::test]
async fn whoever_chooses_sees_the_phones_and_tablets_on_the_wifi() -> TestResult {
    let scratch = Scratch::new()?;
    let mut things = things();
    // One has only the name it gives itself, and one has none at all.
    let mut own_name = phone("00:00:5e:00:53:21", "");
    own_name["hostname"] = json!("a-watch\n");
    let mut no_name = phone("00:00:5e:00:53:22", "");
    no_name["hostname"] = json!(null);
    things.active.extend([own_name, no_name]);
    let console = Console::start(things).await?;
    let found = asked(nobody(&scratch, &console)).await??;
    let expected = [
        ("a-watch", "00:00:5e:00:53:21"),
        ("Device 53:22", "00:00:5e:00:53:22"),
        ("Edda's tablet", EDDA),
        ("Jonas's phone", JONAS),
        ("Mira's phone", MIRA),
    ];
    assert_eq!(found, named(&expected));
    // It is known from now on which console it is, and nobody of the list.
    let kept = std::fs::read_to_string(scratch.path().join(FILE_NAME))?;
    assert!(kept.contains(&fingerprint(&console.identity).to_string()));
    assert!(!kept.contains("00:00:5e"), "{kept}");
    console.stop().await?;
    Ok(())
}

/// The password goes to the console of the home and to nobody else.
#[tokio::test]
async fn another_console_is_not_asked() -> TestResult {
    let scratch = Scratch::new()?;
    let console = Console::start(things()).await?;
    asked(nobody(&scratch, &console)).await??;
    let settings = nobody(&scratch, &console);
    let (mind, _, address) = console.stop().await?;
    let signed_in = mind.asked("/api/auth/login").len();
    let console = Console::again(mind, Identity::new()?, address).await?;
    let told = asked(settings).await?.err().ok_or("it has told it")?;
    assert!(told.contains("cannot show that it is your"), "{told}");
    assert_eq!(console.mind.asked("/api/auth/login").len(), signed_in);
    console.stop().await?;
    Ok(())
}

/// Whoever waits for the answer can do something about it at once.
#[tokio::test]
async fn whoever_has_asked_reads_what_to_do() -> TestResult {
    let scratch = Scratch::new()?;
    let console = Console::start(things()).await?;
    let settings = nobody(&scratch, &console);
    for (path, fault, expected) in [
        ("/api/auth/login", Fault::Status(403), "check them in"),
        // It has just started, and cannot look at the password yet.
        ("/api/auth/login", Fault::Status(401), "a few minutes"),
        ("/api/auth/login", Fault::Status(499), "second factor"),
        ("/api/auth/login", Fault::Status(429), "quarter of an hour"),
        ("/proxy/network", Fault::Status(403), "may not use Network"),
        (
            "/proxy/network",
            Fault::Status(404),
            "does not have Network",
        ),
        ("/proxy/network", Fault::Status(502), "does not answer"),
    ] {
        console.mind.fails(path, Some(fault));
        let told = asked(settings.clone()).await?.err().ok_or(expected)?;
        assert!(told.contains(expected), "{expected}: {told}");
        // Nobody goes on trying, and nobody has a home that knows less than before.
        for word in [PASSWORD, "goes on trying", "tries again", "HTTP"] {
            assert!(!told.contains(word), "{word}: {told}");
        }
        console.mind.fails(path, None);
    }
    console.stop().await?;
    let told = asked(settings).await?.err().ok_or("nobody was there")?;
    assert!(told.contains("does not answer"), "{told}");
    Ok(())
}
