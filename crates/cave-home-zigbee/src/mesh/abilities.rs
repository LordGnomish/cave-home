// SPDX-License-Identifier: Apache-2.0
//! What a blind, a thermostat and a lock say once about what they can do.

use super::device::{Covering, DoorLock, Endpoint, Thermostat};
use super::interview::answered;
use super::talk::Urgency;
use super::{Eui64, Inner, MeshError};
use crate::zcl::data_type::AttributeValue;

/// Window Covering (ZCL revision 8, 7.4).
pub const COVER: u16 = 0x0102;
/// `CurrentPositionLiftPercentage` and `CurrentPositionTiltPercentage`: 0 is
/// open, 100 is closed (7.4.2.1.2.8, 7.4.2.1.2.9).
pub const LIFT: u16 = 0x0008;
pub const TILT: u16 = 0x0009;
/// `WindowCoveringType` and `ConfigStatus`.
const COVER_KIND: u16 = 0x0000;
const COVER_STATUS: u16 = 0x0007;

/// Thermostat (ZCL revision 8, 6.3).
pub const CLIMATE: u16 = 0x0201;
pub const LOCAL_TEMPERATURE: u16 = 0x0000;
/// `OccupiedCoolingSetpoint` and `OccupiedHeatingSetpoint`, which count as well
/// if nobody knows whether somebody is there (6.3.2.2.2.2, 6.3.2.2.2.3).
pub const COOL_TO: u16 = 0x0011;
pub const HEAT_TO: u16 = 0x0012;
pub const SYSTEM_MODE: u16 = 0x001c;
pub const RUNNING_STATE: u16 = 0x0029;
/// `ControlSequenceOfOperation`.
const SEQUENCE: u16 = 0x001b;
/// What each temperature can be: as it is set up, and as the maker has built it.
const HEAT_LIMITS: [(u16, u16); 2] = [(0x0015, 0x0016), (0x0003, 0x0004)];
const COOL_LIMITS: [(u16, u16); 2] = [(0x0017, 0x0018), (0x0005, 0x0006)];

/// Door Lock (ZCL revision 8, 7.3).
pub const LOCK: u16 = 0x0101;
pub const LOCK_STATE: u16 = 0x0000;
/// `RequirePINForRFOperation`.
const NEEDS_CODE: u16 = 0x0033;

type Values = Vec<(u16, AttributeValue)>;

fn value(values: &Values, attribute: u16) -> Option<&AttributeValue> {
    let (_, value) = values.iter().find(|(id, _)| *id == attribute)?;
    Some(value)
}

fn small(values: &Values, attribute: u16) -> Option<u8> {
    u8::try_from(value(values, attribute)?.as_u64()?).ok()
}

/// The first of `pairs` that the device has and that makes sense, or `usual`.
fn limits(values: &Values, pairs: [(u16, u16); 2], usual: (i16, i16)) -> (i16, i16) {
    let hundredths = |attribute| i16::try_from(value(values, attribute)?.as_i64()?).ok();
    let mut found = pairs
        .into_iter()
        .filter_map(|(least, most)| hundredths(least).zip(hundredths(most)));
    found.find(|(least, most)| least < most).unwrap_or(usual)
}

impl Inner {
    /// Ask an endpoint for what it can do and will not say again.
    pub async fn learn(
        &self,
        address: Eui64,
        endpoint: &mut Endpoint,
        lock_reports: bool,
    ) -> Result<(), MeshError> {
        let id = endpoint.id;
        let ask = async |cluster, attributes: &[u16]| {
            let read = self.read(address, id, cluster, attributes, Urgency::Question);
            Ok::<_, MeshError>(answered(read.await)?.unwrap_or_default())
        };
        if endpoint.serves(COVER) {
            let values = ask(COVER, &[COVER_KIND, COVER_STATUS]).await?;
            endpoint.cover = Some(Covering {
                // The defaults of the document.
                kind: small(&values, COVER_KIND).unwrap_or(0),
                status: small(&values, COVER_STATUS).unwrap_or(0),
            });
        }
        if endpoint.serves(CLIMATE) {
            let mut attributes = vec![SEQUENCE];
            let pairs = HEAT_LIMITS.iter().chain(&COOL_LIMITS);
            attributes.extend(pairs.flat_map(|(least, most)| [*least, *most]));
            let values = ask(CLIMATE, &attributes).await?;
            endpoint.climate = Some(Thermostat {
                sequence: small(&values, SEQUENCE).unwrap_or(4),
                heat: limits(&values, HEAT_LIMITS, (700, 3000)),
                cool: limits(&values, COOL_LIMITS, (1600, 3200)),
            });
        }
        if endpoint.serves(LOCK) {
            let read = self.read(
                address,
                id,
                LOCK,
                &[LOCK_STATE, NEEDS_CODE],
                Urgency::Question,
            );
            // One that says nothing at all may be a lock.
            let values = answered(read.await)?;
            let has_state = values
                .as_ref()
                .is_none_or(|values| value(values, LOCK_STATE).is_some());
            let values = values.unwrap_or_default();
            endpoint.lock = Some(DoorLock {
                has_state,
                reports: lock_reports,
                needs_code: small(&values, NEEDS_CODE) == Some(1),
            });
        }
        Ok(())
    }
}

impl Endpoint {
    /// Whether it can do something that it has never been asked about.
    pub(super) fn is_to_be_asked(&self) -> bool {
        (self.serves(COVER) && self.cover.is_none())
            || (self.serves(CLIMATE) && self.climate.is_none())
            || (self.serves(LOCK) && self.lock.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_that_make_no_sense_are_not_taken() {
        let of = |numbers: &[(u16, i16)]| {
            let values = numbers.iter();
            let values = values.map(|(id, value)| (*id, AttributeValue::Int16(*value)));
            limits(&values.collect(), HEAT_LIMITS, (700, 3000))
        };
        assert_eq!(of(&[]), (700, 3000));
        assert_eq!(of(&[(0x15, 500), (0x16, 2500)]), (500, 2500));
        assert_eq!(of(&[(0x15, 500), (3, 600), (4, 2800)]), (600, 2800));
        assert_eq!(of(&[(0x15, 2500), (0x16, 500)]), (700, 3000));
        assert_eq!(
            of(&[(0x15, 0), (0x16, 0), (3, 600), (4, 2800)]),
            (600, 2800)
        );
    }
}
