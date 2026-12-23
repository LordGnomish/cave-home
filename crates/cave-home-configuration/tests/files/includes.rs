// SPDX-License-Identifier: Apache-2.0
//! `!include` and its four relatives, and `!env_var`.

use crate::support::{Folder, TestResult, content, mistakes, section, shown};
use cave_home_configuration::Value;

#[test]
fn a_file_is_included_where_its_name_stands() -> TestResult {
    let folder = Folder::with(&[
        (
            "configuration.yaml",
            "wled: !include lights/strips.yaml\nsun: !include nothing.yaml\n",
        ),
        // Seen from the file in which it stands.
        (
            "lights/strips.yaml",
            "# Two.\n- !include one.yaml\n- host: 192.0.2.2\n",
        ),
        ("lights/one.yaml", "\nhost: 192.0.2.1\n"),
        ("nothing.yaml", "# Later.\n"),
    ])?;
    let home = folder.read()?;
    let strips = content(&home, "wled")?;
    assert_eq!(shown(strips), "[{host: 192.0.2.1}, {host: 192.0.2.2}]");
    let Value::List(strips) = &strips.value else {
        return Err("no list".into());
    };
    let places: Vec<String> = strips.iter().map(|strip| strip.place.to_string()).collect();
    assert_eq!(
        places,
        ["lights/one.yaml, line 2", "lights/strips.yaml, line 3"]
    );
    assert_eq!(shown(content(&home, "sun")?), "~");
    Ok(())
}

/// The files of a folder and of the folders in it, by name. Hidden ones and
/// the secrets are not among them, nor what does not end in `.yaml`.
#[test]
fn the_files_of_a_folder_are_put_together() -> TestResult {
    let mut files = vec![
        ("parts/b.yaml", "{b: 1, both: b}"),
        ("parts/a.yaml", "{a: 1, both: a}"),
        ("parts/later/c.yaml", "{c: 1, both: c}"),
        ("parts/empty.yaml", ""),
        ("parts/secrets.yaml", "{secret: 1}"),
        ("parts/.hidden.yaml", "{hidden: 1}"),
        ("parts/.hidden/d.yaml", "{hidden: 1}"),
        ("parts/notes.txt", "{notes: 1}"),
        ("lists/b.yaml", "[b1, b2]"),
        ("lists/a.yaml", "[a1]"),
        ("lists/empty.yaml", ""),
    ];
    files.push((
        "configuration.yaml",
        "list: !include_dir_list parts\n\
         named: !include_dir_named parts\n\
         merge_named: !include_dir_merge_named parts/\n\
         merge_list: !include_dir_merge_list lists\n",
    ));
    let folder = Folder::with(&files)?;
    let home = folder.read()?;
    for (name, expected) in [
        (
            "list",
            "[{a: 1, both: a}, {b: 1, both: b}, {c: 1, both: c}]",
        ),
        (
            "named",
            "{a: {a: 1, both: a}, b: {b: 1, both: b}, empty: ~, c: {c: 1, both: c}}",
        ),
        // The later file counts more.
        ("merge_named", "{a: 1, both: c, b: 1, c: 1}"),
        ("merge_list", "[a1, b1, b2]"),
    ] {
        assert_eq!(shown(content(&home, name)?), expected, "{name}");
    }
    Ok(())
}

/// Home Assistant leaves out without a word what a person gets wrong here.
#[test]
fn includes_that_are_wrong_say_what_is_missing() -> TestResult {
    let folder = Folder::with(&[
        ("automations.yaml", "[]"),
        ("one/kitchen.yaml", "alias: Tea\n"),
        ("two/kitchen.yaml", "- alias: Tea\n"),
        ("three/kitchen.yml", "- alias: Tea\n"),
        ("circle/a.yaml", "\nb: !include b.yaml\n"),
        ("circle/b.yaml", "a: !include a.yaml\n"),
        ("bad/a.yaml", "a: \"\n"),
    ])?;
    for (value, expected) in [
        (
            "!include automation.yaml",
            "configuration.yaml, line 1: there is no file `automation.yaml`; did you mean \
             `automations.yaml`?",
        ),
        (
            "!include kitchen/tea.yaml",
            "configuration.yaml, line 1: there is no file `kitchen/tea.yaml`",
        ),
        (
            "!include one",
            "configuration.yaml, line 1: `one` is a folder; `!include` takes a file, and \
             `!include_dir_merge_list` the lists in the files of a folder",
        ),
        (
            "!include",
            "configuration.yaml, line 1: `!include` needs a name behind it, as in `!include \
             automations.yaml`",
        ),
        (
            "!include [automations.yaml]",
            "configuration.yaml, line 1: `!include` needs a name behind it, as in `!include \
             automations.yaml`",
        ),
        (
            "!include_dir_list rooms",
            "configuration.yaml, line 1: there is no folder `rooms`",
        ),
        (
            "!include_dir_list automations.yaml",
            "configuration.yaml, line 1: there is no folder `automations.yaml`",
        ),
        (
            "!include_dir_merge_list one",
            "one/kitchen.yaml, line 1: this file has to be a list, and everything in it starts \
             with a dash, because `!include_dir_merge_list` puts lists together",
        ),
        (
            "!include_dir_merge_named two",
            "two/kitchen.yaml, line 1: this file has to have fields with a name and a colon, \
             because `!include_dir_merge_named` puts those together",
        ),
        (
            "!include_dir_merge_list three",
            "configuration.yaml, line 1: no file in the folder `three` ends in `.yaml`, and others \
             are not read",
        ),
        (
            "!include circle/a.yaml",
            "circle/b.yaml, line 1: `circle/a.yaml` would include itself",
        ),
        (
            "!include configuration.yaml",
            "configuration.yaml, line 1: `configuration.yaml` would include itself",
        ),
        (
            "!include bad/a.yaml",
            "bad/a.yaml, line 1: a quotation mark opens here and does not close",
        ),
        (
            "!input lamp",
            "configuration.yaml, line 1: `!input` belongs into a blueprint, and those are not \
             possible yet",
        ),
        (
            "!env_var CAVE_HOME_NO_SUCH_VARIABLE",
            "configuration.yaml, line 1: there is no environment variable \
             `CAVE_HOME_NO_SUCH_VARIABLE`",
        ),
    ] {
        folder.write("configuration.yaml", &format!("x: {value}\n"))?;
        assert_eq!(mistakes(&folder.read()?, "x")?, expected, "{value}");
    }
    Ok(())
}

#[test]
fn a_variable_of_the_environment_can_have_a_default() -> TestResult {
    let folder = Folder::with(&[(
        "configuration.yaml",
        "x: [!env_var CAVE_HOME_NO_SUCH_VARIABLE some words, !env_var CARGO_PKG_NAME]\n",
    )])?;
    let home = folder.read()?;
    assert_eq!(
        shown(content(&home, "x")?),
        "[\"some words\", \"cave-home-configuration\"]"
    );
    Ok(())
}

/// Whoever reads such a file in another way needs it as it is.
#[test]
fn a_section_that_is_a_whole_file_has_its_text() -> TestResult {
    let rules = "# Ours.\n- alias: Tea\n";
    let folder = Folder::with(&[
        (
            "configuration.yaml",
            "automation: !include automations.yaml\nscript: {tea: 1}\nscene: !include scenes.yaml\n",
        ),
        ("automations.yaml", rules),
        ("scenes.yaml", "- !include one.yaml\n"),
        ("one.yaml", "name: Evening\n"),
    ])?;
    let home = folder.read()?;
    let file = |name: &str| Ok::<_, crate::support::TestError>(section(&home, name)?.file.clone());
    let automations = file("automation")?.ok_or("no file")?;
    assert_eq!(automations.text, rules);
    assert_eq!(automations.path, folder.path().join("automations.yaml"));
    assert!(automations.is_plain);
    assert_eq!(file("script")?, None);
    assert!(!file("scene")?.ok_or("no file")?.is_plain);
    Ok(())
}

/// Neither ends in a minute, or takes more memory than a home has.
#[test]
fn what_repeats_itself_without_end_is_too_much() -> TestResult {
    let mut bomb = "a: &a [x, x, x, x, x, x, x, x, x, x]\n".to_owned();
    for (one, next) in "abcdefgh".chars().zip("bcdefghi".chars()) {
        let ten = vec![format!("*{one}"); 10].join(", ");
        bomb.push_str(&format!("{next}: &{next} [{ten}]\n"));
    }
    let folder = Folder::with(&[
        ("configuration.yaml", "x: !include a.yaml\nsun:\n"),
        ("a.yaml", &bomb),
    ])?;
    let told = mistakes(&folder.read()?, "x")?;
    assert!(
        told.contains("with everything it repeats written out"),
        "{told}"
    );
    folder.write("a.yaml", &format!("{}1{}", "[".repeat(70), "]".repeat(70)))?;
    let told = mistakes(&folder.read()?, "x")?;
    assert_eq!(
        told,
        "a.yaml, line 1: too many blocks stand inside one another here; up to 64 are read"
    );
    Ok(())
}
