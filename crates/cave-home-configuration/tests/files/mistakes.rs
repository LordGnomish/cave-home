// SPDX-License-Identifier: Apache-2.0
//! What a person reads about a file that cannot be read.

use crate::support::{Folder, TestResult, content, mistakes, shown, told};
use cave_home_configuration::Configuration;

/// The sentences are those of the reader of rules: a person meets them in both
/// places.
#[test]
fn a_file_that_is_no_yaml_says_what_to_look_for() -> TestResult {
    let place = "this line starts at another place than the lines it belongs to; check the spaces \
                 at its beginning";
    let invisible = "this line has an invisible character in it, as copied texts have; type it \
                     again with ordinary spaces";
    let no_colon =
        "the name of a field needs a colon and a space behind it, as in `host: 192.0.2.1`";
    let cases = [
        (
            "host: a\n\tname: b\n",
            2,
            "a tab stands at the beginning of the line; indent with spaces",
        ),
        (
            "host: 'a\nname: b\n",
            1,
            "a quotation mark opens here and does not close",
        ),
        (
            "host: a\nname: [1, 2\n",
            2,
            "a bracket opens here and does not close",
        ),
        (
            "host: a\nname: {a: 1]\n",
            2,
            "the brackets in this line do not belong together",
        ),
        (
            "host: a\nname: b: c\n",
            2,
            "a second colon stands in this line; put the text in quotes if the colon belongs to it",
        ),
        ("host: a\nname b\nport: 1\n", 2, no_colon),
        ("host: a\nname:\"b\"\nport: 1\n", 2, no_colon),
        // The line after it is right.
        ("one:\n  host:192.0.2.1\n  port: 1\n", 2, no_colon),
        ("one:\n  - host:192.0.2.1\n    port: 1\n", 2, no_colon),
        ("one:\n  host:a\n  name:b\n  port: 1\n", 2, no_colon),
        ("one:\n  host: a\n    name: b\n", 3, place),
        ("one:\n  http://192.0.2.1\n  port: 1\n", 3, place),
        ("one:\n  12:30\n  port: 1\n", 3, place),
        (
            "host: \"a\nname: \"b\"\n",
            2,
            "something stands behind a text in quotes; a quotation mark is missing here or in a \
             line above",
        ),
        ("host: a\n name: b\n", 2, place),
        ("one:\n  host: a\n name: b\n", 3, place),
        ("host: a\nname:\u{a0}b\n", 2, invisible),
        ("host: a\n\u{a0}name: b\n", 2, invisible),
        (
            "host: a\nname: @b\n",
            2,
            "a text that starts with `@` has to stand in quotes",
        ),
        (
            "host: a\nname: *night\n",
            2,
            "`*` repeats a block that is marked `&` with the same name, and there is none above; a text \
             that starts with `*` has to stand in quotes",
        ),
        (
            "one: &a\n  host: a\n  two: *a\n",
            3,
            "this block would contain itself",
        ),
        ("? [a, b]\n: c\n", 1, "the name of a field has to be a word"),
        (
            "host: a\n<<: name\n",
            2,
            "`<<` takes over the fields of another block, as in `<<: *name`, and here is none",
        ),
        (
            "host: a\n---\nname: b\n",
            2,
            "`---` starts a second text; everything in this file belongs into one",
        ),
    ];
    expect(&cases)
}

/// The line with the slip is told, and not the one that YAML cannot go on with.
#[test]
fn a_missing_space_is_told_where_it_is_missing() -> TestResult {
    let place = "this line starts at another place than the lines it belongs to; check the spaces \
                 at its beginning";
    let no_colon =
        "the name of a field needs a colon and a space behind it, as in `host: 192.0.2.1`";
    let other = "this line cannot be read; look for a bracket, a quotation mark or a colon that \
                 does not belong here";
    expect(&[
        // The line after it is right.
        ("one:\n  host:192.0.2.1\n  port: 1\n", 2, no_colon),
        ("one:\n  - host:192.0.2.1\n    port: 1\n", 2, no_colon),
        ("one:\n  host:a\n  name:b\n  port: 1\n", 2, no_colon),
        // With an empty line or a comment in between, or behind it.
        ("one:\n  host:192.0.2.1\n\n  port: 1\n", 2, no_colon),
        (
            "one:\n  host:192.0.2.1\n  # the roof\n  port: 1\n",
            2,
            no_colon,
        ),
        (
            "one:\n  - host:a\n    # the roof\n    port: 1\n",
            2,
            no_colon,
        ),
        ("one:\n  - host:a\n  # the roof\n    port: 1\n", 2, no_colon),
        (
            "one:\n  host:192.0.2.1 # the roof\n  port: 1\n",
            2,
            no_colon,
        ),
        ("one:\n  host: a\n\n    name: b\n", 4, place),
        ("one:\n  host: a\n    name: b\n", 3, place),
        ("one:\n  http://192.0.2.1\n  port: 1\n", 3, place),
        ("one:\n  12:30\n  port: 1\n", 3, place),
        ("one:\n  the roof # south\n  port: 1\n", 2, other),
    ])
}

/// Each text is told with this line and this sentence.
fn expect(cases: &[(&str, usize, &str)]) -> TestResult {
    let folder = Folder::with(&[("configuration.yaml", "x: !include x.yaml\n")])?;
    for (text, line, expected) in cases {
        folder.write("x.yaml", text)?;
        assert_eq!(
            mistakes(&folder.read()?, "x")?,
            format!("x.yaml, line {line}: {expected}"),
            "{text}"
        );
    }
    Ok(())
}

/// Everything at once, as far as the file can be read, and each thing once.
#[test]
fn all_mistakes_are_told_in_the_order_of_the_file() -> TestResult {
    let folder = Folder::with(&[(
        "configuration.yaml",
        "x:\n  one: &one {a: 1, a: 2}\n  two: *one\n  three: *four\n  five: !include six.yaml\n",
    )])?;
    assert_eq!(
        mistakes(&folder.read()?, "x")?,
        "configuration.yaml, line 2: `a` stands here a second time; the first one is in line 2\n\
         configuration.yaml, line 4: `*` repeats a block that is marked `&` with the same name, \
         and there is none above; a text that starts with `*` has to stand in quotes\n\
         configuration.yaml, line 5: there is no file `six.yaml`"
    );
    Ok(())
}

/// What is wrong in a block is wrong wherever it is repeated.
#[test]
fn a_block_with_a_mistake_is_one_in_every_section_that_repeats_it() -> TestResult {
    let folder = Folder::with(&[(
        "configuration.yaml",
        "x: &one {a: 1, a: 2}\ny: *one\nz: {<<: *one, b: 3}\nv: &two !includ a\nw: [*two]\n\
         u: &three !includ [a]\nt: *three\nok: 1\n",
    )])?;
    let home = folder.read()?;
    let twice = "configuration.yaml, line 1: `a` stands here a second time; the first one is in \
                 line 1";
    for name in ["x", "y", "z"] {
        assert_eq!(mistakes(&home, name)?, twice, "{name}");
    }
    for (name, line) in [("v", 4), ("w", 4), ("u", 6), ("t", 6)] {
        let expected = format!(
            "configuration.yaml, line {line}: `!includ` is not known here; did you mean \
             `!include`?"
        );
        assert_eq!(mistakes(&home, name)?, expected, "{name}");
    }
    assert_eq!(shown(content(&home, "ok")?), "1");
    Ok(())
}

#[test]
fn blocks_are_taken_over_once() -> TestResult {
    let text = "a: &a {b: 1}\nx:\n  <<: *a\n  <<: *a\n";
    let folder = Folder::with(&[("configuration.yaml", text)])?;
    assert_eq!(
        mistakes(&folder.read()?, "x")?,
        "configuration.yaml, line 4: `<<` stands here a second time; the first one is in line 3; \
         several blocks stand in one list, as in `<<: [*one, *two]`"
    );
    Ok(())
}

/// Somebody corrects a file in one go, also if it cannot be read to its end.
#[test]
fn a_file_that_cannot_be_read_to_its_end_has_the_other_mistakes_told_as_well() -> TestResult {
    for (text, expected) in [
        (
            "a: {b: 1, b: 2}\nc: 1\nd: !includ x\ne: \"\n",
            "configuration.yaml, line 1: `b` stands here a second time; the first one is in line \
             1\n\
             configuration.yaml, line 3: `!includ` is not known here; did you mean `!include`?\n\
             configuration.yaml, line 4: a quotation mark opens here and does not close",
        ),
        // What follows the template is confused by it, and is not told.
        (
            "a: {% if b %}\nc: 1\n",
            "configuration.yaml, line 1: a template has to stand in quotes, as in `\"{{ … }}\"`",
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

/// A name of a section that is none, and one that looks right and is not.
#[test]
fn a_name_that_cannot_be_used_leaves_the_other_sections_as_they_are() -> TestResult {
    let text = "a: 1\n[b, c]: {d: 1, d: 2}\ne\u{200b}f: 1\n<<: *g\nh: 1\n<<: 1\n";
    let folder = Folder::with(&[("configuration.yaml", text)])?;
    let home = folder.read()?;
    let all: Vec<String> = home
        .sections
        .iter()
        .map(|section| match &section.content {
            Ok(node) => format!("{}: {}", section.name, shown(node)),
            Err(problems) => told(problems),
        })
        .collect();
    let expected = [
        "a: 1",
        "configuration.yaml, line 2: the name of a field has to be a word",
        "configuration.yaml, line 3: this line has an invisible character in it, as copied texts \
         have; type it again with ordinary spaces",
        "configuration.yaml, line 6: `<<` stands here a second time; the first one is in line 4; \
         several blocks stand in one list, as in `<<: [*one, *two]`",
        "h: 1",
    ];
    assert_eq!(all, expected);
    Ok(())
}

/// Somebody has a password that begins with a sign, and has not put it in
/// quotes. The message says where that is, and not what it is.
#[test]
fn a_password_without_its_quotes_is_not_repeated() -> TestResult {
    for sign in ["!", "*", "@", "%"] {
        let text = format!("x:\n  password: {sign}QUFBQU7x\n");
        let folder = Folder::with(&[("configuration.yaml", &text)])?;
        let told = match folder.read() {
            Ok(configuration) => mistakes(&configuration, "x")?,
            Err(error) => error.to_string(),
        };
        let quotes = format!("a text that starts with `{sign}` has to stand in quotes");
        assert!(told.contains(&quotes), "{told}");
        assert!(!told.contains("QUFB"), "{told}");
    }
    Ok(())
}
