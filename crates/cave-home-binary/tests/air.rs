// SPDX-License-Identifier: Apache-2.0
//! `cave-home run` with a monitor for the air, as a household sets it up. The monitor
//! is this test. No real one has been connected yet.

#[path = "address/mod.rs"]
mod address;
#[path = "garden/program.rs"]
mod program;
#[path = "scratch/mod.rs"]
mod scratch;

use cave_home_energy::testing::{Device, Reply, TestError, TestResult};
use program::{Program, cave_home};
use scratch::Scratch;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

/// Upper bound for any single step.
const WAIT: Duration = Duration::from_secs(60);

const SAID: &str = r#"{"wifi": -50, "serialno": "02005e005301", "rco2": 1500, "atmp": 21.5,
    "boot": 3, "firmware": "3.1.4", "model": "I-9PSL"}"#;

fn home_with(settings: &str) -> Result<Scratch, TestError> {
    let folder = Scratch::new()?;
    let permissions = std::fs::Permissions::from_mode(0o700);
    std::fs::set_permissions(folder.path(), permissions)?;
    std::fs::write(folder.path().join("configuration.yaml"), settings)?;
    Ok(folder)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_monitor_in_the_settings_is_in_the_home() -> TestResult {
    let monitor = Device::plug_in(|_| Reply::With(200, SAID.to_owned())).await?;
    let (host, port) = (monitor.address.ip(), monitor.address.port());
    let folder = home_with(&format!(
        "airgradient:\n  - host: {host}\n    port: {port}\n    name: Bedroom\n    \
         scan_interval: 1\n"
    ))?;
    let place = folder.path().to_string_lossy();
    let (said, is_right) = cave_home(&["check-config", "--data-dir", &place])?;
    assert!(is_right, "{said}");
    assert!(monitor.asked().is_empty(), "it only looks at the settings");

    let mut home = Program::run(folder.path()).await?;
    home.wait_for("your home asks the monitor for the air at")
        .await?;
    // The third question comes when the second answer has been shown.
    monitor.is_asked("GET /measures/current", 3).await?;
    home.stop().await?;
    let (said, is_right) = cave_home(&["devices", "--data-dir", &place])?;
    assert!(is_right, "{said}");
    for id in [
        "sensor.bedroom_carbon_dioxide",
        "sensor.bedroom_temperature",
        "sensor.bedroom_air",
    ] {
        assert!(said.contains(id), "{id}: {said}");
    }
    Ok(())
}
