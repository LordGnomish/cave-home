// SPDX-License-Identifier: Apache-2.0
//! One file, and the sections in it.

use crate::support::{Folder, TestResult, content, mistakes, shown, told};
use cave_home_configuration::Configuration;

#[test]
fn the_sections_stand_in_the_order_of_the_file_with_their_places() -> TestResult {
    let folder = Folder::with(&[(
        "configuration.yaml",
        "# A home of ours.\nhomeassistant:\n  name: Our home\n\nautomation morning:\n  - alias: Tea\n\
         automation:\nwled:\n",
    )])?;
    let home = folder.read()?;
    let sections: Vec<_> = home
        .sections
        .iter()
        .map(|section| {
            let label = section.label.as_deref();
            (section.name.as_str(), label, section.place.to_string())
        })
        .collect();
    let place = |line| format!("configuration.yaml, line {line}");
    assert_eq!(
        sections,
        [
            ("homeassistant", None, place(2)),
            ("automation", Some("morning"), place(5)),
            ("automation", None, place(7)),
            ("wled", None, place(8)),
        ]
    );
    assert_eq!(shown(content(&home, "homeassistant")?), "{name: Our home}");
    assert_eq!(shown(content(&home, "wled")?), "~");
    Ok(())
}

#[test]
fn a_home_without_the_file_has_none_and_an_empty_file_has_no_sections() -> TestResult {
    let folder = Folder::with(&[])?;
    assert!(matches!(Configuration::read(folder.path()), Ok(None)));
    for nothing in ["", "\n\n", "# Later.\n", "---\n", "~\n"] {
        folder.write("configuration.yaml", nothing)?;
        assert!(folder.read()?.sections.is_empty(), "{nothing:?}");
    }
    Ok(())
}

/// Values know whether they stood in quotes: `on` is yes, and `"on"` a word.
#[test]
fn values_are_as_they_stand_in_the_file() -> TestResult {
    let text = r#"
wled:
  plain: on
  quoted: "on"
  single: 'it''s'
  number: 0123
  nothing:
  null_word: null
  empty: ""
  several:
    - one
    - 2
    -
  inline: {a: 1, b: [x, "y"]}
  long: one
    two
  folded: >
    three
    four
  lines: |
    five
    six
  a text: !!str 7
"#;
    let folder = Folder::with(&[("configuration.yaml", text)])?;
    let home = folder.read()?;
    let expected = concat!(
        r#"{plain: on, quoted: "on", single: "it's", number: 0123, nothing: ~, null_word: ~, "#,
        r#"empty: "", several: [one, 2, ~], inline: {a: 1, b: [x, "y"]}, long: one two, "#,
        r#"folded: "three four\n", lines: "five\nsix\n", a text: "7"}"#,
    );
    assert_eq!(shown(content(&home, "wled")?), expected);
    Ok(())
}

/// `&name` and `*name`, and `<<`, as `PyYAML` has them.
#[test]
fn a_block_is_repeated_and_taken_over() -> TestResult {
    let text = "
wled:
  - &strip
    host: 192.0.2.1
    name: Shelf
    speed: 1
  - <<: *strip
    name: Desk
  - &quick {speed: 9, effect: rain}
  - <<: [*quick, *strip]
    name: Door
  - name: Stairs
    <<: *quick
  - *strip
";
    let folder = Folder::with(&[("configuration.yaml", text)])?;
    let home = folder.read()?;
    let expected = "[{host: 192.0.2.1, name: Shelf, speed: 1}, \
                    {name: Desk, host: 192.0.2.1, speed: 1}, \
                    {speed: 9, effect: rain}, \
                    {name: Door, speed: 9, effect: rain, host: 192.0.2.1}, \
                    {name: Stairs, speed: 9, effect: rain}, \
                    {host: 192.0.2.1, name: Shelf, speed: 1}]";
    assert_eq!(shown(content(&home, "wled")?), expected);
    Ok(())
}

/// Sections can be taken over as well, and one that stands in the file itself
/// counts more.
#[test]
fn sections_are_taken_over_from_a_block() -> TestResult {
    let text = "
wled: &all
  history: {days: 3}
  wled: {host: 192.0.2.1}
<<: *all
";
    let folder = Folder::with(&[("configuration.yaml", text)])?;
    let home = folder.read()?;
    let names: Vec<&str> = home.sections.iter().map(|one| &*one.name).collect();
    assert_eq!(names, ["wled", "history"]);
    assert_eq!(shown(content(&home, "history")?), "{days: 3}");
    Ok(())
}

/// A file of which nobody knows where its sections begin and end is of no use
/// as a whole.
#[test]
fn a_file_that_cannot_be_read_has_no_sections() -> TestResult {
    for (text, expected) in [
        (
            "wled:\n  host: \"192.0.2.1\n",
            "configuration.yaml, line 2: a quotation mark opens here and does not close",
        ),
        (
            "wled:\n\thost: 192.0.2.1\n",
            "configuration.yaml, line 2: a tab stands at the beginning of the line; indent with \
             spaces",
        ),
        (
            "- wled\n",
            "configuration.yaml, line 1: this file has to have sections, each with its name and a \
             colon, as in `automation: !include automations.yaml`",
        ),
        (
            "wled\n",
            "configuration.yaml, line 1: this file has to have sections, each with its name and a \
             colon, as in `automation: !include automations.yaml`",
        ),
        (
            "wled:\n---\nhue:\n",
            "configuration.yaml, line 2: `---` starts a second text; everything in this file \
             belongs into one",
        ),
    ] {
        let folder = Folder::with(&[("configuration.yaml", text)])?;
        let problems = Configuration::read(folder.path())
            .err()
            .ok_or("it is all right")?;
        assert_eq!(told(&problems), expected);
    }
    Ok(())
}

#[test]
fn a_file_in_another_encoding_a_folder_and_a_file_too_long_are_told() -> TestResult {
    let folder = Folder::with(&[])?;
    let path = folder.path().join("configuration.yaml");
    let told_now = || match Configuration::read(folder.path()) {
        Err(problems) => told(&problems),
        Ok(_) => "nothing".to_owned(),
    };
    std::fs::write(&path, b"wled:\n  name: K\xfcche\n")?;
    assert_eq!(
        told_now(),
        "configuration.yaml, line 2: this text is not in UTF-8 — open the file in an editor and \
         save it with the encoding UTF-8"
    );
    std::fs::write(&path, vec![b'#'; 1024 * 1024 + 1])?;
    assert_eq!(
        told_now(),
        "configuration.yaml: this is too much text; up to 1048576 bytes are read"
    );
    std::fs::remove_file(&path)?;
    std::fs::create_dir(&path)?;
    assert_eq!(
        told_now(),
        "configuration.yaml: this is not a file — move it away, and write a file with this name"
    );
    Ok(())
}

/// The others are as they would be without it.
#[test]
fn a_mistake_belongs_to_its_section_alone() -> TestResult {
    let text = "
history: {days: 3}
wled:
  host: 192.0.2.1
  host: 192.0.2.2
hue: !includ hue.yaml
sun:
zone: {{ states('x') }}
";
    let folder = Folder::with(&[("configuration.yaml", text)])?;
    let home = folder.read()?;
    assert_eq!(shown(content(&home, "history")?), "{days: 3}");
    assert_eq!(shown(content(&home, "sun")?), "~");
    assert_eq!(
        mistakes(&home, "wled")?,
        "configuration.yaml, line 5: `host` stands here a second time; the first one is in line 4"
    );
    assert_eq!(
        mistakes(&home, "hue")?,
        "configuration.yaml, line 6: `!includ` is not known here; did you mean `!include`?"
    );
    assert_eq!(
        mistakes(&home, "zone")?,
        "configuration.yaml, line 8: a template has to stand in quotes, as in `\"{{ … }}\"`"
    );
    Ok(())
}

/// Nobody can say which of the two counts, so neither does.
#[test]
fn a_section_that_is_there_twice_does_not_count() -> TestResult {
    let text = "wled: {host: 192.0.2.1}\nsun:\nwled: {host: 192.0.2.2}\n";
    let folder = Folder::with(&[("configuration.yaml", text)])?;
    let home = folder.read()?;
    let names: Vec<&str> = home.sections.iter().map(|one| &*one.name).collect();
    assert_eq!(names, ["wled", "sun"]);
    assert_eq!(
        mistakes(&home, "wled")?,
        "configuration.yaml, line 3: `wled` stands here a second time; the first one is in line 1"
    );
    content(&home, "sun")?;
    // So nobody goes by the file in the first one either.
    folder.write("rules.yaml", "- alias: Tea\n")?;
    let text = "automation: !include rules.yaml\nautomation: []\n";
    folder.write("configuration.yaml", text)?;
    let home = folder.read()?;
    mistakes(&home, "automation")?;
    assert_eq!(home.sections[0].file, None);
    Ok(())
}
