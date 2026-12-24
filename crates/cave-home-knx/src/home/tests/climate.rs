// SPDX-License-Identifier: Apache-2.0
//! What a thermostat makes of wishes at the edge of what it can.

use super::courses::Lot;
use super::{minutes, ms};
use crate::dpt::dpt9;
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
const TWENTY_ONE: [u8; 2] = [0x0c, 0x1a];
const TWENTY_TWO: [u8; 2] = [0x0c, 0x4c];
const SEVENTEEN: [u8; 2] = [0x06, 0xa4];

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

/// Nothing is colder than the absolute zero, and a thermostat can say that it has
/// not measured anything. What it has said before that stays.
#[test]
fn what_is_no_temperature() -> TestResult {
    let mut bench = Bench::new(ROOM)?;
    bench.hears("6/0/1", &TWENTY)?;
    for none in [dpt9::encode(-273.5)?, dpt9::INVALID] {
        bench.hears("6/0/1", &none)?;
        let (_, attributes) = bench.room.shown(bench.now);
        let measured = attributes.get("current_temperature");
        assert_eq!(measured, Some(&20.0.into()), "{none:02x?}");
    }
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

/// It is turned at the wall, and what it says about its shift gets lost. The hub asks
/// for that, and does not count the next wish from a wrong temperature.
#[test]
fn a_shift_that_gets_lost() -> TestResult {
    for asked_after in [1100, 5000] {
        let mut bench = Bench::new(ROOM)?;
        bench.hears("6/0/2", &TWENTY)?;
        bench.hears("6/0/4", &[0])?;
        bench.now += minutes(1);
        assert_eq!(bench.hears("6/0/2", &TWENTY_TWO)?, ["6/0/4"]);
        bench.now += ms(asked_after);
        // The answer. If that took too long to belong together, both are asked for.
        assert_eq!(bench.hears("6/0/4", &[2])?, ["6/0/2"]);
        bench.hears("6/0/2", &TWENTY_TWO)?;
        assert_eq!(bench.wants(23.0), Ok(steps(3)), "{asked_after}");
    }
    Ok(())
}

/// Some tell the shift in degrees and not in steps. Down is less than none.
#[test]
fn turned_down_by_degrees() -> TestResult {
    let mut bench = Bench::new(&ROOM.replace(
        "temperature_step: 1",
        "temperature_step: 0.5, setpoint_shift_mode: DPT9002",
    ))?;
    bench.hears("6/0/2", &TWENTY)?;
    bench.hears("6/0/4", &dpt9::encode(0.0)?)?;
    let down = dpt9::encode(-1.5)?;
    assert_eq!(bench.hears("6/0/4", &down)?, ["6/0/2"]);
    assert_eq!(bench.hears("6/0/2", &dpt9::encode(18.5)?)?, [""; 0]);
    let three = Payload::Bytes(dpt9::encode(-3.0)?.to_vec());
    assert_eq!(bench.wants(17.0), Ok(vec![three]));
    Ok(())
}

/// The same, and it says its new temperature first, as some do.
#[test]
fn turned_at_the_wall_and_the_temperature_first() -> TestResult {
    let mut bench = Bench::new(ROOM)?;
    bench.hears("6/0/2", &TWENTY)?;
    bench.hears("6/0/4", &[0])?;
    // Two steps, one after the other.
    for (degrees, step) in [(TWENTY_ONE, 1), (TWENTY_TWO, 2)] {
        bench.hears("6/0/2", &degrees)?;
        bench.now += ms(100);
        assert_eq!(bench.hears("6/0/4", &[step])?, ["6/0/2"]);
        assert_eq!(bench.wants(23.0), Ok(steps(3)));
        bench.now += ms(400);
    }
    // It is asked for its temperature then, and that changes nothing.
    bench.hears("6/0/2", &TWENTY_TWO)?;
    assert_eq!(bench.wants(23.0), Ok(steps(3)));
    Ok(())
}

/// One temperature goes with one shift, whatever comes right behind them.
#[test]
fn a_temperature_belongs_to_one_shift() -> TestResult {
    let begin = || -> Result<Bench, Box<dyn std::error::Error>> {
        let mut bench = Bench::new(ROOM)?;
        bench.hears("6/0/2", &TWENTY)?;
        bench.hears("6/0/4", &[0])?;
        bench.hears("6/0/2", &TWENTY_TWO)?;
        bench.now += ms(100);
        Ok(bench)
    };
    // One more step, and its temperature is still to come.
    let mut bench = begin()?;
    bench.hears("6/0/4", &[2])?;
    bench.now += ms(300);
    bench.hears("6/0/4", &[3])?;
    assert_eq!(bench.wants(24.0), Ok(steps(4)));
    // Its own temperature is 22 °C now, and at once somebody wants 25 °C.
    let mut bench = begin()?;
    assert_eq!(bench.wants(25.0), Ok(steps(3)));
    bench.hears("6/0/3", &[3])?;
    bench.now += ms(100);
    bench.hears("6/0/4", &[3])?;
    assert_eq!(bench.wants(26.0), Ok(steps(4)));
    // What it said before the connection was gone is over.
    let mut bench = begin()?;
    bench.room.forget(bench.now);
    bench.hears("6/0/4", &[2])?;
    bench.hears("6/0/2", &TWENTY_TWO)?;
    bench.hears("6/0/4", &[3])?;
    assert_eq!(bench.wants(24.0), Ok(steps(4)));
    Ok(())
}

/// A temperature that has nothing to do with the shift behind it.
#[test]
fn a_shift_long_after_a_temperature() -> TestResult {
    let mut bench = Bench::new(ROOM)?;
    bench.hears("6/0/2", &TWENTY)?;
    bench.hears("6/0/4", &[0])?;
    // The night begins, and hours later somebody turns the wheel.
    bench.hears("6/0/2", &SEVENTEEN)?;
    bench.now += minutes(180);
    bench.hears("6/0/4", &[2])?;
    assert_eq!(bench.wants(20.0), Ok(steps(3)));
    // It tells both, in this order, and the next step does not count from the
    // temperature that belongs to the step before.
    bench.hears("6/0/2", &[0x07, 0x6c])?;
    bench.now += ms(300);
    bench.hears("6/0/4", &[3])?;
    assert_eq!(bench.wants(20.0), Ok(steps(3)));
    // One that is told again is not a new one.
    let mut bench = Bench::new(ROOM)?;
    bench.hears("6/0/4", &[0])?;
    bench.hears("6/0/2", &TWENTY)?;
    bench.now += minutes(10);
    bench.hears("6/0/2", &TWENTY)?;
    bench.hears("6/0/4", &[2])?;
    assert_eq!(bench.wants(23.0), Ok(steps(3)));
    Ok(())
}

/// A thermostat in the wall, which knows its own temperature and how far it is
/// shifted from that.
struct Real {
    own: f64,
    shift: i8,
    says_temperature_first: bool,
}

impl Real {
    /// What it says after a change, one after the other.
    fn says(&self) -> Result<[(&'static str, Vec<u8>); 2], crate::KnxError> {
        let target = self.own + f64::from(self.shift);
        let mut says = [
            ("6/0/2", dpt9::encode(target)?.to_vec()),
            ("6/0/4", vec![self.shift as u8]),
        ];
        if !self.says_temperature_first {
            says.reverse();
        }
        Ok(says)
    }
}

/// Days that are drawn by lot, as in [`courses`](super::courses): the wheel is turned
/// quicker than the thermostat says so, it has other temperatures for the night and
/// the day, and in between somebody wants it so warm.
#[test]
fn it_is_as_warm_as_somebody_wants() -> TestResult {
    for number in 1..=200 {
        let mut lot = Lot::new(number);
        let mut bench = Bench::new(ROOM)?;
        let mut real = Real {
            own: 20.0,
            shift: 0,
            says_temperature_first: lot.below(2) == 0,
        };
        for (group, bytes) in real.says()? {
            bench.hears(group, &bytes)?;
        }
        for _ in 0..30 {
            let mut says = Vec::new();
            match lot.below(4) {
                0 => {
                    real.own = 17.0 + lot.below(7) as f64;
                    let [first, second] = real.says()?;
                    let target = if first.0 == "6/0/2" { first } else { second };
                    says.push(target);
                }
                1 => {
                    let wanted = real.own - 6.0 + lot.below(13) as f64;
                    let say = bench.wants(wanted);
                    let shift = (wanted - real.own) as i8;
                    assert_eq!(say, Ok(steps(shift as u8)), "number {number}");
                    bench.hears("6/0/3", &[shift as u8])?;
                    real.shift = shift;
                    says.extend(real.says()?);
                }
                _ => {
                    for _ in 0..=lot.below(3) {
                        let shift = lot.below(13) as i8 - 6;
                        if shift != real.shift {
                            real.shift = shift;
                            says.extend(real.says()?);
                        }
                    }
                }
            }
            for (group, bytes) in says {
                bench.now += ms(15 + lot.below(400));
                bench.hears(group, &bytes)?;
            }
            bench.now += ms(2_000 + lot.below(5_000));
        }
    }
    Ok(())
}
