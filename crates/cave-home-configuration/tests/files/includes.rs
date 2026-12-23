// SPDX-License-Identifier: Apache-2.0
//! `!include` and its four relatives, and `!env_var`.

use crate::support::{Folder, TestResult, content, mistakes, section, shown};
use cave_home_configuration::{Configuration, Value};
use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::symlink;
use std::process::Command;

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
            "automation: !include automations.yaml\nscript: {tea: 1}\nscene: !include scenes.yaml\n\
             wled: !include wled.yaml\n",
        ),
        ("automations.yaml", rules),
        ("scenes.yaml", "- !include one.yaml\n"),
        ("one.yaml", "name: Evening\n"),
        ("wled.yaml", "- &one {speed: 1}\n- <<: *one\n"),
    ])?;
    let home = folder.read()?;
    let file = |name: &str| Ok::<_, crate::support::TestError>(section(&home, name)?.file.clone());
    let automations = file("automation")?.ok_or("no file")?;
    assert_eq!(automations.text, rules);
    assert_eq!(automations.path, folder.path().join("automations.yaml"));
    assert!(automations.is_plain);
    assert_eq!(file("script")?, None);
    // Not every reader knows `!include`, and not every one `<<`.
    for name in ["scene", "wled"] {
        assert!(!file(name)?.ok_or("no file")?.is_plain, "{name}");
    }
    Ok(())
}

/// Neither ends in a minute, or takes more memory than a home has.
#[test]
fn what_repeats_itself_without_end_is_too_much() -> TestResult {
    let mut bomb = "a: &a [x, x, x, x, x, x, x, x, x, x]\n".to_owned();
    for (one, next) in "abcdefgh".chars().zip("bcdefghi".chars()) {
        let ten = vec![format!("*{one}"); 10].join(", ");
        writeln!(bomb, "{next}: &{next} [{ten}]")?;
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

/// Opening a pipe would wait for somebody to write into it.
#[test]
fn what_is_no_file_or_closed_is_told_where_it_is_asked_for() -> TestResult {
    let folder = Folder::with(&[("configuration.yaml", "x: !include pipe.yaml\n")])?;
    let pipe = folder.path().join("pipe.yaml");
    let made = Command::new("mkfifo").arg(&pipe).status()?;
    assert!(made.success());
    assert_eq!(
        mistakes(&folder.read()?, "x")?,
        "configuration.yaml, line 1: `pipe.yaml` is not a file"
    );
    fs::remove_file(&pipe)?;
    fs::write(&pipe, b"\n\nname: K\xfcche\n")?;
    assert_eq!(
        mistakes(&folder.read()?, "x")?,
        "pipe.yaml, line 3: this text is not in UTF-8 — open the file in an editor and save it \
         with the encoding UTF-8"
    );
    fs::write(&pipe, vec![b'#'; 1024 * 1024 + 1])?;
    assert_eq!(
        mistakes(&folder.read()?, "x")?,
        "pipe.yaml: this is too much text; up to 1048576 bytes are read"
    );
    Ok(())
}

/// A file has its own name, whatever leads to it, and one outside of the folder
/// of the home has its whole path.
#[test]
fn a_file_is_called_by_where_it_is() -> TestResult {
    let outside = Folder::with(&[("strips.yaml", "- a: \"\n"), ("more/x.yaml", "1")])?;
    let folder = Folder::with(&[
        ("rooms/bath.yaml", "- !include ../rooms/./sink.yaml\n"),
        ("rooms/sink.yaml", "\na: \"\n"),
    ])?;
    let elsewhere = outside.path().join("strips.yaml");
    let text = format!(
        "x: !include rooms/bath.yaml\ny: !include {}\nz: !include_dir_list {}\n",
        elsewhere.display(),
        outside.path().join("more").display()
    );
    folder.write("configuration.yaml", &text)?;
    let home = folder.read()?;
    let quote = "a quotation mark opens here and does not close";
    assert_eq!(
        mistakes(&home, "x")?,
        format!("rooms/sink.yaml, line 2: {quote}")
    );
    assert_eq!(
        mistakes(&home, "y")?,
        format!("{}, line 1: {quote}", elsewhere.display())
    );
    assert_eq!(shown(content(&home, "z")?), "[1]");
    Ok(())
}

/// Two names can lead to one file, and that is how a file can include itself
/// without anybody seeing it.
#[test]
fn a_link_is_the_file_it_leads_to() -> TestResult {
    let folder = Folder::with(&[
        (
            "configuration.yaml",
            "x: !include again.yaml\ny: !include_dir_list .\nz: !include b.yaml\n",
        ),
        ("a.yaml", "1"),
    ])?;
    symlink("configuration.yaml", folder.path().join("again.yaml"))?;
    symlink("a.yaml", folder.path().join("b.yaml"))?;
    let home = folder.read()?;
    assert_eq!(
        mistakes(&home, "x")?,
        "configuration.yaml, line 1: `again.yaml` would include itself"
    );
    assert_eq!(
        mistakes(&home, "y")?,
        "configuration.yaml, line 2: `again.yaml` would include itself\n\
         configuration.yaml, line 2: `configuration.yaml` would include itself"
    );
    assert_eq!(shown(content(&home, "z")?), "1");
    // It is read once, under the name that came first.
    let names: Vec<&str> = home.files.iter().map(|file| &*file.name).collect();
    assert_eq!(names, ["configuration.yaml", "a.yaml"]);
    Ok(())
}

/// The files of a home include one another in two or three steps. More than 64
/// are a mistake of a program that has written them.
#[test]
fn a_long_row_of_files_ends() -> TestResult {
    let row = |length: usize| -> TestResult {
        let folder = Folder::with(&[("configuration.yaml", "x: !include 1.yaml\n")])?;
        for number in 1..length {
            let next = format!("!include {}.yaml", number + 1);
            folder.write(&format!("{number}.yaml"), &next)?;
        }
        folder.write(&format!("{length}.yaml"), "end")?;
        let home = folder.read()?;
        assert_eq!(shown(content(&home, "x")?), "end");
        Ok(())
    };
    // With configuration.yaml itself.
    row(63)?;
    let told = row(64).err().ok_or("it is all right")?;
    assert_eq!(
        told.to_string(),
        "63.yaml, line 1: too many files include one another here; up to 64 are read"
    );
    Ok(())
}

/// Each of these is as much as a home can have, and all of them together would
/// be thirty times that.
#[test]
fn a_file_that_is_included_again_and_again_counts_each_time() -> TestResult {
    let large = format!("[{}]", vec!["x"; 100_000].join(", "));
    let line = |number: u32| format!("x{number}: !include large.yaml\n");
    let text: String = (0..30).map(line).collect();
    let folder = Folder::with(&[("configuration.yaml", &text), ("large.yaml", &large)])?;
    let problems = Configuration::read(folder.path())
        .err()
        .ok_or("it is all right")?;
    assert_eq!(problems.len(), 1);
    let told = problems[0].to_string();
    assert!(
        told.ends_with(
            "with everything it repeats written out, this is too much to read; include or repeat \
             less"
        ),
        "{told}"
    );
    Ok(())
}

/// A file counts with its text, also where that is comments alone: it is kept.
#[test]
fn many_long_files_are_too_much_even_with_nothing_in_them() -> TestResult {
    let folder = Folder::with(&[("configuration.yaml", "x: !include_dir_list notes\n")])?;
    let notes = format!("#{}\n", " ".repeat(1024 * 1024 - 2));
    for number in 0..15 {
        folder.write(&format!("notes/{number}.yaml"), &notes)?;
    }
    assert_eq!(shown(content(&folder.read()?, "x")?), "[]");
    folder.write("notes/one more.yaml", &notes)?;
    let problems = Configuration::read(folder.path());
    let problems = problems.err().ok_or("it is all right")?;
    assert_eq!(
        crate::support::told(&problems),
        "configuration.yaml, line 1: with everything it repeats written out, this is too much to \
         read; include or repeat less"
    );
    Ok(())
}

/// What a file has in it counts from where it is included.
#[test]
fn blocks_in_a_file_and_around_it_are_counted_together() -> TestResult {
    let deep =
        |inner: &str, depth: usize| format!("{}{inner}{}", "[".repeat(depth), "]".repeat(depth));
    let folder = Folder::with(&[("part.yaml", &deep("end", 40))])?;
    // The sections are a block as well.
    for (around, is_right) in [(23, true), (24, false)] {
        let text = format!("x: {}\n", deep("!include part.yaml", around));
        folder.write("configuration.yaml", &text)?;
        let home = folder.read()?;
        if is_right {
            assert_eq!(shown(content(&home, "x")?), deep("end", 63));
        } else {
            assert_eq!(
                mistakes(&home, "x")?,
                "part.yaml, line 1: too many blocks stand inside one another here; up to 64 are \
                 read"
            );
        }
    }
    Ok(())
}

/// A name that is too short by a slip can stand for the whole computer.
#[test]
fn a_folder_with_too_much_in_it_is_not_looked_through() -> TestResult {
    let folder = Folder::with(&[("configuration.yaml", "x: !include_dir_list many\n")])?;
    let many = folder.path().join("many");
    fs::create_dir(&many)?;
    for number in 0..10_000 {
        fs::File::create(many.join(number.to_string()))?;
    }
    let not_one = "configuration.yaml, line 1: no file in the folder `many` ends in `.yaml`, and \
                   others are not read";
    assert_eq!(mistakes(&folder.read()?, "x")?, not_one);
    fs::File::create(many.join("one more.yaml"))?;
    assert_eq!(
        mistakes(&folder.read()?, "x")?,
        "configuration.yaml, line 1: the folder `many` has too much in it to look at all of it"
    );
    Ok(())
}
