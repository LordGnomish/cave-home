// SPDX-License-Identifier: Apache-2.0
//! Two blinds and a cover for both of them on days that are drawn by lot, in the
//! real [`House`] on a bus that the test has.
//!
//! People want something of one blind or of both, often of a blind that moves, and
//! press buttons at the wall. Sixty lamps are switched in between, telegrams take
//! their time, stops get lost and the connection ends. In the end every blind is
//! where somebody wanted it last, and the home knows where that is.
//!
//! The same number draws the same day, so that a day that goes wrong can be looked
//! at again.

use super::{home, house, ms};
use crate::home::house::House;
use crate::home::orders::{Failed, Order};
use crate::home::thing::Wish;
use crate::home::travel::Direction;
use crate::line::{LineEvent, NotSent, Trouble};
use crate::telegram::Payload;
use crate::{GroupAddress, GroupService, GroupTelegram, IndividualAddress};
use cave_home_hub::Home;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::time::Duration;
use tokio::sync::oneshot::{self, error::TryRecvError};
use tokio::time::Instant;

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

const LAMPS: usize = 60;
/// The places in the house: the two blinds, the cover for both, and the first lamp.
const BLINDS: [&str; 2] = ["cover.a", "cover.b"];
const ALL: usize = 2;
const FIRST_LAMP: usize = 3;

/// What a day is like.
#[derive(Debug, Clone, Copy)]
struct Kind {
    /// How long a telegram takes at most, in milliseconds. It is 15 at least.
    slowest: u64,
    /// One stop in four gets lost, but never more than two in a row for a blind.
    loses: bool,
    /// The cover for both blinds can be stopped, and goes to places.
    can_stop_all: bool,
    /// The connection ends now and then.
    breaks: bool,
}

/// A lot, always the same one for the same number.
pub struct Lot(u64);

impl Lot {
    pub fn new(number: u64) -> Self {
        let mut lot = Self(number.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        for _ in 0..5 {
            lot.below(2);
        }
        lot
    }

    pub fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % limit
    }

    fn one<T: Copy, const N: usize>(&mut self, of: [T; N]) -> T {
        of[self.below(N as u64) as usize]
    }
}

/// A blind in the wall, which does what it is told and knows nothing of the hub.
struct Real {
    long: [GroupAddress; 2],
    stop: [GroupAddress; 2],
    /// From one end to the other.
    whole: Duration,
    /// From 0, which is open, to 100.
    at: f64,
    goes: Option<Direction>,
}

impl Real {
    fn goes_on(&mut self, time: Duration) {
        let way = 100.0 * time.as_secs_f64() / self.whole.as_secs_f64();
        let (at, is_there) = match self.goes {
            Some(Direction::Up) => (self.at - way, self.at <= way),
            Some(Direction::Down) => (self.at + way, self.at + way >= 100.0),
            None => return,
        };
        self.at = at.clamp(0.0, 100.0);
        self.goes = self.goes.filter(|_| !is_there);
    }

    fn hears(&mut self, telegram: &GroupTelegram) {
        if self.long.contains(&telegram.destination) {
            let is_down = telegram.payload == Payload::Small(1);
            self.goes = Some(if is_down {
                Direction::Down
            } else {
                Direction::Up
            });
        }
        if self.stop.contains(&telegram.destination) {
            self.goes = None;
        }
    }
}

/// Where somebody wants a blind to be in the end.
#[derive(Clone, Copy)]
enum End {
    At(f64),
    /// As far from here as the cover for both blinds has to go. Nobody can say where
    /// that is.
    Together,
}

/// The ends of a blind.
struct Wanted {
    /// What was on the bus last.
    end: End,
    /// The orders that are not there yet, from the oldest to the newest. A button that
    /// is pressed until then comes before them.
    orders: Vec<(usize, End)>,
}

impl Wanted {
    /// The order `number` was on the bus, or whoever wanted that was told that it was
    /// not.
    fn is_answered(&mut self, number: usize, is_done: bool) {
        let mut orders = self.orders.iter();
        let Some(index) = orders.position(|(own, _)| *own == number) else {
            return;
        };
        let (_, end) = self.orders.remove(index);
        if is_done {
            self.end = end;
            self.orders.drain(..index);
        }
    }

    fn last(&self) -> End {
        self.orders.last().map_or(self.end, |(_, end)| *end)
    }
}

/// How somebody who wanted something hears what has become of it.
type Answer = oneshot::Receiver<Result<(), Failed>>;

/// One day.
struct Course<'h> {
    home: &'h Home,
    house: House,
    kind: Kind,
    lot: Lot,
    begin: Instant,
    now: Instant,
    blinds: [Real; 2],
    wanted: [Wanted; 2],
    /// The telegram the interface has, and when it is on the bus.
    in_line: Option<(u64, GroupTelegram, Instant)>,
    /// How many stops got lost, one after the other, for each address.
    lost: HashMap<u16, usize>,
    is_up: bool,
    orders: Vec<Option<Answer>>,
    /// What has happened, for whoever has to look at it.
    story: String,
}

fn address(middle: u16, last: u16) -> GroupAddress {
    GroupAddress::from_raw((3 << 11) | (middle << 8) | last)
}

/// What is in the house.
fn text(whole: Duration, can_stop_all: bool) -> String {
    let time = whole.as_secs();
    let time = format!("travelling_time_down: {time}, travelling_time_up: {time}");
    let stop = if can_stop_all {
        "stop_address: 3/1/0, "
    } else {
        ""
    };
    let mut text = format!(
        "cover:\n  - {{name: A, move_long_address: [3/0/1, 3/0/0], stop_address: [3/1/1, 3/1/0], \
         {time}}}\n  - {{name: B, move_long_address: [3/0/2, 3/0/0], move_short_address: [3/1/2, \
         3/1/0], {time}}}\n  - {{name: All, move_long_address: 3/0/0, {stop}{time}}}\nswitch:\n"
    );
    for lamp in 1..=LAMPS {
        let _ = writeln!(text, "  - {{name: Lamp {lamp}, address: 1/0/{lamp}}}");
    }
    text
}

impl<'h> Course<'h> {
    /// A morning on which everything is closed.
    fn new(home: &'h Home, number: u64, kind: Kind) -> Result<Self, TestError> {
        let mut lot = Lot::new(number);
        let whole = Duration::from_secs(lot.one([10, 20, 30]));
        let blind = |own| Real {
            long: [address(0, own), address(0, 0)],
            stop: [address(1, own), address(1, 0)],
            whole,
            at: 100.0,
            goes: None,
        };
        let now = Instant::now();
        let mut course = Self {
            home,
            house: house(home, &text(whole, kind.can_stop_all))?,
            kind,
            lot,
            begin: now,
            now,
            blinds: [blind(1), blind(2)],
            wanted: [(); 2].map(|()| Wanted {
                end: End::At(100.0),
                orders: Vec::new(),
            }),
            in_line: None,
            lost: HashMap::new(),
            is_up: false,
            orders: Vec::new(),
            story: String::new(),
        };
        course.is_connected()?;
        course.presses(address(0, 0), 1)?;
        course.goes_by(whole)?;
        Ok(course)
    }

    fn whole(&self) -> Duration {
        self.blinds[0].whole
    }

    fn tell(&mut self, what: &str) -> TestResult {
        let time = (self.now - self.begin).as_millis();
        let [a, b] = [&self.blinds[0], &self.blinds[1]].map(|blind| {
            let way = match blind.goes {
                Some(Direction::Up) => '↑',
                Some(Direction::Down) => '↓',
                None => ' ',
            };
            format!("{:5.1}{way}", blind.at)
        });
        writeln!(self.story, "{time:>7} ms, A {a}, B {b}: {what}")?;
        Ok(())
    }

    fn is_connected(&mut self) -> TestResult {
        self.is_up = true;
        let address = IndividualAddress::from_raw(0x11fa);
        self.house.event(LineEvent::Up { address }, self.now)?;
        self.house.due(self.now)?;
        Ok(())
    }

    /// The line takes the next telegram, if it is through with the one before.
    fn next(&mut self) -> TestResult {
        while let Some((ticket, telegram)) = self.house.next_out(self.now) {
            if self.is_up {
                let takes = 15 + self.lot.below(self.kind.slowest - 14);
                self.in_line = Some((ticket, telegram, self.now + ms(takes)));
                break;
            }
            let refused = LineEvent::NotSent(ticket, NotSent::NoConnection);
            self.house.event(refused, self.now)?;
        }
        Ok(())
    }

    /// Whoever has an answer does not wait any more.
    fn hear_answers(&mut self) {
        for (number, order) in self.orders.iter_mut().enumerate() {
            let answer = order.as_mut().map(Answer::try_recv);
            let Some(answer) = answer.filter(|answer| *answer != Err(TryRecvError::Empty)) else {
                continue;
            };
            *order = None;
            for wanted in &mut self.wanted {
                wanted.is_answered(number, answer == Ok(Ok(())));
            }
        }
    }

    /// The telegram in the line is on the bus, or gets lost.
    fn arrives(&mut self) -> TestResult {
        let Some((ticket, telegram, _)) = self.in_line.take() else {
            return Ok(());
        };
        let to = telegram.destination;
        let is_stop = self.blinds.iter().any(|blind| blind.stop.contains(&to));
        let lost = self.lost.entry(to.raw()).or_default();
        let is_lost = is_stop && self.kind.loses && *lost < 2 && self.lot.below(4) == 0;
        *lost = if is_lost { *lost + 1 } else { 0 };
        if is_lost {
            self.tell(&format!("what the hub says to {to} gets lost"))?;
            let event = LineEvent::NotSent(ticket, NotSent::NobodyTookIt);
            self.house.event(event, self.now)?;
            return Ok(());
        }
        for blind in &mut self.blinds {
            blind.hears(&telegram);
        }
        if to.raw() >> 11 == 3 {
            self.tell(&format!("the hub says {:?} to {to}", telegram.payload))?;
        }
        self.house.event(LineEvent::Sent(ticket), self.now)?;
        Ok(())
    }

    /// So much time goes by.
    fn goes_by(&mut self, time: Duration) -> TestResult {
        let end = self.now + time;
        for _ in 0..10_000 {
            self.next()?;
            self.hear_answers();
            let bus = self.in_line.as_ref().map(|(.., at)| *at);
            let clock = self.house.next_at(self.now);
            let next = [bus, clock].into_iter().flatten().min();
            let next = next.map_or(end, |next| next.clamp(self.now, end));
            for blind in &mut self.blinds {
                blind.goes_on(next - self.now);
            }
            self.now = next;
            if bus.is_some_and(|at| at <= next) {
                self.arrives()?;
            } else if next == end && clock.is_none_or(|at| at > next) {
                return Ok(());
            }
            self.house.due(self.now)?;
        }
        Err(format!("it does not come to an end:\n{}", self.story).into())
    }

    /// Somebody wants something of the thing at `place`, so that these blinds are to
    /// be there in the end.
    fn orders(&mut self, place: usize, wish: Wish, ends: [Option<End>; 2]) -> TestResult {
        self.tell(&format!("somebody wants {wish:?} of {place}"))?;
        let (answer, mut answered) = oneshot::channel();
        let order = Order {
            place,
            wish,
            answer,
        };
        self.house.order(order, self.now);
        self.house.due(self.now)?;
        if matches!(answered.try_recv(), Ok(Err(Failed::Refused(_)))) {
            return self.tell("that is refused");
        }
        let number = self.orders.len();
        self.orders.push(Some(answered));
        for (wanted, end) in self.wanted.iter_mut().zip(ends) {
            wanted.orders.extend(end.map(|end| (number, end)));
        }
        Ok(())
    }

    /// Somebody presses a button at the wall.
    fn presses(&mut self, button: GroupAddress, value: u8) -> TestResult {
        self.tell(&format!("a button says {value} to {button}"))?;
        let telegram = GroupTelegram {
            source: IndividualAddress::from_raw(0x1101),
            destination: button,
            service: GroupService::Write,
            payload: Payload::Small(value),
        };
        for (blind, wanted) in self.blinds.iter_mut().zip(&mut self.wanted) {
            blind.hears(&telegram);
            if blind.long.contains(&button) {
                wanted.end = End::At(f64::from(value) * 100.0);
            } else if blind.stop.contains(&button) {
                wanted.end = End::At(blind.at);
            }
        }
        self.house.event(LineEvent::Telegram(telegram), self.now)?;
        self.house.due(self.now)?;
        Ok(())
    }

    /// Where the home shows it.
    fn shown(&self, blind: usize) -> Option<f64> {
        let state = self.home.states().get(BLINDS[blind])?;
        let position = state.attributes.get("current_position")?.as_f64()?;
        Some(100.0 - position)
    }

    /// Somebody wants something of one blind.
    fn wants(&mut self) -> TestResult {
        let blind = self.lot.below(2) as usize;
        let mut ends = [None; 2];
        let (wish, end) = match self.lot.below(6) {
            0 => (Wish::Open, 0.0),
            1 => (Wish::Close, 100.0),
            2 => (Wish::Stop, self.blinds[blind].at),
            way => {
                // Also just where it is, on its way past.
                let anywhere = 1.0 + self.lot.below(99) as f64;
                let here = self.shown(blind).filter(|_| way == 3);
                let place = here.unwrap_or(anywhere).clamp(1.0, 99.0);
                (Wish::Position(100 - place as u8), place)
            }
        };
        ends[blind] = Some(End::At(end));
        self.orders(blind, wish, ends)
    }

    /// Somebody wants something of both blinds at once.
    fn wants_all(&mut self) -> TestResult {
        let both = |place| [Some(End::At(place)); 2];
        if self.kind.can_stop_all && self.lot.below(2) == 0 {
            if self.lot.below(2) == 0 {
                let ends = [0, 1].map(|blind: usize| Some(End::At(self.blinds[blind].at)));
                return self.orders(ALL, Wish::Stop, ends);
            }
            let place = 1 + self.lot.below(99) as u8;
            return self.orders(ALL, Wish::Position(place), [Some(End::Together); 2]);
        }
        if self.lot.below(2) == 0 {
            self.orders(ALL, Wish::Open, both(0.0))
        } else {
            self.orders(ALL, Wish::Close, both(100.0))
        }
    }

    fn switches_lamps(&mut self) -> TestResult {
        let many = 1 + self.lot.below(LAMPS as u64) as usize;
        self.tell(&format!("somebody switches {many} lamps"))?;
        for lamp in 0..many {
            let (answer, answered) = oneshot::channel();
            let order = Order {
                place: FIRST_LAMP + lamp,
                wish: Wish::ON,
                answer,
            };
            self.house.order(order, self.now);
            self.orders.push(Some(answered));
        }
        Ok(())
    }

    /// The connection ends, and is there again after some time.
    fn breaks(&mut self) -> TestResult {
        self.goes_by(Duration::ZERO)?;
        self.tell("the connection ends")?;
        let stood = self.blinds.each_ref().map(|blind| blind.goes.is_none());
        self.is_up = false;
        let refused = |ticket| LineEvent::NotSent(ticket, NotSent::NoConnection);
        // The next one has its turn before the house hears why.
        let next = if let Some((ticket, ..)) = self.in_line.take() {
            self.house.event(refused(ticket), self.now)?;
            self.house.next_out(self.now)
        } else {
            None
        };
        let down = LineEvent::Down(Trouble::Lost);
        self.house.event(down.clone(), self.now)?;
        if let Some((ticket, _)) = next {
            self.house.event(refused(ticket), self.now)?;
        }
        let waits = self.lot.below(self.whole().as_millis() as u64 * 3 / 2);
        self.goes_by(ms(waits / 2))?;
        // It is tried in vain in between, and somebody wants something.
        self.house.event(down, self.now)?;
        self.wants()?;
        self.goes_by(ms(waits / 2))?;
        self.tell("the connection is there again")?;
        for ((blind, wanted), stood) in self.blinds.iter().zip(&mut self.wanted).zip(stood) {
            if blind.goes.is_some() || matches!(wanted.end, End::Together) {
                continue;
            }
            // Nobody has stopped it, and it is at its end. If it stood the home does not
            // know any more where that is, and it goes with the cover for both if that
            // is still on its way.
            wanted.end = if stood && self.kind.can_stop_all {
                End::Together
            } else {
                End::At(blind.at)
            };
        }
        self.is_connected()
    }

    /// One thing happens, and some time goes by.
    fn happens(&mut self) -> TestResult {
        match self.lot.below(12) {
            0..=4 => self.wants()?,
            5 | 6 => self.wants_all()?,
            7 => {
                let button = self.lot.one([1, 2, 0]);
                let value = self.lot.below(2) as u8;
                self.presses(address(0, button), value)?;
            }
            8 => {
                let button = self.lot.one([1, 2, 0]);
                self.presses(address(1, button), 1)?;
            }
            9 if self.kind.breaks => self.breaks()?,
            _ => self.switches_lamps()?,
        }
        let whole = self.whole().as_millis() as u64;
        let longest = self.lot.one([1, 400, 3_000, whole]);
        let time = self.lot.below(longest);
        self.goes_by(ms(time))
    }

    /// How far each blind is from where it was wanted last, and how far from where
    /// the home shows it, in hundredths of its way.
    fn end(&mut self) -> Result<(f64, f64), TestError> {
        let rest = 3 * self.whole() + ms(100 * self.kind.slowest);
        self.goes_by(rest)?;
        let (mut from_wanted, mut from_shown) = (0.0_f64, 0.0_f64);
        for (place, blind) in self.blinds.iter().enumerate() {
            if let End::At(wanted) = self.wanted[place].last() {
                from_wanted = from_wanted.max((blind.at - wanted).abs());
            }
            if let Some(shown) = self.shown(place) {
                from_shown = from_shown.max((blind.at - shown).abs());
            }
        }
        self.tell(&format!(
            "the end, {from_wanted:.1} from where they were wanted, {from_shown:.1} from where \
             the home shows them"
        ))?;
        Ok((from_wanted, from_shown))
    }
}

/// How many days of each kind.
const DAYS: u64 = 25;

/// How far a blind goes while the hub stops it, in hundredths of its way: a telegram
/// is on the bus already, and the stop is said up to three times. The home shows it
/// at the place where it was wanted if it is less than two away.
fn is_near_enough(kind: Kind, whole: Duration) -> f64 {
    let telegrams = ms(4 * kind.slowest);
    2.0 + 100.0 * telegrams.as_secs_f64() / whole.as_secs_f64()
}

#[test]
fn every_blind_ends_where_somebody_wanted_it_last() -> TestResult {
    let (home, _folder) = home("courses")?;
    // All sixteen kinds.
    for kind in 0..16 {
        let is_so = |bit: u32| kind & bit != 0;
        let kind = Kind {
            slowest: if is_so(1) { 415 } else { 40 },
            loses: is_so(2),
            can_stop_all: is_so(4),
            breaks: is_so(8),
        };
        for number in 1..=DAYS {
            let mut course = Course::new(&home, number, kind)?;
            for _ in 0..3 + course.lot.below(12) {
                course.happens()?;
            }
            let (from_wanted, from_shown) = course.end()?;
            let is_right = from_wanted <= is_near_enough(kind, course.whole()) && from_shown < 2.01;
            if !is_right {
                return Err(format!("number {number}, {kind:?}:\n{}", course.story).into());
            }
        }
    }
    Ok(())
}
