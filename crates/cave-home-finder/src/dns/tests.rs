// SPDX-License-Identifier: Apache-2.0
//! Every message here is made for the test, byte by byte where it matters.

use super::*;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The head of an answer with this many answers and additional records.
fn head(flags: u16, questions: u16, answers: u16, additional: u16) -> Vec<u8> {
    [0, flags, questions, answers, 0, additional]
        .iter()
        .flat_map(|number| number.to_be_bytes())
        .collect()
}

fn answers(count: u16) -> Vec<u8> {
    head(0x8400, 0, count, 0)
}

/// The end of a record: type, class, time to live, and what it says.
fn rest(kind: u16, class: u16, ttl: u32, data: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend(kind.to_be_bytes());
    bytes.extend(class.to_be_bytes());
    bytes.extend(ttl.to_be_bytes());
    bytes.extend(u16::try_from(data.len()).unwrap_or(u16::MAX).to_be_bytes());
    bytes.extend(data);
    bytes
}

fn name(text: &str) -> Name {
    Name::of(text)
}

#[test]
fn a_name_that_points_back_into_the_message_is_read() -> TestResult {
    // "_wled._tcp.local" at 12; the instance is "Shelf" and a pointer to it.
    let mut bytes = answers(1);
    bytes.extend(b"\x05_wled\x04_tcp\x05local\x00");
    bytes.extend(rest(12, 1, 4500, b"\x05Shelf\xc0\x0c"));
    let message = Message::read(&bytes)?;
    assert!(message.is_answer);
    let [record] = message.records.as_slice() else {
        return Err("one record".into());
    };
    assert_eq!(record.name, name("_wled._tcp.local"));
    assert_eq!(record.data, Data::Ptr(name("Shelf._wled._tcp.local")));
    assert_eq!(record.ttl, Duration::from_secs(4500));
    assert!(!record.is_the_only_one);
    Ok(())
}

#[test]
fn a_pointer_to_a_pointer_is_read() -> TestResult {
    let mut bytes = answers(2);
    bytes.extend(b"\x04_hue\x04_tcp\x05local\x00"); // 12, "_tcp" at 17
    bytes.extend(rest(12, 1, 60, b"\x01a\xc0\x0c")); // "a" at 12+17+10=39
    bytes.extend(b"\xc0\x27"); // the instance, by its pointer
    bytes.extend(rest(33, 1, 60, b"\0\0\0\0\x01\xbb\x03hue\xc0\x16"));
    let message = Message::read(&bytes)?;
    let last = message.records.last().ok_or("two records")?;
    assert_eq!(last.name, name("a._hue._tcp.local"));
    assert_eq!(
        last.data,
        Data::Srv {
            port: 443,
            host: name("hue.local")
        }
    );
    Ok(())
}

#[test]
fn a_name_that_leads_to_itself_ends_the_reading() {
    for target in [&b"\xc0\x0c"[..], b"\x01a\xc0\x0c", b"\xc0\x0e\xc0\x0c"] {
        let mut bytes = answers(1);
        bytes.extend(target);
        bytes.extend(rest(1, 1, 60, &[192, 0, 2, 1]));
        assert_eq!(Message::read(&bytes), Err(Broken::Name), "{target:?}");
    }
}

#[test]
fn a_name_never_points_forward() {
    let mut bytes = answers(1);
    bytes.extend(b"\xc0\x0e\x01a\x00");
    bytes.extend(rest(1, 1, 60, &[192, 0, 2, 1]));
    assert_eq!(Message::read(&bytes), Err(Broken::Name));
}

#[test]
fn a_name_has_255_bytes_at_most() -> TestResult {
    // Three labels of 63 and one of 61 are 3*64 + 62 + 1 = 255 bytes.
    let label = |length: u8| {
        let mut bytes = vec![length];
        bytes.extend(std::iter::repeat_n(b'x', usize::from(length)));
        bytes
    };
    let long = |last: u8| {
        let mut bytes = answers(1);
        for length in [63, 63, 63, last] {
            bytes.extend(label(length));
        }
        bytes.push(0);
        bytes.extend(rest(1, 1, 60, &[192, 0, 2, 1]));
        bytes
    };
    assert_eq!(Message::read(&long(61))?.records.len(), 1);
    assert_eq!(Message::read(&long(62)), Err(Broken::Name));
    Ok(())
}

#[test]
fn a_label_of_an_unknown_sort_is_not_read() {
    for first in [0x40, 0x80] {
        let mut bytes = answers(1);
        bytes.extend([first, 0]);
        bytes.extend(rest(1, 1, 60, &[192, 0, 2, 1]));
        assert_eq!(Message::read(&bytes), Err(Broken::Name));
    }
}

#[test]
fn large_and_small_letters_are_the_same_in_a_name_and_other_bytes_are_not() {
    assert_eq!(
        name("Shelf._WLED._tcp.local"),
        name("shelf._wled._TCP.Local")
    );
    assert_ne!(name("Büro.local"), name("BÜRO.local"));
    assert_eq!(name("Büro.local").to_string(), "Büro.local");
}

#[test]
fn a_dot_in_the_name_of_a_device_is_a_part_of_it() -> TestResult {
    let mut bytes = answers(1);
    bytes.extend(b"\x04_hue\x04_tcp\x05local\x00");
    bytes.extend(rest(12, 1, 60, b"\x08No. 4 up\xc0\x0c"));
    let message = Message::read(&bytes)?;
    let Some(Data::Ptr(instance)) = message.records.first().map(|record| &record.data) else {
        return Err("a pointer".into());
    };
    assert_eq!(instance.first(), "No. 4 up");
    assert!(instance.is_directly_in(&name("_hue._tcp.local")));
    assert!(!instance.is_directly_in(&name("_tcp.local")));
    Ok(())
}

#[test]
fn several_answers_and_the_additional_ones_are_all_read() -> TestResult {
    let mut bytes = head(0x8400, 0, 1, 4);
    bytes.extend(b"\x08_esphome\x04_tcp\x05local\x00"); // 12
    bytes.extend(rest(12, 1, 4500, b"\x06heater\xc0\x0c")); // instance at 42+... see below
    let instance = b"\x06heater\xc0\x0c";
    bytes.extend(instance);
    bytes.extend(rest(33, 0x8001, 120, b"\0\0\0\0\x17\x85\x06heater\xc0\x1a"));
    bytes.extend(instance);
    bytes.extend(rest(16, 0x8001, 4500, b"\x10mac=02005e10aa01\x07board=x"));
    bytes.extend(b"\x06heater\xc0\x1a");
    bytes.extend(rest(1, 0x8001, 120, &[192, 0, 2, 7]));
    bytes.extend(b"\x06heater\xc0\x1a");
    let v6: Ipv6Addr = "2001:db8::7".parse()?;
    bytes.extend(rest(28, 0x8001, 120, &v6.octets()));
    let message = Message::read(&bytes)?;
    let said: Vec<_> = message.records.iter().map(|record| &record.data).collect();
    assert_eq!(said.len(), 5);
    assert_eq!(
        said.get(1),
        Some(&&Data::Srv {
            port: 6021,
            host: name("heater.local")
        })
    );
    assert_eq!(said.get(3), Some(&&Data::A(Ipv4Addr::new(192, 0, 2, 7))));
    assert_eq!(said.get(4), Some(&&Data::Aaaa(v6)));
    assert!(message.records.iter().skip(1).all(|r| r.is_the_only_one));
    Ok(())
}

#[test]
fn a_message_that_is_cut_off_anywhere_is_not_read() -> TestResult {
    let mut bytes = answers(1);
    bytes.extend(b"\x05_wled\x04_tcp\x05local\x00");
    bytes.extend(rest(12, 1, 4500, b"\x05Shelf\xc0\x0c"));
    Message::read(&bytes)?;
    for length in 0..bytes.len() {
        let cut = bytes.get(..length).ok_or("shorter")?;
        assert_eq!(Message::read(cut), Err(Broken::CutOff), "{length} bytes");
    }
    Ok(())
}

#[test]
fn a_message_can_have_9000_bytes_and_not_one_more() -> TestResult {
    let mut bytes = answers(1);
    bytes.push(0);
    bytes.extend(rest(99, 1, 60, &vec![0; 9000 - 12 - 11]));
    assert_eq!(bytes.len(), LARGEST_MESSAGE);
    assert_eq!(Message::read(&bytes)?.records.len(), 0);
    bytes.push(0);
    assert_eq!(Message::read(&bytes), Err(Broken::TooLarge));
    Ok(())
}

#[test]
fn a_record_that_is_not_what_its_type_says_hides_no_other() -> TestResult {
    for (kind, data) in [
        (1, &b"\x01\x02\x03"[..]),
        (28, b"\x01"),
        (33, b"\0\0\0\0\0"),
        (12, b"\x01a\x00\x00"),
        (12, b"\x05abc"),
        (16, b"\x09abc"),
    ] {
        let mut bytes = answers(2);
        bytes.push(0);
        bytes.extend(rest(kind, 1, 60, data));
        bytes.extend(b"\x01h\x05local\x00");
        bytes.extend(rest(1, 1, 60, &[192, 0, 2, 1]));
        let message = Message::read(&bytes)?;
        let names: Vec<_> = message.records.iter().map(|r| r.name.to_string()).collect();
        assert_eq!(names, ["h.local"], "type {kind}, {data:?}");
    }
    Ok(())
}

#[test]
fn records_of_another_class_are_left_out() -> TestResult {
    let mut bytes = answers(1);
    bytes.extend(b"\x01h\x05local\x00");
    bytes.extend(rest(1, 3, 60, &[192, 0, 2, 1]));
    assert!(Message::read(&bytes)?.records.is_empty());
    Ok(())
}

#[test]
fn a_message_with_an_error_or_another_purpose_says_nothing() -> TestResult {
    // RFC 6762, 18.3 and 18.11: another operation, and a code for an error.
    for flags in [0x8400 | 0x2800, 0x8403] {
        let mut bytes = head(flags, 0, 1, 0);
        bytes.extend(b"\x01h\x05local\x00");
        bytes.extend(rest(1, 1, 60, &[192, 0, 2, 1]));
        assert!(Message::read(&bytes)?.records.is_empty(), "{flags:#x}");
    }
    Ok(())
}

#[test]
fn a_question_says_whether_only_the_asker_is_to_hear_the_answer() -> TestResult {
    let mut bytes = head(0x0200, 2, 0, 0);
    bytes.extend(b"\x04_hue\x04_tcp\x05local\x00\x00\x0c\x00\x01");
    bytes.extend(b"\xc0\x0c\x00\x0c\x80\x01");
    let message = Message::read(&bytes)?;
    assert!(!message.is_answer);
    assert!(message.goes_on);
    let private: Vec<_> = message.questions.iter().map(|q| q.is_private).collect();
    assert_eq!(private, [false, true]);
    Ok(())
}

// --- TXT records -------------------------------------------------------------

#[test]
fn a_txt_record_is_read_as_rfc_6763_says() {
    let txt = Txt::read(b"\x04id=1\x04ID=2\x03=no\x04flag\x02k=\x05a=b=c\x00").unwrap_or_default();
    assert_eq!(txt.text("id").as_deref(), Some("1"), "the first one counts");
    assert_eq!(txt.text("Id").as_deref(), Some("1"), "in any case");
    assert!(txt.has("flag"));
    assert_eq!(txt.text("flag"), None);
    assert_eq!(txt.text("k"), None, "empty is as good as nothing");
    assert_eq!(txt.text("a").as_deref(), Some("b=c"));
    assert!(!txt.has(""));
}

#[test]
fn text_from_a_device_is_short_and_without_control_characters() {
    let long = format!("n={}", "ä".repeat(120));
    let mut bytes = vec![u8::try_from(long.len()).unwrap_or(0)];
    bytes.extend(long.as_bytes());
    bytes.extend(b"\x09m=a\x1b[2J\nb");
    let txt = Txt::read(&bytes).unwrap_or_default();
    assert_eq!(txt.text("n").map(|text| text.chars().count()), Some(100));
    assert_eq!(txt.text("m").as_deref(), Some("a[2Jb"));
}

// --- questions ---------------------------------------------------------------

#[test]
fn all_questions_go_into_one_message_with_what_is_known_already() -> TestResult {
    let services = [name("_hue._tcp.local"), name("_wled._tcp.local")];
    let known = [(
        name("_hue._tcp.local"),
        name("Hall._hue._tcp.local"),
        Duration::from_secs(3000),
    )];
    let messages = questions(&services, &known);
    let [bytes] = messages.as_slice() else {
        return Err("one message".into());
    };
    let message = Message::read(bytes)?;
    assert!(!message.is_answer && !message.goes_on);
    let asked: Vec<_> = message
        .questions
        .iter()
        .map(|q| (q.name.clone(), q.kind))
        .collect();
    assert_eq!(asked, services.map(|service| (service, kind::PTR)));
    assert!(message.questions.iter().all(|q| !q.is_private));
    let [record] = message.records.as_slice() else {
        return Err("one known answer".into());
    };
    assert_eq!(record.data, Data::Ptr(name("Hall._hue._tcp.local")));
    assert_eq!(record.ttl, Duration::from_secs(3000));
    assert!(
        !record.is_the_only_one,
        "RFC 6762, 10.2: never in a question"
    );
    // "_tcp.local" and "_hue._tcp.local" are there once.
    assert_eq!(bytes.windows(5).filter(|part| part == b"local").count(), 1);
    Ok(())
}

#[test]
fn what_does_not_fit_goes_into_further_messages_and_the_ones_before_say_so() -> TestResult {
    let service = name("_hue._tcp.local");
    let known: Vec<_> = (0..200)
        .map(|n| {
            let instance = name(&format!("a lamp with a long name {n}._hue._tcp.local"));
            (service.clone(), instance, Duration::from_secs(60))
        })
        .collect();
    let messages = questions(std::slice::from_ref(&service), &known);
    assert!(messages.len() > 2);
    let mut heard = 0;
    for (at, bytes) in messages.iter().enumerate() {
        assert!(bytes.len() <= 1400, "{} bytes", bytes.len());
        let message = Message::read(bytes)?;
        assert_eq!(message.questions.len(), usize::from(at == 0));
        assert_eq!(message.goes_on, at + 1 < messages.len());
        heard += message.records.len();
    }
    assert_eq!(heard, 200);
    Ok(())
}

#[test]
fn questions_about_single_names_are_split_into_messages_as_well() -> TestResult {
    let wanted: Vec<_> = (0..100)
        .map(|n| {
            (
                name(&format!("device number {n}._wled._tcp.local")),
                kind::SRV,
            )
        })
        .collect();
    let messages = resolving(&wanted);
    let mut asked = Vec::new();
    for bytes in &messages {
        assert!(bytes.len() <= 1400);
        let message = Message::read(bytes)?;
        assert!(!message.goes_on, "each message is complete");
        asked.extend(message.questions.into_iter().map(|q| (q.name, q.kind)));
    }
    assert_eq!(asked, wanted);
    Ok(())
}

#[test]
fn whatever_arrives_is_read_or_refused_and_the_reading_ends() {
    // The same every time: a small generator with a fixed start.
    let mut random = fastrand::Rng::with_seed(6762);
    let mut good = answers(3);
    good.extend(b"\x05_wled\x04_tcp\x05local\x00");
    good.extend(rest(12, 1, 4500, b"\x05Shelf\xc0\x0c"));
    good.extend(b"\x05Shelf\xc0\x0c");
    good.extend(rest(33, 1, 120, b"\0\0\0\0\0\x50\x05shelf\xc0\x17"));
    good.extend(b"\x05Shelf\xc0\x0c");
    good.extend(rest(16, 1, 120, b"\x04id=1"));
    for _ in 0..50_000 {
        let mut bytes = good.clone();
        for _ in 0..random.usize(1..6) {
            let at = random.usize(..bytes.len());
            if let Some(byte) = bytes.get_mut(at) {
                *byte = random.u8(..);
            }
        }
        if let Ok(message) = Message::read(&bytes) {
            assert!(message.records.len() <= bytes.len());
        }
    }
}
