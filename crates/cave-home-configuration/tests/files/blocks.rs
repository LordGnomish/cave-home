// SPDX-License-Identifier: Apache-2.0
//! Settings from a section: what it can have, and what is said about the rest.

use crate::support::{Folder, TestError, TestResult, content, shown, told};
use cave_home_configuration::{Expected, Findings, Node, Secrets};
use std::net::Ipv4Addr;

/// A light strip, as an adapter would read one.
#[derive(Debug, PartialEq)]
struct Strip {
    host: Ipv4Addr,
    name: Option<String>,
    port: Option<i64>,
    gain: Option<f64>,
    is_on: Option<bool>,
    effect: Option<&'static str>,
}

fn strip(node: &Node, found: &Findings) -> Option<Strip> {
    let block = node.block("a light strip", found)?;
    let host = block.needed("host", |node| {
        node.to_parsed("an address such as `192.0.2.1`")
    });
    let strip = Strip {
        name: block.take("name", |node| node.to_text().map(str::to_owned)),
        port: block.take("port", |node| node.to_whole(1..=65_535)),
        gain: block.take("gain", Node::to_number),
        is_on: block.take("is_on", Node::to_bool),
        effect: block.take("effect", |node| node.to_word(&["rain", "solid"])),
        host: host.unwrap_or(Ipv4Addr::UNSPECIFIED),
    };
    block.unused(&["segments"]);
    block.finish();
    host.map(|_| strip)
}

/// The strips in a file with this text, what is wrong, and what is not used.
fn strips(text: &str) -> Result<(Vec<Strip>, String, String), TestError> {
    let folder = Folder::with(&[
        ("configuration.yaml", "wled: !include x.yaml\n"),
        ("x.yaml", text),
    ])?;
    let home = folder.read()?;
    let found = Findings::default();
    let items = content(&home, "wled")?.items();
    let strips = items.iter().filter_map(|node| strip(node, &found));
    let strips = strips.collect();
    let (problems, notes) = found.finish();
    Ok((strips, told(&problems), told(&notes)))
}

#[test]
fn a_block_is_read_field_by_field() -> TestResult {
    let text = "
- host: 192.0.2.1
  name: Shelf
  port: 80
  gain: 0.5
  is_on: on
  effect: rain
- {host: \"192.0.2.2\", port: \"8080\", gain: 2, is_on: \"No\", effect: Solid}
";
    let (strips, problems, notes) = strips(text)?;
    assert_eq!((problems.as_str(), notes.as_str()), ("", ""));
    let expected = [
        Strip {
            host: Ipv4Addr::new(192, 0, 2, 1),
            name: Some("Shelf".to_owned()),
            port: Some(80),
            gain: Some(0.5),
            is_on: Some(true),
            effect: Some("rain"),
        },
        Strip {
            host: Ipv4Addr::new(192, 0, 2, 2),
            name: None,
            port: Some(8080),
            gain: Some(2.0),
            is_on: Some(false),
            effect: Some("solid"),
        },
    ];
    assert_eq!(strips, expected);
    Ok(())
}

/// One thing where a list is expected is a list of one, and nothing is none.
#[test]
fn a_list_can_be_one_thing_or_nothing() -> TestResult {
    assert_eq!(strips("host: 192.0.2.1\n")?.0.len(), 1);
    assert_eq!(strips("")?.0.len(), 0);
    assert_eq!(strips("[]\n")?.0.len(), 0);
    Ok(())
}

#[test]
fn everything_that_is_wrong_is_told_with_what_to_write_instead() -> TestResult {
    let text = "
- hots: 192.0.2.1
  Name: Shelf
  colour: red
- host: strip.example.com
  port: 0
  gain: much
  is_on: maybe
  effect: rian
- host: 192.0.2.1
  port:
  gain: [1]
  effect: {a: 1}
- just words
- [one]
-
- host: 192.0.2.1
  effect: night
  port: 8.5
";
    let (_, problems, _) = strips(text)?;
    let expected = "\
x.yaml, line 2: `hots` is not a field of a light strip; did you mean `host`?
x.yaml, line 2: a light strip needs `host`
x.yaml, line 3: `Name` is not a field of a light strip; did you mean `name`?
x.yaml, line 4: `colour` is not a field of a light strip
x.yaml, line 5: `host` needs an address such as `192.0.2.1`, not `strip.example.com`
x.yaml, line 6: `port` needs a whole number from 1 to 65535, not `0`
x.yaml, line 7: `gain` needs a number, not `much`
x.yaml, line 8: `is_on` needs `true` or `false`, not `maybe`
x.yaml, line 9: `effect` cannot be `rian`; did you mean `rain`?
x.yaml, line 11: there is nothing behind `port`; it needs a whole number from 1 to 65535
x.yaml, line 12: `gain` needs a number, not a list
x.yaml, line 13: `effect` needs `rain` or `solid`, not a block of fields
x.yaml, line 14: a text stands where a light strip is expected; it needs fields with a name and a colon
x.yaml, line 15: a list stands where a light strip is expected; it needs fields with a name and a colon
x.yaml, line 16: a light strip needs `host`
x.yaml, line 18: `effect` cannot be `night`; it can be `rain` or `solid`
x.yaml, line 19: `port` needs a whole number from 1 to 65535, not `8.5`";
    assert_eq!(problems, expected);
    Ok(())
}

/// Home Assistant has the field and the home does nothing with it yet.
#[test]
fn a_field_that_is_not_used_yet_is_a_note_and_no_mistake() -> TestResult {
    let (strips, problems, notes) = strips("host: 192.0.2.1\nsegments: 3\n")?;
    assert_eq!((strips.len(), problems.as_str()), (1, ""));
    assert_eq!(
        notes,
        "x.yaml, line 2: `segments` of a light strip is not used yet"
    );
    Ok(())
}

/// A long value is cut, and one of several lines is one line.
#[test]
fn a_message_stays_one_line_that_a_person_can_read() -> TestResult {
    let long = "x".repeat(200);
    let (_, problems, _) = strips(&format!("host: \"a\\nb\"\nport: {long}\n"))?;
    let expected = format!(
        "x.yaml, line 1: `host` needs an address such as `192.0.2.1`, not `a b`\n\
         x.yaml, line 2: `port` needs a whole number from 1 to 65535, not `{}…`",
        "x".repeat(60)
    );
    assert_eq!(problems, expected);
    Ok(())
}

/// Somebody who reads a value in a way of its own says what it needs.
#[test]
fn what_is_expected_can_be_said_in_other_words() -> TestResult {
    let folder = Folder::with(&[("configuration.yaml", "zone: Istambul\n")])?;
    let home = folder.read()?;
    let found = Findings::default();
    let zone = found.value("zone", content(&home, "zone")?, |node| {
        let text = node.to_text()?;
        let known = text == "Europe/Istanbul";
        known.then_some(()).ok_or(Expected::Said(
            "the name of a time zone, such as `Europe/Istanbul`",
        ))
    });
    assert_eq!(zone, None);
    assert_eq!(
        told(&found.finish().0),
        "configuration.yaml, line 1: `zone` needs the name of a time zone, such as \
         `Europe/Istanbul`, not `Istambul`"
    );
    Ok(())
}

/// What an adapter has to say by itself stands among the rest.
#[test]
fn a_reader_can_tell_and_note_something_of_its_own() -> TestResult {
    let folder = Folder::with(&[(
        "configuration.yaml",
        "wled:\n  one: 1\n  two: 2\n  three: 3\n",
    )])?;
    let home = folder.read()?;
    let found = Findings::default();
    let block = content(&home, "wled")?
        .block("a strip", &found)
        .ok_or("no block")?;
    let three = block.field("three").ok_or("no field")?;
    found.problem(&three.place, "three is too many");
    found.problem(&three.place, "three is too many");
    let two = block.field("two").ok_or("no field")?;
    found.note(&two.place, "two is one more than one");
    assert_eq!(block.place().to_string(), "configuration.yaml, line 2");
    block.finish();
    let (problems, notes) = found.finish();
    assert_eq!(
        told(&problems),
        "configuration.yaml, line 2: `one` is not a field of a strip\n\
         configuration.yaml, line 4: three is too many"
    );
    assert_eq!(
        told(&notes),
        "configuration.yaml, line 3: two is one more than one"
    );
    let place = problems[0].place();
    assert_eq!((place.file(), place.line()), ("configuration.yaml", 2));
    assert_eq!(problems[0].what(), "`one` is not a field of a strip");
    Ok(())
}

/// `zone:` and `zone abroad:` are one list for whoever reads zones.
#[test]
fn several_sections_are_one_list() -> TestResult {
    let folder = Folder::with(&[(
        "configuration.yaml",
        "zone: [{name: a}, {name: b}]\nzone one: {name: c}\nzone none:\n",
    )])?;
    let home = folder.read()?;
    let nodes: Vec<&Node> = home
        .sections
        .iter()
        .filter_map(|section| section.content.as_ref().ok())
        .collect();
    assert_eq!(nodes.len(), 3);
    let list = Node::list_of(&nodes).ok_or("nothing")?;
    assert_eq!(shown(&list), "[{name: a}, {name: b}, {name: c}]");
    assert_eq!(list.place.to_string(), "configuration.yaml, line 1");
    assert_eq!(list.written(Secrets::Open).place(3).line(), 2);
    assert!(Node::list_of(&[]).is_none());
    Ok(())
}

/// Some of the fields are for the program, and the others for a reader that
/// knows only those.
#[test]
fn a_block_can_be_given_away_without_some_of_its_fields() -> TestResult {
    let folder = Folder::with(&[(
        "configuration.yaml",
        "knx: {tunneling: {host: a}, light: [], cover: []}\nsun: 1\n",
    )])?;
    let home = folder.read()?;
    let knx = content(&home, "knx")?;
    assert_eq!(
        shown(&knx.without(&["tunneling", "routing", "cover"])),
        "{light: []}"
    );
    assert_eq!(shown(knx).matches("cover").count(), 1);
    assert_eq!(shown(&content(&home, "sun")?.without(&["a"])), "1");
    Ok(())
}

/// Whoever tells of several files does it in the order in which they are read.
#[test]
fn places_have_an_order() -> TestResult {
    let folder = Folder::with(&[
        ("configuration.yaml", "a: !include x.yaml\nb: 1\n"),
        ("x.yaml", "[1, 2]\n"),
    ])?;
    let home = folder.read()?;
    let places = [
        &home.sections[0].place,
        &home.sections[1].place,
        &content(&home, "a")?.items()[0].place,
        &content(&home, "a")?.items()[1].place,
    ];
    assert!(places.is_sorted());
    assert!(places[2] < places[3]);
    Ok(())
}

/// A key or a password can stand at the wrong place, or without the quotes it
/// needs. The message says where, and not what.
#[test]
fn what_may_be_a_password_is_not_repeated() -> TestResult {
    for text in [
        "- host: 192.0.2.1\n  QUFBQU7x=: 1\n",
        "- host: 192.0.2.1\n  QUFBQU7x: 1\n",
        "- QUFBQU7x\n",
    ] {
        let (_, problems, _) = strips(text)?;
        assert!(problems.starts_with("x.yaml, line "), "{problems}");
        assert!(!problems.contains("QUFB"), "{problems}");
    }
    Ok(())
}

/// As it is copied from a browser, say.
#[test]
fn what_is_more_than_an_address_is_told_as_a_text() -> TestResult {
    let folder = Folder::with(&[(
        "configuration.yaml",
        "one: {host: \"http://me@192.0.2.30\"}\n",
    )])?;
    let home = folder.read()?;
    let found = Findings::default();
    let block = content(&home, "one")?.block("a robot", &found);
    let block = block.ok_or("no block")?;
    let host = block.take("host", |node| {
        node.to_parsed::<Ipv4Addr>("an address such as `192.0.2.1`")
    });
    assert_eq!(host, None);
    // The same where one of a few words is expected.
    let way = block.take("host", |node| node.to_word(&["tcp", "udp"]));
    assert_eq!(way, None);
    assert_eq!(
        told(&found.finish().0),
        "configuration.yaml, line 1: `host` needs an address such as `192.0.2.1`, not a text\n\
         configuration.yaml, line 1: `host` needs `tcp` or `udp`, not a text"
    );
    Ok(())
}
