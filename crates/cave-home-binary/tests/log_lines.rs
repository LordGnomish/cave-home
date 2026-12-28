// SPDX-License-Identifier: Apache-2.0
//! What the log passes on. An error says what a program has met, and not what a
//! person can do; docs/ui-language.md asks for that in every message about an
//! error. So whatever warns with the words of an error has a next step, or says
//! what the home does about it, behind a dash.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

/// The folder with the crates.
fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// What stands in a line for the words of an error.
const PASSED_ON: [&str; 7] = [
    "{error}",
    "{error:#}",
    "{why}",
    "{reason}",
    "{refused}",
    "{fault}",
    "%error",
];

/// Lines that are the sentence of an error and nothing else, by file, and the file
/// with the sentences: those have the next step themselves.
const SENTENCES: [(&str, &str); 8] = [
    ("backup/src/backup.rs", "backup/src/error.rs"),
    ("backup/src/nightly.rs", "backup/src/error.rs"),
    ("hue/src/home/bridges.rs", "hue/src/home/pairing.rs"),
    ("hue/src/home/devices.rs", "hue/src/home/pairing.rs"),
    ("lock/src/home/orders.rs", "lock/src/home/words.rs"),
    ("matter/src/home/keeper.rs", "matter/src/store.rs"),
    ("matter/src/home/mod.rs", "matter/src/store.rs"),
    ("zigbee/src/mesh/run.rs", "zigbee/src/mesh/mod.rs"),
];

/// The crates that `name` needs to be built, itself included.
fn parts_of(name: &str, found: &mut BTreeSet<String>) -> std::io::Result<()> {
    if !found.insert(name.to_owned()) {
        return Ok(());
    }
    let manifest = std::fs::read_to_string(crates().join(name).join("Cargo.toml"))?;
    let (_, needs) = manifest
        .split_once("\n[dependencies]\n")
        .unwrap_or_default();
    let needs = needs.split("\n[").next().unwrap_or_default();
    for line in needs.lines().filter(|line| line.starts_with("cave-home-")) {
        parts_of(line.split([' ', '=']).next().unwrap_or_default(), found)?;
    }
    Ok(())
}

/// Every file of a program below `folder`, without those of tests.
fn sources(folder: &Path, found: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        let is_test = |name: &OsStr| name == "tests" || name == "tests.rs" || name == "testing.rs";
        if path.file_name().is_some_and(is_test) {
            continue;
        }
        if path.is_dir() {
            sources(&path, found)?;
        } else if path.extension() == Some(OsStr::new("rs")) {
            found.push(path);
        }
    }
    Ok(())
}

/// The warnings and errors in `text`, each with its line: what stands between the
/// brackets, with every text in one piece.
fn warnings(text: &str) -> Vec<(usize, String)> {
    // The tests at the end of a file, and not the line that names a file of them.
    let tests = text
        .match_indices("#[cfg(test)]\nmod ")
        .find(|(at, begin)| {
            let rest = text[at + begin.len()..].lines().next();
            rest.is_some_and(|name| name.ends_with('{'))
        });
    let program = tests.map_or(text, |(at, _)| &text[..at]);
    let mut found = Vec::new();
    for begin in ["tracing::warn!(", "tracing::error!("] {
        for (at, _) in program.match_indices(begin) {
            let (mut depth, mut is_text, mut is_escaped) = (1, false, false);
            let inside = program[at + begin.len()..].chars().take_while(|&letter| {
                match letter {
                    _ if is_escaped => is_escaped = false,
                    '\\' if is_text => is_escaped = true,
                    '"' => is_text = !is_text,
                    '(' if !is_text => depth += 1,
                    ')' if !is_text => depth -= 1,
                    _ => {}
                }
                depth > 0
            });
            let inside: String = inside.collect();
            let pieces = inside.split("\\\n").map(str::trim_start);
            let line = program[..at].matches('\n').count() + 1;
            found.push((line, pieces.collect()));
        }
    }
    found
}

/// Whether nothing stands around the words of the error.
fn is_the_sentence_alone(warning: &str) -> bool {
    PASSED_ON
        .iter()
        .any(|error| warning.contains(&format!("\"{error}\"")))
}

#[test]
fn an_error_that_is_passed_on_has_a_next_step() -> TestResult {
    let mut parts = BTreeSet::new();
    parts_of("cave-home-binary", &mut parts)?;
    let (mut without, mut count) = (Vec::new(), 0);
    for part in parts {
        let mut files = Vec::new();
        sources(&crates().join(&part).join("src"), &mut files)?;
        for path in files {
            let text = std::fs::read_to_string(&path)?;
            for (line, warning) in warnings(&text) {
                if !PASSED_ON.iter().any(|error| warning.contains(error)) {
                    continue;
                }
                count += 1;
                let place = path.display().to_string();
                let speaks_for_itself = is_the_sentence_alone(&warning)
                    && SENTENCES.iter().any(|(file, _)| place.ends_with(file));
                if !warning.contains(" — ") && !speaks_for_itself {
                    without.push(format!("{place}:{line}"));
                }
            }
        }
    }
    assert!(count > 40, "it looks in the wrong place: {count}");
    assert!(
        without.is_empty(),
        "these lines pass on an error and do not say what to do: write ` — ` and a next step behind \
         it, one that is right for every error that can come there, or what the home does about \
         it. If the error is a sentence with a next step itself, put the file into `SENTENCES`. \
         {without:#?}"
    );
    Ok(())
}

#[test]
fn a_warning_is_found_in_its_line() {
    let text =
        "fn a() {\n    tracing::warn!(\n        \"{error}\"\n    );\n}\ntracing::error!(\"b\");";
    let lines: Vec<usize> = warnings(text).into_iter().map(|(line, _)| line).collect();
    assert_eq!(lines, [2, 6]);
}

/// The files with the sentences are there, and a person can do something with
/// what they say.
#[test]
fn the_sentences_have_a_next_step() -> TestResult {
    for (_, file) in SENTENCES {
        let text = std::fs::read_to_string(crates().join(format!("cave-home-{file}")))?;
        assert!(text.contains(" — "), "{file}");
    }
    Ok(())
}
