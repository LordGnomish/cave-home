// SPDX-License-Identifier: Apache-2.0
//! What waits for the bus, what goes first, and who hears what of it.

use super::{Folder, home, house, ms};
use crate::home::house::House;
use crate::home::orders::{Failed, Order};
use crate::home::thing::Wish;
use crate::line::{LineEvent, NotSent, Trouble};
use crate::telegram::Payload;
use crate::{GroupAddress, GroupService, GroupTelegram, IndividualAddress};
use cave_home_hub::Home;
use cave_home_hub::command::Color;
use std::collections::BTreeMap;
use std::num::NonZeroU8;
use tokio::sync::oneshot;
use tokio::time::Instant;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
type Answer = oneshot::Receiver<Result<(), Failed>>;
/// What the hub has said: groups, and their values as bytes.
type Said = Vec<(String, Vec<u8>)>;

/// A house on a bus that takes a telegram when the test says so.
struct Bench {
    house: House,
    now: Instant,
    home: Home,
    _folder: Folder,
}

impl Bench {
    fn new(name: &str, text: &str) -> TestResult<Self> {
        let (home, folder) = home(name)?;
        let mut bench = Self {
            house: house(&home, text)?,
            now: Instant::now(),
            home,
            _folder: folder,
        };
        bench.is_connected()?;
        Ok(bench)
    }

    /// Somebody wants something of the thing at `place`.
    fn wants(&mut self, place: usize, wish: Wish) -> Answer {
        let (answer, answered) = oneshot::channel();
        let order = Order {
            place,
            wish,
            answer,
        };
        self.house.order(order, self.now);
        answered
    }

    /// What the line gets next, if it is free.
    fn next(&mut self) -> Option<(u64, GroupTelegram)> {
        self.house.next_out(self.now)
    }

    /// What the hub says until nothing waits any more. All of it is on the bus.
    fn says_all(&mut self) -> TestResult<Said> {
        let mut said = Vec::new();
        while let Some((ticket, telegram)) = self.next() {
            let bytes = match telegram.payload {
                Payload::Small(value) => vec![value],
                Payload::Bytes(bytes) => bytes,
                Payload::None => Vec::new(),
            };
            said.push((telegram.destination.to_string(), bytes));
            self.house.event(LineEvent::Sent(ticket), self.now)?;
        }
        Ok(said)
    }

    /// The telegram in the line does not get to the bus.
    fn loses(&mut self, ticket: u64) -> TestResult {
        let lost = LineEvent::NotSent(ticket, NotSent::NobodyTookIt);
        Ok(self.house.event(lost, self.now)?)
    }

    /// Somebody at the wall says `value` to `group`.
    fn presses(&mut self, group: &str, value: u8) -> TestResult {
        let telegram = GroupTelegram {
            source: IndividualAddress::from_raw(0x1101),
            destination: GroupAddress::parse(group)?,
            service: GroupService::Write,
            payload: Payload::Small(value),
        };
        let event = LineEvent::Telegram(telegram);
        Ok(self.house.event(event, self.now)?)
    }

    /// So much time goes by.
    fn waits(&mut self, milliseconds: u64) -> TestResult {
        self.now += ms(milliseconds);
        Ok(self.house.due(self.now)?)
    }

    /// The connection ends. What the line has is refused, and the next one that waits
    /// has its turn before the house hears why.
    fn is_cut_off(&mut self, in_line: u64) -> TestResult {
        let refused = |ticket| LineEvent::NotSent(ticket, NotSent::NoConnection);
        self.house.event(refused(in_line), self.now)?;
        let mut next = self.next();
        self.house.event(LineEvent::Down(Trouble::Lost), self.now)?;
        while let Some((ticket, _)) = next {
            self.house.event(refused(ticket), self.now)?;
            next = self.next();
        }
        Ok(())
    }

    fn is_connected(&mut self) -> TestResult {
        let address = IndividualAddress::from_raw(0x11fa);
        Ok(self.house.event(LineEvent::Up { address }, self.now)?)
    }

    fn position(&self, id: &str) -> Option<u64> {
        let state = self.home.states().get(id)?;
        state.attributes.get("current_position")?.as_u64()
    }
}

/// What the file says about that counts for everything that can be asked.
#[test]
fn asked_as_often_as_the_file_says() -> TestResult {
    let mut bench = Bench::new(
        "asked",
        "
light: {name: A, address: 1/0/1, state_address: 1/1/1, sync_state: every 5}
switch: {name: B, address: 1/0/2, state_address: 1/1/2, sync_state: every 10}
cover: {name: C, move_long_address: 1/0/3, position_state_address: 1/1/3, sync_state: every 20}
climate:
  name: D
  temperature_address: 1/1/4
  target_temperature_state_address: 1/1/5
  operation_mode_state_address: 1/1/6
  sync_state: every 7
sensor: {name: E, state_address: 1/1/7, type: percent, sync_state: init}
",
    )?;
    let mut asked = BTreeMap::new();
    for _ in 0..21 * 60 {
        for (group, _) in bench.says_all()? {
            *asked.entry(group).or_insert(0) += 1;
        }
        bench.waits(1000)?;
    }
    let expected = [
        ("1/1/1", 5),
        ("1/1/2", 3),
        ("1/1/3", 2),
        ("1/1/4", 3),
        ("1/1/5", 3),
        ("1/1/6", 3),
        ("1/1/7", 1),
    ];
    assert_eq!(
        asked,
        expected
            .map(|(group, times)| (group.to_owned(), times))
            .into()
    );
    Ok(())
}

fn said(all: &[(&str, &[u8])]) -> Said {
    let all = all.iter();
    all.map(|(group, bytes)| ((*group).to_owned(), bytes.to_vec()))
        .collect()
}

/// Two blinds, a cover for both, two lamps and a scene. Each blind takes ten seconds
/// and is closed. B has slats as well.
fn blinds(name: &str) -> TestResult<Bench> {
    let time = "travelling_time_down: 10, travelling_time_up: 10";
    let text = format!(
        "cover:\n  - {{name: A, move_long_address: [3/0/1, 3/0/0], move_short_address: 3/1/1, \
         {time}}}\n  - {{name: B, move_long_address: [3/0/2, 3/0/0], stop_address: 3/4/2, \
         angle_address: 3/5/2, {time}}}\n  - {{name: All, move_long_address: 3/0/0}}\nswitch:\n  - \
         {{name: One, address: 1/0/1}}\n  - {{name: Two, address: 1/0/2}}\nscene:\n  - {{name: \
         Film, address: 7/0/1, scene_number: 5}}\n"
    );
    let mut bench = Bench::new(name, &text)?;
    bench.presses("3/0/0", 1)?;
    bench.waits(10_000)?;
    Ok(bench)
}

const A: usize = 0;
const B: usize = 1;
const ALL: usize = 2;
const ONE: usize = 3;
const TWO: usize = 4;
const FILM: usize = 5;

/// Whoever stands in front of a blind waits for the stop. The lamps do not mind.
#[test]
fn a_stop_goes_first() -> TestResult {
    let mut bench = blinds("goes-first")?;
    bench.presses("3/0/0", 0)?;
    bench.waits(5000)?;
    let _answers = [
        bench.wants(ONE, Wish::ON),
        bench.wants(TWO, Wish::ON),
        bench.wants(B, Wish::Stop),
        bench.wants(A, Wish::Position(50)),
    ];
    let expected: [(&str, &[u8]); 4] = [
        ("3/4/2", &[1]),
        ("3/1/1", &[0]),
        ("1/0/1", &[1]),
        ("1/0/2", &[1]),
    ];
    assert_eq!(bench.says_all()?, said(&expected));
    Ok(())
}

/// What was wanted of the same blind before is over with the stop, and whoever wanted
/// it hears that the stop is through.
#[test]
fn a_stop_ends_what_waits() -> TestResult {
    let mut bench = blinds("ends-what-waits")?;
    let mut lamp = bench.wants(ONE, Wish::ON);
    let mut answers = Vec::new();
    // For one blind an end was wanted, and a place for the other. Somebody presses
    // each button twice.
    for (blind, wish) in [(A, Wish::Open), (B, Wish::Position(20))] {
        answers.push(bench.wants(blind, wish));
        answers.extend([(); 2].map(|()| bench.wants(blind, Wish::Stop)));
    }
    for (number, group) in ["3/1/1", "3/4/2"].into_iter().enumerate() {
        let (ticket, telegram) = bench.next().ok_or("nothing to say")?;
        assert_eq!(telegram.destination.to_string(), group);
        assert!(answers[3 * number].try_recv().is_err());
        bench.house.event(LineEvent::Sent(ticket), bench.now)?;
        for answer in &mut answers[3 * number..3 * number + 3] {
            assert_eq!(answer.try_recv(), Ok(Ok(())), "{group}");
        }
    }
    assert!(lamp.try_recv().is_err());
    assert_eq!(bench.says_all()?, said(&[("1/0/1", &[1])]));
    Ok(())
}

/// Of the ways that wait for one blind only the newest is needed, whether it leads to an
/// end or to a place.
#[test]
fn only_the_last_way_counts() -> TestResult {
    let ways = [
        (Wish::Open, Wish::Position(30), Some(3000)),
        (Wish::Position(80), Wish::Position(30), Some(3000)),
        (Wish::Position(30), Wish::Open, None),
    ];
    for (number, (first, second, stops_after)) in ways.into_iter().enumerate() {
        let mut bench = blinds(&format!("last-way-{number}"))?;
        let _lamp = bench.wants(ONE, Wish::ON);
        let (lamp, _) = bench.next().ok_or("nothing to say")?;
        let mut answers = [bench.wants(A, first), bench.wants(A, second)];
        bench.house.event(LineEvent::Sent(lamp), bench.now)?;
        assert_eq!(bench.says_all()?, said(&[("3/0/1", &[0])]), "{number}");
        for answer in &mut answers {
            assert_eq!(answer.try_recv(), Ok(Ok(())), "{number}");
        }
        bench.waits(stops_after.unwrap_or(10_000))?;
        let stops = stops_after.map_or(0, |_| 1);
        assert_eq!(bench.says_all()?.len(), stops, "{number}");
    }
    Ok(())
}

/// All blinds were to open. Before that was on the bus somebody has wanted one of them
/// to stay where it is, and it does.
#[test]
fn a_newer_wish_for_one_of_all() -> TestResult {
    let mut bench = blinds("one-of-all")?;
    bench.presses("3/0/0", 0)?;
    bench.waits(5000)?;
    let _lamp = bench.wants(ONE, Wish::ON);
    let _all = bench.wants(ALL, Wish::Close);
    let _stop = bench.wants(A, Wish::Stop);
    // It stops at once, goes with the others for as long as a telegram takes, and
    // comes back.
    let mut order = Vec::new();
    for _ in 0..3 {
        let (ticket, telegram) = bench.next().ok_or("nothing to say")?;
        order.push(telegram.destination.to_string());
        bench.house.event(LineEvent::Sent(ticket), bench.now)?;
    }
    assert_eq!(order, ["3/1/1", "1/0/1", "3/0/0"]);
    bench.waits(0)?;
    assert_eq!(bench.says_all()?, said(&[("3/1/1", &[1])]));
    bench.waits(20_000)?;
    assert_eq!(bench.says_all()?, []);
    let places = [bench.position("cover.a"), bench.position("cover.b")];
    assert_eq!(places, [Some(50), Some(0)]);
    Ok(())
}

/// The same, but nothing takes the stop. Then that is nobody's wish any more, and it
/// closes with the others.
#[test]
fn a_newer_wish_in_vain() -> TestResult {
    let mut bench = blinds("in-vain")?;
    bench.presses("3/0/0", 0)?;
    bench.waits(5000)?;
    let _lamp = bench.wants(ONE, Wish::ON);
    let _all = bench.wants(ALL, Wish::Close);
    let mut stop = bench.wants(A, Wish::Stop);
    for _ in 0..3 {
        let (ticket, _) = bench.next().ok_or("nothing to say")?;
        bench.loses(ticket)?;
    }
    assert!(matches!(stop.try_recv(), Ok(Err(_))));
    let expected: [(&str, &[u8]); 2] = [("1/0/1", &[1]), ("3/0/0", &[1])];
    assert_eq!(bench.says_all()?, said(&expected));
    bench.waits(20_000)?;
    assert_eq!(bench.says_all()?, []);
    assert_eq!(bench.position("cover.a"), Some(0));
    Ok(())
}

/// It stands where somebody wants it, and there is nothing to say. It comes back at
/// once when the older command for all takes it along, and not behind the lamps.
#[test]
fn a_place_where_it_stands() -> TestResult {
    let mut bench = blinds("where-it-stands")?;
    bench.presses("3/0/0", 0)?;
    bench.waits(5000)?;
    bench.presses("3/1/1", 0)?;
    let _all = bench.wants(ALL, Wish::Close);
    let _lamp = bench.wants(ONE, Wish::ON);
    let mut here = bench.wants(A, Wish::Position(50));
    let (ticket, telegram) = bench.next().ok_or("nothing to say")?;
    assert_eq!(telegram.destination.to_string(), "3/0/0");
    assert_eq!(here.try_recv(), Ok(Ok(())));
    bench.house.event(LineEvent::Sent(ticket), bench.now)?;
    bench.waits(0)?;
    let expected: [(&str, &[u8]); 2] = [("3/1/1", &[1]), ("1/0/1", &[1])];
    assert_eq!(bench.says_all()?, said(&expected));
    assert_eq!(bench.position("cover.a"), Some(50));
    Ok(())
}

/// A step that somebody wanted before the stop would come behind it.
#[test]
fn a_step_that_is_overtaken() -> TestResult {
    let mut bench = blinds("overtaken")?;
    let _lamp = bench.wants(ONE, Wish::ON);
    let first = bench.next();
    let mut step = bench.wants(A, Wish::OpenTilt);
    let _stop = bench.wants(A, Wish::Stop);
    let (ticket, _) = first.ok_or("nothing to say")?;
    bench.house.event(LineEvent::Sent(ticket), bench.now)?;
    assert_eq!(bench.says_all()?, said(&[("3/1/1", &[1])]));
    assert_eq!(step.try_recv(), Ok(Ok(())));
    Ok(())
}

/// Three times is enough. Whoever wanted it hears that only then.
#[test]
fn a_stop_that_nobody_takes() -> TestResult {
    let mut bench = blinds("nobody-takes")?;
    bench.presses("3/0/1", 0)?;
    bench.waits(3000)?;
    let mut stop = bench.wants(A, Wish::Stop);
    let _lamp = bench.wants(ONE, Wish::ON);
    for time in 1..=3 {
        assert!(stop.try_recv().is_err(), "{time}");
        let (ticket, telegram) = bench.next().ok_or("nothing to say")?;
        assert_eq!(telegram.destination.to_string(), "3/1/1", "{time}");
        bench.loses(ticket)?;
    }
    let failed = Failed::NotSent(NotSent::NobodyTookIt);
    assert_eq!(stop.try_recv(), Ok(Err(failed)));
    assert_eq!(bench.says_all()?, said(&[("1/0/1", &[1])]));
    // Up and down are said once: they are not late.
    let mut down = bench.wants(A, Wish::Close);
    let (ticket, _) = bench.next().ok_or("nothing to say")?;
    bench.loses(ticket)?;
    assert!(matches!(down.try_recv(), Ok(Err(_))));
    assert_eq!(bench.says_all()?, []);
    Ok(())
}

/// A stop that is said once more is still older than what waits behind it.
#[test]
fn a_stop_that_is_said_once_more() -> TestResult {
    let mut bench = blinds("once-more")?;
    bench.presses("3/0/2", 0)?;
    bench.waits(3000)?;
    let mut stop = bench.wants(B, Wish::Stop);
    let (ticket, _) = bench.next().ok_or("nothing to say")?;
    let mut slats = bench.wants(B, Wish::TiltPosition(100));
    bench.loses(ticket)?;
    let expected: [(&str, &[u8]); 2] = [("3/4/2", &[1]), ("3/5/2", &[0])];
    assert_eq!(bench.says_all()?, said(&expected));
    for answer in [&mut stop, &mut slats] {
        assert_eq!(answer.try_recv(), Ok(Ok(())));
    }
    Ok(())
}

/// Whoever has wanted a stop does not wait for it any more. The blind goes on to its
/// place, where the hub stops it.
#[test]
fn a_stop_that_nobody_waits_for() -> TestResult {
    let mut bench = blinds("nobody-waits")?;
    let _place = bench.wants(A, Wish::Position(50));
    assert_eq!(bench.says_all()?, said(&[("3/0/1", &[0])]));
    bench.waits(2000)?;
    drop(bench.wants(A, Wish::Stop));
    assert_eq!(bench.says_all()?, []);
    bench.waits(3000)?;
    assert_eq!(bench.says_all()?, said(&[("3/1/1", &[0])]));
    assert_eq!(bench.position("cover.a"), Some(50));
    Ok(())
}

/// The connection ends while the blind is on its way to a place. Whatever somebody has
/// wanted since then is refused, and the place is still its place.
#[test]
fn what_waits_when_the_connection_ends() -> TestResult {
    let going = |name: &str| -> TestResult<Bench> {
        let mut bench = blinds(name)?;
        let _place = bench.wants(A, Wish::Position(50));
        bench.says_all()?;
        bench.waits(2000)?;
        Ok(bench)
    };
    let comes_to_its_place = |bench: &mut Bench, after: u64| -> TestResult {
        bench.is_connected()?;
        bench.waits(0)?;
        assert_eq!(bench.says_all()?, said(&[("3/0/1", &[0])]));
        bench.waits(after)?;
        assert_eq!(bench.says_all()?, said(&[("3/1/1", &[0])]));
        Ok(())
    };
    let refused = || Ok(Err(Failed::NotSent(NotSent::NoConnection)));
    // It is just at the other place, and later it is nobody's wish.
    let mut bench = going("just-there")?;
    let _lamps = [bench.wants(ONE, Wish::ON), bench.wants(TWO, Wish::ON)];
    let (lamp, _) = bench.next().ok_or("nothing to say")?;
    let mut place = bench.wants(A, Wish::Position(30));
    bench.waits(1000)?;
    bench.is_cut_off(lamp)?;
    assert_eq!(place.try_recv(), refused());
    // Without a connection it is refused at once.
    let mut stop = bench.wants(A, Wish::Stop);
    assert_eq!(stop.try_recv(), refused());
    comes_to_its_place(&mut bench, 2000)?;
    // The hub tries to stop it for the third time.
    let mut bench = going("third-time")?;
    bench.waits(3000)?;
    for _ in 0..2 {
        let (ticket, _) = bench.next().ok_or("nothing to say")?;
        bench.loses(ticket)?;
    }
    let (ticket, telegram) = bench.next().ok_or("nothing to say")?;
    assert_eq!(telegram.destination.to_string(), "3/1/1");
    bench.is_cut_off(ticket)?;
    bench.waits(1000)?;
    bench.is_connected()?;
    bench.waits(0)?;
    assert_eq!(bench.says_all()?, said(&[("3/0/1", &[1])]));
    Ok(())
}

/// Something else of the same blind is lost while the hub sends it on its way again.
#[test]
fn slats_that_are_lost() -> TestResult {
    let mut bench = blinds("slats")?;
    let _place = bench.wants(B, Wish::Position(50));
    bench.says_all()?;
    bench.waits(2000)?;
    bench
        .house
        .event(LineEvent::Down(Trouble::Lost), bench.now)?;
    bench.is_connected()?;
    let mut slats = bench.wants(B, Wish::TiltPosition(100));
    let (ticket, _) = bench.next().ok_or("nothing to say")?;
    bench.waits(0)?;
    bench.loses(ticket)?;
    let lost = Failed::NotSent(NotSent::NobodyTookIt);
    assert_eq!(slats.try_recv(), Ok(Err(lost)));
    assert_eq!(bench.says_all()?, said(&[("3/0/2", &[0])]));
    Ok(())
}

/// Each address has a limit of its own, and it is for steps alone.
#[test]
fn as_many_steps_as_there_may_be() -> TestResult {
    let mut bench = blinds("as-many")?;
    bench.presses("3/0/0", 0)?;
    let steps: Vec<Answer> = (0..65).map(|_| bench.wants(A, Wish::OpenTilt)).collect();
    let refused = |answer: &mut Answer| answer.try_recv() == Ok(Err(Failed::TooMany));
    let refused: Vec<bool> = steps
        .into_iter()
        .map(|mut step| refused(&mut step))
        .collect();
    assert_eq!(refused.iter().position(|is_refused| *is_refused), Some(64));
    for (place, wish) in [(A, Wish::Stop), (A, Wish::Close), (FILM, Wish::Activate)] {
        let mut answer = bench.wants(place, wish.clone());
        assert!(answer.try_recv().is_err(), "{wish:?} of {place}");
    }
    Ok(())
}

/// Nobody guesses whether a way into the house is closed after a break of the
/// connection, and it goes to a place when somebody knows from where. A shutter is where
/// it was.
#[test]
fn a_way_into_the_house_after_a_break() -> TestResult {
    for (class, expected) in [
        ("garage", "unknown"),
        ("gate", "unknown"),
        ("door", "unknown"),
        ("shutter", "closed"),
    ] {
        let text = format!(
            "cover: {{name: Way, device_class: {class}, move_long_address: 3/0/1, stop_address: \
             3/1/1, travelling_time_down: 10, travelling_time_up: 10}}"
        );
        let mut bench = Bench::new(&format!("into-the-house-{class}"), &text)?;
        let state = |bench: &Bench| bench.home.states().get("cover.way").map(|way| way.state);
        let is_gone_for = |bench: &mut Bench, milliseconds: u64| -> TestResult {
            let down = LineEvent::Down(Trouble::Lost);
            bench.house.event(down, bench.now)?;
            bench.waits(milliseconds)?;
            bench.is_connected()
        };
        bench.presses("3/0/1", 1)?;
        bench.waits(10_000)?;
        assert_eq!(state(&bench).as_deref(), Some("closed"), "{class}");
        is_gone_for(&mut bench, 3_600_000)?;
        assert_eq!(state(&bench).as_deref(), Some(expected), "{class}");
        let mut half = bench.wants(0, Wish::Position(50));
        let is_refused = matches!(half.try_recv(), Ok(Err(Failed::Refused(_))));
        assert_eq!(is_refused, expected == "unknown", "{class}");
        bench.says_all()?;
        // Whatever it is, one that is just on its way comes to its place.
        bench.presses("3/0/1", 1)?;
        bench.waits(10_000)?;
        let _half = bench.wants(0, Wish::Position(50));
        assert_eq!(bench.says_all()?, said(&[("3/0/1", &[0])]), "{class}");
        bench.waits(2000)?;
        is_gone_for(&mut bench, 1000)?;
        assert_eq!(state(&bench).as_deref(), Some("opening"), "{class}");
        bench.waits(0)?;
        assert_eq!(bench.says_all()?, said(&[("3/0/1", &[0])]), "{class}");
        bench.waits(2000)?;
        assert_eq!(bench.says_all()?, said(&[("3/1/1", &[1])]), "{class}");
        assert_eq!(bench.position("cover.way"), Some(50), "{class}");
    }
    Ok(())
}

/// Many ask for the same value, or one of them all the time. What people want does not
/// wait behind an answer to each question.
#[test]
fn one_answer_for_all_who_ask() -> TestResult {
    let text = "switch:\n  - {name: Pump, address: 1/0/1, respond_to_read: true}\n  - {name: Lamp, \
                address: 1/0/2}\n";
    let mut bench = Bench::new("one-answer", text)?;
    let asks = |bench: &mut Bench| -> TestResult {
        let telegram = GroupTelegram::read(
            IndividualAddress::from_raw(0x1101),
            GroupAddress::parse("1/0/1")?,
        );
        let event = LineEvent::Telegram(telegram);
        Ok(bench.house.event(event, bench.now)?)
    };
    bench.presses("1/0/1", 1)?;
    asks(&mut bench)?;
    let (first, telegram) = bench.next().ok_or("nothing to say")?;
    assert_eq!(telegram.service, GroupService::Response);
    for _ in 0..100 {
        asks(&mut bench)?;
    }
    let _lamp = bench.wants(1, Wish::ON);
    // The value is another one by the time of the answer.
    bench.presses("1/0/1", 0)?;
    asks(&mut bench)?;
    bench.house.event(LineEvent::Sent(first), bench.now)?;
    let expected: [(&str, &[u8]); 2] = [("1/0/1", &[0]), ("1/0/2", &[1])];
    assert_eq!(bench.says_all()?, said(&expected));
    Ok(())
}

/// A color and a brightness that a lamp takes at one address. Of each only the newest
/// is needed, and both together are more than each of them.
#[test]
fn halves_of_a_value() -> TestResult {
    let text = "light: {name: Lamp, address: 1/0/1, xyy_address: 1/0/2}\nswitch: {name: Pump, \
                address: 1/2/1}";
    let mut bench = Bench::new("halves", text)?;
    bench.presses("1/0/1", 1)?;
    let lamp = |color: Option<f64>, brightness: Option<u8>| Wish::On {
        brightness: brightness.and_then(NonZeroU8::new),
        color: color.map(|at| Color::Xy(at, at)),
    };
    // Which half it is stands in the last byte.
    let halves = |said: Said| -> Vec<Option<u8>> {
        let lamp = said.into_iter().filter(|(group, _)| group == "1/0/2");
        lamp.map(|(_, bytes)| bytes.last().copied()).collect()
    };
    let _pump = bench.wants(1, Wish::ON);
    let mut answers = vec![
        bench.wants(0, lamp(Some(0.2), None)),
        bench.wants(0, lamp(None, Some(10))),
        bench.wants(0, lamp(Some(0.3), None)),
        bench.wants(0, lamp(None, Some(20))),
    ];
    assert_eq!(halves(bench.says_all()?), [Some(2), Some(1)]);
    answers.extend([
        bench.wants(0, lamp(Some(0.2), None)),
        bench.wants(0, lamp(None, Some(10))),
        bench.wants(0, lamp(Some(0.3), Some(30))),
    ]);
    assert_eq!(halves(bench.says_all()?), [Some(3)]);
    for answer in &mut answers {
        assert_eq!(answer.try_recv(), Ok(Ok(())));
    }
    Ok(())
}
