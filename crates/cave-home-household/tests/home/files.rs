// SPDX-License-Identifier: Apache-2.0
//! What is on the disk: the lists are there after a restart, and nothing that
//! the home cannot read is written over.

use crate::support::{Rig, Scratch, TestResult, home_in, list};
use cave_home_household::home::{Lists, ListsConfig, ListsError};
use serde_json::json;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;

fn shopping() -> Vec<cave_home_household::home::ListConfig> {
    vec![list("shopping", "Shopping")]
}

#[tokio::test]
async fn a_list_is_the_same_after_a_restart() -> TestResult {
    let rig = Rig::new().await?;
    assert!(!rig.scratch.file().exists(), "there is nothing to keep yet");
    let cake = json!({ "item": "Cake", "due_datetime": "2027-01-06 15:30:00",
                       "description": "\"with\" cherries" });
    rig.call("add_item", cake).await?;
    rig.call(
        "add_item",
        json!({ "item": "Süt", "due_date": "2027-01-06" }),
    )
    .await?;
    rig.call(
        "update_item",
        json!({ "item": "Süt", "status": "completed" }),
    )
    .await?;
    // The first and the last day that there are.
    for due in ["0001-01-01T00:00:00+14:00", "9999-12-31T23:59:59-12:00"] {
        rig.call("add_item", json!({ "item": due, "due_datetime": due }))
            .await?;
    }
    let before = rig.items().await?;
    let scratch = rig.stop().await?;
    let mode = fs::metadata(scratch.file())?.permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "it is nobody else's");
    let rig = Rig::with(scratch, shopping()).await?;
    assert_eq!(rig.items().await?, before);
    assert_eq!(rig.state("todo.shopping").as_deref(), Some("3"));
    rig.stop().await?;
    Ok(())
}

/// Whoever takes a list out of the settings does not lose what is in it.
#[tokio::test]
async fn a_list_that_is_taken_out_keeps_its_file() -> TestResult {
    let rig = Rig::new().await?;
    rig.call("add_item", json!({ "item": "Milk" })).await?;
    let scratch = rig.stop().await?;
    let rig = Rig::with(scratch, vec![list("jobs", "Jobs")]).await?;
    assert_eq!(rig.state("todo.shopping"), None);
    let scratch = rig.stop().await?;
    let home = home_in("Europe/Istanbul", &scratch)?;
    Lists::forget(&home)?;
    assert_eq!(
        home.states().get("todo.jobs").map(|state| state.state),
        None
    );
    home.stop().await?;
    let rig = Rig::with(scratch, shopping()).await?;
    assert_eq!(rig.items().await?.len(), 1);
    rig.stop().await?;
    Ok(())
}

/// Nobody can say what was in it, so it stays as it is, and the other lists go
/// on.
#[tokio::test]
async fn a_file_that_nobody_can_read_is_left_alone() -> TestResult {
    let newer = r#"{ "version": 2, "items": [] }"#;
    let strange =
        r#"{ "version": 1, "items": [{ "uid": "1", "summary": "Milk", "due": "soon" }] }"#;
    let half =
        r#"{ "version": 1, "items": [{ "uid": "1", "summary": "Milk", "due": "2027-01-05T25" }] }"#;
    let twice = r#"{ "version": 1, "items": [{ "uid": "1", "summary": "a" }, { "uid": "1", "summary": "b" }] }"#;
    for text in ["", "{", newer, strange, half, twice] {
        let scratch = Scratch::new()?;
        fs::create_dir_all(scratch.path().join("lists"))?;
        fs::write(scratch.file(), text)?;
        let lists = vec![list("shopping", "Shopping"), list("jobs", "Jobs")];
        let rig = Rig::with(scratch, lists).await?;
        assert_eq!(
            rig.state("todo.shopping").as_deref(),
            Some("unavailable"),
            "{text}"
        );
        let _ = rig.call("add_item", json!({ "item": "Milk" })).await;
        assert_eq!(fs::read_to_string(rig.scratch.file())?, text);
        rig.call_for("todo.jobs", "add_item", json!({ "item": "Filter" }))
            .await?;
        assert_eq!(rig.state("todo.jobs").as_deref(), Some("1"));
        rig.stop().await?;
    }
    Ok(())
}

/// The list is as it was, for whoever asks and on the disk.
#[tokio::test]
async fn what_the_disk_does_not_take_is_not_in_the_list() -> TestResult {
    let rig = Rig::new().await?;
    // A file stands where the folder of the lists belongs.
    fs::write(rig.scratch.path().join("lists"), "")?;
    let failed = rig.call("add_item", json!({ "item": "Milk" })).await;
    assert!(failed.is_err());
    assert_eq!(rig.items().await?.len(), 0);
    assert_eq!(rig.state("todo.shopping").as_deref(), Some("0"));
    fs::remove_file(rig.scratch.path().join("lists"))?;
    rig.call("add_item", json!({ "item": "Milk" })).await?;
    assert_eq!(rig.items().await?.len(), 1);
    rig.stop().await?;
    Ok(())
}

/// A full disk has its room back.
#[tokio::test]
async fn nothing_is_left_of_a_file_that_did_not_come_to_its_end() -> TestResult {
    let rig = Rig::new().await?;
    // A folder stands where the file belongs.
    fs::create_dir_all(rig.scratch.file())?;
    let failed = rig.call("add_item", json!({ "item": "Milk" })).await;
    assert!(failed.is_err());
    let folder = rig.scratch.path().join("lists");
    let files = || -> std::io::Result<Vec<_>> {
        let files = fs::read_dir(&folder)?;
        files.map(|one| Ok(one?.file_name())).collect()
    };
    assert_eq!(files()?, ["shopping.json"]);
    // What a loss of power has left there is in nobody's way. A copy of the home does
    // not have files with such a name.
    fs::remove_dir(rig.scratch.file())?;
    fs::write(folder.join(".shopping.json.unfinished"), "{")?;
    rig.call("add_item", json!({ "item": "Milk" })).await?;
    assert_eq!(files()?, ["shopping.json"]);
    assert_eq!(rig.items().await?.len(), 1);
    rig.stop().await?;
    Ok(())
}

#[tokio::test]
async fn nothing_changes_after_the_stop() -> TestResult {
    let rig = Rig::new().await?;
    rig.call("add_item", json!({ "item": "Milk" })).await?;
    let before = fs::read(rig.scratch.file())?;
    rig.lists.stop().await;
    assert_eq!(rig.state("todo.shopping").as_deref(), Some("unavailable"));
    assert!(
        rig.call("add_item", json!({ "item": "Tea" }))
            .await
            .is_err()
    );
    assert_eq!(fs::read(rig.scratch.file())?, before);
    // The services go with the lists, and come back with them.
    let again = ListsConfig { lists: shopping() };
    let again = Lists::start(again, rig.home.clone()).await?;
    rig.call("add_item", json!({ "item": "Tea" })).await?;
    assert_eq!(rig.items().await?.len(), 2);
    again.stop().await;
    rig.stop().await?;
    Ok(())
}

#[tokio::test]
async fn settings_that_make_no_sense_are_refused() -> TestResult {
    let scratch = Scratch::new()?;
    let home = home_in("Europe/Istanbul", &scratch)?;
    for (lists, expected) in [
        (
            vec![list("Shopping", "a")],
            ListsError::Id("Shopping".to_owned()),
        ),
        (vec![list("../a", "a")], ListsError::Id("../a".to_owned())),
        (vec![list("", "a")], ListsError::Id(String::new())),
        (vec![list("a__b", "a")], ListsError::Id("a__b".to_owned())),
        (
            vec![list(&"a".repeat(65), "a")],
            ListsError::Id("a".repeat(65)),
        ),
        (vec![list("a", " ")], ListsError::NoName),
        (
            vec![list("a", "a"), list("a", "b")],
            ListsError::SameId("a".to_owned()),
        ),
    ] {
        let started = Lists::start(ListsConfig { lists }, home.clone()).await;
        assert_eq!(started.err(), Some(expected));
    }
    home.stop().await?;
    Ok(())
}

/// The whole list is written with each change, so it has an end.
#[tokio::test]
async fn a_full_list_takes_no_more() -> TestResult {
    let entry = |number: usize, about: &str| json!({ "uid": number.to_string(), "summary": "a", "description": about });
    let long = "x".repeat(16 * 1024 - 1);
    for (count, about) in [(5000, ""), (512, &*long)] {
        let scratch = Scratch::new()?;
        fs::create_dir_all(scratch.path().join("lists"))?;
        let items: Vec<_> = (0..count).map(|number| entry(number, about)).collect();
        let text = json!({ "version": 1, "items": items });
        fs::write(scratch.file(), text.to_string())?;
        let rig = Rig::with(scratch, shopping()).await?;
        let full = rig.call("add_item", json!({ "item": "b" })).await;
        assert!(full.is_err_and(|error| error.contains("full")));
        // A longer text needs room as well. Whatever else happens to an entry does not.
        let longer = json!({ "item": "1", "description": format!("{about}x") });
        let longer = rig.call("update_item", longer).await;
        let has_room = about.is_empty();
        assert_eq!(longer.is_ok(), has_room, "{longer:?}");
        for change in [
            json!({ "item": "1", "status": "completed" }),
            json!({ "item": "1", "description": null }),
        ] {
            rig.call("update_item", change).await?;
        }
        rig.call("remove_item", json!({ "item": "0" })).await?;
        rig.call("add_item", json!({ "item": "b" })).await?;
        assert_eq!(rig.items().await?.len(), count);
        rig.stop().await?;
    }
    Ok(())
}

/// There is nothing to be written.
#[tokio::test]
async fn a_call_that_changes_nothing_writes_nothing() -> TestResult {
    let rig = Rig::new().await?;
    rig.call("remove_completed_items", json!({})).await?;
    rig.call("remove_item", json!({ "item": [] })).await?;
    assert!(!rig.scratch.file().exists());
    rig.stop().await?;
    Ok(())
}
