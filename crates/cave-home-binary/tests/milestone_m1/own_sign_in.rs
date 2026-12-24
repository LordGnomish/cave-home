// SPDX-License-Identifier: Apache-2.0
//! Devices with a name and a password of their own: a garage door, and a lamp on the
//! porch that says more than what it is.

use crate::browser::{Phone, tiles};
use crate::program::{Access, Program, SignIn, says};
use crate::scratch::Scratch;
use crate::support::{TestError, TestResult, within};
use crate::wire::Wire;
use serde_json::json;
use std::path::Path;
use std::time::Duration;
use tokio::time::timeout;

/// `cave-home device-sign-in <words>` for the home in `folder`.
fn sign_ins(folder: &Path, words: &[&str]) -> Result<String, TestError> {
    let folder = folder.to_string_lossy();
    says(&[&["device-sign-in"], words, &["--data-dir", &folder]].concat())
}

/// Have the home make a sign-in for `name`. It is shown once.
fn made(folder: &Path, name: &str) -> Result<SignIn, TestError> {
    let said = sign_ins(folder, &["add", name])?;
    let value = |key: &str| {
        let mut lines = said.lines().map(str::trim);
        let value = lines.find_map(|line| line.strip_prefix(key));
        value
            .map(|value| value.trim().to_owned())
            .ok_or_else(|| format!("no `{key}` in {said}"))
    };
    Ok(SignIn {
        name: value("User:")?,
        password: value("Password:")?,
    })
}

async fn connect(access: &Access, sign_in: &SignIn, name: &str) -> Result<Wire, TestError> {
    let access = Access {
        sign_in: sign_in.clone(),
        ..access.clone()
    };
    let last_will = format!("{}/there", sign_in.name);
    within("a connection", Wire::connect(&access, name, &last_will)).await?
}

/// What a switch called `label` says about itself, which listens at `command`.
fn switch(label: &str, state: &str, command: &str) -> String {
    json!({
        "name": null, "unique_id": label, "state_topic": state, "command_topic": command,
        "device": { "identifiers": [label], "name": label },
    })
    .to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_with_its_own_sign_in_speaks_for_itself_alone() -> TestResult {
    let folder = Scratch::new()?;
    let home = Program::run(folder.path(), &[]).await?;
    let access = home.for_devices()?;
    let mut phone = Phone::new(home.page()?);
    phone.sign_in(&home.for_people()?).await?;
    let mut page = phone.leave_open().await?;

    // Until the garage uses its own, the one that all share is good for it.
    let door = made(folder.path(), "garage")?;
    let mut shared = connect(&access, &access.sign_in, "bridge").await?;
    let about = switch("Garage motor", "garage/state", "garage/set");
    let announced = "homeassistant/switch/garage/motor/config";
    shared.publish(announced, &about, true).await?;
    shared.publish("garage/state", "OFF", true).await?;
    phone.sees(&mut page, "Garage motor", "Off").await?;

    let mut garage = connect(&access, &door, "garage").await?;
    garage.subscribe("garage/set").await?;
    garage.publish(announced, &about, true).await?;
    garage.publish("garage/state", "ON", true).await?;
    phone.sees(&mut page, "Garage motor", "On").await?;

    // Whoever has the shared one, or one of another device, says nothing for it.
    let porch = made(folder.path(), "porch")?;
    let mut lamp = connect(&access, &porch, "porch").await?;
    for (wire, name) in [(&mut shared, "bridge"), (&mut lamp, "porch")] {
        wire.publish("garage/state", "OFF", true).await?;
        wire.publish("garage/set", "ON", false).await?;
        // And has no button on the page that opens it.
        let place = format!("homeassistant/switch/{name}/lamp/config");
        let label = format!("Lamp of {name}");
        let state = format!("{name}/state");
        wire.publish(&place, &switch(&label, &state, "garage/set"), true)
            .await?;
    }
    let refused = lamp.subscribe("garage/#").await;
    assert!(refused.is_err(), "it hears what the garage says");
    lamp.subscribe("porch/set").await?;
    let about = switch("Porch lamp", "porch/state", "porch/set");
    lamp.publish("homeassistant/switch/porch/light/config", &about, true)
        .await?;
    lamp.publish("porch/state", "ON", true).await?;
    phone.sees(&mut page, "Porch lamp", "On").await?;
    let shown = phone.home().await?;
    let shown = tiles(&shown);
    let names: Vec<_> = shown.iter().map(|tile| &*tile.name).collect();
    assert_eq!(names, ["Garage motor", "Porch lamp"]);
    phone.press("Porch lamp").await?;
    let told = within("a command", lamp.packet()).await??;
    let told = lamp.take_in(told.ok_or("the home has gone")?).await?;
    assert_eq!(
        (&*told.topic, &*told.payload),
        ("porch/set", "OFF"),
        "nothing that others have said comes before"
    );
    phone.sees(&mut page, "Garage motor", "On").await?;

    let all = sign_ins(folder.path(), &[])?;
    for (name, is_in) in [("garage", true), ("porch", true), ("bridge", true)] {
        assert_eq!(all.contains(name), is_in, "{all}");
    }
    let said = home.stop().await?;
    page.wait_for_the_end().await?;
    for sign_in in [&door, &porch] {
        let file = std::fs::read_to_string(folder.path().join("device-sign-ins.json"))?;
        assert!(!file.contains(&sign_in.password), "it stands in the file");
        assert!(!said.iter().any(|line| line.contains(&sign_in.password)));
    }

    // It is good after a restart, until somebody takes it away.
    let home = Program::run(folder.path(), &[]).await?;
    let access = home.for_devices()?;
    let mut garage = connect(&access, &door, "garage").await?;
    sign_ins(folder.path(), &["remove", "garage"])?;
    // At once, and not only when it has said nothing for a while.
    let end = timeout(Duration::from_secs(10), garage.packet()).await??;
    assert!(end.is_none(), "{end:?}");
    assert!(connect(&access, &door, "garage").await.is_err());
    connect(&access, &porch, "porch").await?;
    home.stop().await?;
    Ok(())
}
