// SPDX-License-Identifier: Apache-2.0
//! A simulated lock that is connected to the broker of the home: what it says
//! and what it hears, as the documentation of Nuki's MQTT API 1.6 describes it.
//! Every name, number and value is of a home of ours.

use crate::support::{Hub, TestError, TestResult, within};
use crate::wire::{Heard, Wire};

/// Its number, as it is printed on it.
pub const ID: &str = "2B00F1C4";

/// What a lock says about itself when it connects: topic and payload.
pub type Says = Vec<(&'static str, String)>;

/// A lock with a sensor at the door, locked, and with good batteries.
pub fn front_door() -> Says {
    [
        ("deviceType", "4"),
        ("name", "Front door"),
        ("firmware", "4.9.3"),
        ("mode", "2"),
        ("state", "1"),
        ("batteryCritical", "false"),
        ("batteryChargeState", "74"),
        ("batteryCharging", "false"),
        ("keypadBatteryCritical", "false"),
        ("doorsensorState", "2"),
        ("doorsensorBatteryCritical", "false"),
        ("serverConnected", "true"),
        ("timestamp", "2026-12-23T18:00:00+00:00"),
    ]
    .map(|(name, value)| (name, value.to_owned()))
    .to_vec()
}

/// `says`, with other words for some of it. An empty one leaves it out.
pub fn but(says: Says, others: &[(&'static str, &str)]) -> Says {
    let mut says = says;
    for (name, value) in others {
        says.retain(|(known, _)| known != name);
        if !value.is_empty() {
            says.push((name, (*value).to_owned()));
        }
    }
    says
}

/// A lock that is connected.
pub struct Lock {
    id: &'static str,
    wire: Wire,
}

impl Lock {
    /// The front door, which is in the home when this returns.
    pub async fn at(hub: &Hub) -> Result<Self, TestError> {
        let lock = Self::connect(hub, &front_door()).await?;
        hub.until_it_is(crate::support::FRONT_DOOR, "locked")
            .await?;
        Ok(lock)
    }

    /// Connect, listen to commands, and say everything in `says`.
    pub async fn connect(hub: &Hub, says: &Says) -> Result<Self, TestError> {
        let mut lock = Self::arrive(hub, ID, true).await?;
        lock.listen().await?;
        lock.introduce(says).await?;
        Ok(lock)
    }

    /// Connect, and say nothing. `is_new`: the broker keeps nothing for it.
    pub async fn arrive(hub: &Hub, id: &'static str, is_new: bool) -> Result<Self, TestError> {
        let (name, will) = (format!("Nuki_{id}"), format!("nuki/{id}/connected"));
        let wire = Wire::connect(hub.address, &name, &will, is_new);
        let wire = within("the connection of the lock", wire).await??;
        Ok(Self { id, wire })
    }

    /// Listen to commands. A lock does not if `Allow locking` is off.
    pub async fn listen(&mut self) -> TestResult {
        for name in ["lockAction", "lock", "unlock"] {
            let topic = format!("nuki/{}/{name}", self.id);
            within("a subscription", self.wire.subscribe(&topic)).await??;
        }
        Ok(())
    }

    /// Say that it is there, and everything in `says`.
    pub async fn introduce(&mut self, says: &Says) -> TestResult {
        self.says("connected", "true").await?;
        for (name, value) in says {
            self.says(name, value).await?;
        }
        Ok(())
    }

    /// Say how something is, for the broker to keep.
    pub async fn says(&mut self, name: &str, value: &str) -> TestResult {
        let topic = format!("nuki/{}/{name}", self.id);
        self.wire.publish(&topic, value, true).await
    }

    /// Say what happens at the moment.
    pub async fn tells(&mut self, name: &str, value: &str) -> TestResult {
        let topic = format!("nuki/{}/{name}", self.id);
        self.wire.publish(&topic, value, false).await
    }

    /// Say one state after the other.
    pub async fn moves(&mut self, states: &[u8]) -> TestResult {
        for state in states {
            self.says("state", &state.to_string()).await?;
        }
        Ok(())
    }

    /// The next command.
    pub async fn hears(&mut self) -> Result<Heard, TestError> {
        let packet = within("a command", self.wire.packet()).await??;
        Wire::take_in(packet.ok_or("the broker has closed the connection")?)
    }

    /// The number of the next command, which has to be one that a lock obeys.
    pub async fn is_told(&mut self) -> Result<String, TestError> {
        let heard = self.hears().await?;
        assert_eq!(heard.topic, format!("nuki/{}/lockAction", self.id));
        assert!(!heard.retained, "it would hear that whenever it connects");
        Ok(heard.payload)
    }

    /// Lose the connection.
    pub fn loses_connection(self) {
        drop(self);
    }
}
