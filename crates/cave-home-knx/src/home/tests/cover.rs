// SPDX-License-Identifier: Apache-2.0
//! What a blind makes of telegrams, by a clock that the test turns. It takes ten
//! seconds from one end to the other.

use super::ms;
use crate::home::cover::Blind;
use crate::home::point::{Heard, Say};
use crate::home::thing::{Thing, Voice, Wish};
use crate::installation::{self, Kind};
use crate::telegram::{GroupTelegram, Payload};
use crate::{GroupAddress, GroupService, IndividualAddress};
use std::fmt::Write as _;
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
    /// What the hub has said.
    said: Vec<Say>,
}

impl Bench {
    /// A blind with these fields, and with those for up, down and a step unless they
    /// have their own.
    fn with(fields: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let mut text = format!("cover: {{name: Blind, {fields}");
        for (field, group) in [("move_long_address", LONG), ("move_short_address", STEP)] {
            if !fields.contains(field) && !fields.contains("position_address") {
                write!(text, ", {field}: {group}")?;
            }
        }
        text.push('}');
        let installation = installation::from_text(&text).map_err(|all| format!("{all:?}"))?;
        let entity = installation.entities.into_iter().next();
        let Some(Kind::Cover(config)) = entity.map(|entity| entity.kind) else {
            return Err("no blind".into());
        };
        Ok(Self {
            blind: Blind::new(*config),
            now: Instant::now(),
            said: Vec::new(),
        })
    }

    /// A blind that is closed.
    fn closed() -> Result<Self, Box<dyn std::error::Error>> {
        let mut bench = Self::with(
            "position_state_address: 3/2/1, travelling_time_down: 10, travelling_time_up: 10",
        )?;
        bench.hears(AT, Payload::Bytes(vec![255]), Voice::Other)?;
        assert_eq!(bench.state(), ("closed".to_owned(), 0));
        Ok(bench)
    }

    fn hears(
        &mut self,
        group: &str,
        payload: Payload,
        voice: Voice,
    ) -> Result<Heard, crate::KnxError> {
        let telegram = telegram(GroupService::Write, group, payload)?;
        if voice.is_own() {
            self.blind.is_over(telegram.destination);
        }
        Ok(self.blind.hear(&telegram, voice, self.now))
    }

    /// Somebody wants something. Returns what the hub is to say.
    fn asks_for(&mut self, wish: &Wish) -> Vec<Say> {
        self.blind.wish(wish, self.now).unwrap_or_default()
    }

    /// Somebody wants it so far open.
    fn orders(&mut self, position: u8) -> Vec<Say> {
        self.asks_for(&Wish::Position(position))
    }

    /// The turn of these has come. Returns what the hub says now.
    fn turn_of(&mut self, say: Vec<Say>, voice: Voice) -> Vec<Said> {
        let say = say.into_iter();
        let say = say.filter_map(|say| self.blind.say_now(say, voice, self.now));
        let say: Vec<Say> = say.collect();
        self.said.extend(say.iter().cloned());
        said(say)
    }

    /// The same if the line has nothing else to do: it is their turn at once.
    fn wants(&mut self, position: u8) -> Vec<Said> {
        let say = self.orders(position);
        self.turn_of(say, Voice::Order)
    }

    /// So much time goes by. Returns what the hub says then.
    fn waits(&mut self, milliseconds: u64) -> Vec<Said> {
        self.now += ms(milliseconds);
        let next = self.blind.next_at(self.now);
        if next.is_some_and(|at| at <= self.now) {
            let say = self.blind.due(self.now);
            // A question is none of the things that it says itself.
            if say.iter().any(|say| say.service == GroupService::Read) {
                return said(say);
            }
            return self.turn_of(say, Voice::Own);
        }
        Vec::new()
    }

    /// `payload` to `group`, which the hub has said, did not get to the bus. Returns
    /// what it says once more.
    fn loses(
        &mut self,
        group: &str,
        payload: Payload,
    ) -> Result<Vec<Said>, Box<dyn std::error::Error>> {
        let lost = (group.to_owned(), payload);
        let mut all = self.said.iter().rev();
        let lost = all.find(|say| (say.to.to_string(), say.value.clone()) == lost);
        let lost = lost.cloned().ok_or("the hub has not said that")?;
        self.blind.is_over(lost.to);
        let again = self.blind.once_more(&lost, self.now);
        Ok(self.turn_of(again.into_iter().collect(), Voice::Own))
    }

    /// Somebody has asked `group`, and this is the answer.
    fn answers(&mut self, group: &str, payload: Payload) -> Result<Heard, crate::KnxError> {
        let telegram = telegram(GroupService::Response, group, payload)?;
        Ok(self.blind.hear(&telegram, Voice::Other, self.now))
    }

    /// Whether the home says that nobody has told it where it is.
    fn is_assumed(&self) -> bool {
        let (_, attributes) = self.blind.shown(self.now);
        attributes.get("assumed_state") == Some(&true.into())
    }

    fn state(&self) -> (String, u64) {
        let (state, attributes) = self.blind.shown(self.now);
        let position = attributes.get("current_position");
        let position = position.and_then(serde_json::Value::as_u64);
        (state.unwrap_or_default(), position.unwrap_or(999))
    }
}

fn telegram(
    service: GroupService,
    group: &str,
    payload: Payload,
) -> Result<GroupTelegram, crate::KnxError> {
    Ok(GroupTelegram {
        source: IndividualAddress::from_raw(0x1101),
        destination: GroupAddress::parse(group)?,
        service,
        payload,
    })
}

/// A group and what the hub says to it.
type Said = (String, Payload);

fn said(say: Vec<Say>) -> Vec<Said> {
    let say = say.into_iter();
    say.map(|say| (say.to.to_string(), say.value)).collect()
}

fn one(group: &str, payload: Payload) -> Vec<Said> {
    vec![(group.to_owned(), payload)]
}

/// Both commands to go up are on their way when the first one is through.
#[test]
fn a_second_place_before_the_first_is_through() -> TestResult {
    let mut bench = Bench::closed()?;
    assert_eq!(bench.wants(30), one(LONG, UP));
    assert_eq!(bench.wants(50), one(LONG, UP));
    bench.hears(LONG, UP, Voice::Order)?;
    bench.waits(100);
    bench.hears(LONG, UP, Voice::Order)?;
    assert_eq!(bench.waits(4800), []);
    assert_eq!(bench.waits(100), one(STEP, UP));
    Ok(())
}

/// First further, and then back: what is behind it is no place on the way.
#[test]
fn a_second_place_the_other_way() -> TestResult {
    let mut bench = Bench::closed()?;
    bench.hears(AT, Payload::Bytes(vec![128]), Voice::Other)?;
    assert_eq!(bench.wants(90), one(LONG, UP));
    assert_eq!(bench.wants(20), one(LONG, DOWN));
    bench.hears(LONG, UP, Voice::Order)?;
    assert_eq!(bench.state().0, "opening");
    bench.waits(100);
    bench.hears(LONG, DOWN, Voice::Order)?;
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
    bench.hears(LONG, UP, Voice::Order)?;
    bench.waits(4900);
    assert_eq!(bench.wants(80), one(LONG, UP));
    assert_eq!(bench.waits(200), []);
    // It comes through, late, and there is a stop for the new place.
    bench.hears(LONG, UP, Voice::Order)?;
    assert_eq!(bench.waits(2700), []);
    assert_eq!(bench.waits(300), one(STEP, UP));

    // It does not come through, so the old one is overdue.
    let mut bench = Bench::closed()?;
    bench.wants(50);
    bench.hears(LONG, UP, Voice::Order)?;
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

/// Before a command is through somebody wants something else, and that is lost. Then
/// the first one counts.
#[test]
fn a_newer_command_that_is_lost() -> TestResult {
    let going = || -> Result<Bench, Box<dyn std::error::Error>> {
        let mut bench = Bench::closed()?;
        assert_eq!(bench.wants(50), one(LONG, UP));
        let close = bench.asks_for(&Wish::Close);
        bench.hears(LONG, UP, Voice::Order)?;
        bench.waits(1000);
        assert_eq!(bench.turn_of(close, Voice::Order), one(LONG, DOWN));
        Ok(bench)
    };
    let mut bench = going()?;
    assert_eq!(bench.loses(LONG, DOWN)?, []);
    assert_eq!(bench.waits(3900), []);
    assert_eq!(bench.waits(100), one(STEP, UP));
    // The same if it is lost because the connection ends.
    let mut bench = going()?;
    bench.blind.forget(bench.now);
    bench.now += ms(1000);
    assert_eq!(bench.blind.is_back(bench.now), None);
    assert_eq!(bench.waits(0), one(LONG, UP));
    bench.hears(LONG, UP, Voice::Own)?;
    assert_eq!(bench.waits(3000), one(STEP, UP));
    Ok(())
}

/// A stop is lost, and what was wanted after it as well. Both were wanted by somebody
/// who has heard that by now, so it goes on to its place.
#[test]
fn two_commands_that_are_lost() -> TestResult {
    let mut bench = Bench::closed()?;
    bench.wants(90);
    bench.hears(LONG, UP, Voice::Order)?;
    bench.waits(3000);
    let stop = bench.asks_for(&Wish::Stop);
    assert_eq!(bench.turn_of(stop, Voice::Order), one(STEP, UP));
    let close = bench.asks_for(&Wish::Close);
    assert_eq!(bench.loses(STEP, UP)?, []);
    assert_eq!(bench.turn_of(close, Voice::Order), one(LONG, DOWN));
    assert_eq!(bench.loses(LONG, DOWN)?, []);
    assert_eq!(bench.waits(5900), []);
    assert_eq!(bench.waits(100), one(STEP, UP));
    Ok(())
}

/// An older command for all takes it along, and it does not go back at once because
/// something newer waits. That is refused when the connection ends.
#[test]
fn a_way_back_that_has_to_wait() -> TestResult {
    let mut bench = Bench::closed()?;
    bench.wants(50);
    bench.hears(LONG, UP, Voice::Order)?;
    bench.waits(2000);
    bench.orders(80);
    bench.hears(LONG, DOWN, Voice::Outdated)?;
    assert_eq!(bench.waits(0), []);
    bench.blind.forget(bench.now);
    bench.now += ms(500);
    assert_eq!(bench.blind.is_back(bench.now), None);
    assert_eq!(bench.waits(0), one(LONG, UP));
    bench.hears(LONG, UP, Voice::Own)?;
    assert_eq!(bench.waits(3400), []);
    assert_eq!(bench.waits(100), one(STEP, UP));
    // The older command was to stop all. One that stands is left where it is, and
    // that is known.
    let mut bench = Bench::closed()?;
    bench.wants(50);
    bench.hears(LONG, UP, Voice::Order)?;
    bench.waits(2000);
    bench.orders(80);
    bench.hears(STEP, UP, Voice::Outdated)?;
    assert_eq!(bench.waits(0), []);
    bench.blind.forget(bench.now);
    bench.now += ms(500);
    assert_eq!(bench.blind.is_back(bench.now), None);
    assert_eq!(bench.waits(0), []);
    assert_eq!(bench.state(), ("open".to_owned(), 20));
    Ok(())
}

/// All are on their way to a place, and somebody stops this one. If the hub has to say
/// once more what it wanted of all, after a break of the connection for instance, this
/// one stays. If all of them were stopped it goes along.
#[test]
fn stopped_alone_on_the_way_of_all() -> TestResult {
    let fields = "move_long_address: [3/0/1, 3/0/0], move_short_address: [3/1/1, 3/1/0], \
                  stop_address: [3/4/1, 3/4/0], position_state_address: 3/2/1, \
                  travelling_time_down: 10, travelling_time_up: 10";
    for (group, voice, stays) in [
        ("3/4/1", Voice::Order, true),
        ("3/4/1", Voice::Other, true),
        (STEP, Voice::Other, true),
        ("3/4/0", Voice::Other, false),
        ("3/1/0", Voice::Other, false),
        // The hub stops something else that has the same address.
        ("3/4/1", Voice::Neighbour, false),
    ] {
        let going = || -> Result<Bench, Box<dyn std::error::Error>> {
            let mut bench = Bench::with(fields)?;
            bench.hears(AT, Payload::Bytes(vec![255]), Voice::Other)?;
            bench.hears("3/0/0", UP, Voice::Neighbour)?;
            bench.waits(2000);
            bench.hears(group, UP, voice)?;
            assert_eq!(bench.state(), ("open".to_owned(), 20), "{group}");
            bench.waits(1000);
            bench.hears("3/0/0", UP, Voice::Neighbour)?;
            Ok(bench)
        };
        // It is stopped at once, or comes back if the bus is slow.
        let said = [one("3/4/1", DOWN), one(LONG, DOWN)];
        let said = said.map(|said| if stays { said } else { Vec::new() });
        for (milliseconds, said) in [0, 1000].into_iter().zip(said) {
            let mut bench = going()?;
            assert_eq!(bench.waits(milliseconds), said, "{group}, {voice:?}");
        }
    }
    Ok(())
}

/// The hub is about to send it on after a break, and somebody wants something else.
/// If that is lost it goes on all the same.
#[test]
fn a_newer_command_that_is_lost_after_a_break() -> TestResult {
    for wish in [Wish::Close, Wish::Position(20), Wish::Stop] {
        let mut bench = Bench::closed()?;
        bench.wants(50);
        bench.hears(LONG, UP, Voice::Order)?;
        bench.waits(3000);
        bench.blind.forget(bench.now);
        bench.now += ms(1000);
        assert_eq!(bench.blind.is_back(bench.now), None);
        let own = bench.blind.due(bench.now);
        let newer = bench.asks_for(&wish);
        assert_eq!(bench.turn_of(own, Voice::Own), [], "{wish:?}");
        let newer = bench.turn_of(newer, Voice::Order);
        assert_eq!(newer.len(), 1, "{wish:?}");
        assert_eq!(bench.waits(0), [], "{wish:?}");
        for (group, payload) in newer {
            bench.loses(&group, payload)?;
        }
        bench.blind.gives_up(bench.now);
        assert_eq!(bench.waits(0), one(LONG, UP), "{wish:?}");
        bench.hears(LONG, UP, Voice::Own)?;
        assert_eq!(bench.waits(1000), one(STEP, UP), "{wish:?}");
    }
    Ok(())
}

/// It is slow, and by the time the command is through it is there or past it.
#[test]
fn a_place_it_has_passed_already() -> TestResult {
    let mut bench = Bench::closed()?;
    bench.wants(90);
    bench.hears(LONG, UP, Voice::Order)?;
    bench.waits(3000);
    bench.wants(40);
    bench.waits(1500);
    bench.hears(LONG, UP, Voice::Order)?;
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
    bench.hears(LONG, UP, Voice::Other)?;
    bench.waits(5000);
    assert_eq!(bench.wants(50), one(STEP, UP));
    bench.hears(STEP, UP, Voice::Order)?;
    assert_eq!(bench.wants(50), []);
    // It is about to go.
    assert_eq!(bench.wants(90), one(LONG, UP));
    let here = bench.orders(50);
    bench.hears(LONG, UP, Voice::Order)?;
    assert_eq!(bench.turn_of(here, Voice::Order), one(STEP, UP));
    Ok(())
}

/// It says itself where it is, and is quicker or slower than the file says.
#[test]
fn what_it_says_itself_counts() -> TestResult {
    let mut bench = Bench::closed()?;
    bench.wants(50);
    bench.hears(LONG, UP, Voice::Order)?;
    bench.waits(2000);
    bench.hears(AT, Payload::Bytes(vec![153]), Voice::Other)?;
    assert_eq!(bench.waits(900), []);
    assert_eq!(bench.waits(200), one(STEP, UP));

    // There already, or past it.
    for at in [127, 100] {
        let mut bench = Bench::closed()?;
        bench.wants(50);
        bench.hears(LONG, UP, Voice::Order)?;
        bench.waits(2000);
        bench.hears(AT, Payload::Bytes(vec![at]), Voice::Other)?;
        assert_eq!(bench.waits(0), one(STEP, UP), "{at}");
    }
    let mut bench = Bench::closed()?;
    bench.hears(AT, Payload::Bytes(vec![0]), Voice::Other)?;
    bench.wants(50);
    bench.hears(LONG, DOWN, Voice::Order)?;
    bench.waits(2000);
    bench.hears(AT, Payload::Bytes(vec![150]), Voice::Other)?;
    assert_eq!(bench.waits(0), one(STEP, DOWN));
    Ok(())
}

/// When it should be there it is asked where it is.
#[test]
fn asked_at_the_end() -> TestResult {
    let mut bench = Bench::closed()?;
    bench.hears(LONG, UP, Voice::Other)?;
    assert_eq!(bench.waits(9900), []);
    assert_eq!(bench.waits(100), one(AT, Payload::None));
    assert_eq!(bench.waits(2000), []);
    // Not if it has said so itself.
    bench.hears(LONG, DOWN, Voice::Other)?;
    bench.waits(9000);
    bench.hears(AT, Payload::Bytes(vec![255]), Voice::Other)?;
    assert_eq!(bench.waits(2000), []);
    // It is to say where it has stopped.
    bench.hears(LONG, UP, Voice::Other)?;
    bench.waits(3000);
    let heard = bench.hears(STEP, UP, Voice::Other)?;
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
        bench.hears(LONG, UP, Voice::Order)?;
        assert_eq!(bench.waits(5000), one(STEP, UP));
        Ok(bench)
    };
    let mut bench = stopping()?;
    assert_eq!(bench.loses(STEP, UP)?, one(STEP, UP));
    bench.hears(STEP, UP, Voice::Own)?;
    assert_eq!(bench.loses(STEP, UP)?, []);
    // Somebody has something else in mind.
    let mut bench = stopping()?;
    bench.wants(80);
    assert_eq!(bench.loses(STEP, UP)?, []);
    assert_eq!(bench.waits(100), []);
    // That does not come through, so the stop is still to be said.
    assert_eq!(bench.loses(LONG, UP)?, []);
    assert_eq!(bench.waits(0), one(STEP, UP));
    let mut bench = stopping()?;
    bench.hears(LONG, UP, Voice::Other)?;
    assert_eq!(bench.loses(STEP, UP)?, []);
    assert_eq!(bench.blind.gives_up(bench.now), None);
    // Nothing helps, so it goes on.
    let mut bench = stopping()?;
    assert!(bench.blind.gives_up(bench.now).is_some());
    assert_eq!(bench.state().0, "opening");
    bench.waits(5000);
    assert_eq!(bench.state(), ("open".to_owned(), 100));
    assert_eq!(bench.loses(STEP, UP)?, []);
    // One that stands goes nowhere.
    let say = bench.asks_for(&Wish::Stop);
    assert_eq!(bench.turn_of(say, Voice::Order), one(STEP, UP));
    assert_eq!(bench.blind.gives_up(bench.now), None);
    Ok(())
}

/// The same for somebody who wants it to stay where it just is.
#[test]
fn a_stop_that_somebody_wants_is_said_until_it_is_through() -> TestResult {
    let mut bench = Bench::closed()?;
    bench.wants(90);
    bench.hears(LONG, UP, Voice::Order)?;
    bench.waits(5000);
    for wish in [Wish::Position(50), Wish::Stop] {
        let say = bench.asks_for(&wish);
        assert!(say.iter().all(|say| say.is_urgent), "{wish:?}");
        assert_eq!(bench.turn_of(say, Voice::Order), one(STEP, UP), "{wish:?}");
        assert_eq!(bench.loses(STEP, UP)?, one(STEP, UP), "{wish:?}");
        // A button that was pressed before it was through changes nothing.
        bench.hears(LONG, UP, Voice::Other)?;
        assert_eq!(bench.loses(STEP, UP)?, one(STEP, UP), "{wish:?}");
    }
    bench.hears(STEP, UP, Voice::Order)?;
    // The place it was to go to before is nobody's wish any more.
    assert_eq!(bench.waits(9000), []);
    assert_eq!(bench.state(), ("open".to_owned(), 50));
    Ok(())
}

/// Nothing helps, and whoever wanted that is told. It goes on to where it was to go
/// before.
#[test]
fn a_stop_that_somebody_wants_in_vain() -> TestResult {
    for wish in [Wish::Position(50), Wish::Stop] {
        let mut bench = Bench::closed()?;
        bench.wants(90);
        bench.hears(LONG, UP, Voice::Order)?;
        bench.waits(5000);
        let say = bench.asks_for(&wish);
        bench.turn_of(say, Voice::Order);
        assert_eq!(bench.waits(3000), [], "{wish:?}");
        assert_eq!(bench.blind.gives_up(bench.now), None, "{wish:?}");
        assert_eq!(bench.waits(900), [], "{wish:?}");
        assert_eq!(bench.waits(100), one(STEP, UP), "{wish:?}");
        // It is there before the stop is given up. One stop at a time is enough.
        let mut bench = Bench::closed()?;
        bench.wants(90);
        bench.hears(LONG, UP, Voice::Order)?;
        bench.waits(5000);
        let say = bench.asks_for(&wish);
        bench.turn_of(say, Voice::Order);
        assert_eq!(bench.waits(4500), [], "{wish:?}");
        assert_eq!(bench.blind.gives_up(bench.now), None, "{wish:?}");
        assert_eq!(bench.waits(0), one(STEP, UP), "{wish:?}");
        // The same if the connection ends.
        let mut bench = Bench::closed()?;
        bench.wants(90);
        bench.hears(LONG, UP, Voice::Order)?;
        bench.waits(5000);
        let say = bench.asks_for(&wish);
        bench.turn_of(say, Voice::Order);
        bench.blind.forget(bench.now);
        bench.now += ms(1000);
        assert_eq!(bench.blind.is_back(bench.now), None, "{wish:?}");
        assert_eq!(bench.waits(0), one(LONG, UP), "{wish:?}");
        bench.hears(LONG, UP, Voice::Own)?;
        assert_eq!(bench.waits(3000), one(STEP, UP), "{wish:?}");
    }
    Ok(())
}

/// Until it is its turn it goes on. Then the way to its place may be another one,
/// or none.
#[test]
fn the_way_is_that_of_the_moment() -> TestResult {
    let mut bench = Bench::closed()?;
    bench.hears(LONG, UP, Voice::Other)?;
    bench.waits(4000);
    let half = bench.orders(50);
    assert!(half.iter().all(|say| !say.is_urgent));
    // It has passed the place.
    bench.waits(3000);
    assert_eq!(bench.turn_of(half, Voice::Order), one(LONG, DOWN));
    bench.hears(LONG, DOWN, Voice::Order)?;
    assert_eq!(bench.waits(1900), []);
    assert_eq!(bench.waits(100), one(STEP, DOWN));
    bench.hears(STEP, DOWN, Voice::Own)?;
    assert_eq!(bench.state(), ("open".to_owned(), 50));
    // It is just there.
    let mut bench = Bench::closed()?;
    bench.hears(LONG, UP, Voice::Other)?;
    bench.waits(4000);
    let half = bench.orders(50);
    bench.waits(900);
    assert_eq!(bench.turn_of(half, Voice::Order), one(STEP, UP));
    // It has been stopped there by somebody else.
    let mut bench = Bench::closed()?;
    bench.hears(LONG, UP, Voice::Other)?;
    bench.waits(4000);
    let half = bench.orders(50);
    bench.waits(1000);
    bench.hears(STEP, UP, Voice::Other)?;
    assert_eq!(bench.turn_of(half, Voice::Order), []);
    // And nothing of that is waited for.
    bench.hears(LONG, UP, Voice::Other)?;
    assert_eq!(bench.waits(9000), one(AT, Payload::None));
    Ok(())
}

/// Somebody asks for the last value of these groups, a panel at the wall for
/// instance.
#[test]
fn an_answer_moves_nothing() -> TestResult {
    let mut bench = Bench::closed()?;
    assert_eq!(bench.answers(LONG, UP)?, Heard::default());
    assert_eq!(bench.state(), ("closed".to_owned(), 0));
    bench.wants(50);
    bench.hears(LONG, UP, Voice::Order)?;
    bench.waits(2000);
    for (group, value) in [(LONG, DOWN), (STEP, UP)] {
        assert_eq!(bench.answers(group, value)?, Heard::default());
    }
    assert_eq!(bench.state(), ("opening".to_owned(), 20));
    assert_eq!(bench.waits(3000), one(STEP, UP));
    Ok(())
}

/// For a blind that goes to places by itself an answer tells where it was sent
/// last. If nobody knows more, it is there.
#[test]
fn an_answer_about_the_last_place() -> TestResult {
    let mut bench = Bench::with("position_address: 3/3/1, travelling_time_down: 10")?;
    bench.answers("3/3/1", Payload::Bytes(vec![102]))?;
    assert_eq!(bench.state(), ("open".to_owned(), 60));
    bench.hears("3/3/1", Payload::Bytes(vec![204]), Voice::Other)?;
    bench.waits(1000);
    bench.answers("3/3/1", Payload::Bytes(vec![102]))?;
    assert_eq!(bench.state(), ("closing".to_owned(), 50));
    Ok(())
}

/// Nothing that was to happen before the bus was gone happens after that, except
/// for a blind that is still on its way to a place: it comes there.
#[test]
fn a_bus_that_is_gone() -> TestResult {
    let going = || -> Result<Bench, Box<dyn std::error::Error>> {
        let mut bench = Bench::closed()?;
        bench.wants(50);
        bench.hears(LONG, UP, Voice::Order)?;
        bench.waits(3000);
        Ok(bench)
    };
    // The bus is there again before the blind is at its place.
    let mut bench = going()?;
    bench.blind.forget(bench.now);
    bench.now += ms(1000);
    assert_eq!(bench.blind.is_back(bench.now), None);
    assert_eq!(bench.state(), ("opening".to_owned(), 40));
    assert_eq!(bench.waits(0), one(LONG, UP));
    // That gets lost, like anything else.
    assert_eq!(bench.loses(LONG, UP)?, one(LONG, UP));
    assert_eq!(bench.waits(0), []);
    bench.hears(LONG, UP, Voice::Own)?;
    assert_eq!(bench.waits(900), []);
    assert_eq!(bench.waits(100), one(STEP, UP));
    // Behind it: it comes back, also if the stop was said and did not get through.
    let mut bench = going()?;
    assert_eq!(bench.waits(2000), one(STEP, UP));
    bench.blind.forget(bench.now);
    bench.now += ms(2000);
    assert_eq!(bench.blind.is_back(bench.now), None);
    assert_eq!(bench.waits(0), one(LONG, DOWN));
    bench.hears(LONG, DOWN, Voice::Own)?;
    assert_eq!(bench.waits(2000), one(STEP, DOWN));
    // Somebody at the wall has been quicker.
    let mut bench = going()?;
    bench.blind.forget(bench.now);
    bench.now += ms(1000);
    assert_eq!(bench.blind.is_back(bench.now), None);
    let say = bench.blind.due(bench.now);
    bench.hears(LONG, DOWN, Voice::Other)?;
    assert_eq!(bench.turn_of(say, Voice::Own), []);
    assert_eq!(bench.waits(1), []);
    Ok(())
}

/// The bus is there again when it is at its end. It stays there, and the home knows
/// that.
#[test]
fn a_bus_that_is_gone_for_long() -> TestResult {
    let mut bench = Bench::closed()?;
    bench.wants(50);
    bench.hears(LONG, UP, Voice::Order)?;
    bench.waits(3000);
    bench.blind.forget(bench.now);
    bench.now += ms(60_000);
    let told = bench.blind.is_back(bench.now);
    assert_eq!(
        told.map(|(group, words)| (group.to_string(), words.0)),
        Some((STEP.to_owned(), "nobody could stop"))
    );
    assert_eq!(bench.waits(0), []);
    assert_eq!(bench.state(), ("open".to_owned(), 100));
    // One that stood is still there, as far as anybody knows.
    bench.blind.forget(bench.now);
    bench.now += ms(60_000);
    assert_eq!(bench.blind.is_back(bench.now), None);
    assert_eq!(bench.waits(0), []);
    assert_eq!(bench.state(), ("open".to_owned(), 100));
    Ok(())
}

/// What the bus has said since there is a connection is sure. What the home knew
/// before that may be wrong by now, and it says so.
#[test]
fn what_nobody_has_said_since_a_break() -> TestResult {
    let fields = "position_address: 3/3/1, position_state_address: 3/2/1, move_long_address: \
                  3/0/1, move_short_address: 3/1/1, travelling_time_down: 10, \
                  travelling_time_up: 10";
    let hundred = |hundredths: u8| Payload::Bytes(vec![hundredths]);
    let mut bench = Bench::with(fields)?;
    assert!(bench.is_assumed());
    for (group, value, is_sure) in [
        (LONG, UP, true),
        (AT, hundred(255), true),
        // Somebody wants it at a place that it finds itself.
        ("3/3/1", hundred(51), true),
        // A step, or a stop, says nothing about the place.
        (STEP, UP, false),
    ] {
        let place = bench.state();
        bench.blind.forget(bench.now);
        assert_eq!(bench.blind.is_back(bench.now), None);
        assert_eq!(bench.state(), place, "{group}");
        assert!(bench.is_assumed(), "{group}");
        bench.hears(group, value, Voice::Other)?;
        assert_eq!(bench.is_assumed(), !is_sure, "{group}");
        bench.waits(10_000);
    }
    // It is asked for the place where it was sent last. That it is there is more than
    // a guess, and that it went up or down once is nothing about where it is.
    bench.blind.forget(bench.now);
    bench.answers(LONG, DOWN)?;
    assert!(bench.is_assumed());
    bench.answers("3/3/1", hundred(204))?;
    assert_eq!(bench.state(), ("open".to_owned(), 20));
    assert!(!bench.is_assumed());
    // One that is still on its way is not there yet.
    bench.hears(LONG, UP, Voice::Other)?;
    bench.waits(1000);
    bench.blind.forget(bench.now);
    bench.answers("3/3/1", hundred(204))?;
    assert_eq!(bench.state(), ("opening".to_owned(), 30));
    Ok(())
}

/// One that goes to its end comes there without a bus. The home knows that, and
/// nobody has to say it again.
#[test]
fn a_way_to_the_end_without_a_bus() -> TestResult {
    let going = || -> Result<Bench, Box<dyn std::error::Error>> {
        let mut bench = Bench::closed()?;
        bench.hears(LONG, UP, Voice::Order)?;
        bench.waits(1000);
        bench.blind.forget(bench.now);
        Ok(bench)
    };
    let mut bench = going()?;
    bench.now += ms(1000);
    assert_eq!(bench.blind.is_back(bench.now), None);
    assert_eq!(bench.state(), ("opening".to_owned(), 20));
    assert_eq!(bench.waits(0), []);
    // The hub brings all others back to their place.
    bench.hears(LONG, DOWN, Voice::Neighbour)?;
    assert_eq!(bench.waits(0), one(LONG, UP));
    let mut bench = going()?;
    bench.now += ms(60_000);
    assert_eq!(bench.blind.is_back(bench.now), None);
    assert_eq!(bench.waits(0), []);
    assert_eq!(bench.state(), ("open".to_owned(), 100));
    Ok(())
}

/// Nobody knows where it is until it has been at one of its ends.
#[test]
fn the_first_way_takes_its_time() -> TestResult {
    let mut bench = Bench::with("travelling_time_down: 10, travelling_time_up: 20")?;
    assert_eq!(bench.state(), (String::new(), 999));
    bench.hears(LONG, UP, Voice::Other)?;
    assert_eq!(bench.state(), ("opening".to_owned(), 999));
    assert_eq!(bench.orders(50), []);
    bench.waits(19_900);
    assert_eq!(bench.state(), ("opening".to_owned(), 999));
    bench.waits(100);
    assert_eq!(bench.state(), ("open".to_owned(), 100));
    // Stopped before that it is anywhere.
    let mut bench = Bench::with("travelling_time_down: 10, travelling_time_up: 20")?;
    bench.hears(LONG, DOWN, Voice::Other)?;
    bench.waits(5000);
    bench.hears(STEP, DOWN, Voice::Other)?;
    assert_eq!(bench.state(), (String::new(), 999));
    Ok(())
}

/// It goes a way of its own when the stop for all blinds comes.
#[test]
fn a_stop_for_the_others() -> TestResult {
    let mut bench = Bench::with(
        "move_long_address: [3/0/1, 3/0/0], stop_address: [3/4/1, 3/4/0], travelling_time_down: \
         10, travelling_time_up: 10",
    )?;
    bench.hears(LONG, DOWN, Voice::Other)?;
    bench.waits(10_000);
    // All go up, and are stopped half way by the hub.
    bench.hears("3/0/0", UP, Voice::Other)?;
    bench.waits(5000);
    bench.hears("3/4/0", DOWN, Voice::Neighbour)?;
    assert_eq!(bench.waits(0), []);
    assert_eq!(bench.state(), ("open".to_owned(), 50));
    // This one is sent on by somebody before the others are stopped.
    bench.hears("3/0/0", UP, Voice::Other)?;
    bench.wants(80);
    bench.hears(LONG, UP, Voice::Order)?;
    bench.waits(1000);
    bench.hears("3/4/0", DOWN, Voice::Neighbour)?;
    assert_eq!(bench.waits(0), one(LONG, UP));
    bench.hears(LONG, UP, Voice::Own)?;
    assert_eq!(bench.waits(2000), one("3/4/1", DOWN));
    bench.hears("3/4/1", DOWN, Voice::Own)?;
    assert_eq!(bench.state(), ("open".to_owned(), 80));
    // The same on its way to an end, and when the others are sent back and stopped at
    // once.
    bench.hears(LONG, DOWN, Voice::Other)?;
    bench.waits(1000);
    bench.hears("3/4/0", DOWN, Voice::Neighbour)?;
    assert_eq!(bench.waits(0), one(LONG, DOWN));
    bench.hears(LONG, DOWN, Voice::Own)?;
    bench.hears("3/0/0", UP, Voice::Neighbour)?;
    bench.hears("3/4/0", DOWN, Voice::Neighbour)?;
    assert_eq!(bench.waits(0), one(LONG, DOWN));
    bench.hears(LONG, DOWN, Voice::Own)?;
    // Or stopped and sent back, before this one has been sent on.
    bench.hears("3/4/0", DOWN, Voice::Neighbour)?;
    bench.hears("3/0/0", UP, Voice::Neighbour)?;
    assert_eq!(bench.waits(0), one(LONG, DOWN));
    bench.hears(LONG, DOWN, Voice::Own)?;
    // All have to be sent on their way once more, and this one stays where it is.
    bench.waits(1000);
    bench.hears("3/4/1", DOWN, Voice::Other)?;
    bench.hears("3/0/0", UP, Voice::Neighbour)?;
    assert_eq!(bench.waits(0), one("3/4/1", DOWN));
    bench.hears("3/4/1", DOWN, Voice::Own)?;
    // Somebody who stops all means all.
    bench.hears(LONG, DOWN, Voice::Other)?;
    bench.waits(500);
    bench.hears("3/4/0", DOWN, Voice::Other)?;
    assert_eq!(bench.waits(0), []);
    Ok(())
}

/// The same for blinds that go to a place by themselves.
#[test]
fn a_place_for_the_others() -> TestResult {
    let mut bench = Bench::with(
        "position_address: [3/3/1, 3/3/0], stop_address: [3/4/1, 3/4/0], travelling_time_down: \
         10, travelling_time_up: 10",
    )?;
    bench.hears("3/3/1", Payload::Bytes(vec![0]), Voice::Other)?;
    bench.wants(60);
    bench.hears("3/3/1", Payload::Bytes(vec![102]), Voice::Order)?;
    bench.waits(1000);
    // Both of these were wanted before.
    let back = one("3/3/1", Payload::Bytes(vec![102]));
    bench.hears("3/3/0", Payload::Bytes(vec![255]), Voice::Outdated)?;
    assert_eq!(bench.waits(0), back);
    // Once is enough.
    assert_eq!(bench.waits(0), []);
    bench.hears("3/3/1", Payload::Bytes(vec![102]), Voice::Own)?;
    // The hub sends all others back and stops them at once.
    bench.hears("3/3/0", Payload::Bytes(vec![255]), Voice::Neighbour)?;
    bench.hears("3/4/0", DOWN, Voice::Neighbour)?;
    assert_eq!(bench.waits(0), back);
    bench.hears("3/3/1", Payload::Bytes(vec![102]), Voice::Own)?;
    bench.hears("3/4/0", DOWN, Voice::Outdated)?;
    assert_eq!(bench.waits(0), back);
    bench.hears("3/3/1", Payload::Bytes(vec![102]), Voice::Own)?;
    bench.waits(5000);
    assert_eq!(bench.state(), ("open".to_owned(), 60));
    // It is there already.
    bench.hears("3/3/0", Payload::Bytes(vec![102]), Voice::Outdated)?;
    assert_eq!(bench.waits(0), []);
    // Somebody sends all of them elsewhere, and then the hub does. It goes along.
    bench.hears("3/3/0", Payload::Bytes(vec![255]), Voice::Other)?;
    bench.hears("3/3/0", Payload::Bytes(vec![51]), Voice::Neighbour)?;
    assert_eq!(bench.waits(0), []);
    Ok(())
}

/// The hub has given a stop to the interface, and somebody presses a button before
/// it is on the bus. It stops the wrong way.
#[test]
fn a_stop_that_stops_another_way() -> TestResult {
    let mut bench = Bench::closed()?;
    bench.wants(50);
    bench.hears(LONG, UP, Voice::Order)?;
    assert_eq!(bench.waits(5000), one(STEP, UP));
    bench.hears(LONG, DOWN, Voice::Other)?;
    bench.waits(300);
    bench.hears(STEP, UP, Voice::Own)?;
    assert_eq!(bench.waits(0), one(LONG, DOWN));
    bench.hears(LONG, DOWN, Voice::Own)?;
    assert_eq!(bench.state().0, "closing");
    Ok(())
}

/// The same when it was to bring the blind back after a break.
#[test]
fn a_way_back_that_comes_too_late() -> TestResult {
    let coming_back = || -> Result<Bench, Box<dyn std::error::Error>> {
        let mut bench = Bench::closed()?;
        bench.wants(50);
        bench.hears(LONG, UP, Voice::Order)?;
        bench.waits(3000);
        bench.blind.forget(bench.now);
        bench.now += ms(3000);
        assert_eq!(bench.blind.is_back(bench.now), None);
        assert_eq!(bench.waits(0), one(LONG, DOWN));
        Ok(bench)
    };
    // It is to go on to its end.
    let mut bench = coming_back()?;
    bench.hears(LONG, UP, Voice::Other)?;
    bench.waits(300);
    bench.hears(LONG, DOWN, Voice::Own)?;
    assert_eq!(bench.waits(0), one(LONG, UP));
    bench.hears(LONG, UP, Voice::Own)?;
    bench.waits(9000);
    assert_eq!(bench.state(), ("open".to_owned(), 100));
    // The hub cannot say that. Then it goes on to the other end, and the place where
    // it was to stop is over.
    let mut bench = coming_back()?;
    bench.hears(LONG, UP, Voice::Other)?;
    bench.hears(LONG, DOWN, Voice::Own)?;
    assert_eq!(bench.waits(0), one(LONG, UP));
    assert_eq!(bench.loses(LONG, UP)?, one(LONG, UP));
    assert!(bench.blind.gives_up(bench.now).is_some());
    bench.blind.is_over(GroupAddress::parse(LONG)?);
    assert_eq!(bench.waits(6000), one(AT, Payload::None));
    assert_eq!(bench.state(), ("closed".to_owned(), 0));
    // It goes the same way as the hub has said, and not only to the place.
    let mut bench = coming_back()?;
    bench.hears(LONG, DOWN, Voice::Other)?;
    bench.waits(300);
    bench.hears(LONG, DOWN, Voice::Own)?;
    assert_eq!(bench.waits(1000), []);
    assert_eq!(bench.waits(4700), one(AT, Payload::None));
    assert_eq!(bench.state(), ("closed".to_owned(), 0));
    // It is to stay where it was.
    let mut bench = coming_back()?;
    bench.hears(STEP, UP, Voice::Other)?;
    bench.hears(LONG, DOWN, Voice::Own)?;
    assert_eq!(bench.waits(0), one(STEP, DOWN));
    bench.hears(STEP, DOWN, Voice::Own)?;
    assert_eq!(bench.state(), ("open".to_owned(), 60));
    // One that finds its places by itself was sent to another one.
    let mut bench = Bench::with(
        "position_address: [3/3/1, 3/3/0], travelling_time_down: 10, travelling_time_up: 10",
    )?;
    bench.hears("3/3/1", Payload::Bytes(vec![102]), Voice::Order)?;
    bench.hears("3/3/0", Payload::Bytes(vec![0]), Voice::Outdated)?;
    let back = one("3/3/1", Payload::Bytes(vec![102]));
    assert_eq!(bench.waits(0), back);
    bench.hears("3/3/1", Payload::Bytes(vec![255]), Voice::Other)?;
    bench.hears("3/3/1", Payload::Bytes(vec![102]), Voice::Own)?;
    assert_eq!(bench.waits(0), one("3/3/1", Payload::Bytes(vec![255])));
    Ok(())
}

/// A command for all blinds waits for the bus, and meanwhile somebody wants
/// something else of this one, which is urgent and comes first.
#[test]
fn an_older_command_for_all() -> TestResult {
    let mut bench = Bench::closed()?;
    // It is there already. The hub asks whether that is so.
    bench.hears(LONG, DOWN, Voice::Outdated)?;
    assert_eq!(bench.waits(0), one(AT, Payload::None));
    bench.hears(LONG, UP, Voice::Other)?;
    bench.waits(5000);
    assert_eq!(bench.wants(50), one(STEP, UP));
    bench.hears(STEP, UP, Voice::Order)?;
    bench.waits(2000);
    bench.hears(LONG, DOWN, Voice::Outdated)?;
    assert_eq!(bench.waits(0), one(STEP, DOWN));
    bench.hears(STEP, DOWN, Voice::Own)?;
    assert_eq!(bench.state(), ("open".to_owned(), 50));
    // Nobody knows where it stands: it is stopped at once, and stays about there.
    let mut other = Bench::with("travelling_time_down: 10")?;
    other.hears(LONG, UP, Voice::Outdated)?;
    assert_eq!(other.waits(0), one(STEP, UP));
    other.hears(STEP, UP, Voice::Own)?;
    assert_eq!(other.waits(60_000), []);
    // On its way to a place, or to the same end as all.
    bench.wants(80);
    bench.hears(LONG, UP, Voice::Order)?;
    bench.waits(1000);
    bench.hears(LONG, DOWN, Voice::Outdated)?;
    assert_eq!(bench.waits(0), one(LONG, UP));
    bench.hears(LONG, UP, Voice::Own)?;
    bench.hears(LONG, UP, Voice::Outdated)?;
    assert_eq!(bench.waits(1900), []);
    assert_eq!(bench.waits(100), one(STEP, UP));
    Ok(())
}

/// As long as the stop is not through it goes on, and the home shows that.
#[test]
fn a_stop_that_takes_its_time() -> TestResult {
    let mut bench = Bench::closed()?;
    bench.wants(5);
    bench.hears(LONG, UP, Voice::Order)?;
    assert_eq!(bench.waits(500), one(STEP, UP));
    bench.waits(1700);
    bench.hears(STEP, UP, Voice::Order)?;
    assert_eq!(bench.state(), ("open".to_owned(), 22));
    // One that comes at once is taken to be right, and nothing is needed to have it
    // there.
    let mut bench = Bench::closed()?;
    bench.wants(50);
    bench.hears(LONG, UP, Voice::Order)?;
    bench.waits(5060);
    bench.hears(STEP, UP, Voice::Order)?;
    assert_eq!(bench.state(), ("open".to_owned(), 50));
    assert_eq!(bench.wants(50), []);
    Ok(())
}

/// The hub ends, and nobody will stop the blind later.
#[test]
fn the_last_words() -> TestResult {
    let mut bench = Bench::closed()?;
    bench.wants(50);
    assert_eq!(bench.blind.last_words(), []);
    bench.hears(LONG, UP, Voice::Order)?;
    assert_eq!(said(bench.blind.last_words()), one(STEP, UP));
    bench.hears(STEP, UP, Voice::Other)?;
    assert_eq!(bench.blind.last_words(), []);
    // It goes to its end, and somebody has just wanted to stop it.
    bench.hears(LONG, UP, Voice::Other)?;
    assert_eq!(bench.blind.last_words(), []);
    bench.asks_for(&Wish::Stop);
    assert_eq!(said(bench.blind.last_words()), one(STEP, UP));
    Ok(())
}
