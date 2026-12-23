// SPDX-License-Identifier: Apache-2.0
//! What a thermostat makes of wishes at the edge of what it can.

use crate::home::climate::Thermostat;
use crate::home::point::Say;
use crate::home::thing::{Refusal, Thing, Wish};
use crate::installation::{self, Kind};
use crate::telegram::{GroupTelegram, Payload};
use crate::{GroupAddress, GroupService, IndividualAddress};
use tokio::time::Instant;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// It is moved by up to six steps of a degree from its own temperature, and the
/// file has wider limits.
const ROOM: &str = "climate: {name: Room, temperature_address: 6/0/1, \
                    target_temperature_state_address: 6/0/2, setpoint_shift_address: 6/0/3, \
                    setpoint_shift_state_address: 6/0/4, temperature_step: 1, min_temp: 5, \
                    max_temp: 35, operation_mode_address: 6/0/5, operation_modes: [comfort]}";

#[test]
fn as_far_as_it_goes() -> TestResult {
    let installation = installation::from_text(ROOM).map_err(|all| format!("{all:?}"))?;
    let entity = installation.entities.into_iter().next();
    let Some(Kind::Climate(config)) = entity.map(|entity| entity.kind) else {
        return Err("no thermostat".into());
    };
    let (mut room, now) = (Thermostat::new(*config), Instant::now());
    // 20 degrees, and no steps up or down.
    for (group, bytes) in [("6/0/2", vec![0x07, 0xd0]), ("6/0/4", vec![0])] {
        let telegram = GroupTelegram {
            source: IndividualAddress::from_raw(0x1101),
            destination: GroupAddress::parse(group)?,
            service: GroupService::Write,
            payload: Payload::Bytes(bytes),
        };
        assert!(room.hear(&telegram, false, now).is_news);
    }
    let to = GroupAddress::parse("6/0/3")?;
    for (degrees, steps) in [(22.0, 2), (30.0, 6), (9.0, 0xfa)] {
        let wish = Wish::Temperature {
            degrees,
            mode: None,
        };
        let expected = Say::write(to, Payload::Bytes(vec![steps]));
        assert_eq!(room.wish(&wish, now), Ok(vec![expected]));
    }
    let standby = Wish::Preset("standby".to_owned());
    assert_eq!(room.wish(&standby, now), Err(Refusal::NotSupported));
    Ok(())
}
