// SPDX-License-Identifier: Apache-2.0
//! The services of a list, as Home Assistant 2026.12.3 has them
//! (`homeassistant/components/todo/services.py`).

use crate::support::{Rig, Scratch, TestResult, list};
use serde_json::{Value, json};

fn named(names: &[(&str, bool)]) -> Vec<(String, bool)> {
    let names = names.iter();
    names
        .map(|(name, is_done)| ((*name).to_owned(), *is_done))
        .collect()
}

#[tokio::test]
async fn an_entry_is_added_ticked_off_and_removed() -> TestResult {
    let rig = Rig::new().await?;
    assert_eq!(rig.state("todo.shopping").as_deref(), Some("0"));
    rig.call("add_item", json!({ "item": " Milk " })).await?;
    rig.call("add_item", json!({ "item": "Bread" })).await?;
    assert_eq!(
        rig.names().await?,
        named(&[("Milk", false), ("Bread", false)])
    );
    // The state says how much is left.
    assert_eq!(rig.state("todo.shopping").as_deref(), Some("2"));

    let done = json!({ "item": "Milk", "status": "completed" });
    rig.call("update_item", done).await?;
    assert_eq!(
        rig.names().await?,
        named(&[("Milk", true), ("Bread", false)])
    );
    assert_eq!(rig.state("todo.shopping").as_deref(), Some("1"));

    rig.call("remove_item", json!({ "item": "Bread" })).await?;
    assert_eq!(rig.names().await?, named(&[("Milk", true)]));
    assert_eq!(rig.state("todo.shopping").as_deref(), Some("0"));
    rig.stop().await?;
    Ok(())
}

#[tokio::test]
async fn an_entry_has_all_that_somebody_has_said_about_it() -> TestResult {
    let rig = Rig::new().await?;
    for item in [
        json!({ "item": "Milk", "description": "Two\nlitres", "due_date": "2027-01-06" }),
        // By the clock of the home, or by another one.
        json!({ "item": "Cake", "due_datetime": "2027-01-06 15:30:00" }),
        json!({ "item": "Flowers", "due_datetime": "2027-01-06T15:30:00+01:00" }),
        json!({ "item": 7 }),
        json!({ "item": "Tax", "due_datetime": "2027-6-1" }),
        json!({ "item": "Call", "due_datetime": "2027-06-01T06:00Z" }),
    ] {
        rig.call("add_item", item).await?;
    }
    let mut items = rig.items().await?;
    let mut ids = Vec::new();
    for item in &mut items {
        let id = item.as_object_mut().and_then(|item| item.remove("uid"));
        ids.push(id.ok_or("an entry has no id")?.to_string());
    }
    assert_eq!(
        items,
        [
            json!({ "summary": "Milk", "status": "needs_action", "due": "2027-01-06",
                    "description": "Two\nlitres" }),
            json!({ "summary": "Cake", "status": "needs_action",
                    "due": "2027-01-06T15:30:00+03:00" }),
            json!({ "summary": "Flowers", "status": "needs_action",
                    "due": "2027-01-06T17:30:00+03:00" }),
            json!({ "summary": "7", "status": "needs_action" }),
            json!({ "summary": "Tax", "status": "needs_action",
                    "due": "2027-06-01T00:00:00+03:00" }),
            json!({ "summary": "Call", "status": "needs_action",
                    "due": "2027-06-01T09:00:00+03:00" }),
        ]
    );
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 6, "each has an id of its own");
    rig.stop().await?;
    Ok(())
}

/// What the call does not name stays, and what is `null` goes.
#[tokio::test]
async fn an_entry_is_changed_field_by_field() -> TestResult {
    let rig = Rig::new().await?;
    let milk = json!({ "item": "Milk", "description": "Two", "due_date": "2027-01-06" });
    rig.call("add_item", milk).await?;
    let id = rig.items().await?[0]["uid"].clone();
    let mut expected = json!({
        "summary": "Oat milk", "uid": id, "status": "needs_action",
        "due": "2027-01-06", "description": "Two",
    });
    rig.call(
        "update_item",
        json!({ "item": "Milk", "rename": " Oat milk " }),
    )
    .await?;
    assert_eq!(rig.items().await?, [expected.clone()]);
    // The id names it as well as the name.
    rig.call("update_item", json!({ "item": id, "due_date": null }))
        .await?;
    expected.as_object_mut().ok_or("no entry")?.remove("due");
    assert_eq!(rig.items().await?, [expected.clone()]);
    let more = json!({ "item": id, "description": null, "due_datetime": "2027-01-07 8:00:00" });
    rig.call("update_item", more).await?;
    expected
        .as_object_mut()
        .ok_or("no entry")?
        .remove("description");
    expected["due"] = json!("2027-01-07T08:00:00+03:00");
    assert_eq!(rig.items().await?, [expected.clone()]);
    // When it was done is there as long as it is done.
    rig.call("update_item", json!({ "item": id, "status": "completed" }))
        .await?;
    let items = rig.items().await?;
    let completed = items[0]["completed"].as_str().ok_or("not said")?;
    assert!(completed.starts_with("2027-01-05T09:0"), "{completed}");
    rig.call(
        "update_item",
        json!({ "item": id, "status": "needs_action" }),
    )
    .await?;
    assert_eq!(rig.items().await?, [expected]);
    rig.stop().await?;
    Ok(())
}

#[tokio::test]
async fn an_answer_has_the_entries_that_somebody_asks_for() -> TestResult {
    let rig = Rig::new().await?;
    for name in ["Milk", "Bread"] {
        rig.call("add_item", json!({ "item": name })).await?;
    }
    rig.call(
        "update_item",
        json!({ "item": "Milk", "status": "completed" }),
    )
    .await?;
    for (status, expected) in [
        (json!("needs_action"), vec!["Bread"]),
        (json!(["completed"]), vec!["Milk"]),
        (json!(["completed", "needs_action"]), vec!["Milk", "Bread"]),
        (json!([]), vec!["Milk", "Bread"]),
    ] {
        let items = rig.items_with(json!({ "status": status })).await?;
        let names: Vec<_> = items.iter().map(|item| item["summary"].clone()).collect();
        assert_eq!(names, expected, "{status}");
    }
    rig.stop().await?;
    Ok(())
}

#[tokio::test]
async fn several_entries_go_at_once_or_none() -> TestResult {
    let rig = Rig::new().await?;
    for name in ["Milk", "Bread", "Salt", "Rice"] {
        rig.call("add_item", json!({ "item": name })).await?;
    }
    let wrong = rig
        .call("remove_item", json!({ "item": ["Milk", "Tea"] }))
        .await;
    let wrong = wrong.err().ok_or("it was no error")?;
    assert!(wrong.contains("Tea"), "{wrong}");
    assert_eq!(rig.items().await?.len(), 4);
    rig.call("add_item", json!({ "item": 7 })).await?;
    rig.call("remove_item", json!({ "item": ["Milk", 7, "Salt"] }))
        .await?;
    assert_eq!(
        rig.names().await?,
        named(&[("Bread", false), ("Rice", false)])
    );

    rig.call("remove_completed_items", json!({})).await?;
    assert_eq!(rig.items().await?.len(), 2);
    rig.call(
        "update_item",
        json!({ "item": "Bread", "status": "completed" }),
    )
    .await?;
    rig.call("remove_completed_items", json!({})).await?;
    assert_eq!(rig.names().await?, named(&[("Rice", false)]));
    rig.stop().await?;
    Ok(())
}

/// A call that says something wrong changes nothing, and the error says what.
#[tokio::test]
async fn what_a_list_cannot_take_is_told() -> TestResult {
    let rig = Rig::new().await?;
    rig.call("add_item", json!({ "item": "Milk" })).await?;
    let before = rig.items().await?;
    let long = "x".repeat(16 * 1024 + 1);
    for (service, data, says) in [
        ("add_item", json!({}), "`item`"),
        ("add_item", json!({ "item": "  " }), "`item`"),
        ("add_item", json!({ "item": long }), "shorter"),
        (
            "add_item",
            json!({ "item": "Tea", "description": long }),
            "shorter",
        ),
        (
            "add_item",
            json!({ "item": "Tea", "due_date": "soon" }),
            "`due_date`",
        ),
        (
            "add_item",
            json!({ "item": "Tea", "due_date": "2027-02-30" }),
            "`due_date`",
        ),
        (
            "add_item",
            json!({ "item": "Tea", "due_datetime": "soon" }),
            "`due_datetime`",
        ),
        // Nobody could read the file again.
        (
            "add_item",
            json!({ "item": "Tea", "due_date": "-0001-12-31" }),
            "`due_date`",
        ),
        (
            "add_item",
            json!({ "item": "Tea", "due_datetime": "0000-01-01T00:00:00+14:00" }),
            "`due_datetime`",
        ),
        (
            "add_item",
            json!({ "item": "Tea", "due_date": "2027-01-06", "due_datetime": "2027-01-06 9:00:00" }),
            "either",
        ),
        (
            "add_item",
            json!({ "item": "Tea", "status": "completed" }),
            "status",
        ),
        ("update_item", json!({ "item": "Milk" }), "`rename`"),
        (
            "update_item",
            json!({ "item": "Milk", "rename": " " }),
            "`rename`",
        ),
        (
            "update_item",
            json!({ "item": "Milk", "status": "done" }),
            "`status`",
        ),
        (
            "update_item",
            json!({ "item": "Tea", "rename": "Coffee" }),
            "Tea",
        ),
        ("remove_item", json!({ "item": "Tea" }), "Tea"),
        ("remove_item", json!({}), "`item`"),
    ] {
        let wrong = rig.call(service, data.clone()).await;
        let wrong = wrong
            .err()
            .ok_or_else(|| format!("{service} took {data}"))?;
        assert!(wrong.contains(says), "{service} {data}: {wrong}");
        assert_eq!(rig.items().await?, before, "{service} {data}");
    }
    rig.stop().await?;
    Ok(())
}

#[tokio::test]
async fn each_list_has_its_own_entries() -> TestResult {
    let lists = vec![list("shopping", "Shopping"), list("jobs", "Things to do")];
    let rig = Rig::with(Scratch::new()?, lists).await?;
    let jobs = "todo.jobs";
    rig.call_for(jobs, "add_item", json!({ "item": "Filter" }))
        .await?;
    assert_eq!(rig.items().await?, [Value::Null; 0]);
    assert_eq!(rig.state(jobs).as_deref(), Some("1"));
    let shown = rig.home.states().get(jobs).ok_or("no list")?;
    assert_eq!(shown.name(), "Things to do");
    // Add, delete and change, a day, a time and a text; no order of one's own.
    assert_eq!(shown.attributes["supported_features"], json!(119));
    rig.stop().await?;
    Ok(())
}

/// Everybody adds at the same time, and nothing is lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn everybody_can_write_at_once() -> TestResult {
    let rig = std::sync::Arc::new(Rig::new().await?);
    let mut writers = Vec::new();
    for number in 0..20 {
        let rig = rig.clone();
        writers.push(tokio::spawn(async move {
            rig.call("add_item", json!({ "item": format!("Number {number}") }))
                .await
        }));
    }
    for writer in writers {
        writer.await??;
    }
    assert_eq!(rig.items().await?.len(), 20);
    assert_eq!(rig.state("todo.shopping").as_deref(), Some("20"));
    let rig = std::sync::Arc::into_inner(rig).ok_or("somebody still has it")?;
    rig.stop().await?;
    Ok(())
}

/// With two of the same name it is the first one, and the time at which something
/// was done is that of the first time.
#[tokio::test]
async fn two_entries_with_one_name() -> TestResult {
    let rig = Rig::new().await?;
    for about in ["first", "second"] {
        rig.call("add_item", json!({ "item": "Milk", "description": about }))
            .await?;
    }
    let done = json!({ "item": "Milk", "status": "completed" });
    rig.call("update_item", done.clone()).await?;
    let before = rig.items().await?;
    assert_eq!(before[0]["description"], "first");
    assert_eq!(before[0]["status"], "completed");
    assert_eq!(before[1]["status"], "needs_action");
    rig.hands.pass(std::time::Duration::from_secs(3600));
    rig.call("update_item", done).await?;
    assert_eq!(rig.items().await?, before);
    rig.stop().await?;
    Ok(())
}

/// As a template says it: `{{ now() + timedelta(hours=2) }}` has parts of a second
/// and how far it is from Greenwich.
#[tokio::test]
async fn a_time_can_come_from_a_template() -> TestResult {
    let rig = Rig::new().await?;
    for said in [
        "2027-01-06 15:30:00.123456+03:00",
        "2027-01-06T15:30:00.5",
        "2027-01-06T12:30:00.123456Z",
        "2027-01-06T12:30:00+0000",
        "2027-01-06 07:30-05",
    ] {
        rig.call("add_item", json!({ "item": said, "due_datetime": said }))
            .await?;
        let items = rig.items().await?;
        let due = items.last().map(|item| item["due"].clone());
        assert_eq!(due, Some(json!("2027-01-06T15:30:00+03:00")), "{said}");
    }
    for said in [
        "2027-01-06 15:30:00+",
        "2027-01-06 15:30:00+3",
        "2027-01-06 15:30:00 soon",
        "2027-01-06 15:30.5",
        "2027-01-06 15",
        "15:30:00",
    ] {
        let wrong = rig.call("add_item", json!({ "item": said, "due_datetime": said }));
        let wrong = wrong.await.err().ok_or(said)?;
        assert!(wrong.contains("`due_datetime`"), "{said}: {wrong}");
    }
    rig.stop().await?;
    Ok(())
}

/// In the hour that there is twice it is the first one, and in the one that
/// is left out the clock has gone on.
#[tokio::test]
async fn a_time_is_by_the_clock_of_the_home() -> TestResult {
    let lists = vec![list("shopping", "Shopping")];
    let rig = Rig::in_zone("Europe/Berlin", Scratch::new()?, lists).await?;
    for (said, expected) in [
        ("2027-03-27 12:00:00", "2027-03-27T12:00:00+01:00"),
        ("2027-03-28 12:00:00", "2027-03-28T12:00:00+02:00"),
        ("2027-10-30 12:00:00", "2027-10-30T12:00:00+02:00"),
        ("2027-10-31 12:00:00", "2027-10-31T12:00:00+01:00"),
        ("2027-10-31 02:30:00", "2027-10-31T02:30:00+02:00"),
        ("2027-03-28 02:30:00", "2027-03-28T03:30:00+02:00"),
    ] {
        rig.call("add_item", json!({ "item": said, "due_datetime": said }))
            .await?;
        let items = rig.items().await?;
        let due = items.last().map(|item| item["due"].clone());
        assert_eq!(due, Some(json!(expected)), "{said}");
    }
    rig.stop().await?;
    Ok(())
}
