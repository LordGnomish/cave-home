// SPDX-License-Identifier: Apache-2.0
//! What a person reads about a file that cannot be read.

use crate::support::{Folder, TestResult, mistakes};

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
            "`*night` repeats a block that is marked `&night`, and there is none above",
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
         configuration.yaml, line 4: `*four` repeats a block that is marked `&four`, and there is \
         none above\n\
         configuration.yaml, line 5: there is no file `six.yaml`"
    );
    Ok(())
}
