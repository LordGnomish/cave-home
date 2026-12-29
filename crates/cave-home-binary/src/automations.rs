// SPDX-License-Identifier: Apache-2.0
//! What the home does by itself: the rules in the files of the household.
//!
//! A person writes them in [`FILE_NAME`] in the data folder, in the format of
//! Home Assistant that [`cave_home_automation::rules`] reads, or in sections of
//! `configuration.yaml` ([`crate::configuration`]), which can be in several
//! files. [`Rules`] knows where. [`follow_those`] has the running home do what
//! they say, once at every start: what changes in the files counts from the next
//! start on. The home ends that itself before it stops
//! ([`Home::stop_automations`]), and [`say_what_ends`] names what is not done
//! then. [`check`] reads a file in the same way without a home.
//!
//! # A mistake in the file
//!
//! It never stops the home, and the home never follows a part of the rules:
//! with a mistake in them, it follows none. The log says everything a person has
//! to change, one line for each.
//!
//! Until then the home follows the rules it had when the file was last all
//! right. For that it keeps a copy of the text in the data folder,
//! [`COPY_NAME`], for its owner only. The copy is of the last text with rules
//! in it: when somebody empties or removes the file, perhaps by mistake, the
//! home follows no rules, leaves the copy as it is and says where it is. The
//! home never changes the file itself. Rules that stand in sections are in the
//! copy of those ([`crate::configuration::COPY_NAME`]).
//!
//! # What the home does not have
//!
//! That a rule names an entity or a room the home does not know is no mistake
//! in the file: a lamp can come later. The home follows the rule, and the log
//! says once what is missing. An action that is for another kind of device
//! than the one it names does nothing, whatever comes later: that is said by
//! [`check`] as well, which knows no home.

mod missing;

use crate::configuration::Text;
use crate::kept::keep;
use crate::log::one_line;
use cave_home_automation::automation::AutomationEngine;
use cave_home_automation::rules::{self, MAX_BYTES, Note, Problem, ProblemKind, Rule, RuleFile};
use cave_home_automation::{EventBus, InMemoryEventBus, ServiceRegistry, StateMachine};
use cave_home_configuration::Node;
use cave_home_hub::{Clock, Home, Refused};
use missing::Missing;
use std::fs::{self, File};
use std::io::{self, ErrorKind, IsTerminal, Read};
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

/// How many lines there are at most about what the home does not have, or what
/// does nothing in it. How many more there would be is one more.
const MOST_MISSING: usize = 50;

/// Where the rules of a home stand.
pub struct Rules {
    pub source: Source,
    /// Those that stood in sections when they were last all right.
    pub before: Option<Before>,
}

pub enum Source {
    /// In a file with nothing else in it: [`FILE_NAME`], which need not be there, or
    /// one that a section includes.
    File {
        /// What a person calls it.
        name: String,
        path: PathBuf,
        /// The section that says so, for the copy.
        nodes: Vec<(String, Node)>,
    },
    /// In sections, perhaps in several files.
    Sections {
        /// The file they are read from.
        path: PathBuf,
        /// The one that a person corrects, and how.
        to_correct: PathBuf,
        what_to_do: String,
        /// `None` if there is a mistake that hides the rules. It has been told.
        now: Option<Text>,
        /// For the copy.
        nodes: Vec<(String, Node)>,
    },
}

/// The rules in the copy of the sections.
pub struct Before {
    pub copy: PathBuf,
    /// `None` if they stand in a file of their own, which has a copy of its own.
    pub text: Option<Text>,
    pub nodes: Vec<(String, Node)>,
}

impl Rules {
    /// Those of a home without settings: they stand in [`FILE_NAME`] in its data
    /// folder.
    #[must_use]
    pub fn in_own_file(data_dir: &Path) -> Self {
        Self {
            source: Source::File {
                name: FILE_NAME.to_owned(),
                path: data_dir.join(FILE_NAME),
                nodes: Vec::new(),
            },
            before: None,
        }
    }
}

/// A text with rules, for whoever has to find a line in it.
enum Lines<'t> {
    /// All of it is the file with this name.
    File(&'t str),
    /// It comes from several places.
    Parts(&'t Text),
}

impl Lines<'_> {
    /// `what` there is to say about a line, with the place of that in front.
    fn say(&self, line: usize, what: &str) -> String {
        match self {
            Self::File(name) => format!("{name}, line {line}{what}"),
            Self::Parts(text) => format!("{}{}", text.place(line), text.hide(what)),
        }
    }

    fn problem(&self, problem: &Problem) -> String {
        let kind = &problem.kind;
        let what = problem
            .rule
            .as_ref()
            .map_or_else(|| format!(": {kind}"), |rule| format!(", {rule}: {kind}"));
        self.say(problem.line, &what)
    }

    /// The lines about a field that changes nothing.
    fn note(&self, note: &Note) -> Vec<String> {
        match self {
            Self::File(name) => vec![format!("{name}: {note}")],
            Self::Parts(_) => {
                let what = format!(": `{}` of {} has no effect here", note.field, note.part);
                let lines = note.lines.iter();
                lines.map(|line| self.say(*line, &what)).collect()
            }
        }
    }

    /// A line for each of `missing`, and one about those that are too many.
    fn all_missing(&self, missing: &[Missing]) -> Vec<String> {
        let mut said: Vec<String> = missing
            .iter()
            .take(MOST_MISSING)
            .map(|missing| {
                let (line, what) = missing.line_and_rest();
                self.say(line, &what)
            })
            .collect();
        let more = missing.len().saturating_sub(MOST_MISSING);
        if more > 0 {
            let of = match self {
                Self::File(name) => format!("{name}: "),
                Self::Parts(_) => String::new(),
            };
            said.push(format!("{of}{more} more like these are left out here"));
        }
        said
    }
}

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
    OtherEncoding { line: usize },
    /// Everything in the text that a person has to change.
    Problems(Vec<Problem>),
    /// The home does not take the rule that begins in this line.
    Refused { line: usize, reason: Refused },
}

impl RulesError {
    /// What a person reads, a line for each thing. `lines` leads to the places in
    /// the text.
    fn told(&self, lines: &Lines<'_>) -> Vec<String> {
        vec![match self {
            Self::Missing { path } => format!("there is no file `{}`", path.display()),
            Self::NoFile { path } => format!(
                "`{}` is not a file — move it away, and write the rules of your home in a file \
                 with this name",
                path.display()
            ),
            Self::Closed { path } => format!(
                "`{}` is closed to the user your home runs as — `sudo chmod a+r {}` opens it",
                path.display(),
                typed(path)
            ),
            Self::Unreadable { path, reason } => format!(
                "`{}` cannot be read ({reason}) — make it readable for cave-home",
                path.display()
            ),
            Self::OtherEncoding { line } => lines.say(
                *line,
                ": this text is not in UTF-8 — open the file in an editor and save it with the \
                 encoding UTF-8",
            ),
            Self::Problems(problems) => {
                return problems.iter().map(|one| lines.problem(one)).collect();
            }
            Self::Refused { line, reason } => lines.say(*line, &format!(": {reason}")),
        }]
    }
}

/// `command` for the person who reads the log. When that is not a terminal, the
/// system has started the home, as a user of its own, and its files are closed
/// to the person.
pub(crate) fn by_hand(command: &str) -> String {
    by_hand_in(io::stdout().is_terminal(), command)
}

fn by_hand_in(is_a_terminal: bool, command: &str) -> String {
    let sudo = if is_a_terminal { "" } else { "sudo " };
    format!("`{sudo}{command}`")
}

/// `path` as it is typed in a command: in quotes if it has more than letters,
/// digits and what is as harmless in there.
pub(crate) fn typed(path: &Path) -> String {
    let path = path.display().to_string();
    let is_harmless = |c: char| c.is_alphanumeric() || "/._-".contains(c);
    if path.chars().all(is_harmless) {
        path
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

/// The rules that the home follows.
struct Followed {
    /// What there is to say about them, a line for each thing.
    about: Vec<String>,
    /// How many of them are turned on, and how many are not.
    on: usize,
    off: usize,
}

/// Have `home` follow the rules in [`FILE_NAME`] in `data_dir`, or those from
/// before if there is a mistake in it: [`follow_those`] for a home without
/// settings.
pub fn follow<L: FnMut(&str)>(home: &Home, data_dir: &Path, log: L) {
    let _ = follow_those(home, data_dir, Rules::in_own_file(data_dir), log);
}

/// Have `home` follow `rules`, or those from before if there is a mistake in them.
///
/// `log` is told about it: first what there is to say about the files, and in the
/// last line which rules the home follows. Returns the sections with rules that
/// are to be kept, if they stand in sections.
pub fn follow_those<L: FnMut(&str)>(
    home: &Home,
    data_dir: &Path,
    rules: Rules,
    mut log: L,
) -> Vec<(String, Node)> {
    let Rules { source, before } = rules;
    let copy = data_dir.join(COPY_NAME);
    // Why not these, the file that a person corrects then, and how.
    let (told, to_correct, what_to_do) = match source {
        Source::File { name, path, nodes } => match follow_file(home, &name, &path) {
            Ok((text, followed)) => {
                for line in &followed.about {
                    log(line);
                }
                let kept = if followed.on + followed.off > 0 {
                    keep(data_dir, COPY_NAME, &text)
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
                log(&verdict(&path, &followed, Some(&copy)));
                return nodes;
            }
            Err(RulesError::Missing { path }) => {
                log(&if is_there(&copy) {
                    format!(
                        "your home follows no rules: there is no file {} — {}",
                        path.display(),
                        back_from(&copy, &path)
                    )
                } else {
                    format!(
                        "your home follows no rules yet: it looks for them in {}",
                        path.display()
                    )
                });
                return nodes;
            }
            Err(error) => {
                let command = format!("cave-home check-automations {}", typed(&path));
                let what_to_do = format!(
                    "correct it, check it with {}, and start your home again",
                    by_hand(&command)
                );
                (error.told(&Lines::File(&name)), path, what_to_do)
            }
        },
        Source::Sections {
            path,
            to_correct,
            what_to_do,
            now,
            nodes,
        } => {
            let followed = now.as_ref().map(|text| follow_text(home, text));
            match followed {
                Some(Ok(followed)) => {
                    for line in &followed.about {
                        log(line);
                    }
                    log(&verdict(&path, &followed, None));
                    return nodes;
                }
                Some(Err(told)) => (told, to_correct, what_to_do),
                None => (Vec::new(), to_correct, what_to_do),
            }
        }
    };
    for line in &told {
        log(line);
    }
    let (instead, nodes) = instead_of_them(home, &copy, before, &mut log);
    log(&format!(
        "your home follows {instead} until {} is all right — {what_to_do}",
        to_correct.display()
    ));
    nodes
}

/// Have `home` follow the rules it had before, and say which these are: those
/// from the sections, which may be none, or else those in `copy`. `log` hears why,
/// if they cannot be used. Returns the sections that are to be kept.
fn instead_of_them<L: FnMut(&str)>(
    home: &Home,
    copy: &Path,
    before: Option<Before>,
    log: &mut L,
) -> (String, Vec<(String, Node)>) {
    let kept_in = |on: usize, copy: &Path| {
        format!(
            "the {} it had before, kept in {},",
            count(on),
            copy.display()
        )
    };
    let mut in_vain = |reason: Option<String>| {
        // One line is enough: the file is the home's own, and nobody is to
        // correct it.
        if let Some(reason) = reason {
            log(&format!(
                "your home cannot go back to the rules it had before: {reason}"
            ));
        }
    };
    let none = || "no rules".to_owned();
    let mut nodes = Vec::new();
    match before {
        None => {}
        Some(Before {
            text: None,
            nodes: of_file,
            ..
        }) => nodes = of_file,
        Some(Before {
            copy,
            text: Some(text),
            nodes,
        }) => match follow_text(home, &text) {
            Ok(Followed { on: 0, .. }) => return (none(), nodes),
            Ok(Followed { on, .. }) => return (kept_in(on, &copy), nodes),
            Err(told) => in_vain(told.into_iter().next()),
        },
    }
    match follow_file(home, COPY_NAME, copy) {
        Ok((_, Followed { on: on @ 1.., .. })) => return (kept_in(on, copy), nodes),
        Ok(_) | Err(RulesError::Missing { .. }) => {}
        Err(error) => in_vain(error.told(&Lines::File(COPY_NAME)).into_iter().next()),
    }
    (none(), nodes)
}

/// Give `log` a line for each rule of `home` that is in the middle of its steps.
///
/// It ends there with the home, and does not go on after the next start: one that
/// has opened a door and was to close it later leaves it open.
pub fn say_what_ends<L: FnMut(&str)>(home: &Home, mut log: L) {
    for rule in home.states().all(Some("automation")) {
        let runs = rule.attributes.get("current");
        if runs.and_then(serde_json::Value::as_u64) > Some(0) {
            log(&format!(
                "the rule \"{}\" ends in the middle of its steps, because your home stops: look \
                 whether it has left something open or on",
                one_line(&rule.name(), 100)
            ));
        }
    }
}

/// What `cave-home check-automations` says about the file at `path`, for a home
/// that goes by `clock`. `is_read` is whether that home reads it.
///
/// The file is read as [`follow`] reads it, an engine is asked as the one of a
/// home is, and nothing is changed, so a home can be running meanwhile. What
/// that home does not have is not known here.
///
/// # Errors
/// What it says about a file whose rules the home would not follow, or that has
/// one that would do nothing.
pub fn check(path: &Path, clock: &Clock, is_read: bool) -> Result<String, String> {
    let name = path.file_name().map_or(path, Path::new).display();
    let name = name.to_string();
    let lines = Lines::File(&name);
    let read = read(path).and_then(|(_, file)| {
        would_be_taken(&file.rules, clock)?;
        Ok(file)
    });
    let file = read.map_err(|error| match error {
        RulesError::Missing { .. } => error.told(&lines).join("\n"),
        // Whoever asks is somebody else than the home.
        RulesError::Closed { path } => format!(
            "the rules in `{}` are for the user your home runs as: put `sudo` in front of this \
             command",
            path.display()
        ),
        error => format!(
            "{}\nyour home would follow none of the rules in {}",
            error.told(&lines).join("\n"),
            path.display()
        ),
    })?;
    let (mut said, in_vain) = about(&file, &lines);
    let (on, off) = on_and_off(&file.rules);
    if in_vain {
        said.push(format!(
            "your home would follow {} from {}, and part of that would do nothing",
            count(on),
            path.display()
        ));
        return Err(said.join("\n"));
    }
    let more = if off > 0 {
        format!(", and {}", turned_off(off))
    } else {
        String::new()
    };
    let when = if is_read {
        "Your home reads the file when it starts."
    } else {
        "Your home does not read the file: `automation` in configuration.yaml says which rules it \
         follows."
    };
    said.push(format!(
        "{} is all right: {}{more}. {when}",
        path.display(),
        count(on)
    ));
    Ok(said.join("\n"))
}

/// What `cave-home check-config` says about `rules`, for a home that goes by
/// `clock`: a line for each thing, and then how many there are. That they would
/// not be followed as they stand there is the error.
pub fn look(rules: &Rules, clock: &Clock) -> (Vec<String>, Result<String, String>) {
    let of_nobody = || "your home would follow none of these rules".to_owned();
    let (found, lines) = match &rules.source {
        Source::File { name, path, .. } => {
            (read(path).map(|(_, file)| file), Lines::File(name.as_str()))
        }
        Source::Sections { now: None, .. } => return (Vec::new(), Err(of_nobody())),
        Source::Sections {
            now: Some(text), ..
        } => (
            rules::from_text(text.as_str()).map_err(RulesError::Problems),
            Lines::Parts(text),
        ),
    };
    let taken = found.and_then(|file| {
        would_be_taken(&file.rules, clock)?;
        Ok(file)
    });
    let file = match taken {
        Ok(file) => file,
        Err(RulesError::Missing { .. }) => return (Vec::new(), Ok(count(0))),
        Err(error) => return (error.told(&lines), Err(of_nobody())),
    };
    let (about, in_vain) = about(&file, &lines);
    let (on, _) = on_and_off(&file.rules);
    let verdict = if in_vain {
        Err(format!(
            "your home would follow {}, and part of that would do nothing",
            count(on)
        ))
    } else {
        Ok(count(on))
    };
    (about, verdict)
}

/// What there is to say about the rules in `file` whatever a home has, and whether
/// part of them does nothing.
fn about(file: &RuleFile, lines: &Lines<'_>) -> (Vec<String>, bool) {
    let mut about: Vec<String> = Vec::new();
    for note in &file.notes {
        about.extend(lines.note(note));
    }
    let in_vain = missing::in_every_home(&file.rules);
    about.extend(lines.all_missing(&in_vain));
    (about, !in_vain.is_empty())
}

/// Have `home` follow the rules in the file at `path`, which is called `name`.
/// Returns its text as well.
fn follow_file(home: &Home, name: &str, path: &Path) -> Result<(String, Followed), RulesError> {
    let (text, file) = read(path)?;
    let followed = follow_rules(home, &file, &Lines::File(name))?;
    Ok((text, followed))
}

/// Have `home` follow the rules in `text`. The error is everything that is wrong
/// with them, a line for each.
fn follow_text(home: &Home, text: &Text) -> Result<Followed, Vec<String>> {
    let lines = Lines::Parts(text);
    let file = rules::from_text(text.as_str()).map_err(RulesError::Problems);
    let followed = file.and_then(|file| follow_rules(home, &file, &lines));
    followed.map_err(|error| error.told(&lines))
}

fn follow_rules(home: &Home, file: &RuleFile, lines: &Lines<'_>) -> Result<Followed, RulesError> {
    let (on, off) = on_and_off(&file.rules);
    add(home, file.rules.clone())?;
    // Behind that, because a rule can name another one of the file.
    let missing = missing::in_home(home, &file.rules);
    let mut about = Vec::new();
    for note in &file.notes {
        about.extend(lines.note(note));
    }
    about.extend(lines.all_missing(&missing));
    Ok(Followed { about, on, off })
}

/// The text in the file at `path`, and what the reader makes of it.
fn read(path: &Path) -> Result<(String, RuleFile), RulesError> {
    let text = text_in(path)?;
    let file = rules::from_text(&text).map_err(RulesError::Problems)?;
    Ok((text, file))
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
        return Err(RulesError::Problems(vec![problem]));
    }
    String::from_utf8(content).map_err(|error| {
        let readable = &error.as_bytes()[..error.utf8_error().valid_up_to()];
        let line = readable.split(|byte| *byte == b'\n').count();
        RulesError::OtherEncoding { line }
    })
}

/// Have `home` follow all of `rules`, or none of them if there is one that it
/// refuses.
fn add(home: &Home, rules: Vec<Rule>) -> Result<(), RulesError> {
    let automations = home.automations();
    let mut added: Vec<String> = Vec::new();
    for Rule { config, line, .. } in rules {
        let id = config.id.clone();
        if let Err(reason) = automations.add(config) {
            for id in &added {
                let _ = automations.remove(id);
            }
            return Err(RulesError::Refused { line, reason });
        }
        added.push(id);
    }
    Ok(())
}

/// Whether [`add`] would have a home follow `rules` that goes by `clock`. The
/// engine that is asked has no home: it knows no devices, its clock does not run,
/// and it ends here.
fn would_be_taken(rules: &[Rule], clock: &Clock) -> Result<(), RulesError> {
    let refused = |line: usize, reason: String| RulesError::Refused {
        line,
        reason: Refused::Automation(reason),
    };
    // A rule by the clock waits in a runtime for its time.
    let runtime = Builder::new_current_thread().enable_time().build();
    let runtime = runtime.map_err(|error| refused(1, error.to_string()))?;
    let _entered = runtime.enter();
    let bus: Arc<dyn EventBus> = Arc::new(InMemoryEventBus::new());
    let engine = AutomationEngine::new(
        Arc::new(StateMachine::with_clock(bus.clone(), clock.clone())),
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

/// Which rules of the file at `path` the home follows. `copy` is where those from
/// before may be, if they were in a file of their own.
fn verdict(path: &Path, followed: &Followed, copy: Option<&Path>) -> String {
    let copy = copy.filter(|copy| is_there(copy));
    let back = copy.map(|copy| back_from(copy, path));
    let path = path.display();
    match (followed.on, followed.off) {
        (0, 0) => {
            let back = back.map_or_else(String::new, |back| format!(" — {back}"));
            format!("your home follows no rules: there are none in {path}{back}")
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use cave_home_automation::automation::Trigger;
    use cave_home_hub::service::{EntityService, Whom};
    use cave_home_hub::{HomeConfig, SupportsResponse};
    use std::future::ready;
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
        let mut rules = three_rules()?;
        rules[1].config.triggers = vec![Trigger::Homeassistant {
            event: "start".to_owned(),
        }];
        let refused = add(&place.home, rules).err();
        let refused = refused.ok_or("the home took every rule")?;
        let refused = refused.told(&Lines::File("automations.yaml")).join("\n");
        assert!(
            refused.starts_with("automations.yaml, line 5: "),
            "{refused}"
        );
        assert!(refused.contains("`homeassistant`"), "{refused}");
        assert_eq!(place.followed(), [""; 0]);

        assert!(add(&place.home, three_rules()?).is_ok());
        assert_eq!(place.followed(), ["morning", "night", "noon"]);
        Ok(())
    }

    /// The program is newer and the file is not. What was all right goes on: the copy has
    /// the same text, so there is nothing that the home could go back to.
    #[test]
    fn rules_go_on_when_the_program_is_newer() -> TestResult {
        let place = Place::new()?;
        let text = r#"
- id: bath
  triggers: { trigger: state, entity_id: switch.window, to: "on" }
  conditions:
    - condition: state
      entity_id: climate.bath
      attribute: hvac_action
      state: heating
      for: "00:10:00"
  actions: { action: light.turn_on, target: { entity_id: light.bed } }
- id: water
  triggers: { trigger: state, entity_id: binary_sensor.water, to: "on" }
  actions: { action: valve.close_valve, target: { entity_id: valve.main } }
"#;
        for name in [FILE_NAME, COPY_NAME] {
            fs::write(place.folder.join(name), text)?;
        }
        let mut said = Vec::new();
        follow(&place.home, &place.folder, |line| {
            said.push(line.to_owned());
        });
        assert_eq!(place.followed(), ["bath", "water"], "{said:#?}");
        Ok(())
    }

    /// A rule that has no place for the answer ends there each time. One that keeps it
    /// goes on.
    #[test]
    fn an_action_that_only_answers_is_said_at_the_start() -> TestResult {
        let place = Place::new()?;
        let lamps = Whom::Domain("light");
        let offer = |name, answers| {
            let service = EntityService::new("light", name, lamps, |_| Ok(()));
            let service = service.answers(answers);
            place.home.add_service(service, |_, ()| ready(Ok(None)))
        };
        let _hours = offer("hours", SupportsResponse::Only)?;
        let _keep = offer("keep", SupportsResponse::Optional)?;
        let text = r#"
- triggers: { trigger: time, at: "07:00:00" }
  actions:
    - { action: light.keep, target: { entity_id: none } }
    - { action: light.hours, target: { entity_id: none } }
- triggers: { trigger: time, at: "08:00:00" }
  actions:
    - { action: light.hours, target: { entity_id: none }, response_variable: hours }
"#;
        fs::write(place.folder.join(FILE_NAME), text)?;
        let mut said = Vec::new();
        follow(&place.home, &place.folder, |line| {
            said.push(line.to_owned());
        });
        let hours = "automations.yaml, line 2, rule 1: `light.hours` only gives an answer, and \
                     the rule stops at that step unless a `response_variable` keeps it";
        assert_eq!(said.first().map(String::as_str), Some(hours), "{said:#?}");
        assert_eq!(said.len(), 2, "{said:#?}");
        Ok(())
    }

    /// With the lamps of the hall goes the rule that would put them on again. It is in
    /// no room, and is told of none.
    #[test]
    fn a_rule_that_goes_off_with_a_room_is_no_mistake() -> TestResult {
        let place = Place::new()?;
        place.home.areas().create("Hall")?;
        let text = r#"
- alias: Hall
  triggers: { trigger: time, at: "07:00:00" }
  actions: [ { action: light.turn_on, target: { area_id: hall } } ]
- alias: Bed
  triggers: { trigger: time, at: "23:00:00" }
  actions:
    - { action: homeassistant.turn_off, target: { entity_id: automation.hall, area_id: hall } }
"#;
        fs::write(place.folder.join(FILE_NAME), text)?;
        let mut said = Vec::new();
        follow(&place.home, &place.folder, |line| {
            said.push(line.to_owned());
        });
        let stops = said
            .iter()
            .filter(|line| line.contains("stops at that step"));
        assert_eq!(stops.count(), 0, "{said:#?}");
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
                about: Vec::new(),
                on,
                off,
            };
            let said = verdict(path, &followed, Some(Path::new("/dev/null/copy")));
            assert_eq!(said, format!("your home follows {expected}"));
        }
    }
}
