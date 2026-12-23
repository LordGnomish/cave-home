// SPDX-License-Identifier: Apache-2.0
//! What an adapter shows, and what of it reaches the home.

use cave_home_energy::testing::{TestHome, TestResult};
use cave_home_energy::{Board, Kind, Thing};
use cave_home_hub::{Attributes, DeviceInfo, Event};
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
    let id = show(&mut board, &device, Some("5"))?;
    assert_eq!(id, "sensor.roof_power");
    assert!(since() > 0);
    assert!(board.has(&thing));
    show(&mut board, &device, Some("5"))?;
    assert_eq!(since(), 0);
    show(&mut board, &device, None)?;
    assert_eq!(home.state(&id).as_deref(), Some("unknown"));
    assert_eq!(since(), 1);

    // What was gone is back, also when it says the same.
    board.take_away("1_")?;
    assert_eq!(home.state(&id).as_deref(), Some("unavailable"));
    show(&mut board, &device, None)?;
    assert_eq!(home.state(&id).as_deref(), Some("unknown"));
    board.take_away("2_")?;
    assert_eq!(home.state(&id).as_deref(), Some("unknown"));

    // It is called something else now, and is the same one.
    device.name = Some("Garage".to_owned());
    assert_eq!(show(&mut board, &device, Some("5"))?, id);
    let name = home.attribute(&id, "friendly_name");
    assert_eq!(name, "Garage power");
    home.stop().await
}
