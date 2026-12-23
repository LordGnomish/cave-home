// SPDX-License-Identifier: Apache-2.0
//! What a blind makes of telegrams, by a clock that the test turns. It takes ten
//! seconds from one end to the other.

use super::ms;
use crate::home::cover::Blind;
use crate::home::point::{Heard, Say};
use crate::home::thing::{Thing, Wish};
use crate::installation::{self, Kind};
use crate::telegram::{GroupTelegram, Payload};
use crate::{GroupAddress, GroupService, IndividualAddress};
use tokio::time::Instant;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const LONG: &str = "3/0/1";
const STEP: &str = "3/1/1";
const AT: &str = "3/2/1";
const UP: Payload = Payload::Small(0);
const DOWN: Payload = Payload::Small(1);

struct Bench {
    blind: Blind,
    now: Instant,
}

impl Bench {
    /// A blind that is closed.
    fn closed() -> Result<Self, Box<dyn std::error::Error>> {
        let text = "cover: {name: Blind, move_long_address: 3/0/1, move_short_address: 3/1/1, \
                    position_state_address: 3/2/1, travelling_time_down: 10, travelling_time_up: \
                    10}";
        let installation = installation::from_text(text).map_err(|all| format!("{all:?}"))?;
        let entity = installation.entities.into_iter().next();
        let Some(Kind::Cover(config)) = entity.map(|entity| entity.kind) else {
            return Err("no blind".into());
        };
        let mut bench = Self {
            blind: Blind::new(*config),
            now: Instant::now(),
        };
        bench.hears(AT, Payload::Bytes(vec![255]), false)?;
        assert_eq!(bench.state(), ("closed".to_owned(), 0));
        Ok(bench)
    }

    fn hears(
        &mut self,
        group: &str,
        payload: Payload,
        is_own: bool,
    ) -> Result<Heard, crate::KnxError> {
        let telegram = GroupTelegram {
            source: IndividualAddress::from_raw(0x1101),
            destination: GroupAddress::parse(group)?,
            service: GroupService::Write,
            payload,
        };
        if is_own {
            self.blind.is_over(telegram.destination);
        }
        Ok(self.blind.hear(&telegram, is_own, self.now))
    }

    /// Somebody wants it so far open. Returns what the hub is to say.
    fn wants(&mut self, position: u8) -> Vec<(String, Payload)> {
        let say = self.blind.wish(&Wish::Position(position), self.now);
        said(say.unwrap_or_default())
    }

    /// So much time goes by. Returns what the hub says then.
    fn waits(&mut self, milliseconds: u64) -> Vec<(String, Payload)> {
        self.now += ms(milliseconds);
        if self
            .blind
            .next_at(self.now)
            .is_some_and(|at| at <= self.now)
        {
            said(self.blind.due(self.now))
        } else {
            Vec::new()
        }
    }

    fn state(&self) -> (String, u64) {
        let (state, attributes) = self.blind.shown(self.now);
        let position = attributes.get("current_position");
        let position = position.and_then(serde_json::Value::as_u64);
        (state.unwrap_or_default(), position.unwrap_or(999))
    }
}

fn said(say: Vec<Say>) -> Vec<(String, Payload)> {
    let say = say.into_iter();
    say.map(|say| (say.to.to_string(), say.value)).collect()
}

fn one(group: &str, payload: Payload) -> Vec<(String, Payload)> {
    vec![(group.to_owned(), payload)]
}

/// Both commands to go up are on their way when the first one is through.
#[test]
fn a_second_place_before_the_first_is_through() -> TestResult {
    let mut bench = Bench::closed()?;
    assert_eq!(bench.wants(30), one(LONG, UP));
    assert_eq!(bench.wants(50), one(LONG, UP));
    bench.hears(LONG, UP, true)?;
    bench.waits(100);
    bench.hears(LONG, UP, true)?;
    assert_eq!(bench.waits(4800), []);
    assert_eq!(bench.waits(100), one(STEP, UP));
    Ok(())
}

/// First further, and then back: what is behind it is no place on the way.
#[test]
fn a_second_place_the_other_way() -> TestResult {
    let mut bench = Bench::closed()?;
    bench.hears(AT, Payload::Bytes(vec![128]), false)?;
    assert_eq!(bench.wants(90), one(LONG, UP));
    assert_eq!(bench.wants(20), one(LONG, DOWN));
    bench.hears(LONG, UP, true)?;
    assert_eq!(bench.state().0, "opening");
    bench.waits(100);
    bench.hears(LONG, DOWN, true)?;
    assert_eq!(bench.state().0, "closing");
    assert_eq!(bench.waits(2900), []);
    assert_eq!(bench.waits(300), one(STEP, DOWN));
    Ok(())
}

/// No stop goes behind a command that is still on its way: it would stop that.
#[test]
fn no_stop_behind_a_newer_command() -> TestResult {
    let mut bench = Bench::closed()?;
    bench.wants(50);
    bench.hears(LONG, UP, true)?;
    bench.waits(4900);
    assert_eq!(bench.wants(80), one(LONG, UP));
    assert_eq!(bench.waits(200), []);
    // It comes through, late, and there is a stop for the new place.
    bench.hears(LONG, UP, true)?;
    assert_eq!(bench.waits(2700), []);
    assert_eq!(bench.waits(300), one(STEP, UP));

    // It does not come through, so the old one is overdue.
    let mut bench = Bench::closed()?;
    bench.wants(50);
    bench.hears(LONG, UP, true)?;
    bench.waits(4900);
    bench.wants(80);
    assert_eq!(bench.waits(200), []);
    // Something else that does not come through is not meant.
    bench.blind.is_over(GroupAddress::parse(STEP)?);
    assert_eq!(bench.waits(1), []);
    bench.blind.is_over(GroupAddress::parse(LONG)?);
    assert_eq!(bench.waits(1), one(STEP, UP));
    Ok(())
}

/// It is slow, and by the time the command is through it is there or past it.
#[test]
fn a_place_it_has_passed_already() -> TestResult {
    let mut bench = Bench::closed()?;
    bench.wants(90);
    bench.hears(LONG, UP, true)?;
    bench.waits(3000);
    bench.wants(40);
    bench.waits(1500);
    bench.hears(LONG, UP, true)?;
    assert_eq!(bench.waits(0), one(STEP, UP));
    Ok(())
}

/// It is wanted where it just is, on its way past.
#[test]
fn stay_where_you_are() -> TestResult {
    let mut bench = Bench::closed()?;
    // It stands there.
    assert_eq!(bench.wants(0), one(LONG, DOWN));
    let mut bench = Bench::closed()?;
    bench.hears(LONG, UP, false)?;
    bench.waits(5000);
    assert_eq!(bench.wants(50), one(STEP, UP));
    bench.hears(STEP, UP, true)?;
    assert_eq!(bench.wants(50), []);
    // It is about to go.
    assert_eq!(bench.wants(90), one(LONG, UP));
    assert_eq!(bench.wants(50), one(STEP, UP));
    Ok(())
}

/// It says itself where it is, and is quicker or slower than the file says.
#[test]
fn what_it_says_itself_counts() -> TestResult {
    let mut bench = Bench::closed()?;
    bench.wants(50);
    bench.hears(LONG, UP, true)?;
    bench.waits(2000);
    bench.hears(AT, Payload::Bytes(vec![153]), false)?;
    assert_eq!(bench.waits(900), []);
    assert_eq!(bench.waits(200), one(STEP, UP));

    // There already, or past it.
    for at in [127, 100] {
        let mut bench = Bench::closed()?;
        bench.wants(50);
        bench.hears(LONG, UP, true)?;
        bench.waits(2000);
        bench.hears(AT, Payload::Bytes(vec![at]), false)?;
        assert_eq!(bench.waits(0), one(STEP, UP), "{at}");
    }
    let mut bench = Bench::closed()?;
    bench.hears(AT, Payload::Bytes(vec![0]), false)?;
    bench.wants(50);
    bench.hears(LONG, DOWN, true)?;
    bench.waits(2000);
    bench.hears(AT, Payload::Bytes(vec![150]), false)?;
    assert_eq!(bench.waits(0), one(STEP, DOWN));
    Ok(())
}

/// When it should be there it is asked where it is.
#[test]
fn asked_at_the_end() -> TestResult {
    let mut bench = Bench::closed()?;
    bench.hears(LONG, UP, false)?;
    assert_eq!(bench.waits(9900), []);
    assert_eq!(bench.waits(100), one(AT, Payload::None));
    assert_eq!(bench.waits(2000), []);
    // Not if it has said so itself.
    bench.hears(LONG, DOWN, false)?;
    bench.waits(9000);
    bench.hears(AT, Payload::Bytes(vec![255]), false)?;
    assert_eq!(bench.waits(2000), []);
    // It is to say where it has stopped.
    bench.hears(LONG, UP, false)?;
    bench.waits(3000);
    let heard = bench.hears(STEP, UP, false)?;
    assert_eq!(heard.check, [GroupAddress::parse(AT)?]);
    assert_eq!(bench.waits(0), []);
    Ok(())
}

/// A stop that was not on the bus is said again as long as somebody wants it.
#[test]
fn a_stop_is_said_until_it_is_through() -> TestResult {
    let stopping = || -> Result<Bench, Box<dyn std::error::Error>> {
        let mut bench = Bench::closed()?;
        bench.wants(50);
        bench.hears(LONG, UP, true)?;
        assert_eq!(bench.waits(5000), one(STEP, UP));
        Ok(bench)
    };
    let mut bench = stopping()?;
    assert_eq!(said(bench.blind.once_more()), one(STEP, UP));
    bench.hears(STEP, UP, true)?;
    assert_eq!(said(bench.blind.once_more()), []);
    // Somebody has something else in mind.
    let mut bench = stopping()?;
    bench.wants(80);
    assert_eq!(said(bench.blind.once_more()), []);
    assert_eq!(bench.waits(100), []);
    // That does not come through, so the stop is still to be said.
    bench.blind.is_over(GroupAddress::parse(LONG)?);
    assert_eq!(bench.waits(0), one(STEP, UP));
    let mut bench = stopping()?;
    bench.hears(LONG, UP, false)?;
    assert_eq!(said(bench.blind.once_more()), []);
    assert!(!bench.blind.gives_up(bench.now));
    // Nothing helps, so it goes on.
    let mut bench = stopping()?;
    assert!(bench.blind.gives_up(bench.now));
    assert_eq!(bench.state().0, "opening");
    bench.waits(5000);
    assert_eq!(bench.state(), ("open".to_owned(), 100));
    assert_eq!(said(bench.blind.once_more()), []);
    Ok(())
}

/// Nothing that was to happen before the bus was gone happens after that.
#[test]
fn a_bus_that_is_gone() -> TestResult {
    let mut bench = Bench::closed()?;
    bench.wants(50);
    bench.hears(LONG, UP, true)?;
    assert_eq!(bench.waits(5000), one(STEP, UP));
    bench.wants(80);
    bench.blind.forget();
    assert_eq!(bench.waits(5000), []);
    assert_eq!(said(bench.blind.once_more()), []);
    // What was on its way then is not waited for.
    bench.hears(AT, Payload::Bytes(vec![255]), false)?;
    bench.wants(50);
    bench.hears(LONG, UP, true)?;
    assert_eq!(bench.waits(5000), one(STEP, UP));
    bench.blind.forget();
    assert_eq!(said(bench.blind.once_more()), []);
    Ok(())
}

/// As long as the stop is not through it goes on, and the home shows that.
#[test]
fn a_stop_that_takes_its_time() -> TestResult {
    let mut bench = Bench::closed()?;
    bench.wants(5);
    bench.hears(LONG, UP, true)?;
    assert_eq!(bench.waits(500), one(STEP, UP));
    bench.waits(1700);
    bench.hears(STEP, UP, true)?;
    assert_eq!(bench.state(), ("open".to_owned(), 22));
    // One that comes at once is taken to be right.
    let mut bench = Bench::closed()?;
    bench.wants(50);
    bench.hears(LONG, UP, true)?;
    bench.waits(5060);
    bench.hears(STEP, UP, true)?;
    assert_eq!(bench.state(), ("open".to_owned(), 50));
    Ok(())
}
