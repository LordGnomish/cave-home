// SPDX-License-Identifier: Apache-2.0
//! With a clock that the tests move, and messages made for them.

use super::*;
use crate::dns::{Data, Question, Record, Txt, kind};
use crate::net::Net;
use crate::testing::{Answer, LINK, TestResult, at, wanted};

const HOUR: u64 = 3600;
const AWAY: Duration = Duration::from_secs(120);
const SECOND: Duration = Duration::from_secs(1);

fn hue(name: &str, address: &str) -> Answer {
    Answer::new("_hue._tcp.local", name, "hue.local", 443)
        .txt(&["bridgeid=001788fffe000001"])
        .address(address)
}

/// A listener on one link, and the moment it began.
fn listener() -> (Listener, Instant) {
    let start = Instant::now();
    let mut listener = Listener::new(wanted(&["_hue._tcp", "_wled._tcp"]), AWAY);
    listener.link_came(LINK, &[Net::new(at("192.0.2.1"), 24)], start);
    (listener, start)
}

/// Everything the listener asks up to `until` seconds after `start`, each with
/// its second.
fn asked(listener: &mut Listener, start: Instant, until: u64) -> Vec<(f64, Message)> {
    let end = start + Duration::from_secs(until);
    let mut asked = Vec::new();
    while let Some(next) = listener.wake().filter(|next| *next <= end) {
        for (link, bytes) in listener.due(next) {
            assert_eq!(link, LINK);
            let message = Message::read(&bytes).unwrap_or_else(|_| Message {
                is_answer: true,
                goes_on: false,
                questions: Vec::new(),
                records: Vec::new(),
            });
            assert!(!message.is_answer);
            asked.push(((next - start).as_secs_f64(), message));
        }
    }
    asked
}

fn names(listener: &Listener) -> Vec<String> {
    let mut names: Vec<_> = listener.announced().into_iter().map(|a| a.name).collect();
    names.sort();
    names
}

fn kinds(message: &Message) -> Vec<u16> {
    message
        .questions
        .iter()
        .map(|q: &Question| q.kind)
        .collect()
}

fn a_second_before(moment: Instant) -> Instant {
    moment.checked_sub(SECOND).unwrap_or(moment)
}

fn hear(listener: &mut Listener, answer: &Answer, now: Instant) {
    listener.hear(LINK, at("192.0.2.9"), &answer.bytes(), now);
}

// --- how often is asked ------------------------------------------------------

#[test]
fn a_quiet_network_is_asked_less_and_less_and_then_once_an_hour() {
    let (mut listener, start) = listener();
    let seconds: Vec<f64> = asked(&mut listener, start, 24 * HOUR)
        .into_iter()
        .map(|(second, message)| {
            assert_eq!(kinds(&message), [kind::PTR, kind::PTR], "all in one");
            second
        })
        .collect();
    // RFC 6762, 5.2: a moment of chance, a second, then at least twice as
    // long each time, and an hour at most.
    assert!((0.02..=0.12).contains(&seconds.first().copied().unwrap_or(9.0)));
    let pauses: Vec<f64> = seconds.windows(2).map(|two| two[1] - two[0]).collect();
    assert!((1.0..1.1).contains(&pauses[0]), "{pauses:?}");
    for two in pauses.windows(2) {
        assert!(two[1] >= two[0] * 1.9 || two[0] >= 2048.0, "{pauses:?}");
        assert!(two[1] <= 3700.0);
    }
    assert!(
        seconds.len() < 13 + 24,
        "{} questions in a day",
        seconds.len()
    );
}

#[test]
fn the_answers_may_be_heard_by_everybody() {
    // The port is shared with other programs; an answer to the hub alone
    // could reach one of them instead.
    let (mut listener, start) = listener();
    for (_, message) in asked(&mut listener, start, 60) {
        assert!(message.questions.iter().all(|q| !q.is_private));
    }
}

#[test]
fn what_is_known_is_said_with_the_question_while_it_is_fresh() {
    let (mut listener, start) = listener();
    hear(&mut listener, &hue("Hall", "192.0.2.9"), start);
    let known = |message: &Message| {
        message
            .records
            .iter()
            .map(|record: &Record| (record.data.clone(), record.ttl.as_secs()))
            .collect::<Vec<_>>()
    };
    let rounds = asked(&mut listener, start, 4000);
    for (second, message) in rounds {
        // RFC 6762, 7.1: not when less than half of its time is left.
        if second < 2250.0 {
            let hall = Data::Ptr(Name::of("Hall._hue._tcp.local"));
            let said = known(&message);
            assert_eq!(said.len(), 1);
            assert_eq!(said[0].0, hall);
            assert!((Duration::from_secs(said[0].1).as_secs_f64() - (4500.0 - second)).abs() < 2.0);
        } else {
            assert_eq!(known(&message), []);
        }
    }
}

#[test]
fn another_hub_that_asks_the_same_saves_this_one_the_question() {
    let (mut listener, start) = listener();
    asked(&mut listener, start, 100);
    let next = listener.wake().unwrap_or(start);
    let other = questions(&[Name::of("_hue._tcp.local")], &[]);
    listener.hear(LINK, at("192.0.2.2"), &other[0], a_second_before(next));
    let sent = listener.due(next);
    let message = Message::read(&sent[0].1);
    let names: Vec<_> = message
        .iter()
        .flat_map(|message| &message.questions)
        .map(|question| question.name.to_string())
        .collect();
    assert_eq!(names, ["_wled._tcp.local"]);
}

#[test]
fn a_question_of_another_hub_that_knows_more_does_not_count() {
    // The answers it leaves out would be missing here.
    let (mut listener, start) = listener();
    asked(&mut listener, start, 100);
    let next = listener.wake().unwrap_or(start);
    let service = Name::of("_hue._tcp.local");
    let known = [(
        service.clone(),
        Name::of("Attic._hue._tcp.local"),
        Duration::from_secs(4000),
    )];
    let other = questions(&[service], &known);
    listener.hear(LINK, at("192.0.2.2"), &other[0], a_second_before(next));
    let sent = listener.due(next);
    let count = Message::read(&sent[0].1).map(|message| message.questions.len());
    assert_eq!(count, Ok(2));
}

#[test]
fn a_question_with_more_known_answers_behind_it_does_not_count() {
    // Nobody can say yet what the other hub knows.
    let (mut listener, start) = listener();
    asked(&mut listener, start, 100);
    let next = listener.wake().unwrap_or(start);
    let mut other = questions(&[Name::of("_hue._tcp.local")], &[]);
    other[0][2] |= 0x02;
    listener.hear(LINK, at("192.0.2.2"), &other[0], a_second_before(next));
    let sent = listener.due(next);
    let count = Message::read(&sent[0].1).map(|message| message.questions.len());
    assert_eq!(count, Ok(2));
}

#[test]
fn a_question_whose_answer_only_the_other_hub_hears_does_not_count() {
    let (mut listener, start) = listener();
    asked(&mut listener, start, 100);
    let next = listener.wake().unwrap_or(start);
    let mut other = questions(&[Name::of("_hue._tcp.local")], &[]);
    // The class is the last thing in the message.
    let class = other[0].len() - 2;
    other[0][class] |= 0x80;
    listener.hear(LINK, at("192.0.2.2"), &other[0], a_second_before(next));
    let sent = listener.due(next);
    let count = Message::read(&sent[0].1).map(|message| message.questions.len());
    assert_eq!(count, Ok(2));
}

#[test]
fn the_own_question_that_comes_back_does_not_count_as_one_of_another_hub() {
    let (mut listener, start) = listener();
    let mut rounds = 0;
    let end = start + Duration::from_secs(100);
    while let Some(next) = listener.wake().filter(|next| *next <= end) {
        for (link, bytes) in listener.due(next) {
            rounds += 1;
            assert_eq!(Message::read(&bytes).map(|m| m.questions.len()), Ok(2));
            let back = next + Duration::from_millis(50);
            listener.hear(link, at("192.0.2.1"), &bytes, back);
        }
    }
    assert_eq!(rounds, 7, "0, 1, 3, 7, 15, 31, 63");
}

#[test]
fn looking_again_begins_with_short_pauses() {
    let (mut listener, start) = listener();
    asked(&mut listener, start, 5 * HOUR);
    let again = start + Duration::from_secs(5 * HOUR);
    listener.look_again(again);
    assert_eq!(asked(&mut listener, again, 10).len(), 4, "0, 1, 3, 7");
}

// --- what is announced -------------------------------------------------------

#[test]
fn a_device_that_says_everything_at_once_is_there_at_once() -> TestResult {
    let (mut listener, start) = listener();
    let answer = hue("Hall", "192.0.2.9")
        .address("2001:db8::9")
        .address("fe80::9");
    hear(&mut listener, &answer, start);
    let announced = listener.announced();
    let [hall] = announced.as_slice() else {
        return Err("one device".into());
    };
    assert_eq!(hall.service, "_hue._tcp");
    assert_eq!(hall.name, "Hall");
    assert_eq!(hall.host, "hue.local");
    assert_eq!(hall.port, 443);
    assert_eq!(
        hall.txt.text("bridgeid").as_deref(),
        Some("001788fffe000001")
    );
    let places: Vec<_> = hall.addresses.iter().map(ToString::to_string).collect();
    // The address of the network alone is of no use without the network.
    assert_eq!(
        places,
        ["192.0.2.9:443", "[2001:db8::9]:443", "[fe80::9%7]:443"]
    );
    Ok(())
}

#[test]
fn an_address_in_the_network_of_the_hub_is_first() {
    // A computer that runs containers announces the addresses for them too.
    let (mut listener, start) = listener();
    let answer = hue("Hall", "172.17.0.1")
        .address("169.254.3.4")
        .address("192.0.2.9");
    hear(&mut listener, &answer, start);
    let first = listener
        .announced()
        .first()
        .and_then(|a| a.addresses.first().copied());
    assert_eq!(first.map(|place| place.ip()), Some(at("192.0.2.9")));
}

#[test]
fn addresses_that_lead_nowhere_are_left_out() {
    let (mut listener, start) = listener();
    let answer = hue("Hall", "0.0.0.0")
        .address("224.0.0.251")
        .address("127.0.0.1")
        .address("255.255.255.255")
        .address("::1");
    hear(&mut listener, &answer, start);
    assert_eq!(names(&listener), [""; 0]);
}

/// A page has links to these addresses. One of another network at home counts, as
/// behind a router that passes this on.
#[test]
fn an_address_outside_of_the_house_is_left_out() {
    for (address, count) in [("203.0.113.7", 0), ("10.7.0.9", 1), ("192.0.2.9", 1)] {
        let (mut listener, start) = listener();
        hear(&mut listener, &hue("Hall", address), start);
        assert_eq!(listener.announced().len(), count, "{address}");
    }
}

#[test]
fn what_is_missing_is_asked_for_a_few_times_and_not_for_ever() {
    let (mut listener, start) = listener();
    hear(
        &mut listener,
        &hue("Hall", "192.0.2.9").only_pointer(),
        start,
    );
    assert_eq!(names(&listener), [""; 0]);
    let single: Vec<_> = asked(&mut listener, start, 1000)
        .into_iter()
        .filter(|(_, message)| !kinds(message).contains(&kind::PTR))
        .collect();
    assert!(
        single
            .iter()
            .all(|(_, m)| kinds(m) == [kind::SRV, kind::TXT])
    );
    // Four quick tries, then with the rounds: 0, 1, 3, 7, 15 … 511.
    let quick = single.iter().filter(|(second, _)| *second < 8.0).count();
    assert!(quick <= 8, "{quick}");
    assert!(single.len() <= 4 + 11, "{}", single.len());
}

#[test]
fn an_answer_in_several_messages_becomes_one_device() {
    let (mut listener, start) = listener();
    let hall = hue("Hall", "192.0.2.9");
    hear(&mut listener, &hall.only_pointer(), start);
    hear(&mut listener, &hall.only_service(), start);
    // Now only the address is missing, and only it is asked for.
    let questions: Vec<_> = asked(&mut listener, start, 0)
        .into_iter()
        .chain(asked(&mut listener, start, 1))
        .filter(|(_, message)| !kinds(message).contains(&kind::PTR))
        .collect();
    assert_eq!(kinds(&questions[0].1), [kind::A, kind::AAAA]);
    hear(
        &mut listener,
        &hall.only_address(),
        start + Duration::from_secs(1),
    );
    assert_eq!(names(&listener), ["Hall"]);
}

#[test]
fn services_nobody_looks_for_are_not_kept() {
    let (mut listener, start) = listener();
    let other = Answer::new("_ssh._tcp.local", "computer", "pc.local", 22).address("192.0.2.3");
    hear(&mut listener, &other, start);
    assert_eq!(names(&listener), [""; 0]);
    assert!(
        listener
            .links
            .values()
            .all(|link| link.instances.is_empty())
    );
}

#[test]
fn only_the_names_somebody_looks_for_count_where_everybody_announces() {
    let start = Instant::now();
    let mut listener = Listener::new(
        vec![Wanted {
            service: "_http._tcp",
            names: &["shelly"],
        }],
        AWAY,
    );
    listener.link_came(LINK, &[], start);
    for name in ["Shelly1-02005E10AA01", "My web page"] {
        let answer = Answer::new("_http._tcp.local", name, "h.local", 80).address("192.0.2.3");
        hear(&mut listener, &answer, start);
    }
    assert_eq!(names(&listener), ["Shelly1-02005E10AA01"]);
}

#[test]
fn a_question_is_not_an_answer() {
    // The known answers of another hub are no news from the device.
    let (mut listener, start) = listener();
    let service = Name::of("_hue._tcp.local");
    let known = [(
        service.clone(),
        Name::of("Hall._hue._tcp.local"),
        Duration::from_secs(4000),
    )];
    for bytes in questions(&[service], &known) {
        listener.hear(LINK, at("192.0.2.2"), &bytes, start);
    }
    assert!(
        listener
            .links
            .values()
            .all(|link| link.instances.is_empty())
    );
}

// --- coming, changing, going -------------------------------------------------

#[test]
fn a_goodbye_counts_after_one_second_and_not_if_the_device_is_back_by_then() {
    let (mut listener, start) = listener();
    let hall = hue("Hall", "192.0.2.9");
    hear(&mut listener, &hall, start);
    hear(&mut listener, &hall.goodbye(), start);
    let _ = listener.due(start + Duration::from_millis(900));
    assert_eq!(names(&listener), ["Hall"]);
    hear(&mut listener, &hall, start + Duration::from_millis(950));
    let _ = listener.due(start + Duration::from_secs(5));
    assert_eq!(names(&listener), ["Hall"]);
    hear(
        &mut listener,
        &hall.goodbye(),
        start + Duration::from_secs(6),
    );
    assert!(listener.wake() <= Some(start + Duration::from_secs(7)));
    let _ = listener.due(start + Duration::from_secs(7));
    assert_eq!(names(&listener), [""; 0]);
}

#[test]
fn a_goodbye_of_the_service_alone_is_one_as_well() {
    let (mut listener, start) = listener();
    let hall = hue("Hall", "192.0.2.9");
    hear(&mut listener, &hall, start);
    hear(&mut listener, &hall.goodbye().only_service(), start);
    let _ = listener.due(start + SECOND);
    assert_eq!(names(&listener), [""; 0]);
}

#[test]
fn looking_again_all_the_time_does_not_keep_the_question_back() {
    let (mut listener, start) = listener();
    asked(&mut listener, start, 100);
    let mut count = 0;
    for step in 0..100 {
        let now = start + Duration::from_secs(100) + Duration::from_millis(step * 10);
        listener.look_again(now);
        count += listener.due(now).len();
    }
    assert!((4..=50).contains(&count), "{count} questions in a second");
}

#[test]
fn a_device_that_says_nothing_any_more_is_asked_for_and_then_gone() {
    let (mut listener, start) = listener();
    // Long enough to have the rounds an hour apart.
    asked(&mut listener, start, 5 * HOUR);
    let round = listener.wake().unwrap_or(start);
    let _ = listener.due(round);
    let heard = round + Duration::from_secs(1);
    hear(&mut listener, &hue("Hall", "192.0.2.9").ttl(1000), heard);
    let seconds: Vec<_> = asked(&mut listener, heard, 999)
        .into_iter()
        .map(|(second, message)| {
            assert_eq!(message.questions[0].name, Name::of("_hue._tcp.local"));
            assert_eq!(message.records, [], "it is to answer");
            second / 10.0
        })
        .collect();
    // RFC 6762, 5.2: at 80, 85, 90 and 95 per cent, and a little chance.
    assert_eq!(seconds.len(), 4, "{seconds:?}");
    for (second, percent) in seconds.iter().zip([80.0, 85.0, 90.0, 95.0]) {
        assert!((percent..=percent + 2.0).contains(second), "{seconds:?}");
    }
    assert_eq!(names(&listener), ["Hall"]);
    let _ = listener.due(heard + Duration::from_secs(1000));
    assert_eq!(names(&listener), [""; 0]);
}

#[test]
fn a_device_that_answers_stays() {
    let (mut listener, start) = listener();
    let hall = hue("Hall", "192.0.2.9");
    hear(&mut listener, &hall, start);
    let end = start + Duration::from_secs(48 * HOUR);
    let mut questions = 0;
    while let Some(next) = listener.wake().filter(|next| *next <= end) {
        for (_, bytes) in listener.due(next) {
            questions += 1;
            let known = Message::read(&bytes).map(|message| message.records.len());
            if known == Ok(0) {
                hear(&mut listener, &hall, next);
            }
        }
        assert_eq!(names(&listener), ["Hall"]);
    }
    assert!(questions < 110, "{questions} questions in two days");
}

#[test]
fn a_device_with_a_short_time_to_live_stays_ten_minutes() {
    // Many small devices say 120 seconds for everything. Asking all of them
    // every two minutes, for ever, would be loud.
    let (mut listener, start) = listener();
    hear(&mut listener, &hue("Hall", "192.0.2.9").ttl(120), start);
    let _ = listener.due(start + Duration::from_secs(599));
    assert_eq!(names(&listener), ["Hall"]);
    let _ = listener.due(start + Duration::from_secs(600));
    assert_eq!(names(&listener), [""; 0]);
}

#[test]
fn an_address_is_remembered_beyond_its_time_and_asked_for_with_the_next_round() {
    let (mut listener, start) = listener();
    let hall = hue("Hall", "192.0.2.9").host_ttl(120);
    hear(&mut listener, &hall, start);
    let rounds = asked(&mut listener, start, 1000);
    assert_eq!(names(&listener), ["Hall"]);
    let single: Vec<_> = rounds
        .iter()
        .filter(|(_, message)| !kinds(message).contains(&kind::PTR))
        .collect();
    // Rounds at 0, 1, 3 … 127, 255 and 511; the last three have it.
    assert_eq!(single.len(), 3);
    assert!(single.iter().all(|(second, _)| *second > 120.0));
    assert_eq!(
        kinds(&single[0].1),
        [kind::SRV, kind::TXT, kind::A, kind::AAAA]
    );
}

#[test]
fn a_new_address_takes_the_place_of_the_old_one() {
    let (mut listener, start) = listener();
    hear(&mut listener, &hue("Hall", "192.0.2.9"), start);
    let later = start + Duration::from_secs(10);
    hear(&mut listener, &hue("Hall", "192.0.2.77"), later);
    let _ = listener.due(later + Duration::from_secs(1));
    let places: Vec<_> = listener
        .announced()
        .into_iter()
        .flat_map(|a| a.addresses)
        .collect();
    assert_eq!(
        places.iter().map(SocketAddr::ip).collect::<Vec<_>>(),
        [at("192.0.2.77")]
    );
}

#[test]
fn addresses_that_come_within_a_second_belong_together() {
    // RFC 6762, 10.2: a device with many of them needs two messages.
    let (mut listener, start) = listener();
    hear(&mut listener, &hue("Hall", "192.0.2.9"), start);
    hear(
        &mut listener,
        &hue("Hall", "192.0.2.10"),
        start + Duration::from_millis(500),
    );
    let _ = listener.due(start + Duration::from_secs(5));
    assert_eq!(listener.announced()[0].addresses.len(), 2);
}

#[test]
fn an_address_of_the_other_family_does_not_replace_anything() {
    let (mut listener, start) = listener();
    hear(&mut listener, &hue("Hall", "192.0.2.9"), start);
    let later = start + Duration::from_secs(10);
    hear(&mut listener, &hue("Hall", "2001:db8::9"), later);
    let _ = listener.due(later + Duration::from_secs(5));
    assert_eq!(listener.announced()[0].addresses.len(), 2);
}

#[test]
fn what_a_device_says_about_itself_can_change() {
    let (mut listener, start) = listener();
    hear(&mut listener, &hue("Hall", "192.0.2.9"), start);
    let now = Answer::new("_hue._tcp.local", "Hall", "new.local", 8443)
        .txt(&["bridgeid=001788fffe000001", "modelid=BSB003"])
        .address("192.0.2.9");
    hear(&mut listener, &now, start + Duration::from_secs(10));
    let hall = &listener.announced()[0];
    assert_eq!((hall.host.as_str(), hall.port), ("new.local", 8443));
    assert_eq!(hall.txt.text("modelid").as_deref(), Some("BSB003"));
}

// --- networks ----------------------------------------------------------------

#[test]
fn each_network_is_asked_and_heard_for_itself() {
    let (mut listener, start) = listener();
    asked(&mut listener, start, 100);
    let later = start + Duration::from_secs(100);
    listener.link_came(8, &[], later);
    let first = later + Duration::from_millis(120);
    let links: Vec<_> = listener
        .due(first)
        .into_iter()
        .map(|(link, _)| link)
        .collect();
    assert_eq!(links, [8]);
    listener.hear(8, at("192.0.2.9"), &hue("Hall", "192.0.2.9").bytes(), first);
    listener.hear(
        LINK,
        at("192.0.2.9"),
        &hue("Hall", "192.0.2.9").bytes(),
        first,
    );
    let heard: Vec<_> = listener.announced().into_iter().map(|a| a.link).collect();
    assert_eq!(heard, [LINK, 8]);
}

#[test]
fn a_network_that_is_back_soon_has_lost_nothing_and_is_asked_again() {
    let (mut listener, start) = listener();
    hear(&mut listener, &hue("Hall", "192.0.2.9"), start);
    asked(&mut listener, start, 1000);
    let gone = start + Duration::from_secs(1000);
    listener.link_went(LINK, gone);
    assert_eq!(listener.due(gone + Duration::from_secs(60)), []);
    assert_eq!(names(&listener), ["Hall"]);
    let back = gone + Duration::from_secs(61);
    listener.link_came(LINK, &[], back);
    assert_eq!(names(&listener), ["Hall"]);
    assert_eq!(asked(&mut listener, back, 2).len(), 2);
}

#[test]
fn a_network_that_stays_away_takes_its_devices_with_it() {
    let (mut listener, start) = listener();
    hear(&mut listener, &hue("Hall", "192.0.2.9"), start);
    listener.link_went(LINK, start);
    let end = start + Duration::from_secs(120);
    assert_eq!(listener.wake(), Some(end));
    let _ = listener.due(end);
    assert_eq!(names(&listener), [""; 0]);
    assert_eq!(listener.wake(), None);
}

// --- limits ------------------------------------------------------------------

#[test]
fn a_talkative_sender_leaves_room_for_the_others() {
    let (mut listener, start) = listener();
    for number in 0..5000 {
        let name = format!("lamp {number}");
        let answer = Answer::new("_wled._tcp.local", &name, &format!("h{number}.local"), 80)
            .address("192.0.2.66");
        listener.hear(LINK, at("192.0.2.66"), &answer.bytes(), start);
    }
    hear(&mut listener, &hue("Hall", "192.0.2.9"), start);
    assert_eq!(listener.announced().len(), MOST_OF_ONE + 1);
}

#[test]
fn there_is_an_end_to_what_is_remembered() {
    let (mut listener, start) = listener();
    for sender in 0..20_u8 {
        for number in 0..200 {
            // As long as a name can be.
            let name = format!("{:x<60}", format!("{sender} {number} "));
            let answer = Answer::new("_wled._tcp.local", &name, "h.local", 80);
            let from = IpAddr::from([192, 0, 2, sender]);
            listener.hear(LINK, from, &answer.only_pointer().bytes(), start);
        }
    }
    let count = |listener: &Listener| listener.links[&LINK].instances.len();
    assert_eq!(count(&listener), MOST);
    assert!(listener.is_full());
    // The questions for all of them are few messages at a time.
    let messages = listener.due(start + Duration::from_millis(200));
    assert!(messages.len() <= MOST_MESSAGES, "{}", messages.len());
    for _ in 0..100 {
        let many = hue("Hall", "192.0.2.9");
        hear(&mut listener, &many, start);
    }
    assert_eq!(count(&listener), MOST);
}

#[test]
fn a_device_has_sixteen_addresses_at_most() {
    let (mut listener, start) = listener();
    let mut answer = hue("Hall", "192.0.2.9");
    for last in 10..60 {
        answer = answer.address(&format!("192.0.2.{last}"));
    }
    hear(&mut listener, &answer, start);
    assert_eq!(listener.announced()[0].addresses.len(), 16);
}

#[test]
fn a_time_to_live_of_a_hundred_years_is_a_day() {
    let (mut listener, start) = listener();
    hear(
        &mut listener,
        &hue("Hall", "192.0.2.9").ttl(u32::MAX),
        start,
    );
    let _ = listener.due(start + Duration::from_secs(24 * HOUR));
    assert_eq!(names(&listener), [""; 0]);
}

#[test]
fn a_device_without_a_txt_record_is_there_after_the_tries() {
    let (mut listener, start) = listener();
    let bare = Answer::new("_wled._tcp.local", "Shelf", "s.local", 80)
        .address("192.0.2.9")
        .without_txt();
    hear(&mut listener, &bare, start);
    assert_eq!(names(&listener), [""; 0]);
    asked(&mut listener, start, 20);
    assert_eq!(names(&listener), ["Shelf"]);
    assert_eq!(listener.announced()[0].txt, Txt::default());
}

// --- what is another answer than before --------------------------------------

#[test]
fn only_an_answer_that_says_something_else_asks_for_another_look() {
    let (mut listener, start) = listener();
    let mut says_more = |answer: &Answer, second: u32| {
        let now = start + SECOND * second;
        listener.hear(LINK, at("192.0.2.9"), &answer.bytes(), now)
    };
    let hall = hue("Hall", "192.0.2.9");
    assert!(says_more(&hall, 0));
    assert!(!says_more(&hall, 0));
    assert!(!says_more(&hall, 60));
    // Each of these is another one, and none of them is the second time.
    let mut port = hall.clone();
    port.port = 444;
    let text = port.clone().txt(&["bridgeid=001788fffe000001", "a=b"]);
    let address = text.clone().address("192.0.2.10");
    let mut host = address.clone();
    host.host = "other.local".to_owned();
    // Another device is there already, so that nothing but the name is new.
    let mut second = host.clone();
    second.name = "Second".to_owned();
    assert!(says_more(&second, 90));
    for (at, other) in [port, text, address, host].iter().enumerate() {
        let second = 100 + 10 * u32::try_from(at).unwrap_or_default();
        assert!(says_more(other, second), "{other:?}");
        assert!(!says_more(other, second), "{other:?}");
        assert!(!says_more(other, second + 5), "{other:?}");
    }
    // Something of no interest, and something that is no message.
    let other = Answer::new("_other._tcp.local", "x", "x.local", 1).address("192.0.2.9");
    assert!(!says_more(&other, 200));
    assert!(!listener.hear(LINK, at("192.0.2.9"), b"?", start));
}

#[test]
fn a_device_that_says_it_in_parts_asks_for_another_look_with_the_last_one() {
    let (mut listener, start) = listener();
    let hall = hue("Hall", "192.0.2.9");
    for part in [
        hall.only_pointer(),
        hall.only_service(),
        hall.only_address(),
    ] {
        assert!(listener.hear(LINK, at("192.0.2.9"), &part.bytes(), start));
    }
    assert_eq!(names(&listener), ["Hall"]);
}
