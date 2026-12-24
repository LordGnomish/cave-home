// SPDX-License-Identifier: Apache-2.0
//! What a thermostat makes of wishes at the edge of what it can.

use crate::home::climate::Thermostat;
use crate::home::thing::{Refusal, Thing, Voice, Wish};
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

/// A thermostat, and a way for the test to talk to it.
struct Bench {
    room: Thermostat,
    now: Instant,
}

impl Bench {
    fn new(text: &str) -> Result<Self, String> {
        let installation = installation::from_text(text).map_err(|all| format!("{all:?}"))?;
        let entity = installation.entities.into_iter().next();
        let Some(Kind::Climate(config)) = entity.map(|entity| entity.kind) else {
            return Err("no thermostat".to_owned());
        };
        Ok(Self {
            room: Thermostat::new(*config),
            now: Instant::now(),
        })
    }

    /// Returns the groups that are to say something soon.
    fn hears(&mut self, group: &str, bytes: &[u8]) -> Result<Vec<String>, crate::KnxError> {
        let telegram = GroupTelegram {
            source: IndividualAddress::from_raw(0x1101),
            destination: GroupAddress::parse(group)?,
            service: GroupService::Write,
            payload: Payload::Bytes(bytes.to_vec()),
        };
        let heard = self.room.hear(&telegram, Voice::Other, self.now);
        Ok(heard.check.iter().map(ToString::to_string).collect())
    }

    /// The bytes it sends to be so warm.
    fn wants(&mut self, degrees: f64) -> Result<Vec<Payload>, Refusal> {
        let wish = Wish::Temperature {
            degrees,
            mode: None,
        };
        let say = self.room.wish(&wish, self.now)?;
        Ok(say.into_iter().map(|say| say.value).collect())
    }
}

fn steps(steps: u8) -> Vec<Payload> {
    vec![Payload::Bytes(vec![steps])]
}

const TWENTY: [u8; 2] = [0x07, 0xd0];
const TWENTY_TWO: [u8; 2] = [0x0c, 0x4c];

#[test]
fn as_far_as_it_goes() -> TestResult {
    let mut bench = Bench::new(ROOM)?;
    bench.hears("6/0/2", &TWENTY)?;
    bench.hears("6/0/4", &[0])?;
    for (degrees, up) in [(22.0, 2), (26.0, 6), (14.0, 0xfa)] {
        assert_eq!(bench.wants(degrees), Ok(steps(up)));
    }
    // The file says 35, and the thermostat cannot do it.
    for degrees in [27.0, 13.0] {
        let why = "it can be set from 14 to 26 °C at the moment".to_owned();
        assert_eq!(bench.wants(degrees), Err(Refusal::Unsuitable(why)));
    }
    // What is shown as 26 can be set, although it is a little more than that.
    bench.hears("6/0/2", &[0x07, 0xcc])?;
    assert_eq!(bench.wants(26.0), Ok(steps(6)));
    let standby = Wish::Preset("standby".to_owned());
    let refused = bench.room.wish(&standby, bench.now);
    assert_eq!(refused, Err(Refusal::NotSupported));
    Ok(())
}

/// Between a command and the two answers to it one of them is old.
#[test]
fn twice_before_it_has_answered() -> TestResult {
    let mut bench = Bench::new(ROOM)?;
    bench.hears("6/0/2", &TWENTY)?;
    bench.hears("6/0/4", &[0])?;
    assert_eq!(bench.wants(22.0), Ok(steps(2)));
    // The hub has said it, and the thermostat tells the one and then the other.
    assert_eq!(bench.hears("6/0/3", &[2])?, ["6/0/2", "6/0/4"]);
    assert_eq!(bench.wants(23.0), Ok(steps(3)));
    bench.hears("6/0/4", &[2])?;
    assert_eq!(bench.wants(23.0), Ok(steps(3)));
    bench.hears("6/0/2", &TWENTY_TWO)?;
    assert_eq!(bench.wants(23.0), Ok(steps(3)));
    Ok(())
}

/// The same, and it tells its new temperature first.
#[test]
fn the_other_answer_first() -> TestResult {
    let mut bench = Bench::new(ROOM)?;
    bench.hears("6/0/2", &TWENTY)?;
    bench.hears("6/0/4", &[0])?;
    bench.hears("6/0/3", &[2])?;
    bench.hears("6/0/2", &TWENTY_TWO)?;
    assert_eq!(bench.wants(23.0), Ok(steps(3)));
    // It is asked once more, because nobody knows which came first.
    assert_eq!(bench.hears("6/0/4", &[2])?, ["6/0/2"]);
    bench.hears("6/0/2", &TWENTY_TWO)?;
    assert_eq!(bench.wants(23.0), Ok(steps(3)));
    Ok(())
}

/// Somebody turns the wheel at the wall, and it says so in one order or the
/// other.
#[test]
fn turned_at_the_wall() -> TestResult {
    let mut bench = Bench::new(ROOM)?;
    bench.hears("6/0/2", &TWENTY)?;
    bench.hears("6/0/4", &[0])?;
    // It is to say its temperature as well: that is another one now.
    assert_eq!(bench.hears("6/0/4", &[2])?, ["6/0/2"]);
    assert_eq!(bench.wants(23.0), Ok(steps(3)));
    bench.hears("6/0/2", &TWENTY_TWO)?;
    assert_eq!(bench.wants(23.0), Ok(steps(3)));
    // The same shift again changes nothing.
    assert_eq!(bench.hears("6/0/4", &[2])?, Vec::<String>::new());
    // It takes another temperature as its own, for the night for instance.
    bench.hears("6/0/2", &TWENTY)?;
    assert_eq!(bench.wants(21.0), Ok(steps(3)));
    bench.room.forget(bench.now);
    assert!(bench.wants(21.0).is_err());
    Ok(())
}
