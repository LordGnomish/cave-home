// SPDX-License-Identifier: Apache-2.0
//! Making a bridge and the home known to each other.

use super::bridge::{KEY, TestBridge};
use super::support::{Scratch, TestResult, within};
use crate::errors::HueError;
use crate::home::pairing::FILE_NAME;
use crate::home::{Language, PairedBridge, PairingError, StoredError};
use crate::v2::controllers::base::V2Request;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;

#[tokio::test]
async fn the_button_has_to_be_pressed_first() -> TestResult {
    let (folder, bridge) = (Scratch::new()?, TestBridge::start(Vec::new()).await?);
    let refused = within(PairedBridge::pair(folder.path(), &bridge.host())).await?;
    assert!(
        matches!(refused, Err(PairingError::ButtonNotPressed)),
        "{refused:?}"
    );
    assert_eq!(fs::read_dir(folder.path())?.count(), 0);

    bridge.behave(|manners| manners.pressed = true);
    let paired = within(PairedBridge::pair(folder.path(), &bridge.host())).await??;
    assert_eq!(paired.host(), bridge.host());
    assert_eq!(paired.bridge_id(), "00005e005301");
    assert_eq!(PairedBridge::load(folder.path())?, paired);
    Ok(())
}

#[tokio::test]
async fn the_key_is_in_a_file_for_its_owner_and_nowhere_else() -> TestResult {
    let (folder, bridge) = (Scratch::new()?, TestBridge::start(Vec::new()).await?);
    bridge.behave(|manners| manners.pressed = true);
    // What a write that was interrupted has left behind.
    let unfinished = folder.path().join(format!(".{FILE_NAME}.unfinished"));
    fs::write(&unfinished, "{")?;
    let data = folder.path().join("new").join("data");
    for folder in [folder.path(), &data] {
        let paired = within(PairedBridge::pair(folder, &bridge.host())).await??;
        assert!(!format!("{paired:?}").contains(KEY), "{paired:?}");
        let path = folder.join(FILE_NAME);
        assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        let stored: Value = serde_json::from_slice(&fs::read(&path)?)?;
        assert_eq!(stored["application_key"], json!(KEY));
        assert_eq!(stored["version"], json!(1));
    }
    assert!(!unfinished.exists());
    assert_eq!(fs::read_dir(&data)?.count(), 1);

    // Somebody has made it readable for everybody.
    let path = data.join(FILE_NAME);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
    PairedBridge::load(&data)?;
    assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
    Ok(())
}

#[tokio::test]
async fn a_key_that_cannot_be_kept_is_not_asked_for() -> TestResult {
    let (folder, bridge) = (Scratch::new()?, TestBridge::start(Vec::new()).await?);
    bridge.behave(|manners| manners.pressed = true);
    let no_folder = folder.path().join("a file");
    fs::write(&no_folder, "")?;
    let refused = within(PairedBridge::pair(&no_folder, &bridge.host())).await?;
    assert!(
        matches!(refused, Err(PairingError::NotSaved { .. })),
        "{refused:?}"
    );
    assert!(bridge.seen().iter().all(|request| request.method == "GET"));
    Ok(())
}

#[tokio::test]
async fn what_is_no_bridge_or_an_old_one_is_told_from_a_bridge() -> TestResult {
    let (folder, mut bridge) = (Scratch::new()?, TestBridge::start(Vec::new()).await?);
    bridge.behave(|manners| manners.pressed = true);
    for answer in ["<html>a printer</html>", "{}", "[]"] {
        bridge.behave(|manners| manners.config = Some(answer.to_owned()));
        let refused = within(PairedBridge::pair(folder.path(), &bridge.host())).await?;
        assert!(
            matches!(refused, Err(PairingError::NotABridge)),
            "{refused:?}"
        );
    }
    bridge.behave(|manners| (manners.config, manners.old) = (None, true));
    let refused = within(PairedBridge::pair(folder.path(), &bridge.host())).await?;
    assert!(matches!(refused, Err(PairingError::TooOld)), "{refused:?}");

    bridge.goes_away().await;
    for host in [
        &bridge.host(),
        "",
        "no address/at all",
        "a@b",
        "192.0.2.1?x",
    ] {
        let refused = within(PairedBridge::pair(folder.path(), host)).await?;
        assert!(
            matches!(refused, Err(PairingError::NotFound)),
            "{host}: {refused:?}"
        );
    }
    assert_eq!(fs::read_dir(folder.path())?.count(), 0);
    Ok(())
}

#[tokio::test]
async fn another_device_at_the_address_gets_no_key() -> TestResult {
    let (folder, mut bridge) = (Scratch::new()?, TestBridge::start(Vec::new()).await?);
    bridge.behave(|manners| manners.pressed = true);
    let paired = within(PairedBridge::pair(folder.path(), &bridge.host())).await??;
    let (transport, certificate) = paired.transport()?;
    within(transport.get("resource")).await??;
    assert!(!certificate.is_other());

    bridge.is_replaced().await?;
    let before = bridge.seen().len();
    let (transport, certificate) = paired.transport()?;
    let refused = within(transport.get("resource")).await?;
    assert!(
        matches!(refused, Err(HueError::Transport(_))),
        "{refused:?}"
    );
    assert!(certificate.is_other());
    assert_eq!(bridge.seen().len(), before);
    Ok(())
}

#[test]
fn a_file_that_cannot_be_used_is_told_and_left_as_it_is() -> TestResult {
    let folder = Scratch::new()?;
    let path = folder.path().join(FILE_NAME);
    let found = PairedBridge::load(folder.path());
    assert!(matches!(found, Err(StoredError::NotPaired)), "{found:?}");
    let good = json!({
        "version": 1, "host": "192.0.2.10", "bridge_id": "00005e005301",
        "application_key": "example", "certificate": "ab".repeat(32),
    });
    fs::write(&path, good.to_string())?;
    assert_eq!(PairedBridge::load(folder.path())?.host(), "192.0.2.10");
    for (field, value) in [
        ("version", json!(0)),
        ("host", json!("no address/at all")),
        ("application_key", json!("two\nlines")),
        ("application_key", json!("")),
        ("certificate", json!("ab")),
        ("certificate", json!("é".repeat(32))),
        ("more", json!(1)),
    ] {
        let mut content = good.clone();
        content[field] = value;
        fs::write(&path, content.to_string())?;
        let found = PairedBridge::load(folder.path());
        assert!(
            matches!(found, Err(StoredError::Damaged { .. })),
            "{content}: {found:?}"
        );
        assert_eq!(fs::read_to_string(&path)?, content.to_string());
    }
    fs::write(&path, json!({"version": 2, "bridges": []}).to_string())?;
    let found = PairedBridge::load(folder.path());
    assert!(matches!(found, Err(StoredError::Newer { .. })), "{found:?}");
    Ok(())
}

#[test]
fn a_person_reads_plain_words_in_three_languages() -> TestResult {
    let not_saved = PairingError::NotSaved {
        reason: std::io::Error::other("a reason for the log"),
    };
    let errors = [
        PairingError::NotFound,
        PairingError::NotABridge,
        PairingError::TooOld,
        PairingError::ButtonNotPressed,
        PairingError::NoAnswer,
        not_saved,
    ];
    let mut texts = std::collections::BTreeSet::new();
    for error in &errors {
        for language in Language::ALL {
            let text = error.message(language);
            for word in ["key", "API", "TLS", "IP", "HTTP", "certificate", "log"] {
                assert!(!text.contains(word), "`{word}` in: {text}");
            }
            // What is the matter, and what to do about it.
            assert!(text.matches(['.', '!']).count() >= 2, "{text}");
            assert!(texts.insert(text), "twice: {text}");
        }
    }
    Ok(())
}
