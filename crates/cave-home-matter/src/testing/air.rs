// SPDX-License-Identifier: Apache-2.0
//! What a test says by hand, for everybody on this computer.

use super::TestResult;
use crate::discovery::{Announcement, Kind, Network};
use mdns_sd::{IfKind, ServiceDaemon, ServiceInfo};
use std::collections::{BTreeMap, HashMap};
use tokio::task::JoinHandle;

/// Announces what is in a [`Network::by_hand`] on the loopback of this
/// computer, so that a hub in another process finds it. It ends when this is
/// dropped.
pub struct OnAir {
    daemon: ServiceDaemon,
    following: JoinHandle<()>,
}

impl Drop for OnAir {
    fn drop(&mut self) {
        self.following.abort();
        let _ = self.daemon.shutdown();
    }
}

impl OnAir {
    /// # Errors
    /// Nobody can say anything in the network.
    pub fn new(network: &Network) -> TestResult<Self> {
        let daemon = ServiceDaemon::new()?;
        daemon.disable_interface(IfKind::All)?;
        daemon.enable_interface(IfKind::LoopbackV4)?;
        let (mut changes, speaker) = (network.changes(), daemon.clone());
        let following = tokio::spawn(async move {
            let mut said: BTreeMap<_, Announcement> = BTreeMap::new();
            loop {
                let now = changes.borrow_and_update().clone();
                for ((kind, _), device) in said.iter().filter(|(key, _)| !now.contains_key(*key)) {
                    let name = format!("{}.{}", device.instance, kind.service());
                    let _ = speaker.unregister(&name);
                }
                for (key, device) in &now {
                    if said.get(key) != Some(device) {
                        let service = service(key.0, device);
                        let _ = service.map(|service| speaker.register(service));
                    }
                }
                said = now;
                if changes.changed().await.is_err() {
                    return;
                }
            }
        });
        Ok(Self { daemon, following })
    }
}

fn service(kind: Kind, device: &Announcement) -> Option<ServiceInfo> {
    let address = device.addresses.first()?;
    let host = format!("{}.local.", device.instance);
    let text: HashMap<String, String> = device.text.clone().into_iter().collect();
    let (kind, name) = (kind.service(), &device.instance);
    ServiceInfo::new(kind, name, &host, address.ip(), address.port(), Some(text)).ok()
}
