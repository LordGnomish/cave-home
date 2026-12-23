// SPDX-License-Identifier: Apache-2.0
//! What is wrong in a text is said with the line and in plain words.

use cave_home_helpers::{Config, Text};

/// What `text` is told, each line without the name of the file.
fn told(text: &str) -> Vec<String> {
    let read = Config::read(&[Text::configuration("a.yaml", text)]);
    let problems = read.err().unwrap_or_default();
    let said = problems.iter().map(ToString::to_string);
    said.map(|said| said.trim_start_matches("a.yaml, ").to_owned())
        .collect()
}

/// Each of `texts` is told what stands behind it, and nothing else.
fn are_told(texts: &[(&str, &str)]) {
    for (text, said) in texts {
        assert_eq!(told(text), [*said], "{text}");
    }
}

#[test]
fn what_is_wrong_is_said() {
    are_told(&[
        (
            "timer:\n  bath:\n    durration: 5\n",
            "line 3, timer \"bath\": `durration` is not a setting of a timer; did you mean \
             `duration`?",
        ),
        (
            "timer:\n  bath: {duration: 5:00}\n",
            "line 2, timer \"bath\": `5:00` can be read in two ways; write `0:5:00` for minutes \
             and seconds, or `\"5:00\"` for hours and minutes",
        ),
        (
            "timer:\n  bath:\n    duration: long\n",
            "line 3, timer \"bath\": `duration` has to be a length of time like `\"00:05:00\"` or \
             a number of seconds, and `long` is not",
        ),
        (
            "timer:\n  bath: {duration: -5}\n",
            "line 2, timer \"bath\": `duration` cannot be less than nothing",
        ),
        (
            "input_boolean:\n  a: {initial: maybe}\n",
            "line 2, input_boolean \"a\": `initial` has to be yes or no, and `maybe` is not",
        ),
        (
            "input_boolean:\n  a: {icon: lamp}\n",
            "line 2, input_boolean \"a\": `icon` has to be a picture like `mdi:lamp`, and `lamp` \
             is not",
        ),
        (
            "input_boolean:\n  a:\n    name:\n",
            "line 3, input_boolean \"a\": `name` has no value; it has to be a text",
        ),
        (
            "input_boolean:\n  My guests:\n",
            "line 2, input_boolean \"My guests\": a name here has small letters from a to z, \
             digits, and one `_` between two of them",
        ),
        (
            "input_boolean:\n  a:\n  a:\n",
            "line 3, input_boolean \"a\": there is one with this name already, in a.yaml, line 2",
        ),
        (
            "input_boolean:\n  - a\n",
            "line 2: below `input_boolean:` belong names, each with a colon",
        ),
        (
            "input_boolean:\n  a: on\n",
            "line 2, input_boolean \"a\": the settings of an input_boolean belong here, each with \
             its name",
        ),
    ]);
}

#[test]
fn what_is_wrong_with_values_and_files_is_said() {
    are_told(&[
        (
            "input_number:\n  a:\n    min: 5\n",
            "line 3, input_number \"a\": `max` is missing",
        ),
        (
            "input_number:\n  a:\n    min: 5\n    max: 4\n",
            "line 4, input_number \"a\": `max` has to be more than `min`, which is 5",
        ),
        (
            "input_number:\n  a:\n    min: 5\n    min: 6\n    max: 7\n",
            "line 4, input_number \"a\": `min` is here already, in line 3",
        ),
        (
            "input_select:\n  a:\n    options:\n      - on\n      - x\n",
            "line 4, input_select \"a\": `on` needs quotes to be a text: `\"on\"`",
        ),
        (
            "input_select:\n  a:\n    options: [x]\n    initial: y\n",
            "line 4, input_select \"a\": `initial` has to be one of the options, and `y` is not",
        ),
        (
            "input_text:\n  a: {mode: letter}\n",
            "line 2, input_text \"a\": `mode` has to be one of `text`, `password`, and `letter` is \
             not",
        ),
        (
            "input_text:\n  a: {max: 300}\n",
            "line 2, input_text \"a\": `max` has to be a whole number from 1 to 255, and `300` is \
             not",
        ),
        (
            "input_datetime:\n  a: {name: A}\n",
            "line 2, input_datetime \"a\": it needs `has_date: true`, `has_time: true` or both",
        ),
        (
            "input_datetime:\n  a: {has_time: true, initial: \"soon\"}\n",
            "line 2, input_datetime \"a\": `initial` has to be a time like `\"18:30:00\"`, and \
             `soon` is not",
        ),
        (
            "schedule:\n  a:\n    name: A\n    monday:\n      - from: \"10:00\"\n        to: \
             \"11:00\"\n      - from: \"10:30\"\n        to: \"12:00\"\n",
            "line 7, schedule \"a\": two of the times of monday overlap",
        ),
        (
            "timer: !include timers.yaml\n",
            "line 1: the file of `!include timers.yaml` is not here",
        ),
        (
            "timer:\n  a:\n    name: !secret name\n",
            "line 3, timer \"a\": `!secret` cannot be used here yet; write out what belongs here",
        ),
        (
            "timer:\n\ta: 1\n",
            "line 2: there is a tab in front of the text; only spaces can stand there",
        ),
        (
            "- a\n",
            "line 1: a configuration has sections, each with its name and a colon: `timer:` say",
        ),
    ]);
}

/// Everything at once, in the order of the lines, and nothing is used then.
#[test]
fn all_that_is_wrong_is_said_at_once() {
    let text = "counter:\n  a: {step: x}\n  b:\ntimer:\n  c: {duration: y}\n  d: {restore: z}\n";
    let lines: Vec<String> = told(text)
        .iter()
        .filter_map(|said| said.split(',').next().map(str::to_owned))
        .collect();
    assert_eq!(lines, ["line 2", "line 5", "line 6"]);
}

/// A configuration is mostly about other things, which are none of ours.
#[test]
fn the_sections_of_others_are_left_alone() -> Result<(), String> {
    let config = Config::read(&[
        Text::configuration(
            "configuration.yaml",
            "homeassistant: !include core.yaml\nautomation: !include automations.yaml\n\
             http: {port: 80, port: 81}\ndefault_config:\ntimer: !include timers.yaml\n\
             counter: {a: }\ncounter upstairs: {b: }\ninput_text:\n",
        ),
        Text::section("timer", "timers.yaml", "bath:\nkitchen: {duration: 60}\n"),
        Text::section("timer", "more.yaml", ""),
    ])
    .map_err(|problems| problems[0].to_string())?;
    let expected = ["counter.a", "counter.b", "timer.bath", "timer.kitchen"];
    assert_eq!(config.ids(), expected);
    Ok(())
}

#[test]
fn a_name_can_be_there_once_in_all_files() {
    let read = Config::read(&[
        Text::configuration("a.yaml", "timer:\n  bath:\n"),
        Text::section("timer", "b.yaml", "bath:\n"),
    ]);
    let said = read.err().map(|problems| problems[0].to_string());
    let expected =
        "b.yaml, line 1, timer \"bath\": there is one with this name already, in a.yaml, line 2";
    assert_eq!(said.as_deref(), Some(expected));
}

/// A program that has made its texts of several files knows better where the
/// lines come from.
#[test]
fn the_place_of_the_other_one_can_be_shown_in_another_way() {
    let text = Text::configuration("a.yaml", "timer:\n  bath:\n  bath:\n  Bath:\n");
    let problems = Config::read(&[text]).err().unwrap_or_default();
    let others = problems.iter().map(|problem| {
        let other = problem.other.as_ref();
        (
            problem.what.as_str(),
            other.map(|(file, line)| (file.as_str(), *line)),
        )
    });
    let others: Vec<_> = others.collect();
    assert_eq!(
        others[0],
        ("there is one with this name already", Some(("a.yaml", 2)))
    );
    assert_eq!(others[1].1, None);
}

#[test]
fn what_was_read_one_by_one_can_be_one_configuration() -> Result<(), String> {
    let read = |text| {
        let read = Config::read(&[Text::configuration("a.yaml", text)]);
        read.map_err(|problems| problems[0].to_string())
    };
    let both = read("timer: {bath: {}}\n")?.and(read("counter: {a: {}}\n")?);
    assert_eq!(both.ids(), ["timer.bath", "counter.a"]);
    Ok(())
}

#[test]
fn what_is_wrong_with_scenes_and_scripts_is_said() {
    are_told(&[
        (
            "scene:\n  - name: Film\n    entities:\n      light.a: 5\n",
            "line 4, scene \"Film\": `light.a` needs a state, and that is a text; write it in \
             quotes: `\"5\"`",
        ),
        (
            "scene:\n  - name: Film\n    entities: {lamp: on}\n",
            "line 3, scene \"Film\": `lamp` is not the id of an entity",
        ),
        (
            "scene:\n  - name: S\n    entities:\n      light.a: !secret lamp\n",
            "line 4, scene \"S\": `!secret` cannot be used here yet; write out what belongs here",
        ),
        (
            "scene:\n  - name: S\n    entities:\n      light.a: {state: on, effect: !secret x}\n",
            "line 4, scene \"S\": `!secret` cannot be used here yet; write out what belongs here",
        ),
        (
            "schedule:\n  a:\n    name: A\n    monday:\n      - {from: \"10:00\", to: \
             \"11:00\", data: {x: !secret x}}\n",
            "line 5, schedule \"a\": `!secret` cannot be used here yet; write out what belongs \
             here",
        ),
        (
            "timer:\n  a:\n    duration: {minutes: !secret 5}\n",
            "line 3, timer \"a\": `!secret` cannot be used here yet; write out what belongs here",
        ),
        (
            "scene:\n  - entities: {light.a: on}\n",
            "line 2: `name` is missing",
        ),
        (
            "script:\n  a:\n    alias: A\n",
            "line 3, script \"a\": `sequence` is missing",
        ),
        (
            "script:\n  toggle:\n    sequence: []\n",
            "line 3, script \"toggle\": a script cannot be called `toggle`, which is a service of \
             all scripts",
        ),
        (
            "script:\n  a:\n    mode: often\n    sequence: []\n",
            "line 3, script \"a\": `mode` has to be one of `single`, `restart`, `queued`, \
             `parallel`, and `often` is not",
        ),
        (
            "script:\n  a:\n    use_blueprint: {path: a.yaml}\n",
            "line 3, script \"a\": a blueprint cannot be used yet; write the values into the steps",
        ),
        (
            "script:\n  a:\n    sequence:\n      - delay: 5\n      - acton: light.turn_on\n",
            "line 5, script \"a\": `acton` is not a field of a step; did you mean `action`?",
        ),
        (
            "script:\n  a:\n    fields:\n      x: {requird: true}\n    sequence: []\n",
            "line 4, script \"a\": `requird` is not a setting of a value of a script; did you mean \
             `required`?",
        ),
    ]);
}

/// Whatever somebody writes there is an answer, and it is about a line that is
/// there.
#[test]
fn every_slip_has_an_answer() {
    const TEXT: &str = "timer:\n  a: &a {duration: \"0:01:00\", restore: yes}\n  b: *a\n\
        input_number:\n  n: {min: 0, max: 1.5}\nscene:\n  - name: S\n    entities:\n      \
        light.a: {state: 'on', brightness: 5}\nscript:\n  s:\n    sequence:\n      - delay: 5\n\
        schedule:\n  p:\n    name: P\n    monday: [{from: '07:00', to: '24:00'}]\n\
        input_datetime:\n  d: {has_date: true, initial: '2025-01-01'}\n";
    assert_eq!(told(TEXT), Vec::<String>::new());
    let lines = TEXT.lines().count();
    let look = |text: &str| {
        for said in told(text) {
            let line = said.trim_start_matches("line ");
            let line: String = line.chars().take_while(char::is_ascii_digit).collect();
            let line = line.parse().unwrap_or(0);
            assert!((1..=lines + 1).contains(&line), "{said}\n{text}");
        }
    };
    for (at, _) in TEXT.char_indices() {
        let (before, after) = TEXT.split_at(at);
        look(before);
        look(&(before.to_owned() + &after[1..]));
        for slip in ["\"", ":", "{", "]", "*", "\n", "\t", "ü"] {
            look(&format!("{before}{slip}{after}"));
            look(&format!("{before}{slip}{}", &after[1..]));
        }
    }
}
