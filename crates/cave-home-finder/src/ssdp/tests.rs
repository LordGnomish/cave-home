// SPDX-License-Identifier: Apache-2.0
//! With a clock that the tests move, and messages made for them.

use super::*;
use crate::testing::{LINK, at};

const UUID: &str = "0a000000-0000-4000-8000-02005eaa0020";
const PLACE: &str = "http://192.0.2.9:80/description.xml";

fn answer(place: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=100\r\nEXT:\r\nLOCATION: {place}\r\n\
         ST: upnp:rootdevice\r\nUSN: uuid:{UUID}::upnp:rootdevice\r\n\r\n"
    )
}

fn notify(what: &str, place: &str) -> String {
    format!(
        "NOTIFY * HTTP/1.1\r\nHost: 239.255.255.250:1900\r\ncache-control:max-age = 100\r\n\
         Location: {place}\r\nNT: upnp:rootdevice\r\nNTS: {what}\r\n\
         USN: uuid:{UUID}::upnp:rootdevice\r\n\r\n"
    )
}

fn heard(text: &str) -> (Neighbours, Instant) {
    let mut neighbours = Neighbours::default();
    let now = Instant::now();
    neighbours.hear(LINK, at("192.0.2.9"), text.as_bytes(), now);
    (neighbours, now)
}

#[test]
fn the_question_is_for_root_devices_and_leaves_them_time() {
    let text = String::from_utf8_lossy(&search()).into_owned();
    assert!(text.starts_with("M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\n"));
    assert!(text.contains("\r\nMAN: \"ssdp:discover\"\r\n"));
    assert!(text.contains("\r\nMX: 3\r\n") && text.contains("\r\nST: upnp:rootdevice\r\n"));
    assert!(text.ends_with("\r\n\r\n"));
}

#[test]
fn an_answer_and_an_announcement_lead_to_a_description() {
    for text in [answer(PLACE), notify("ssdp:alive", PLACE)] {
        let (mut neighbours, now) = heard(&text);
        let jobs = neighbours.fetch(now);
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].uuid, UUID);
        assert_eq!(jobs[0].place.to_string(), "192.0.2.9:80");
        assert_eq!(jobs[0].path, "/description.xml");
        assert_eq!(neighbours.fetch(now), [], "it is on its way");
    }
}

#[test]
fn a_description_is_only_fetched_from_where_the_answer_came_from() {
    for place in [
        "http://192.0.2.10/description.xml",
        "https://192.0.2.9/description.xml",
        "http://device.example.com/description.xml",
        "http://192.0.2.9@198.51.100.1/description.xml",
        "http://[2001:db8::1]/description.xml",
        "http://192.0.2.9:0/description.xml",
        "ftp://192.0.2.9/x",
        "/description.xml",
        "",
    ] {
        let (mut neighbours, now) = heard(&answer(place));
        assert_eq!(neighbours.fetch(now), [], "{place}");
        assert!(neighbours.seen().is_empty(), "{place}");
    }
}

#[test]
fn a_description_without_a_path_or_port_is_at_the_usual_ones() {
    let (mut neighbours, now) = heard(&answer("http://192.0.2.9"));
    let jobs = neighbours.fetch(now);
    assert_eq!((jobs[0].place.port(), jobs[0].path.as_str()), (80, "/"));
}

#[test]
fn what_is_no_answer_is_left_out() {
    let search = String::from_utf8_lossy(&search()).into_owned();
    let without_usn = answer(PLACE).replace("USN", "XUSN");
    let other = answer(PLACE).replace("200 OK", "404 Not Found");
    let part = answer(PLACE).replace("::upnp:rootdevice", "::urn:schemas-upnp-org:service:X:1");
    for text in [
        search,
        without_usn,
        other,
        part,
        String::new(),
        "\0\u{1}\u{2}".to_owned(),
    ] {
        let (neighbours, _) = heard(&text);
        assert!(neighbours.roots.is_empty(), "{text}");
    }
}

#[test]
fn a_device_is_there_with_its_description() {
    let (mut neighbours, now) = heard(&answer(PLACE));
    assert_eq!(neighbours.seen().len(), 0, "nothing is known about it yet");
    let job = neighbours.fetch(now).remove(0);
    let about = Description {
        kind: Some("urn:schemas-upnp-org:device:InternetGatewayDevice:1".to_owned()),
        ..Description::default()
    };
    neighbours.fetched(&job, Some(about), now);
    assert_eq!(neighbours.seen().len(), 1);
    // It is not fetched again for every announcement.
    let later = now + Duration::from_secs(60);
    neighbours.hear(LINK, at("192.0.2.9"), answer(PLACE).as_bytes(), later);
    assert_eq!(neighbours.fetch(later), []);
}

#[test]
fn a_description_that_cannot_be_read_is_tried_three_times_with_longer_pauses() {
    let (mut neighbours, now) = heard(&answer(PLACE));
    let mut tries = Vec::new();
    for second in 0..3000 {
        let moment = now + Duration::from_secs(second);
        for job in neighbours.fetch(moment) {
            tries.push(second);
            neighbours.fetched(&job, None, moment);
        }
    }
    assert_eq!(tries, [0, 5, 65]);
    // At a new address it begins again.
    let moment = now + Duration::from_secs(3000);
    let other = answer("http://192.0.2.10/d.xml");
    neighbours.hear(LINK, at("192.0.2.10"), other.as_bytes(), moment);
    assert_eq!(neighbours.fetch(moment).len(), 1);
}

#[test]
fn a_description_that_comes_after_the_device_has_moved_is_not_the_right_one() {
    let (mut neighbours, now) = heard(&answer(PLACE));
    let job = neighbours.fetch(now).remove(0);
    let other = answer("http://192.0.2.10/d.xml");
    neighbours.hear(LINK, at("192.0.2.10"), other.as_bytes(), now);
    neighbours.fetched(&job, Some(Description::default()), now);
    let next = neighbours.fetch(now);
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].place.ip(), at("192.0.2.10"));
}

#[test]
fn a_goodbye_counts_at_once_and_only_from_the_device() {
    let (mut neighbours, now) = heard(&answer(PLACE));
    let goodbye = notify("ssdp:byebye", PLACE);
    neighbours.hear(LINK, at("192.0.2.66"), goodbye.as_bytes(), now);
    assert_eq!(neighbours.roots.len(), 1);
    neighbours.hear(LINK, at("192.0.2.9"), goodbye.as_bytes(), now);
    assert_eq!(neighbours.roots.len(), 0);
}

#[test]
fn a_device_that_is_not_heard_again_is_gone_after_its_time_or_75_minutes() {
    let (mut neighbours, now) = heard(&answer(PLACE));
    let end = now + Duration::from_secs(75 * 60);
    assert_eq!(neighbours.wake(), Some(now), "the description");
    let job = neighbours.fetch(now).remove(0);
    neighbours.fetched(&job, Some(Description::default()), now);
    assert_eq!(neighbours.wake(), Some(end));
    neighbours.forget(now + Duration::from_secs(75 * 60 - 1));
    assert_eq!(neighbours.roots.len(), 1);
    neighbours.forget(end);
    assert_eq!(neighbours.roots.len(), 0);

    let long = answer(PLACE).replace("max-age=100", "max-age=999999999");
    let (mut neighbours, now) = heard(&long);
    neighbours.forget(now + Duration::from_secs(24 * 3600));
    assert_eq!(neighbours.roots.len(), 0, "a day at most");
}

#[test]
fn a_network_that_is_gone_takes_its_devices_with_it() {
    let (mut neighbours, _) = heard(&answer(PLACE));
    neighbours.link_is_gone(LINK + 1);
    assert_eq!(neighbours.roots.len(), 1);
    neighbours.link_is_gone(LINK);
    assert_eq!(neighbours.roots.len(), 0);
}

#[test]
fn there_is_an_end_to_what_one_sender_and_all_together_can_fill() {
    let mut neighbours = Neighbours::default();
    let now = Instant::now();
    for sender in 0..100_u8 {
        for number in 0..50 {
            let from = IpAddr::from([192, 0, 2, sender]);
            let text = answer(&format!("http://{from}/d.xml"))
                .replace("02005eaa0020", &format!("{sender:04x}{number:08x}"));
            neighbours.hear(LINK, from, text.as_bytes(), now);
        }
        assert!(neighbours.roots.len() <= (usize::from(sender) + 1) * MOST_OF_ONE);
    }
    assert_eq!(neighbours.roots.len(), MOST);
    assert_eq!(neighbours.fetch(now).len(), MOST_AT_ONCE);
    // The others wait for these, and until then there is nothing to do.
    assert!(neighbours.wake() > Some(now));
}

// --- descriptions ------------------------------------------------------------

#[test]
fn a_description_is_that_of_the_root_device() {
    let about = Description::read(
        br#"<?xml version="1.0"?>
        <root xmlns="urn:schemas-upnp-org:device-1-0">
          <device>
            <deviceType>urn:schemas-upnp-org:device:Basic:1</deviceType>
            <friendlyName> Lights &amp; more </friendlyName>
            <manufacturer>Example</manufacturer>
            <manufacturerURL>http://example.com</manufacturerURL>
            <modelDescription>A bridge</modelDescription>
            <modelName>Bridge 5</modelName>
            <modelNumber>B5</modelNumber>
            <serialNumber>02005eaa0020</serialNumber>
            <UDN>uuid:1</UDN>
            <roomName>Hall</roomName>
            <deviceList><device><friendlyName>inner</friendlyName></device></deviceList>
          </device>
        </root>"#,
    );
    let text = |text: &str| Some(text.to_owned());
    assert_eq!(
        about,
        Some(Description {
            kind: text("urn:schemas-upnp-org:device:Basic:1"),
            name: text("Lights & more"),
            maker: text("Example"),
            maker_page: text("http://example.com"),
            model: text("Bridge 5"),
            about_model: text("A bridge"),
            model_number: text("B5"),
            serial: text("02005eaa0020"),
            udn: text("uuid:1"),
            room: text("Hall"),
        })
    );
}

#[test]
fn a_description_that_is_none_is_refused() {
    let nested = "<a>".repeat(100_000);
    let entities = "<!DOCTYPE r [<!ENTITY a \"aaaaaaaaaa\"><!ENTITY b \"&a;&a;&a;&a;\">]>\
        <root><device><friendlyName>&b;</friendlyName></device></root>";
    for text in [
        "",
        "hello",
        "<root/>",
        "<root><device>",
        nested.as_str(),
        entities,
    ] {
        assert_eq!(Description::read(text.as_bytes()), None);
    }
}

#[test]
fn elements_can_be_inside_each_other_64_times_and_not_more() {
    let nested = |depth: usize| {
        let (open, close) = ("<a>".repeat(depth - 2), "</a>".repeat(depth - 2));
        let text = format!("<root><device>{open}{close}</device></root>");
        Description::read(text.as_bytes())
    };
    assert_eq!(nested(64), Some(Description::default()));
    assert_eq!(nested(65), None);
    assert_eq!(nested(1_000_000), None);
}

#[test]
fn characters_that_are_written_as_names_or_numbers_are_read() {
    let text = "<root><device><friendlyName>&#66;&#xfc;ro &quot;1&quot; &nbsp;</friendlyName>\
        <modelName><![CDATA[A & B]]></modelName></device></root>";
    let about = Description::read(text.as_bytes()).unwrap_or_default();
    assert_eq!(about.name.as_deref(), Some("B\u{fc}ro \"1\" \u{fffd}"));
    assert_eq!(about.model.as_deref(), Some("A & B"));
}

#[test]
fn a_description_in_another_encoding_is_read_as_far_as_possible() {
    let about =
        Description::read(b"<root><device><friendlyName>B\xfcro</friendlyName></device></root>");
    assert_eq!(
        about.and_then(|about| about.name).as_deref(),
        Some("B\u{fffd}ro")
    );
}

#[test]
fn only_an_answer_that_says_something_else_asks_for_another_look() {
    let mut neighbours = Neighbours::default();
    let now = Instant::now();
    let mut says_more = |text: &str| neighbours.hear(LINK, at("192.0.2.9"), text.as_bytes(), now);
    let bridge = |text: &str| text.replace("EXT:", "EXT:\r\nhue-bridgeid: 02005EFFFEAA0001");
    assert!(says_more(&answer(PLACE)));
    assert!(!says_more(&answer(PLACE)));
    assert!(!says_more(&notify("ssdp:alive", PLACE)));
    assert!(says_more(&bridge(&answer(PLACE))));
    assert!(!says_more(&bridge(&answer(PLACE))));
    // It has said that once already.
    assert!(!says_more(&answer(PLACE)));
    let other = "http://192.0.2.9:81/description.xml";
    assert!(says_more(&answer(other)));
    assert!(!says_more(&answer(other)));
    assert!(says_more(&notify("ssdp:byebye", other)));
    assert!(!says_more(&notify("ssdp:byebye", other)));
    assert!(!says_more("?"));
}
