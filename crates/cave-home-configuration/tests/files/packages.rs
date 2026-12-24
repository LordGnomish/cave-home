// SPDX-License-Identifier: Apache-2.0
//! Packages: what is about one thing stands in one place, and is in the sections
//! of the home. What Home Assistant makes of them is in `compared.rs`.

use crate::support::{Folder, TestResult, content, mistakes, shown, told};
use cave_home_configuration::{Configuration, text_of};

const RULES: [(&str, &str); 1] = [("automation", "automations.yaml")];

const HOME: &str = "homeassistant: {name: Our home, packages: !include_dir_named packages}\n";

/// A message about a value leads to the file in which it stands.
#[test]
fn every_value_knows_where_it_stands() -> TestResult {
    let folder = Folder::with(&[
        (
            "configuration.yaml",
            "homeassistant:\n  packages: !include_dir_named packages\nlight:\n  - name: Hall\ntimer:\n  \
             tea:\n",
        ),
        (
            "packages/bath.yaml",
            "timer:\n  bath:\n    duration: 600\nlight:\n  name: Bath\n",
        ),
    ])?;
    let home = folder.read()?;
    let lights = content(&home, "light")?.items();
    let places = lights.iter().map(|light| light.place.to_string());
    assert_eq!(
        places.collect::<Vec<_>>(),
        ["configuration.yaml, line 4", "packages/bath.yaml, line 5"]
    );
    let bath = content(&home, "timer")?.field("bath").ok_or("no timer")?;
    let time = bath.field("duration").ok_or("no time")?;
    assert_eq!(time.place.to_string(), "packages/bath.yaml, line 3");
    // Whoever reads the home as a whole does not find the packages again.
    assert_eq!(shown(content(&home, "homeassistant")?), "{}");
    let files: Vec<&str> = home.files.iter().map(|file| file.name.as_str()).collect();
    assert_eq!(files, ["configuration.yaml", "packages/bath.yaml"]);
    Ok(())
}

/// The rules of a home stand in a file of their own unless `configuration.yaml`
/// says something else. A package with rules says nothing about those of the others.
#[test]
fn a_file_that_is_usual_for_a_section_counts_next_to_the_packages() -> TestResult {
    let tea = "automation: [{alias: Tea}]\n";
    let frost = "automation frost: [{alias: Drain it}]\n";
    let own = "- alias: Good night\n";
    for (main, package, file, expected) in [
        (
            "",
            tea,
            Some(own),
            "[{alias: \"Good night\"}, {alias: Tea}]",
        ),
        ("", tea, None, "[{alias: Tea}]"),
        ("", tea, Some(""), "[{alias: Tea}]"),
        ("automation: []\n", tea, Some(own), "[{alias: Tea}]"),
        ("automation:\n", tea, Some(own), "[{alias: Tea}]"),
        (
            "automation: !include automations.yaml\n",
            tea,
            Some(own),
            "[{alias: \"Good night\"}, {alias: Tea}]",
        ),
        (
            "",
            frost,
            Some(own),
            "[{alias: \"Good night\"}] [{alias: \"Drain it\"}]",
        ),
        (
            "automation more: []\n",
            frost,
            Some(own),
            "[] [{alias: \"Drain it\"}]",
        ),
        // Nobody asks for that file here.
        ("", "timer: {tea: }\n", Some(own), ""),
    ] {
        let main = format!("{HOME}{main}");
        let mut files = vec![
            ("configuration.yaml", main.as_str()),
            ("packages/a.yaml", package),
        ];
        files.extend(file.map(|text| ("automations.yaml", text)));
        let folder = Folder::with(&files)?;
        let home = Configuration::read_with(folder.path(), &RULES).map_err(|all| told(&all))?;
        let home = home.ok_or("no home")?;
        let rules = home
            .sections
            .iter()
            .filter(|section| section.name == "automation");
        let rules: Vec<String> = rules
            .map(|section| section.content.as_ref().map(shown).map_err(|all| told(all)))
            .collect::<Result<_, _>>()?;
        // `shown` has no quotes around a text without them.
        let expected = expected.replace('"', "");
        assert_eq!(rules.join(" "), expected, "{main}{package}{file:?}");
    }
    Ok(())
}

/// A mistake in that file is one of the section, and the packages do not hide it.
#[test]
fn a_mistake_in_the_usual_file_is_one_of_its_section() -> TestResult {
    let folder = Folder::with(&[
        ("configuration.yaml", HOME),
        (
            "packages/a.yaml",
            "automation: [{alias: Tea}]\ntimer: {tea: }\n",
        ),
        ("automations.yaml", "- alias: \"Good night\n"),
    ])?;
    let home = Configuration::read_with(folder.path(), &RULES).map_err(|all| told(&all))?;
    let home = home.ok_or("no home")?;
    assert_eq!(
        mistakes(&home, "automation")?,
        "automations.yaml, line 1: a quotation mark opens here and does not close"
    );
    assert_eq!(shown(content(&home, "timer")?), "{tea: ~}");
    Ok(())
}

/// Nobody can tell what is in a home with a package that cannot be read. Everything
/// there is to correct is told at once.
#[test]
fn all_mistakes_are_told_if_nobody_can_read_the_packages() -> TestResult {
    let folder = Folder::with(&[
        (
            "configuration.yaml",
            "homeassistant:\n  packages: !include_dir_named packages\nlight: {a: 1, a: 2}\n",
        ),
        ("packages/a.yaml", "timer: \"\n"),
        ("packages/Büro.yaml", "timer: [}\n"),
    ])?;
    let read = Configuration::read(folder.path());
    let problems = read.err().ok_or("it can be read")?;
    assert_eq!(
        told(&problems),
        "packages/Büro.yaml, line 1: the brackets in this line do not belong together\n\
         packages/a.yaml, line 1: a quotation mark opens here and does not close\n\
         configuration.yaml, line 3: `a` stands here a second time; the first one is in line 3"
    );
    Ok(())
}

/// The section about the home can stand in a file of its own, and that file can have
/// a mistake that has nothing to do with the packages in it.
#[test]
fn packages_in_a_file_with_another_mistake() -> TestResult {
    let mut files = vec![
        (
            "configuration.yaml",
            "homeassistant: !include home.yaml\nlight: []\n",
        ),
        ("packages/a.yaml", "timer: {tea: }\n"),
        (
            "home.yaml",
            "name: A\nname: B\npackages: !include_dir_named packages\n",
        ),
    ];
    let folder = Folder::with(&files)?;
    let problems = Configuration::read(folder.path())
        .err()
        .ok_or("it can be read")?;
    let mistake = "home.yaml, line 2: `name` stands here a second time; the first one is in line 1";
    assert_eq!(told(&problems), mistake);
    // Without packages it is a mistake of the section alone.
    files[2].1 = "name: A\nname: B\n";
    let folder = Folder::with(&files)?;
    let home = folder.read()?;
    assert_eq!(mistakes(&home, "homeassistant")?, mistake);
    assert_eq!(shown(content(&home, "light")?), "[]");
    Ok(())
}

#[test]
fn the_name_of_a_package_is_a_plain_word() -> TestResult {
    for (name, meant) in [
        ("kitchen", None),
        ("attic_2", None),
        ("2nd_floor", None),
        ("Living Room", Some(", as in `living_room`")),
        ("-bath--room-", Some(", as in `bath_room`")),
        ("_bath", Some(", as in `bath`")),
        ("bath__room", Some(", as in `bath_room`")),
        ("Küche", Some("")),
        ("?", Some("")),
    ] {
        let text = format!("homeassistant: {{packages: {{\"{name}\": {{timer: {{tea: }}}}}}}}\n");
        let folder = Folder::with(&[("configuration.yaml", &text)])?;
        match (Configuration::read(folder.path()), meant) {
            (Ok(Some(home)), None) => {
                assert_eq!(shown(content(&home, "timer")?), "{tea: ~}", "{name}");
            }
            (Err(problems), Some(meant)) => assert_eq!(
                told(&problems),
                format!(
                    "configuration.yaml, line 1: `{name}` cannot be the name of a package; it has \
                     small letters, digits and `_` only{meant}"
                )
            ),
            _ => return Err(format!("{name}: something else").into()),
        }
    }
    Ok(())
}

/// The home keeps the sections that were all right. They have the packages in them,
/// and are read without these.
#[test]
fn what_is_kept_needs_no_packages() -> TestResult {
    let folder = Folder::with(&[
        (
            "configuration.yaml",
            "homeassistant: {packages: !include_dir_named packages}\ntimer: {tea: {duration: 180}}\n",
        ),
        ("secrets.yaml", "code: tulip\n"),
        (
            "packages/a.yaml",
            "timer: {bath: {duration: 600}}\ninput_text: {door: {initial: !secret code}}\n",
        ),
    ])?;
    let home = folder.read()?;
    let sections = home.sections.iter();
    let sections = sections.map(|one| Some((one.key(), one.content.clone().ok()?)));
    let kept = text_of(&sections.collect::<Option<Vec<_>>>().ok_or("a mistake")?);
    assert_eq!(
        kept,
        "homeassistant: {}\ntimer:\n  tea:\n    duration: 180\n  bath:\n    duration: 600\n\
         input_text:\n  door:\n    initial: !secret code\n"
    );
    Ok(())
}
