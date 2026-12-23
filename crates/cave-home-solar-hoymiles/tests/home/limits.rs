// SPDX-License-Identifier: Apache-2.0
//! The limit of an inverter.

use crate::dtu::{Dtu, Manner, PASSWORD, config, home, inverter};
use cave_home_energy::testing::TestResult;
use cave_home_solar_hoymiles::home::{OpenDtu, OpenDtuConfig};
use serde_json::{Value, json};

const LIMIT: &str = "number.garage_power_limit";

fn set(value: f64) -> Value {
    json!({ "entity_id": LIMIT, "value": value })
}

#[tokio::test]
async fn the_limit_is_set_until_the_night() -> TestResult {
    let garage = inverter("116180000001", "Garage", 600.0, (2500.0, 1000.0));
    let dtu = Dtu::start(Manner::Locked, vec![garage]).await?;
    let home = home()?;
    let config = OpenDtuConfig {
        password: Some(PASSWORD.to_owned()),
        ..config(&dtu)?
    };
    let shown = format!("{config:?}");
    assert!(shown.contains("has_password: true"), "{shown}");
    assert!(!shown.contains(PASSWORD));
    let adapter = OpenDtu::start(config, &home.home)?;
    home.until_it_is(LIMIT, "100").await?;
    assert_eq!(home.attribute(LIMIT, "max"), json!(100));
    assert_eq!(home.attribute(LIMIT, "unit_of_measurement"), json!("%"));
    home.call("opendtu.set_value", set(50.0)).await?;
    home.until_it_is(LIMIT, "50").await?;
    let orders = dtu.device.orders();
    assert_eq!(orders.len(), 1);
    let order = orders[0].body.strip_prefix("data=").unwrap_or_default();
    let order: Value = serde_json::from_str(order)?;
    let expected = json!({ "serial": "116180000001", "limit_type": 1, "limit_value": 50.0 });
    assert_eq!(order, expected);

    let told = home.refused("opendtu.set_value", set(101.0)).await?;
    assert!(told.contains("takes 0 to 100, and not 101"), "{told}");
    dtu.refuses(Some(
        json!({ "type": "warning", "message": "Values are missing!" }),
    ));
    let told = home.refused("opendtu.set_value", set(60.0)).await?;
    assert!(told.contains("it did not take this value"), "{told}");
    assert_eq!(home.state(LIMIT).as_deref(), Some("50"));
    adapter.stop().await;
    home.stop().await
}

#[tokio::test]
async fn a_wrong_password_is_told() -> TestResult {
    let garage = inverter("1", "Garage", 600.0, (2500.0, 1000.0));
    let dtu = Dtu::start(Manner::New, vec![garage]).await?;
    let home = home()?;
    let config = OpenDtuConfig {
        password: Some("wrong".to_owned()),
        ..config(&dtu)?
    };
    let adapter = OpenDtu::start(config, &home.home)?;
    home.until_it_is(LIMIT, "100").await?;
    let told = home.refused("opendtu.set_value", set(50.0)).await?;
    assert!(told.contains("it wants another password"), "{told}");
    adapter.stop().await;
    home.stop().await
}
