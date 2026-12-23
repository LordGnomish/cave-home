// SPDX-License-Identifier: Apache-2.0
//! What an adapter shows, and what of it reaches the home.

use cave_home_energy::testing::{TestHome, TestResult};
use cave_home_energy::{Board, Kind, Thing};
use cave_home_hub::{
    Attributes, BoxFuture, Command, Control, ControlError, DeviceInfo, Event, NewEntity, Refused,
};
use parking_lot::Mutex;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use time::macros::datetime;

#[tokio::test]
async fn only_what_has_changed_is_reported() -> TestResult {
    let home = TestHome::at(datetime!(2021-06-01 12:00 UTC), "UTC")?;
    let mut device = DeviceInfo {
        identifiers: vec![("test".to_owned(), "1".to_owned())],
        name: Some("Roof".to_owned()),
        ..DeviceInfo::default()
    };
    let thing = Thing {
        unique_id: "1_power".to_owned(),
        kind: Kind::Power,
        name: "power".to_owned(),
    };
    let reports = Arc::new(AtomicUsize::new(0));
    let count = |event: &'static str| {
        let reports = reports.clone();
        let note = move |_: &Event| {
            reports.fetch_add(1, Ordering::SeqCst);
        };
        home.home.bus().async_listen_dyn(event, Arc::new(note))
    };
    let _changes = (count("state_changed"), count("state_reported"));
    let since = || reports.swap(0, Ordering::SeqCst);

    let mut board = Board::new(home.home.clone(), "test");
    assert!(!board.has(&thing));
    let show = |board: &mut Board, device: &DeviceInfo, state| {
        board.show(device, &thing, state, Attributes::new())
    };
    show(&mut board, &device, Some("5"))?;
    let id = "sensor.roof_power";
    assert_eq!(home.state(id).as_deref(), Some("5"));
    assert!(since() > 0);
    assert!(board.has(&thing));
    show(&mut board, &device, Some("5"))?;
    assert_eq!(since(), 0);
    show(&mut board, &device, None)?;
    assert_eq!(home.state(id).as_deref(), Some("unknown"));
    assert_eq!(since(), 1);

    // What was gone is back, also when it says the same.
    board.take_away("1_")?;
    assert_eq!(home.state(id).as_deref(), Some("unavailable"));
    show(&mut board, &device, None)?;
    assert_eq!(home.state(id).as_deref(), Some("unknown"));
    board.take_away("2_")?;
    assert_eq!(home.state(id).as_deref(), Some("unknown"));

    // It is called something else now, and is the same one.
    device.name = Some("Garage".to_owned());
    show(&mut board, &device, Some("5"))?;
    assert_eq!(home.state(id).as_deref(), Some("5"));
    let name = home.attribute(id, "friendly_name");
    assert_eq!(name, "Garage power");

    // An adapter ends when the home has.
    home.home.stop().await?;
    assert_eq!(board.take_away("1_"), Err(Refused::Stopped));
    assert_eq!(show(&mut board, &device, Some("6")), Err(Refused::Stopped));
    home.stop().await
}

/// A household throws one sensor out. The others go on, and what gets its id
/// afterwards is left alone.
#[tokio::test]
async fn what_somebody_has_removed_stays_away() -> TestResult {
    let home = TestHome::at(datetime!(2021-06-01 12:00 UTC), "UTC")?;
    let mut device = DeviceInfo {
        identifiers: vec![("test".to_owned(), "1".to_owned())],
        ..DeviceInfo::default()
    };
    let thing = |id: &str| Thing {
        unique_id: format!("1_{id}"),
        kind: Kind::Power,
        name: id.to_owned(),
    };
    let mut board = Board::new(home.home.clone(), "test");
    let show = |board: &mut Board, device: &DeviceInfo, state| {
        board.show(device, &thing("roof"), Some(state), Attributes::new())?;
        board.show(device, &thing("grid"), Some(state), Attributes::new())
    };
    show(&mut board, &device, "5")?;
    home.home.remove_entity("sensor.roof")?;
    show(&mut board, &device, "6")?;
    assert_eq!(home.state("sensor.roof"), None);
    assert_eq!(home.state("sensor.grid").as_deref(), Some("6"));

    let other = home.home.add(
        NewEntity {
            platform: "other".to_owned(),
            unique_id: "1".to_owned(),
            domain: "sensor".to_owned(),
            name: "roof".to_owned(),
            device: None,
        },
        None,
    )?;
    assert_eq!(other.id().as_deref(), Some("sensor.roof"));
    other.report("1", Attributes::new())?;
    show(&mut board, &device, "7")?;
    device.name = Some("House".to_owned());
    show(&mut board, &device, "8")?;
    assert_eq!(home.state("sensor.house_roof"), None);
    assert_eq!(home.home.own_entities("test").len(), 1);
    assert_eq!(home.state("sensor.roof").as_deref(), Some("1"));
    board.take_away("")?;
    assert_eq!(home.state("sensor.roof").as_deref(), Some("1"));
    assert_eq!(home.state("sensor.grid").as_deref(), Some("unavailable"));
    home.stop().await
}

/// Notes what it is asked for.
#[derive(Default)]
struct Notes(Mutex<Vec<Command>>);

impl Control for Notes {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        self.0.lock().push(command);
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn a_number_is_set_with_the_service_of_the_home() -> TestResult {
    let home = TestHome::at(datetime!(2021-06-01 12:00 UTC), "UTC")?;
    let mut device = DeviceInfo {
        identifiers: vec![("test".to_owned(), "1".to_owned())],
        ..DeviceInfo::default()
    };
    let thing = Thing {
        unique_id: "1_limit".to_owned(),
        kind: Kind::Setting,
        name: "limit".to_owned(),
    };
    let notes = Arc::new(Notes::default());
    let mut board = Board::new(home.home.clone(), "test");
    let set = |value: f64| json!({ "entity_id": "number.limit", "value": value });
    for (name, value) in [(None, 5.0), (Some("Roof"), 6.0)] {
        // Also after it has got another name.
        device.name = name.map(str::to_owned);
        let more = Attributes::from([("max".to_owned(), json!(10))]);
        board.show_with(&device, &thing, Some("1"), more, Some(notes.clone()))?;
        home.call("number.set_value", set(value)).await?;
    }
    let told = home.refused("number.set_value", set(11.0)).await?;
    assert!(told.contains("0 to 10"), "{told}");
    assert_eq!(
        *notes.0.lock(),
        [Command::Number(5.0), Command::Number(6.0)]
    );
    home.stop().await
}
