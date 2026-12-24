// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a data folder, a network with a stick, and the wait
//! for something to be so.

use cave_home_zigbee::mesh::{Eui64, Mesh, MeshConfig, MeshEvent, MeshStatus, Port, Timing};
use cave_home_zigbee_stick::devices::Device;
use cave_home_zigbee_stick::stick::Stick;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::{Instant, sleep, timeout};

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects one to be quick.
pub const WAIT: Duration = Duration::from_secs(60);

static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A new, empty folder, removed when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> std::io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-zigbee-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // Left over from an earlier process with the same number, if at all.
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Settings for `stick`, in which nothing takes long.
pub fn config(stick: &Stick, scratch: &Scratch) -> MeshConfig {
    let port = Port::Network {
        address: stick.port.to_string(),
    };
    let mut config = MeshConfig::new(port, scratch.path());
    config.timing = Timing {
        answer: Duration::from_secs(5),
        retry: Duration::from_millis(20),
        retry_most: Duration::from_millis(100),
        settle: Duration::from_millis(50),
        lock_looks: [50, 100, 200, 400].map(Duration::from_millis),
        lock_silence: Duration::from_millis(500),
        ..Timing::default()
    };
    config
}

/// Start the network of `stick`, and wait until it runs.
pub async fn start(stick: &Stick, scratch: &Scratch) -> Result<Mesh, TestError> {
    let mesh = Mesh::start(config(stick, scratch))?;
    running(&mesh).await?;
    Ok(mesh)
}

pub async fn running(mesh: &Mesh) -> TestResult {
    let mut status = mesh.status();
    let is_running = |status: &MeshStatus| matches!(status, MeshStatus::Running { .. });
    let waited = timeout(WAIT, status.wait_for(is_running)).await;
    waited.map_err(|_| format!("it is {:?}", mesh.status().borrow()))??;
    Ok(())
}

/// Wait until the network waits for a stick, and return why.
pub async fn waiting(mesh: &Mesh) -> Result<String, TestError> {
    let mut status = mesh.status();
    let is_waiting = |status: &MeshStatus| matches!(status, MeshStatus::Waiting(_));
    let status = timeout(WAIT, status.wait_for(is_waiting)).await??;
    match &*status {
        MeshStatus::Waiting(why) => Ok(why.clone()),
        other => Err(format!("{other:?}").into()),
    }
}

/// Wait until `what` returns something.
pub async fn until<T>(name: &str, mut what: impl FnMut() -> Option<T>) -> Result<T, TestError> {
    let start = Instant::now();
    loop {
        if let Some(done) = what() {
            return Ok(done);
        }
        if start.elapsed() > WAIT {
            return Err(format!("waited in vain: {name}").into());
        }
        sleep(Duration::from_millis(2)).await;
    }
}

/// Wait until `what` is true.
pub async fn is_so(name: &str, mut what: impl FnMut() -> bool) -> TestResult {
    until(name, || what().then_some(())).await
}

/// Wait for an event of which `what` makes something.
pub async fn hear<T>(
    events: &mut UnboundedReceiver<MeshEvent>,
    mut what: impl FnMut(MeshEvent) -> Option<T>,
) -> Result<T, TestError> {
    let heard = timeout(WAIT, async {
        while let Some(event) = events.recv().await {
            if let Some(found) = what(event) {
                return Some(found);
            }
        }
        None
    });
    Ok(heard.await?.ok_or("the network has ended")?)
}

/// The value of an attribute, as soon as there is one.
pub async fn value(
    events: &mut UnboundedReceiver<MeshEvent>,
    from: u64,
    wanted: (u16, u16),
) -> Result<cave_home_zigbee::zcl::data_type::AttributeValue, TestError> {
    hear(events, |event| match event {
        MeshEvent::Value {
            address,
            cluster,
            attribute,
            value,
            ..
        } if address == Eui64(from) && (cluster, attribute) == wanted => Some(value),
        _ => None,
    })
    .await
}

/// Whether the hub is done with getting to know the device.
pub fn is_set_up(mesh: &Mesh, address: u64) -> bool {
    mesh.devices().iter().any(|(device, available)| {
        device.address == Eui64(address)
            && device.stage == cave_home_zigbee::mesh::Stage::Configured
            && *available
    })
}

/// Let `devices` join, and wait until the hub knows them all.
pub async fn add(stick: &Stick, mesh: &Mesh, devices: Vec<Device>) -> TestResult {
    let addresses: Vec<u64> = devices.iter().map(|device| device.address).collect();
    mesh.permit_join(Duration::from_secs(200)).await?;
    for device in devices {
        let address = device.address;
        if !stick.with(|world| world.join(device)) {
            return Err(format!("{address:#x} could not join").into());
        }
    }
    for address in addresses {
        is_so("the device is set up", || is_set_up(mesh, address)).await?;
    }
    mesh.stop_joining().await?;
    Ok(())
}
