// SPDX-License-Identifier: Apache-2.0
//! A section as a text of its own, for a reader that takes a text and answers
//! with its lines.

use crate::support::{Folder, TestResult, content, shown};
use cave_home_configuration::{Configuration, Node, Secrets, text_of};
use std::fmt::Write as _;

#[test]
fn a_section_is_written_out_and_every_line_leads_back() -> TestResult {
    let folder = Folder::with(&[
        (
            "configuration.yaml",
            "\nautomation:\n  - !include tea.yaml\n  - alias: Bath\n    triggers: []\n    \
             data: {a: on, b: \"on\"}\n    actions:\n      - - deep\n        - deeper\n      -\n",
        ),
        (
            "tea.yaml",
            "# Every day.\nalias: Tea\n\nmessage: |\n  Hello\n  there\n",
        ),
    ])?;
    let home = folder.read()?;
    let written = content(&home, "automation")?.written(Secrets::Open);
    let expected = "\
- alias: Tea
  message: \"Hello\\nthere\\n\"
- alias: Bath
  triggers: []
  data:
    a: on
    b: \"on\"
  actions:
    -
      - deep
      - deeper
    -
";
    assert_eq!(written.text, expected);
    let places: Vec<String> = (1..=written.text.lines().count())
        .map(|line| written.place(line).to_string())
        .collect();
    let expected = [
        "tea.yaml, line 2",
        "tea.yaml, line 4",
        "configuration.yaml, line 4",
        "configuration.yaml, line 5",
        "configuration.yaml, line 6",
        "configuration.yaml, line 6",
        "configuration.yaml, line 6",
        "configuration.yaml, line 7",
        "configuration.yaml, line 8",
        "configuration.yaml, line 8",
        "configuration.yaml, line 9",
        "configuration.yaml, line 10",
    ];
    assert_eq!(places, expected);
    // A line that is not there leads to the last one, or to the first.
    assert_eq!(written.place(0).to_string(), expected[0]);
    assert_eq!(written.place(100).to_string(), expected[11]);
    Ok(())
}

/// Whatever stands in a file comes back as it was, also what is hard to write.
#[test]
fn what_is_written_reads_the_same() -> TestResult {
    let hard = [
        "~",
        "null",
        "Null",
        "",
        " ",
        " a",
        "a ",
        "- a",
        "-",
        "a: b",
        "a:",
        ":a",
        "a #b",
        "#a",
        "'a'",
        "\"a\"",
        "it's",
        "{a}",
        "[a]",
        "a, b",
        "&a",
        "*a",
        "!a",
        "|",
        ">",
        "%a",
        "@a",
        "`a`",
        "? a",
        "\\",
        "\\n",
        "a\nb",
        "\na\n",
        "a\tb",
        "\u{1}\u{7f}\u{85}\u{a0}",
        "\u{feff}",
        "\u{2028}",
        "İğne",
        "💡",
        "on",
        "0123",
        "1e3",
        "---",
        "...",
        "--- a",
        "<<",
        "=",
        "a\\\"b",
        "{{ states('sensor.a') }}",
        "{% if a %}",
        "a:b",
        "a#b",
        "x\r\ny",
    ];
    let quoted = |text: &str| -> String {
        let letters = text.chars().map(u32::from);
        let letters: Vec<String> = letters.map(|c| format!("\\U{c:08X}")).collect();
        format!("\"{}\"", letters.concat())
    };
    let mut text = String::from("x:\n");
    for (number, one) in hard.iter().enumerate() {
        let one = quoted(one);
        writeln!(
            text,
            "  - {one}\n  - {one}: {one}\n    n{number}: [{one}, [{one}]]"
        )?;
    }
    // Without quotes, as far as that is possible.
    for one in [
        "on", "0123", "a:b", "a#b", "-a", "?a", ":a", "it's", "a 'b'", "~a", "<", "a\\b",
    ] {
        writeln!(text, "  - {one}\n  - k: {one}\n  - {{k: {one}}}")?;
    }
    text.push_str("  - {}\n  - []\n  - {a: {}, b: [], c: [[]], d: [{}]}\n  - [[[1]], [{a: 1}]]\n");
    let folder = Folder::with(&[("configuration.yaml", &text)])?;
    let home = folder.read()?;
    let before = content(&home, "x")?;
    let written = before.written(Secrets::Open).text;
    folder.write("configuration.yaml", "x: !include x.yaml\n")?;
    folder.write("x.yaml", &written)?;
    let home = folder.read()?;
    assert_eq!(shown(content(&home, "x")?), shown(before), "{written}");
    Ok(())
}

/// A value, and nothing at all.
#[test]
fn a_section_can_be_one_value_or_none() -> TestResult {
    let folder = Folder::with(&[(
        "configuration.yaml",
        "a: word\nb: \"on\"\nc:\nd: {}\ne: []\nf: ---\ng: ... and so on\n",
    )])?;
    let home = folder.read()?;
    for (name, expected) in [
        ("a", "word\n"),
        ("b", "\"on\"\n"),
        ("c", "\n"),
        ("d", "{}\n"),
        ("e", "[]\n"),
        // Three dashes at the beginning of a line would start a second text.
        ("f", "\"---\"\n"),
        ("g", "\"... and so on\"\n"),
    ] {
        assert_eq!(content(&home, name)?.written(Secrets::Open).text, expected);
    }
    Ok(())
}

/// A home keeps the sections that were all right in a file of the same form.
#[test]
fn sections_are_written_as_a_file_that_reads_the_same() -> TestResult {
    let folder = Folder::with(&[
        (
            "configuration.yaml",
            "homeassistant: {name: Our home, longitude: !secret place}\nsun:\n\
             automation morning: !include tea.yaml\nzone: !secret zones\nwled: []\n",
        ),
        ("tea.yaml", "- alias: Tea\n"),
        ("secrets.yaml", "place: 16.37\nzones: [{name: School}]\n"),
    ])?;
    let home = folder.read()?;
    let mut sections = Vec::new();
    for section in &home.sections {
        let node = content(&home, &section.name)?;
        sections.push((section.key(), node.clone()));
    }
    let text = text_of(&sections);
    assert_eq!(
        text,
        "homeassistant:\n  name: Our home\n  longitude: !secret place\nsun:\n\
         automation morning:\n  - alias: Tea\nzone: !secret zones\nwled: []\n"
    );
    folder.write("copy.yaml", &text)?;
    let copy = Configuration::read_as(folder.path(), "copy.yaml");
    let copy = copy.map_err(|_| "it is wrong")?.ok_or("no file")?;
    assert_eq!(copy.sections.len(), home.sections.len());
    for (one, other) in home.sections.iter().zip(&copy.sections) {
        assert_eq!((&one.name, &one.label), (&other.name, &other.label));
        let [before, after] =
            [(&home, one), (&copy, other)].map(|(home, one)| content(home, &one.name).map(shown));
        assert_eq!(before?, after?);
    }
    assert_eq!(copy.files[0].name, "copy.yaml");
    Ok(())
}

/// What a file has in it can stay there.
#[test]
fn a_section_can_be_written_as_the_file_it_comes_from() -> TestResult {
    let folder = Folder::with(&[
        ("a.yaml", "- alias: Tea\n"),
        ("our rules/b: \"1\".yaml", "- alias: Bath\n"),
    ])?;
    folder.write("configuration.yaml", "automation:\n")?;
    let place = folder.read()?.sections[0].place.clone();
    let all_of = |file: &str| Node::of_file(&place, file);
    let absolute = folder.path().join("a.yaml").display().to_string();
    let text = text_of(&[
        ("automation".to_owned(), all_of("a.yaml")),
        ("automation 2".to_owned(), all_of("our rules/b: \"1\".yaml")),
        ("automation 3".to_owned(), all_of(&absolute)),
    ]);
    assert_eq!(
        text,
        format!(
            "automation: !include a.yaml\n\
             automation 2: !include \"our rules/b: \\\"1\\\".yaml\"\n\
             automation 3: !include \"{absolute}\"\n"
        )
    );
    folder.write("configuration.yaml", &text)?;
    let home = folder.read()?;
    let sections = home.sections.iter();
    let read: Result<Vec<String>, _> = sections
        .map(|one| {
            one.content
                .as_ref()
                .map(shown)
                .map_err(|told| crate::support::told(told))
        })
        .collect();
    assert_eq!(
        read?,
        ["[{alias: Tea}]", "[{alias: Bath}]", "[{alias: Tea}]"]
    );
    Ok(())
}
