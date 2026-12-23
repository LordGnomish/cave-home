// SPDX-License-Identifier: Apache-2.0
//! What the home does by itself: the rules in a file of the household.
//!
//! A person writes them in [`FILE_NAME`] in the data folder, in the format of
//! Home Assistant that [`cave_home_automation::rules`] reads. [`follow`] has
//! the running home do what they say, once at every start: what changes in
//! the file counts from the next start on. [`rest`] ends that before the home
//! stops. [`check`] reads a file in the same way without a home.
//!
//! # A mistake in the file
//!
//! It never stops the home, and the home never follows a part of the file:
//! with a mistake in it, it follows none of its rules. The log says everything
//! a person has to change, one line for each.
//!
//! Until then the home follows the rules it had when the file was last all
//! right. For that it keeps a copy of the text in the data folder,
//! [`COPY_NAME`], for its owner only. The copy is of the last text with rules
//! in it: when somebody empties or removes the file, perhaps by mistake, the
//! home follows no rules, leaves the copy as it is and says where it is. The
//! home never changes the file itself.
//!
//! # What the home does not have
//!
//! That a rule names an entity or a room the home does not know is no mistake
//! in the file: a lamp can come later. The home follows the rule, and the log
//! says once what is missing. An action that is for another kind of device
//! than the one it names does nothing, whatever comes later: that is said by
//! [`check`] as well, which knows no home.

mod missing;

use cave_home_automation::automation::AutomationEngine;
use cave_home_automation::rules::{self, MAX_BYTES, Note, Problem, ProblemKind, Rule, RuleFile};
use cave_home_automation::{EventBus, InMemoryEventBus, ServiceRegistry, StateMachine};
use cave_home_hub::{Home, Refused};
use missing::Missing;
use std::fmt::{self, Write as _};
use std::fs::{self, File};
use std::io::{self, ErrorKind, IsTerminal, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::runtime::Builder;

/// The name of the file in the data folder, the one it has in Home Assistant.
pub const FILE_NAME: &str = "automations.yaml";

/// The name of the copy of the last text with rules in it and without a
/// mistake, in the data folder as well.
pub const COPY_NAME: &str = "automations.last-good.yaml";

/// What is read of a file at most: one byte more than the reader takes, which
/// tells a file that is too long from the longest one.
const MOST: u64 = MAX_BYTES as u64 + 1;

/// How many lines there are at most about what the home does not have.
const MOST_MISSING: usize = 50;

/// Why the home follows none of the rules in a file. The text is for the
/// person who wrote them, one sentence to a line.
#[derive(Debug)]
pub enum RulesError {
    /// There is no such file.
    Missing { path: PathBuf },
    /// Something else has its name, a folder say.
    NoFile { path: PathBuf },
    /// The file is there, and its permissions keep the home out.
    Closed { path: PathBuf },
    /// The file is there and cannot be read for another reason.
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
            Self::Closed { path } => write!(
                f,
                "`{}` is closed to the user your home runs as — `sudo chmod a+r {}` opens it",
                path.display(),
                typed(path)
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

/// `command` for the person who reads the log. When that is not a terminal, the
/// system has started the home, as a user of its own, and its files are closed
/// to the person.
fn by_hand(command: &str) -> String {
    by_hand_in(io::stdout().is_terminal(), command)
}

fn by_hand_in(is_a_terminal: bool, command: &str) -> String {
    let sudo = if is_a_terminal { "" } else { "sudo " };
    format!("`{sudo}{command}`")
}

/// `path` as it is typed in a command: in quotes if it has more than letters,
/// digits and what is as harmless in there.
fn typed(path: &Path) -> String {
    let path = path.display().to_string();
    let is_harmless = |c: char| c.is_alphanumeric() || "/._-".contains(c);
    if path.chars().all(is_harmless) {
        path
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

/// The name of the file at `path`, without its folder.
fn name(path: &Path) -> std::path::Display<'_> {
    path.file_name().map_or(path, Path::new).display()
}

/// The rules of a file that the home follows.
struct Followed {
    text: String,
    notes: Vec<Note>,
    missing: Vec<Missing>,
    /// How many of them are turned on, and how many are not.
    on: usize,
    off: usize,
}

/// Have `home` follow the rules in the file in `data_dir`, or those from
/// before if there is a mistake in it.
///
/// `log` is told about it: first what there is to say about the file, and in
/// the last line which rules the home follows.
pub fn follow<L: FnMut(&str)>(home: &Home, data_dir: &Path, mut log: L) {
    let path = data_dir.join(FILE_NAME);
    let copy = data_dir.join(COPY_NAME);
    let verdict = match follow_file(home, &path) {
        Ok(followed) => {
            for note in &followed.notes {
                log(&format!("{FILE_NAME}: {note}"));
            }
            for missing in followed.missing.iter().take(MOST_MISSING) {
                log(&format!("{FILE_NAME}, {missing}"));
            }
            let more = followed.missing.len().saturating_sub(MOST_MISSING);
            if more > 0 {
                log(&format!(
                    "{FILE_NAME}: {more} more of what these rules name is not in your home"
                ));
            }
            let kept = if followed.on + followed.off > 0 {
                keep(data_dir, &followed.text)
            } else {
                Ok(())
            };
            if let Err(reason) = kept {
                log(&format!(
                    "your home could not keep a copy of these rules in {} ({reason}) — with a \
                     mistake in the file it would go back to older ones, or to none",
                    copy.display()
                ));
            }
            verdict(&path, &followed, &copy)
        }
        Err(RulesError::Missing { path }) if is_there(&copy) => format!(
            "your home follows no rules: there is no file {} — {}",
            path.display(),
            back_from(&copy, &path)
        ),
        Err(RulesError::Missing { path }) => format!(
            "your home follows no rules yet: it looks for them in {}",
            path.display()
        ),
        Err(error) => {
            for line in error.to_string().lines() {
                log(line);
            }
            format!(
                "your home follows {} until {} is all right — correct it, check it with {}, and \
                 start your home again",
                before(home, &copy, &mut log),
                path.display(),
                by_hand(&format!("cave-home check-automations {}", typed(&path)))
            )
        }
    };
    log(&verdict);
}

/// Have `home` follow the rules in its copy, and say which these are. `log`
/// hears why, if they cannot be used.
fn before<L: FnMut(&str)>(home: &Home, copy: &Path, log: &mut L) -> String {
    match follow_file(home, copy) {
        Ok(Followed { on: on @ 1.., .. }) => {
            return format!(
                "the {} it had before, kept in {},",
                count(on),
                copy.display()
            );
        }
        Ok(_) | Err(RulesError::Missing { .. }) => {}
        Err(error) => {
            // One line is enough: the file is the home's own, and nobody is
            // to correct it.
            let reason = error.to_string();
            let reason = reason.lines().next().unwrap_or_default();
            log(&format!(
                "your home cannot go back to the rules it had before: {reason}"
            ));
        }
    }
    "no rules".to_owned()
}

/// Have `home` follow no rule any more, because it is about to stop.
///
/// What is heard of its devices from now on comes from the stop, and is no
/// reason to switch anything. What a rule has begun goes on until the home
/// stops.
pub fn rest(home: &Home) {
    let automations = home.automations();
    for rule in automations.list() {
        let _ = automations.remove(&rule.config.id);
    }
}

/// What `cave-home check-automations` says about the file at `path`.
///
/// The file is read as [`follow`] reads it, an engine is asked as the one of a
/// home is, and nothing is changed, so a home can be running meanwhile. What
/// that home does not have is not known here.
///
/// # Errors
/// What it says about a file whose rules the home would not follow, or that has
/// one that would do nothing.
pub fn check(path: &Path) -> Result<String, String> {
    let read = read(path).and_then(|(_, file)| {
        would_be_taken(path, &file.rules)?;
        Ok(file)
    });
    let file = read.map_err(|error| match error {
        RulesError::Missing { .. } => error.to_string(),
        // Whoever asks is somebody else than the home.
        RulesError::Closed { path } => format!(
            "the rules in `{}` are for the user your home runs as: put `sudo` in front of this \
             command",
            path.display()
        ),
        error => format!(
            "{error}\nyour home would follow none of the rules in {}",
            path.display()
        ),
    })?;
    let mut said = String::new();
    for note in &file.notes {
        let _ = writeln!(said, "{}: {note}", name(path));
    }
    let (on, off) = on_and_off(&file.rules);
    let in_vain = missing::in_every_home(&file.rules);
    if !in_vain.is_empty() {
        for what in in_vain.iter().take(MOST_MISSING) {
            let _ = writeln!(said, "{}, {what}", name(path));
        }
        let _ = write!(
            said,
            "your home would follow {} from {}, and part of that would do nothing",
            count(on),
            path.display()
        );
        return Err(said);
    }
    let _ = write!(said, "{} is all right: {}", path.display(), count(on));
    if off > 0 {
        let _ = write!(said, ", and {}", turned_off(off));
    }
    said.push_str(". Your home reads the file when it starts.");
    Ok(said)
}

/// Have `home` follow the rules in the file at `path`.
fn follow_file(home: &Home, path: &Path) -> Result<Followed, RulesError> {
    let (text, file) = read(path)?;
    let (on, off) = on_and_off(&file.rules);
    let missing = missing::in_home(home, &file.rules);
    add(home, path, file.rules)?;
    Ok(Followed {
        text,
        notes: file.notes,
        missing,
        on,
        off,
    })
}

/// The text in the file at `path`, and what the reader makes of it.
fn read(path: &Path) -> Result<(String, RuleFile), RulesError> {
    let text = text_in(path)?;
    match rules::from_text(&text) {
        Ok(file) => Ok((text, file)),
        Err(problems) => Err(RulesError::Problems {
            path: path.to_owned(),
            problems,
        }),
    }
}

fn text_in(path: &Path) -> Result<String, RulesError> {
    let here = || path.to_owned();
    let unreadable = |reason: io::Error| match reason.kind() {
        ErrorKind::PermissionDenied => RulesError::Closed { path: here() },
        _ => RulesError::Unreadable {
            path: here(),
            reason,
        },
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

/// Whether [`add`] would have a home follow `rules`. The engine that is asked
/// has no home: it knows no devices, its clock does not run, and it ends here.
fn would_be_taken(path: &Path, rules: &[Rule]) -> Result<(), RulesError> {
    let refused = |line: usize, reason: String| RulesError::Refused {
        path: path.to_owned(),
        line,
        reason: Refused::Automation(reason),
    };
    // A rule by the clock waits in a runtime for its time.
    let runtime = Builder::new_current_thread().enable_time().build();
    let runtime = runtime.map_err(|error| refused(1, error.to_string()))?;
    let _entered = runtime.enter();
    let bus: Arc<dyn EventBus> = Arc::new(InMemoryEventBus::new());
    let engine = AutomationEngine::new(
        Arc::new(StateMachine::new(bus.clone())),
        Arc::new(ServiceRegistry::new(bus.clone())),
        bus,
        Arc::default(),
    );
    for Rule { config, line, .. } in rules {
        let taken = engine.register(config.clone());
        taken.map_err(|error| refused(*line, error.to_string()))?;
    }
    Ok(())
}

/// Which rules of the file at `path` the home follows. `copy` is where those
/// from before may be.
fn verdict(path: &Path, followed: &Followed, copy: &Path) -> String {
    let back = || back_from(copy, path);
    let path = path.display();
    match (followed.on, followed.off) {
        (0, 0) if is_there(copy) => format!(
            "your home follows no rules: there are none in {path} — {}",
            back()
        ),
        (0, 0) => format!("your home follows no rules: there are none in {path}"),
        (0, _) => format!("your home follows no rules: those in {path} are turned off"),
        (on, 0) => format!("your home follows {} from {path}", count(on)),
        (on, off) => format!(
            "your home follows {} from {path}; {}",
            count(on),
            turned_off(off)
        ),
    }
}

/// Where the rules from before are, and how they get from the copy into the file
/// at `path`.
fn back_from(copy: &Path, path: &Path) -> String {
    let command = format!("cp {} {}", typed(copy), typed(path));
    format!(
        "those it had before are in {}; {} brings them back at the next start",
        copy.display(),
        by_hand(&command)
    )
}

/// How many of `rules` are turned on, and how many are not.
fn on_and_off(rules: &[Rule]) -> (usize, usize) {
    let on = rules.iter().filter(|rule| rule.config.enabled).count();
    (on, rules.len() - on)
}

/// `no rules`, `1 rule`, `2 rules`.
fn count(rules: usize) -> String {
    match rules {
        0 => "no rules".to_owned(),
        1 => "1 rule".to_owned(),
        _ => format!("{rules} rules"),
    }
}

/// `1 more is turned off`, `2 more are turned off`.
fn turned_off(rules: usize) -> String {
    format!(
        "{rules} more {} turned off",
        if rules == 1 { "is" } else { "are" }
    )
}

/// Whether there is a file at `path`.
fn is_there(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|found| found.is_file())
}

/// Have `text` in the copy in `folder`. Nothing is written when it is there
/// already, and only its owner can read it.
///
/// It is written in full under another name and brought to the disk before it
/// takes the place of the one from before, so that there is a whole one at
/// every moment.
fn keep(folder: &Path, text: &str) -> io::Result<()> {
    let copy = folder.join(COPY_NAME);
    let may_be_kept = fs::metadata(&copy).is_ok_and(|found| {
        let is_open_to_others = found.permissions().mode() & 0o077 != 0;
        found.is_file() && found.len() == text.len() as u64 && !is_open_to_others
    });
    if may_be_kept && fs::read(&copy).is_ok_and(|kept| kept == text.as_bytes()) {
        return Ok(());
    }
    let unfinished = folder.join(format!(".{COPY_NAME}.unfinished"));
    // What an interrupted start has left there.
    match fs::remove_file(&unfinished) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = cave_home_files::create(&unfinished)?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&unfinished, &copy));
    if let Err(error) = written {
        let _ = fs::remove_file(&unfinished);
        return Err(error);
    }
    // The new name is on the disk as well.
    File::open(folder)?.sync_all()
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

    /// The person at a terminal has started the home, and its files are theirs.
    #[test]
    fn a_command_needs_sudo_when_the_system_has_started_the_home() {
        assert_eq!(by_hand_in(true, "cave-home help"), "`cave-home help`");
        assert_eq!(by_hand_in(false, "cave-home help"), "`sudo cave-home help`");
    }

    /// Whoever copies the command out of the log gets the file it means.
    #[test]
    fn a_path_in_a_command_stands_in_quotes_if_it_needs_them() {
        for (path, expected) in [
            ("/var/lib/cave-home/a.yaml", "/var/lib/cave-home/a.yaml"),
            ("/home/ayşe/ev_1", "/home/ayşe/ev_1"),
            ("/srv/our home/a", "'/srv/our home/a'"),
            ("/srv/it's/$HOME", r"'/srv/it'\''s/$HOME'"),
            ("", ""),
        ] {
            assert_eq!(typed(Path::new(path)), expected);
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
        rules[1].config.triggers = vec![Trigger::Homeassistant {
            event: "start".to_owned(),
        }];
        let refused = add(&place.home, path, rules).err();
        let refused = refused.ok_or("the home took every rule")?.to_string();
        assert!(
            refused.starts_with("automations.yaml, line 5: "),
            "{refused}"
        );
        assert!(refused.contains("`homeassistant`"), "{refused}");
        assert_eq!(place.followed(), [""; 0]);

        add(&place.home, path, three_rules()?)?;
        assert_eq!(place.followed(), ["morning", "night", "noon"]);
        Ok(())
    }

    #[test]
    fn the_verdict_counts_the_rules_that_are_turned_on() {
        let path = Path::new("/data/automations.yaml");
        let cases = [
            (3, 0, "3 rules from /data/automations.yaml"),
            (1, 0, "1 rule from /data/automations.yaml"),
            (
                2,
                1,
                "2 rules from /data/automations.yaml; 1 more is turned off",
            ),
            (
                1,
                2,
                "1 rule from /data/automations.yaml; 2 more are turned off",
            ),
            (
                0,
                3,
                "no rules: those in /data/automations.yaml are turned off",
            ),
            (0, 0, "no rules: there are none in /data/automations.yaml"),
        ];
        for (on, off, expected) in cases {
            let followed = Followed {
                text: String::new(),
                notes: Vec::new(),
                missing: Vec::new(),
                on,
                off,
            };
            let said = verdict(path, &followed, Path::new("/dev/null/copy"));
            assert_eq!(said, format!("your home follows {expected}"));
        }
    }
}
