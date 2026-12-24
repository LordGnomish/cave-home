// SPDX-License-Identifier: Apache-2.0
//! What a device is asked when it joins, and what it is told to report.

use std::sync::Arc;
use std::time::Duration;

use tokio::time::{Instant, sleep};

use super::abilities::{
    CLIMATE, COOL_TO, COVER, HEAT_TO, LIFT, LOCAL_TEMPERATURE, LOCK, LOCK_STATE, RUNNING_STATE,
    SYSTEM_MODE, TILT,
};
use super::device::{Colour, Device, Endpoint, Stage, Zone};
use super::talk::Urgency;
use super::{Eui64, HUB_ENDPOINT, Inner, Known, MeshError, MeshEvent, Refresh, zdo};
use crate::color_control::{COLOR_CONTROL_CLUSTER_ID as COLOUR, attribute_id as colour_attribute};
use crate::ias_zone::{
    EnrollResponseCode, IAS_ZONE_CLUSTER_ID as IAS_ZONE, IasZoneCommand,
    attribute_id as zone_attribute,
};
use crate::level_control::LEVEL_CONTROL_CLUSTER_ID as LEVEL;
use crate::occupancy_sensing::OCCUPANCY_SENSING_CLUSTER_ID as OCCUPANCY;
use crate::onoff::ON_OFF_CLUSTER_ID as ON_OFF;
use crate::zcl::data_type::{AttributeValue, ZclDataType};
use crate::zcl::foundation::{ConfigureReporting, ReportingDirection, WriteAttributes};

pub const BASIC: u16 = 0x0000;
pub const POWER: u16 = 0x0001;
/// With these two a device finds out whether the hub is there. The hub has to
/// answer both (Base Device Behavior 3.1, 6.4, 7.3; ZCL revision 8, 3.16, 3.18).
pub const POLL_CONTROL: u16 = 0x0020;
pub const KEEP_ALIVE: u16 = 0x0025;
pub const SCENES: u16 = 0x0005;
pub const ILLUMINANCE: u16 = 0x0400;
pub const TEMPERATURE: u16 = 0x0402;
pub const HUMIDITY: u16 = 0x0405;

/// Its first attribute, `ZCLVersion`, is there in every device (3.2.2.2.1).
pub const ZCL_VERSION: u16 = 0x0000;
/// `BatteryPercentageRemaining` (3.3.2.2.3.2).
pub const BATTERY: u16 = 0x0021;
/// `MeasuredValue` of every measurement cluster, `OnOff`, `CurrentLevel` and
/// `Occupancy`.
pub const FIRST: u16 = 0x0000;

/// `ManufacturerName` and `ModelIdentifier` (3.2.2.2.5, 3.2.2.2.6).
const MANUFACTURER: u16 = 0x0004;
const MODEL: u16 = 0x0005;

/// An attribute the hub wants to hear of.
struct Wanted {
    attribute: u16,
    data_type: ZclDataType,
    /// The least and the most time between two reports, in seconds.
    least: u16,
    most: u16,
    /// How much it has to change, for a number.
    change: Option<AttributeValue>,
}

const HOUR: u16 = 3600;

/// What a cluster is told to report. The clusters say that these attributes
/// can be (ZCL revision 8, column "Access", "P"); how often is ours.
fn wanted(cluster: u16) -> Vec<Wanted> {
    use AttributeValue::{Int16, Uint8, Uint16};
    use ZclDataType as T;
    let of = |attribute, data_type, least, most, change| Wanted {
        attribute,
        data_type,
        least,
        most,
        change,
    };
    match cluster {
        ON_OFF => vec![of(FIRST, T::Boolean, 0, 600, None)],
        LEVEL => vec![of(FIRST, T::Uint8, 1, HOUR, Some(Uint8(1)))],
        COLOUR => vec![
            of(
                colour_attribute::CURRENT_HUE,
                T::Uint8,
                1,
                HOUR,
                Some(Uint8(1)),
            ),
            of(
                colour_attribute::CURRENT_SATURATION,
                T::Uint8,
                1,
                HOUR,
                Some(Uint8(1)),
            ),
            of(
                colour_attribute::CURRENT_X,
                T::Uint16,
                1,
                HOUR,
                Some(Uint16(100)),
            ),
            of(
                colour_attribute::CURRENT_Y,
                T::Uint16,
                1,
                HOUR,
                Some(Uint16(100)),
            ),
            of(
                colour_attribute::COLOR_TEMPERATURE_MIREDS,
                T::Uint16,
                1,
                HOUR,
                Some(Uint16(1)),
            ),
            of(colour_attribute::COLOR_MODE, T::Enum8, 1, HOUR, None),
        ],
        // Two halves of a percent, and at least twice a day: that is how the
        // hub knows that a sleeping device is still there.
        POWER => vec![of(BATTERY, T::Uint8, HOUR, 12 * HOUR, Some(Uint8(2)))],
        ILLUMINANCE => vec![of(FIRST, T::Uint16, 10, HOUR, Some(Uint16(500)))],
        TEMPERATURE => vec![of(FIRST, T::Int16, 10, HOUR, Some(Int16(20)))],
        HUMIDITY => vec![of(FIRST, T::Uint16, 10, HOUR, Some(Uint16(100)))],
        OCCUPANCY => vec![of(FIRST, T::Bitmap8, 0, HOUR, None)],
        COVER => vec![
            of(LIFT, T::Uint8, 1, HOUR, Some(Uint8(1))),
            of(TILT, T::Uint8, 1, HOUR, Some(Uint8(1))),
        ],
        // The document says it of the first one only. A device that cannot report
        // the others refuses just those.
        CLIMATE => vec![
            of(LOCAL_TEMPERATURE, T::Int16, 10, HOUR, Some(Int16(10))),
            of(COOL_TO, T::Int16, 1, HOUR, Some(Int16(10))),
            of(HEAT_TO, T::Int16, 1, HOUR, Some(Int16(10))),
            of(SYSTEM_MODE, T::Enum8, 1, HOUR, None),
            of(RUNNING_STATE, T::Bitmap16, 1, HOUR, None),
        ],
        LOCK => vec![of(LOCK_STATE, T::Enum8, 0, HOUR, None)],
        _ => Vec::new(),
    }
}

/// The attributes that say how a cluster is at the moment.
pub fn state_of(cluster: u16) -> Vec<u16> {
    if cluster == IAS_ZONE {
        return vec![zone_attribute::ZONE_STATUS];
    }
    let mut attributes: Vec<u16> = wanted(cluster)
        .iter()
        .map(|wanted| wanted.attribute)
        .collect();
    if cluster == COLOUR {
        // Nothing says that a device can report it.
        attributes.push(colour_attribute::COLOR_LOOP_ACTIVE);
    }
    attributes
}

/// Clusters whose commands a button sends.
pub const fn is_asked_by_buttons(cluster: u16) -> bool {
    matches!(cluster, ON_OFF | LEVEL | SCENES | COLOUR)
}

impl Inner {
    /// Find out what the device `address` is, and have it report to the hub, if
    /// that has not been done and nobody is at it.
    pub fn interview(self: &Arc<Self>, address: Eui64) {
        let begins = self.with_known(address, |known| {
            let is_due = !known.device.left && known.device.stage != Stage::Configured;
            is_due && !std::mem::replace(&mut known.interviewed, true)
        });
        if begins != Some(true) {
            return;
        }
        let inner = self.clone();
        self.spawn(async move {
            let done = inner.introduce(address).await;
            inner.with_known(address, |known| known.interviewed = false);
            match done {
                // If it was set back meanwhile, once more.
                Ok(()) => inner.interview(address),
                // It goes on when the device is heard again.
                Err(error) => {
                    tracing::debug!(target: "cave_home_zigbee", "{address}: {error}");
                }
            }
        });
    }

    /// Ask one that has not told what it is whether it is there. When it answers
    /// it is heard, and then the rest follows.
    pub async fn knock(&self, address: Eui64) {
        let question = zdo::cluster::NODE_DESC;
        let _ = self
            .ask_zdo(
                address,
                question,
                Urgency::Look,
                &zdo::about,
                zdo::node_kind,
            )
            .await;
    }

    async fn introduce(self: &Arc<Self>, address: Eui64) -> Result<(), MeshError> {
        let known = || {
            self.with_known(address, |known| (known.device.clone(), known.joins))
                .ok_or(MeshError::NoDevice)
        };
        let (device, joins) = known()?;
        if !device.is_described() {
            let described = self.describe(device).await?;
            self.set_device(&described, joins);
        }
        let (device, joins) = known()?;
        let configured = self.set_up(device).await?;
        self.with_known(address, |known| known.learned = Some(Instant::now()));
        self.set_device(&configured, joins);
        self.refresh(address, Urgency::Question).await;
        Ok(())
    }

    /// Keep what has been found out since the device had joined so often, except
    /// for what may have changed meanwhile.
    fn set_device(&self, found: &Device, joins: u32) {
        self.with(|state| {
            let Some(known) = state.devices.get_mut(&found.address) else {
                return;
            };
            let (short, left) = (known.device.short, known.device.left);
            let stage = if known.joins == joins {
                found.stage
            } else {
                // It has forgotten what it was told.
                Stage::Described
            };
            known.device = Device {
                short,
                stage,
                left,
                ..found.clone()
            };
            let event = MeshEvent::Device(known.device.clone());
            state.tell(&event);
            state.set_available(found.address, !left);
        });
        self.changed.notify_one();
    }

    async fn describe(&self, mut device: Device) -> Result<Device, MeshError> {
        let address = device.address;
        let question = zdo::cluster::NODE_DESC;
        device.kind = self
            .ask_zdo(
                address,
                question,
                Urgency::Question,
                &zdo::about,
                zdo::node_kind,
            )
            .await?;
        // From now on it is waited for, if it sleeps.
        self.with_known(address, |known| known.device.kind = device.kind);
        let ids = self
            .ask_zdo(
                address,
                zdo::cluster::ACTIVE_EP,
                Urgency::Question,
                &zdo::about,
                zdo::endpoints,
            )
            .await?;
        device.endpoints.clear();
        (device.manufacturer, device.model) = (None, None);
        for id in ids {
            let question = |sequence, short| zdo::simple_desc(sequence, short, id);
            let cluster = zdo::cluster::SIMPLE_DESC;
            match self
                .ask_zdo(
                    address,
                    cluster,
                    Urgency::Question,
                    &question,
                    zdo::endpoint,
                )
                .await
            {
                Ok(endpoint) => device.endpoints.push(endpoint),
                // One that it does not describe is one nobody can use.
                Err(MeshError::Refused) => {}
                Err(error) => return Err(error),
            }
        }
        let endpoints = device.endpoints.iter();
        let with_names = endpoints.filter(|endpoint| endpoint.serves(BASIC));
        let with_names: Vec<u8> = with_names.map(|endpoint| endpoint.id).collect();
        for id in with_names {
            if device.manufacturer.is_some() || device.model.is_some() {
                break;
            }
            // Some locks tell their name at another one than the first.
            let names = self
                .read(
                    address,
                    id,
                    BASIC,
                    &[MANUFACTURER, MODEL],
                    Urgency::Question,
                )
                .await;
            for (attribute, value) in answered(names)?.unwrap_or_default() {
                let name = value.as_text().and_then(readable);
                match attribute {
                    MANUFACTURER => device.manufacturer = name,
                    MODEL => device.model = name,
                    _ => {}
                }
            }
        }
        device.stage = Stage::Described;
        Ok(device)
    }

    async fn set_up(&self, mut device: Device) -> Result<Device, MeshError> {
        let hub = self.with(|state| state.hub).ok_or(MeshError::NotReady)?;
        let address = device.address;
        let mut endpoints = std::mem::take(&mut device.endpoints);
        for endpoint in &mut endpoints {
            let mut lock_reports = false;
            for cluster in endpoint.inputs.clone() {
                let records: Vec<u8> = wanted(cluster).iter().flat_map(record).collect();
                if records.is_empty() && cluster != POLL_CONTROL {
                    continue;
                }
                self.bind(address, endpoint.id, cluster, hub).await?;
                endpoint.checks_in |= cluster == POLL_CONTROL;
                if records.is_empty() {
                    continue;
                }
                // A device that cannot report what it is asked for says so,
                // and is asked for its values instead.
                let done = self
                    .ask_zcl(
                        (address, endpoint.id, cluster),
                        Urgency::Question,
                        0x06,
                        &records,
                        // A single success stands for all of them (2.5.8).
                        |frame| Some(frame.command_id == 0x07 && frame.payload == [0]),
                    )
                    .await;
                let reports = answered(done)?.unwrap_or(false);
                lock_reports |= cluster == LOCK && reports;
            }
            for cluster in endpoint.outputs.clone() {
                if is_asked_by_buttons(cluster) {
                    self.bind(address, endpoint.id, cluster, hub).await?;
                }
            }
            if endpoint.serves(COLOUR) {
                endpoint.colour = self.colour(address, endpoint.id).await?;
            }
            self.learn(address, endpoint, lock_reports).await?;
            if endpoint.serves(IAS_ZONE) {
                endpoint.zone = self.enrol(address, endpoint, hub).await?;
            }
        }
        device.endpoints = endpoints;
        device.stage = Stage::Configured;
        Ok(device)
    }

    /// Have `cluster` of an endpoint send what it says to the hub. A device
    /// that keeps no bindings refuses, and may report all the same.
    async fn bind(
        &self,
        address: Eui64,
        endpoint: u8,
        cluster: u16,
        hub: Eui64,
    ) -> Result<(), MeshError> {
        let question =
            |sequence, _: u16| zdo::bind(sequence, address, endpoint, cluster, hub, HUB_ENDPOINT);
        let answer = |answer: &[u8]| zdo::is_success(answer).then_some(());
        let bound = self
            .ask_zdo(
                address,
                zdo::cluster::BIND,
                Urgency::Question,
                &question,
                answer,
            )
            .await;
        answered(bound).map(|_| ())
    }

    /// What the Color Control cluster can do (ZCL revision 8, 5.2.2.2).
    async fn colour(&self, address: Eui64, endpoint: u8) -> Result<Option<Colour>, MeshError> {
        const CAPABILITIES: u16 = colour_attribute::COLOR_CAPABILITIES;
        const COLDEST: u16 = colour_attribute::COLOR_TEMP_PHYSICAL_MIN_MIREDS;
        const WARMEST: u16 = colour_attribute::COLOR_TEMP_PHYSICAL_MAX_MIREDS;
        let values = self
            .read(
                address,
                endpoint,
                COLOUR,
                &[CAPABILITIES, COLDEST, WARMEST],
                Urgency::Question,
            )
            .await;
        let Some(values) = answered(values)? else {
            return Ok(None);
        };
        let value = |attribute| {
            let (_, value) = values.iter().find(|(id, _)| *id == attribute)?;
            u16::try_from(value.as_u64()?).ok()
        };
        // Without them, or if they contradict each other, the whole range of
        // the attribute.
        let (coldest, warmest) = value(COLDEST)
            .zip(value(WARMEST))
            .filter(|(coldest, warmest)| coldest < warmest)
            .unwrap_or((0, 0xfeff));
        Ok(value(CAPABILITIES).map(|capabilities| Colour {
            capabilities,
            coldest,
            warmest,
        }))
    }

    /// Have a sensor tell the hub its alarms (ZCL revision 8, 8.2.2.2.3): it is
    /// given the address of the hub and, without waiting for its question, a
    /// number ("Auto-Enroll-Response"). If it asks all the same, it gets the
    /// same number.
    async fn enrol(
        &self,
        address: Eui64,
        endpoint: &Endpoint,
        hub: Eui64,
    ) -> Result<Option<Zone>, MeshError> {
        let id = endpoint.id;
        let kind = self
            .read(
                address,
                id,
                IAS_ZONE,
                &[zone_attribute::ZONE_TYPE],
                Urgency::Question,
            )
            .await;
        let kind = answered(kind)?
            .and_then(|values| values.first()?.1.as_u64())
            .and_then(|kind| u16::try_from(kind).ok());
        let number = endpoint
            .zone
            .map_or_else(|| self.free_zone(address), |zone| zone.number);
        // Before it can ask, so that it gets the same answer.
        self.with_known(address, |known| {
            let endpoints = &mut known.device.endpoints;
            if let Some(endpoint) = endpoints.iter_mut().find(|known| known.id == id) {
                let kind = kind.unwrap_or(0xffff);
                endpoint.zone = Some(Zone { kind, number });
            }
        });
        let hub = AttributeValue::Raw(ZclDataType::IeeeAddress, hub.0.to_le_bytes().to_vec());
        let writes = vec![(zone_attribute::IAS_CIE_ADDRESS, hub)];
        let written = self
            .ask_zcl(
                (address, id, IAS_ZONE),
                Urgency::Question,
                0x02,
                &WriteAttributes { writes }.encode(),
                |_| Some(()),
            )
            .await;
        answered(written)?;
        let enrolled = IasZoneCommand::ZoneEnrollResponse {
            code: EnrollResponseCode::Success,
            zone_id: number,
        };
        let sent = self
            .command(
                address,
                id,
                IAS_ZONE,
                enrolled.command_id(),
                &enrolled.encode_payload(),
            )
            .await;
        // A sleeping sensor may be asleep again. Then it asks by itself, or
        // needs no number: many report without.
        match sent {
            Err(MeshError::NoAnswer) => {}
            other => {
                answered(other)?;
            }
        }
        Ok(Some(Zone {
            kind: kind.unwrap_or(0xffff),
            number,
        }))
    }

    /// A number no other sensor has. There are 255 of them; after that one is
    /// given twice, which nothing here depends on.
    fn free_zone(&self, address: Eui64) -> u8 {
        let used: Vec<u8> = self.with(|state| {
            state
                .devices
                .values()
                .filter(|known| known.device.address != address)
                .flat_map(|known| &known.device.endpoints)
                .filter_map(|endpoint| endpoint.zone.map(|zone| zone.number))
                .collect()
        });
        (0..0xff)
            .find(|number| !used.contains(number))
            .unwrap_or(0xfe)
    }

    /// Ask a device for all its values. A sleeping one is asked when it wakes
    /// up.
    pub async fn refresh(&self, address: Eui64, urgency: Urgency) {
        let device = self.with_known(address, |known| {
            let is_due = known.refresh == Refresh::Over && !known.device.left && known.is_ready();
            is_due.then(|| {
                known.refresh = Refresh::Runs;
                known.device.clone()
            })
        });
        let Some(device) = device.flatten() else {
            return;
        };
        loop {
            let mut is_there = true;
            'all: for endpoint in &device.endpoints {
                for cluster in &endpoint.inputs {
                    let attributes = state_of(*cluster);
                    if attributes.is_empty() {
                        continue;
                    }
                    let read = self
                        .read(address, endpoint.id, *cluster, &attributes, urgency)
                        .await;
                    if answered(read).is_err() {
                        is_there = false;
                        break 'all;
                    }
                }
            }

            // Once more, however much has happened meanwhile.
            let again = self.with_known(address, |known| {
                let again = known.refresh == Refresh::Again && is_there;
                known.refresh = if again { Refresh::Runs } else { Refresh::Over };
                again
            });
            if again != Some(true) {
                return;
            }
        }
    }

    /// Something has happened at a device: ask it how it is, also if that is just
    /// being done.
    pub async fn something_happened(&self, address: Eui64) {
        let is_asked = self.with_known(address, |known| {
            let is_asked = known.refresh != Refresh::Over;
            if is_asked {
                known.refresh = Refresh::Again;
            }
            is_asked
        });
        if is_asked == Some(false) {
            self.refresh(address, Urgency::Question).await;
        }
    }

    /// Ask a device how it is and what it can do.
    pub async fn renew(&self, address: Eui64, urgency: Urgency) {
        self.refresh(address, urgency).await;
        self.learn_again(address).await;
        self.have_checked_in(address).await;
    }

    /// Tell a device that was set up before the hub knew of Poll Control where to
    /// ask for the hub. Once is enough: it keeps that.
    async fn have_checked_in(&self, address: Eui64) {
        let due = self.with(|state| {
            let known = state.devices.get(&address)?;
            let is_due =
                |endpoint: &&Endpoint| endpoint.serves(POLL_CONTROL) && !endpoint.checks_in;
            let endpoints = known.device.endpoints.iter().filter(is_due);
            let endpoints: Vec<u8> = endpoints.map(|endpoint| endpoint.id).collect();
            let is_there = known.is_ready() && !known.device.left;
            Some((state.hub.filter(|_| is_there)?, known.joins, endpoints))
        });
        let Some((hub, joins, endpoints)) = due else {
            return;
        };
        for id in endpoints {
            if self.bind(address, id, POLL_CONTROL, hub).await.is_err() {
                return;
            }
            self.with_known(address, |known| {
                let mut endpoints = known.device.endpoints.iter_mut();
                let endpoint = endpoints.find(|endpoint| endpoint.id == id);
                if let Some(endpoint) = endpoint.filter(|_| known.joins == joins) {
                    endpoint.checks_in = true;
                }
            });
            self.changed.notify_one();
        }
    }

    /// Ask what has become of a command, once the device has had the time to
    /// carry it out, which is `lasts` and a bit more. Most report by
    /// themselves, but not all. After several commands it is asked once, when
    /// the last one is done.
    pub fn look_later(self: &Arc<Self>, address: Eui64, endpoint: u8, lasts: Duration) {
        let inner = self.clone();
        let count = move |known: &mut Known| known.commands.get(&endpoint).copied();
        let command = self.with_known(address, count);
        self.spawn(async move {
            sleep(lasts + inner.config.timing.settle).await;
            if inner.with_known(address, count) != command {
                return;
            }
            let served = inner.with_known(address, |known| {
                let endpoint = known.device.endpoint(endpoint);
                endpoint.map(|endpoint| endpoint.inputs.clone())
            });
            let served = served.flatten().unwrap_or_default();
            for cluster in [ON_OFF, LEVEL, COLOUR, COVER, CLIMATE] {
                let attributes = state_of(cluster);
                if served.contains(&cluster) {
                    let read = inner
                        .read(address, endpoint, cluster, &attributes, Urgency::Question)
                        .await;
                    if answered(read).is_err() {
                        return;
                    }
                }
            }
        });
    }
}

/// Take a refusal for an answer, and silence too: the device is there and
/// cannot do this, or does not say so.
pub fn answered<T>(result: Result<T, MeshError>) -> Result<Option<T>, MeshError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(MeshError::Refused | MeshError::NoReply) => Ok(None),
        Err(error) => Err(error),
    }
}

/// A record of a Configure Reporting command.
fn record(wanted: &Wanted) -> Vec<u8> {
    ConfigureReporting {
        direction: ReportingDirection::Reported,
        attribute_id: wanted.attribute,
        data_type: wanted.data_type,
        min_interval: wanted.least,
        max_interval: wanted.most,
        reportable_change: wanted.change.clone(),
    }
    .encode()
}

/// A name without what makers put behind and into it: zeros, blanks, control
/// characters.
fn readable(name: &str) -> Option<String> {
    let name: String = name.chars().filter(|sign| !sign.is_control()).collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::super::{Known, Looks, Mesh, MeshConfig, Port};
    use super::*;
    use tokio::time::Instant;

    fn mesh(folder: &std::path::Path) -> Result<Mesh, MeshError> {
        let port = Port::Network {
            // Nobody listens there.
            address: "127.0.0.1:1".to_owned(),
        };
        Mesh::start(MeshConfig::new(port, folder))
    }

    /// One, two, four minutes, and never more than fifteen.
    #[test]
    fn a_silent_device_is_asked_less_and_less_often() {
        let minutes = [0, 1, 2, 3, 4, 40].map(|count| {
            let looks = Looks {
                count,
                ..Looks::default()
            };
            looks.pause(Duration::from_secs(60)).as_secs() / 60
        });
        assert_eq!(minutes, [1, 2, 4, 8, 15, 15]);
    }

    /// Nothing is heard of it for a minute, neither what it says itself nor what
    /// it was asked before.
    #[tokio::test]
    async fn a_removed_device_is_not_listened_to_for_a_while()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = std::env::temp_dir().join(format!("cave-home-gone-{}", std::process::id()));
        let mesh = mesh(&folder)?;
        let address = Eui64(7);
        let (_, mut events) = mesh.subscribe();
        let removed = |seconds| {
            let at = Instant::now().checked_sub(Duration::from_secs(seconds));
            mesh.inner.with(|state| {
                state.removed.extend(at.map(|at| (address, at)));
            });
        };
        removed(59);
        assert!(!mesh.inner.at(address, 1));
        let values = [(FIRST, AttributeValue::Uint8(1))];
        mesh.inner.tell_values(address, 1, LEVEL, &values);
        assert!(events.try_recv().is_err());
        removed(61);
        assert!(mesh.inner.at(address, 1));
        mesh.inner.tell_values(address, 1, LEVEL, &values);
        assert!(events.try_recv().is_ok());
        mesh.stop().await?;
        std::fs::remove_dir_all(&folder)?;
        Ok(())
    }

    /// The clock of a small computer is not set until it has the internet.
    #[tokio::test]
    async fn a_month_does_not_go_by_with_the_clock_being_set()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = std::env::temp_dir().join(format!("cave-home-month-{}", std::process::id()));
        let mesh = mesh(&folder)?;
        let now = super::super::seconds();
        let gone = |address| {
            mesh.inner
                .with(|state| state.gone.get(&Eui64(address)).copied())
        };
        mesh.inner.with(|state| {
            state.gone.insert(Eui64(1), Some(60));
            state.gone.insert(Eui64(2), Some(now - 31 * 24 * 3600));
            state.gone.insert(Eui64(3), None);
        });
        let is_gone = [1, 2, 3].map(|address| mesh.is_gone(Eui64(address)));
        assert_eq!(is_gone, [false, true, true]);
        mesh.inner.with(super::super::State::count_from_now);
        assert!(gone(1).flatten().is_some_and(|since| since >= now));
        assert_eq!(gone(2).flatten(), Some(now - 31 * 24 * 3600));
        assert_eq!(gone(3), Some(None));
        mesh.stop().await?;
        std::fs::remove_dir_all(&folder)?;
        Ok(())
    }

    /// The hub runs for weeks. Somebody sets the clock meanwhile.
    #[tokio::test]
    async fn the_month_begins_while_the_hub_runs() -> Result<(), Box<dyn std::error::Error>> {
        let folder = std::env::temp_dir().join(format!("cave-home-clock-{}", std::process::id()));
        let mesh = mesh(&folder)?;
        let now = super::super::seconds();
        mesh.inner
            .with(|state| state.gone.insert(Eui64(1), Some(60)));
        mesh.inner.look_around();
        let since = mesh.inner.with(|state| state.gone.get(&Eui64(1)).copied());
        assert!(since.flatten().is_some_and(|since| since >= now));
        mesh.stop().await?;
        std::fs::remove_dir_all(&folder)?;
        Ok(())
    }

    /// It has joined, and has not said what it is for a day.
    #[tokio::test]
    async fn one_that_never_says_what_it_is_is_forgotten() -> Result<(), Box<dyn std::error::Error>>
    {
        let folder = std::env::temp_dir().join(format!("cave-home-mute-{}", std::process::id()));
        let mesh = mesh(&folder)?;
        let since = |hours: u64| Instant::now().checked_sub(Duration::from_secs(hours * 3600));
        for (address, hours, stage) in [
            (1, 23, Stage::New),
            (2, 25, Stage::New),
            (3, 25, Stage::Described),
        ] {
            let mut device = Device::new(Eui64(address), 0x1000);
            device.stage = stage;
            let mut known = Known::new(device);
            known.since = since(hours).ok_or("the clock begins too late")?;
            mesh.inner
                .with(|state| state.devices.insert(Eui64(address), known));
        }
        let left = mesh.inner.with(|state| {
            state.forget_silent(Instant::now());
            let mut left: Vec<_> = state.devices.keys().map(|address| address.0).collect();
            left.sort_unstable();
            left
        });
        assert_eq!(left, [1, 3]);
        mesh.stop().await?;
        std::fs::remove_dir_all(&folder)?;
        Ok(())
    }

    /// It has left between its last answer and the moment that is written down.
    #[tokio::test]
    async fn a_device_that_leaves_while_it_is_set_up_has_left()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = std::env::temp_dir().join(format!("cave-home-left-{}", std::process::id()));
        let mesh = mesh(&folder)?;
        let address = Eui64(7);
        let mut found = Device::new(address, 0x1234);
        found.stage = Stage::Described;
        let mut known = Known::new(found.clone());
        known.device.left = true;
        known.device.short = 0x4321;
        mesh.inner
            .with(|state| state.devices.insert(address, known));
        mesh.inner.set_device(&found, 0);
        let (device, available) = mesh.devices().pop().ok_or("it is not known")?;
        assert!(device.left && !available);
        assert_eq!(device.short, 0x4321);
        mesh.stop().await?;
        std::fs::remove_dir_all(&folder)?;
        Ok(())
    }
}
