// SPDX-License-Identifier: Apache-2.0
//! What the home does by itself: the rules in a file of the household.
//!
//! A person writes them in [`FILE_NAME`] in the data folder, in the format of
//! Home Assistant that [`cave_home_automation::rules`] reads. [`follow`] has
//! the running home do what they say, once at every start: what changes in
//! the file counts from the next start on.
//!
//! A mistake in the file never stops the home, and the home never follows a
//! part of the file: with a mistake in it, it follows none of its rules. The
//! log says everything a person has to change, one line for each.

use cave_home_automation::rules::{self, MAX_BYTES, Problem, ProblemKind, Rule, RuleFile};
use cave_home_hub::{Home, Refused};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

/// The name of the file in the data folder, the one it has in Home Assistant.
pub const FILE_NAME: &str = "automations.yaml";

/// What is read of a file at most: one byte more than the reader takes, which
/// tells a file that is too long from the longest one.
const MOST: u64 = MAX_BYTES as u64 + 1;

/// Why the home follows none of the rules in a file. The text is for the
/// person who wrote them, one sentence to a line.
#[derive(Debug)]
pub enum RulesError {
    /// There is no such file.
    Missing { path: PathBuf },
    /// Something else has its name, a folder say.
    NoFile { path: PathBuf },
    /// The file is there and cannot be read.
    Unreadable { path: PathBuf, reason: io::Error },
    /// The text has another encoding, which shows in this line first.
    OtherEncoding { path: PathBuf, line: usize },
    /// Everything in the text that a person has to change.
    Problems {
        path: PathBuf,
        problems: Vec<Problem>,
    },
    /// The home does not take the rule that begins in this line.
    Refused {
        path: PathBuf,
        line: usize,
        reason: Refused,
    },
}

impl fmt::Display for RulesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing { path } => write!(f, "there is no file `{}`", path.display()),
            Self::NoFile { path } => write!(
                f,
                "`{}` is not a file — move it away, and write the rules of your home in a file \
                 with this name",
                path.display()
            ),
            Self::Unreadable { path, reason } => write!(
                f,
                "`{}` cannot be read ({reason}) — make it readable for cave-home",
                path.display()
            ),
            Self::OtherEncoding { path, line } => write!(
                f,
                "{}, line {line}: this text is not in UTF-8 — open the file in an editor and save \
                 it with the encoding UTF-8",
                name(path)
            ),
            Self::Problems { path, problems } => {
                for (index, problem) in problems.iter().enumerate() {
                    if index > 0 {
                        writeln!(f)?;
                    }
                    write!(f, "{}, {problem}", name(path))?;
                }
                Ok(())
            }
            Self::Refused { path, line, reason } => {
                write!(f, "{}, line {line}: {reason}", name(path))
            }
        }
    }
}

impl std::error::Error for RulesError {}

/// The name of the file at `path`, without its folder.
fn name(path: &Path) -> std::path::Display<'_> {
    path.file_name().map_or(path, Path::new).display()
}

/// Have `home` follow the rules in the file in `data_dir`, and tell `log`
/// about it: first what there is to say about the file, and in the last line
/// which rules the home follows.
pub fn follow<L: FnMut(&str)>(home: &Home, data_dir: &Path, mut log: L) {
    let path = data_dir.join(FILE_NAME);
    let followed = read(&path).and_then(|RuleFile { rules, notes }| {
        let verdict = verdict(&path, &rules);
        add(home, &path, rules)?;
        Ok((notes, verdict))
    });
    match followed {
        Ok((notes, verdict)) => {
            for note in notes {
                log(&format!("{FILE_NAME}: {note}"));
            }
            log(&verdict);
        }
        Err(RulesError::Missing { path }) => log(&format!(
            "your home follows no rules yet: it looks for them in {}",
            path.display()
        )),
        Err(error) => {
            for line in error.to_string().lines() {
                log(line);
            }
            log(&format!(
                "your home follows no rules until {} is all right — correct it, and start your \
                 home again",
                path.display()
            ));
        }
    }
}

/// The rules in the file at `path`, as the home reads them.
///
/// # Errors
/// Why the home follows none of them.
fn read(path: &Path) -> Result<RuleFile, RulesError> {
    rules::from_text(&text_in(path)?).map_err(|problems| RulesError::Problems {
        path: path.to_owned(),
        problems,
    })
}

fn text_in(path: &Path) -> Result<String, RulesError> {
    let here = || path.to_owned();
    let unreadable = |reason| RulesError::Unreadable {
        path: here(),
        reason,
    };
    // Looked at before it is opened: opening something that is no file, a
    // named pipe say, might wait for ever.
    match fs::metadata(path) {
        Ok(found) if !found.is_file() => return Err(RulesError::NoFile { path: here() }),
        Ok(_) => {}
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Err(RulesError::Missing { path: here() });
        }
        Err(error) => return Err(unreadable(error)),
    }
    let mut content = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MOST).read_to_end(&mut content))
        .map_err(unreadable)?;
    if content.len() > MAX_BYTES {
        // What the reader says to it. The rest of the file has not been read,
        // and what there is may end in the middle of a letter.
        let problem = Problem {
            line: 1,
            rule: None,
            kind: ProblemKind::TooLong,
        };
        return Err(RulesError::Problems {
            path: here(),
            problems: vec![problem],
        });
    }
    String::from_utf8(content).map_err(|error| {
        let readable = &error.as_bytes()[..error.utf8_error().valid_up_to()];
        let line = readable.split(|byte| *byte == b'\n').count();
        RulesError::OtherEncoding { path: here(), line }
    })
}

/// Have `home` follow all of `rules`, those of the file at `path`, or none of
/// them if there is one that it refuses.
fn add(home: &Home, path: &Path, rules: Vec<Rule>) -> Result<(), RulesError> {
    let automations = home.automations();
    let mut added: Vec<String> = Vec::new();
    for Rule { config, line, .. } in rules {
        let id = config.id.clone();
        if let Err(reason) = automations.add(config) {
            for id in &added {
                let _ = automations.remove(id);
            }
            return Err(RulesError::Refused {
                path: path.to_owned(),
                line,
                reason,
            });
        }
        added.push(id);
    }
    Ok(())
}

/// Which of `rules`, those of the file at `path`, the home follows.
fn verdict(path: &Path, rules: &[Rule]) -> String {
    let path = path.display();
    let off = rules.iter().filter(|rule| !rule.config.enabled).count();
    match (rules.len() - off, off) {
        (0, 0) => format!("your home follows no rules: there are none in {path}"),
        (0, _) => format!("your home follows no rules: those in {path} are turned off"),
        (on, 0) => format!("your home follows {} from {path}", count(on)),
        (on, off) => format!(
            "your home follows {} from {path}; {off} more {} turned off",
            count(on),
            if off == 1 { "is" } else { "are" }
        ),
    }
}

/// `1 rule`, `2 rules`.
fn count(rules: usize) -> String {
    format!("{rules} rule{}", if rules == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cave_home_automation::automation::Trigger;
    use cave_home_hub::HomeConfig;
    use std::sync::atomic::{AtomicU32, Ordering};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A home in a folder of its own, which is removed when the test is over.
    struct Place {
        folder: PathBuf,
        home: Home,
    }

    impl Place {
        fn new() -> Result<Self, Box<dyn std::error::Error>> {
            /// Tells the folders of one test process apart.
            static NUMBER: AtomicU32 = AtomicU32::new(0);
            let number = NUMBER.fetch_add(1, Ordering::Relaxed);
            let name = format!("cave-home-rules-{}-{number}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&folder);
            let data_dir = folder.clone();
            let home = Home::start(HomeConfig { data_dir })?;
            Ok(Self { folder, home })
        }

        /// The ids of the rules the home follows.
        fn followed(&self) -> Vec<String> {
            let rules = self.home.automations().list();
            rules.into_iter().map(|rule| rule.config.id).collect()
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.folder);
        }
    }

    /// Three rules that begin in the lines 1, 5 and 9.
    const RULES: &str = "\
- id: morning
  triggers: { trigger: state, entity_id: switch.bed, to: \"on\" }
  actions: { action: light.turn_on, target: { entity_id: light.bed } }

- id: noon
  triggers: { trigger: state, entity_id: switch.bed, to: \"on\" }
  actions: { action: light.turn_on, target: { entity_id: light.bed } }

- id: night
  triggers: { trigger: state, entity_id: switch.bed, to: \"on\" }
  actions: { action: light.turn_on, target: { entity_id: light.bed } }
";

    fn three_rules() -> Result<Vec<Rule>, &'static str> {
        let file = rules::from_text(RULES).map_err(|_| "the rules have a mistake in them")?;
        Ok(file.rules)
    }

    /// The reader refuses what the home does not take before the home is
    /// asked. Should the two disagree one day, half a file is no file either.
    #[test]
    fn a_home_that_refuses_one_rule_follows_none_of_the_file() -> TestResult {
        let place = Place::new()?;
        let path = Path::new("/data/automations.yaml");
        let mut rules = three_rules()?;
        rules[1].config.triggers = vec![Trigger::Time {
            at: "12:00".to_owned(),
        }];
        let refused = add(&place.home, path, rules).err();
        let refused = refused.ok_or("the home took every rule")?.to_string();
        assert!(
            refused.starts_with("automations.yaml, line 5: "),
            "{refused}"
        );
        assert!(refused.contains("`time`"), "{refused}");
        assert_eq!(place.followed(), [""; 0]);

        add(&place.home, path, three_rules()?)?;
        assert_eq!(place.followed(), ["morning", "night", "noon"]);
        Ok(())
    }

    #[test]
    fn the_verdict_counts_the_rules_that_are_turned_on() -> TestResult {
        let path = Path::new("/data/automations.yaml");
        let mut rules = three_rules()?;
        let mut say = |on: [bool; 3], count: usize| {
            for (rule, on) in rules.iter_mut().zip(on) {
                rule.config.enabled = on;
            }
            verdict(path, &rules[..count])
        };
        let on = "your home follows";
        let cases = [
            (say([true; 3], 3), "3 rules from /data/automations.yaml"),
            (say([true; 3], 1), "1 rule from /data/automations.yaml"),
            (
                say([true, false, true], 3),
                "2 rules from /data/automations.yaml; 1 more is turned off",
            ),
            (
                say([false, false, true], 3),
                "1 rule from /data/automations.yaml; 2 more are turned off",
            ),
            (
                say([false; 3], 3),
                "no rules: those in /data/automations.yaml are turned off",
            ),
            (
                say([true; 3], 0),
                "no rules: there are none in /data/automations.yaml",
            ),
        ];
        for (said, expected) in cases {
            assert_eq!(said, format!("{on} {expected}"));
        }
        Ok(())
    }
}
