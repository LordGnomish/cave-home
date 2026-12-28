// SPDX-License-Identifier: Apache-2.0
//! `script`: steps that are run when somebody asks for them
//! (`components/script/__init__.py` and the class `Script` in
//! `helpers/script.py`).
//!
//! The steps are run by cave-home-automation. Here is decided how often a
//! script runs at the same time, and who waits for whom.

use crate::config::{Thing, named};
use crate::kinds::{
    Act, Data, Done, Form, Helper, Kind, Saved, Settings as Any, data, given, service,
};
use crate::problem::Findings;
use crate::reader::Block;
use crate::steps;
use crate::when::{Now, iso};
use crate::yaml::Node;
use cave_home_automation::script::Script as Steps;
use cave_home_hub::Attributes;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::AbortHandle;

pub const DOMAIN: &str = "script";

pub const KIND: Kind = Kind {
    domain: DOMAIN,
    form: Form::Own(read),
    services: &[
        service!("turn_on", ["variables"], variables),
        service!("turn_off", ["variables"], variables),
        service!("toggle", ["variables"], variables),
    ],
};

/// A script cannot have the name of a service that is for all scripts.
const TAKEN: [&str; 4] = ["reload", "toggle", "turn_off", "turn_on"];

/// The service of one script: `script.good_night`.
pub const BY_NAME: &str = "by_name";

fn variables(given_data: &Data) -> Result<Data, String> {
    let variables = given(given_data, "variables", "names with values", |value| {
        value.as_object().cloned()
    })?;
    values(&variables.unwrap_or_default())?;
    Ok(data([]))
}

/// Whether a script can do something with `values`.
pub fn values(values: &Data) -> Result<(), String> {
    let first = values.keys().next();
    first.map_or(Ok(()), |name| {
        Err(format!(
            "cannot be given `{name}`: the steps of a script cannot use values yet"
        ))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Single,
    Restart,
    Queued,
    Parallel,
}

const MODES: [(&str, Mode); 4] = [
    ("single", Mode::Single),
    ("restart", Mode::Restart),
    ("queued", Mode::Queued),
    ("parallel", Mode::Parallel),
];

#[derive(Debug, Clone)]
pub struct Settings {
    steps: Arc<Steps>,
    mode: Mode,
    max: usize,
    /// Whether the log says that it runs too often.
    is_silent: bool,
    /// All that is written about it, to tell whether that has changed.
    written: Value,
}

impl PartialEq for Settings {
    fn eq(&self, other: &Self) -> bool {
        self.written == other.written
    }
}

fn read(node: &Node, found: &mut Findings) -> Vec<(usize, Thing)> {
    named(node, DOMAIN, found, read_script)
}

fn read_script(key: &str, node: &Node, found: &mut Findings) -> Option<Thing> {
    let before = found.problems.len();
    let known = [
        "alias",
        "description",
        "icon",
        "sequence",
        "mode",
        "max",
        "max_exceeded",
        "fields",
        "variables",
        "trace",
        "use_blueprint",
    ];
    let block = Block::of(node, "a script", &known, found)?;
    for (name, what) in [
        ("use_blueprint", "a blueprint"),
        ("variables", "`variables` of a script"),
    ] {
        if let Some((line, _)) = block.get(name) {
            let what = format!("{what} cannot be used yet; write the values into the steps");
            found.tell(line, what);
        }
    }
    if TAKEN.contains(&key) {
        let what = format!("a script cannot be called `{key}`, which is a service of all scripts");
        found.tell(block.line, what);
    }
    let alias = block.text("alias", found);
    let icon = block.icon(found);
    // For people who read the file.
    block.text("description", found);
    if let Some((_, fields)) = block.get("fields") {
        read_fields(fields, found);
    }
    let modes = MODES.map(|(name, _)| name);
    let mode = block.one_of("mode", &modes, found).unwrap_or("single");
    let max = block
        .whole("max", (2, i64::from(u16::MAX)), found)
        .unwrap_or(10);
    let exceeded = "`silent`, or how loud the log says it: `warning` say";
    let is_silent = block.read("max_exceeded", exceeded, found, |value| {
        let loud = value.as_str()?.to_uppercase();
        let levels = [
            "SILENT", "NOTSET", "DEBUG", "INFO", "WARNING", "WARN", "ERROR", "FATAL", "CRITICAL",
        ];
        levels.contains(&loud.as_str()).then_some(loud == "SILENT")
    });
    let steps = match block.get("sequence") {
        Some((_, sequence)) => steps::read(sequence, found),
        None if block.get("use_blueprint").is_none() => {
            block.needs("sequence", found);
            None
        }
        None => None,
    };
    if found.problems.len() > before {
        return None;
    }
    let name = alias.unwrap_or_else(|| key.to_owned());
    let mode = MODES.iter().find(|(known, _)| *known == mode)?.1;
    Some(Thing {
        domain: DOMAIN,
        key: key.to_owned(),
        object_id: key.to_owned(),
        settings: Any::Script(Settings {
            steps: Arc::new(Steps::new(name.clone(), steps?)),
            mode,
            max: usize::try_from(max).ok()?,
            is_silent: is_silent.unwrap_or(false),
            written: node.json(),
        }),
        name: Some(name),
        icon,
        is_made: false,
    })
}

/// What `fields` says about the values of a script is for whoever shows a form
/// for them. It is looked at so that a slip is found.
fn read_fields(node: &Node, found: &mut Findings) {
    let known = [
        "name",
        "description",
        "advanced",
        "required",
        "example",
        "default",
        "selector",
    ];
    if let crate::yaml::Value::Fields(fields) = &node.value {
        for field in fields {
            if let Some(block) = Block::of(&field.value, "a value of a script", &known, found) {
                block.yes_or_no("advanced", found);
                block.yes_or_no("required", found);
            }
        }
    } else {
        let what = "`fields` has the names of values, each with what there is to say about it";
        found.tell(node.line, what);
    }
}

/// How often scripts can begin one another within [`HURRY`]. Whoever does that
/// more often does it without a wait, and would never come to an end.
const MOST_IN_A_HURRY: u32 = 100;
const HURRY: Duration = Duration::from_secs(5);

/// A run, for the calls that come from it.
#[derive(Debug)]
pub struct Caller {
    /// The key of the script.
    script: String,
    /// Set when the run has ended.
    is_over: AtomicBool,
    /// The run that waits for this one, if one does.
    waits: Option<Arc<Self>>,
    /// How many runs have begun one another, and since when by the time the
    /// clock runs.
    hurry: (u32, Duration),
}

impl Caller {
    /// Whether this run has ended, or one that waits for it.
    pub fn is_over(&self) -> bool {
        self.is_over.load(Ordering::SeqCst) || self.waits.as_ref().is_some_and(|c| c.is_over())
    }

    /// Whether this is a run of `script`, or one of those that wait for it is.
    fn comes_from(&self, script: &str) -> bool {
        self.script == script || self.waits.as_ref().is_some_and(|c| c.comes_from(script))
    }
}

/// One of the runs of a script, before its first step.
pub struct Run {
    pub number: u64,
    pub steps: Arc<Steps>,
    /// Those that have to be over before it begins.
    pub before: Vec<watch::Receiver<()>>,
    /// Goes when it is over.
    pub over: watch::Sender<()>,
    /// Whether somebody waits for its end.
    pub is_waited_for: bool,
    /// It, for the calls it makes.
    pub itself: Arc<Caller>,
}

impl std::fmt::Debug for Run {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Run({} of {})", self.number, self.steps.name)
    }
}

/// A run that has begun, or waits for others.
struct Begun {
    number: u64,
    itself: Arc<Caller>,
    over: watch::Receiver<()>,
    task: Option<AbortHandle>,
}

impl Drop for Begun {
    fn drop(&mut self) {
        self.itself.is_over.store(true, Ordering::SeqCst);
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

pub struct Script {
    key: String,
    settings: Settings,
    runs: Vec<Begun>,
    number: u64,
    last_triggered: Option<String>,
}

impl Script {
    pub const fn new(key: String, settings: Settings) -> Self {
        Self {
            key,
            settings,
            runs: Vec::new(),
            number: 0,
            last_triggered: None,
        }
    }

    /// End all runs. One that is in the middle of a step comes to its next wait
    /// all the same, so whoever goes by the end waits for what this returns.
    fn end_runs(&mut self) -> Vec<watch::Receiver<()>> {
        let runs = std::mem::take(&mut self.runs);
        runs.iter().map(|run| run.over.clone()).collect()
    }

    /// Begin a run, if the mode has room for one. `caller` is the run that asks
    /// for it, if one does.
    fn run(&mut self, caller: Option<&Arc<Caller>>, is_waited_for: bool, now: &Now) -> Done {
        let Settings {
            mode,
            max,
            is_silent,
            ..
        } = self.settings;
        let name = &self.settings.steps.name;
        // As in Home Assistant this is said in any case.
        let told = data([("name", json!(name)), ("item_id", json!(self.key))]);
        let events = vec![("script_started", told)];
        let refused = Done {
            events,
            ..Done::default()
        };
        let is_full = match mode {
            Mode::Single => !self.runs.is_empty(),
            Mode::Restart => false,
            Mode::Queued | Mode::Parallel => self.runs.len() >= max,
        };
        if is_full {
            if !is_silent {
                tracing::warn!(
                    target: "cave_home_helpers",
                    "the script `{name}` runs already, and does not run once more"
                );
            }
            return refused;
        }
        // It would wait for its own end, or end itself.
        let is_itself = caller.is_some_and(|caller| caller.comes_from(&self.key));
        if is_waited_for && is_itself && matches!(mode, Mode::Restart | Mode::Queued) {
            tracing::warn!(
                target: "cave_home_helpers",
                "the script `{name}` asks for itself while it runs, and does not run once more"
            );
            return refused;
        }
        let hurry = caller.map(|caller| caller.hurry);
        let hurry = hurry.filter(|(_, since)| now.running.saturating_sub(*since) < HURRY);
        let (count, since) = hurry.map_or((0, now.running), |(count, since)| (count + 1, since));
        if count >= MOST_IN_A_HURRY {
            tracing::error!(
                target: "cave_home_helpers",
                "the script `{name}` was begun by scripts {MOST_IN_A_HURRY} times in a row without \
                 a wait, and ends here; put a delay between"
            );
            return refused;
        }
        self.number += 1;
        let before = match mode {
            Mode::Queued => self.runs.iter().map(|run| run.over.clone()).collect(),
            Mode::Restart => self.end_runs(),
            _ => Vec::new(),
        };
        let (over, ends) = watch::channel(());
        let itself = Arc::new(Caller {
            script: self.key.clone(),
            is_over: AtomicBool::new(false),
            waits: caller.filter(|_| is_waited_for).cloned(),
            hurry: (count, since),
        });
        self.runs.push(Begun {
            number: self.number,
            itself: itself.clone(),
            over: ends,
            task: None,
        });
        self.last_triggered = Some(iso(now.moment));
        Done {
            write: true,
            act: Some(Act::Run(Run {
                number: self.number,
                steps: self.settings.steps.clone(),
                before,
                over,
                is_waited_for,
                itself,
            })),
            ..refused
        }
    }
}

impl Helper for Script {
    fn shown(&self) -> Saved {
        let mode = self.settings.mode;
        let name = MODES.iter().find(|(_, known)| *known == mode);
        let mut attributes = Attributes::from([
            ("last_triggered".to_owned(), json!(self.last_triggered)),
            ("mode".to_owned(), json!(name.map(|(name, _)| name))),
            ("current".to_owned(), json!(self.runs.len())),
        ]);
        if matches!(mode, Mode::Queued | Mode::Parallel) {
            attributes.insert("max".to_owned(), json!(self.settings.max));
        }
        Saved {
            state: if self.runs.is_empty() { "off" } else { "on" }.to_owned(),
            attributes,
        }
    }

    fn begin(&mut self, saved: Option<&Saved>, _now: &Now) -> Done {
        let last = saved.and_then(|saved| saved.attributes.get("last_triggered"));
        self.last_triggered = last.and_then(Value::as_str).map(str::to_owned);
        Done::written()
    }

    /// Other steps are another script, so what runs of the old one ends.
    fn change(&mut self, settings: &Any, _now: &Now) -> Done {
        if let Any::Script(settings) = settings {
            self.settings = settings.clone();
        }
        self.runs.clear();
        Done::written()
    }

    fn serve(&mut self, service: &str, _data: &Data, now: &Now) -> Result<Done, String> {
        self.serve_for(None, service, now)
    }

    fn serve_for(
        &mut self,
        caller: Option<&Arc<Caller>>,
        service: &str,
        now: &Now,
    ) -> Result<Done, String> {
        // One ends with the run that waits for it, also before anybody has had
        // the time to say so.
        let before = self.runs.len();
        self.runs.retain(|run| !run.itself.is_over());
        let has_ended = self.runs.len() < before;
        let is_on = !self.runs.is_empty();
        let mut done = match service {
            BY_NAME => self.run(caller, true, now),
            "turn_off" | "toggle" if is_on => Done {
                write: true,
                act: Some(Act::Wait(self.end_runs())),
                ..Done::default()
            },
            "turn_off" => Done::default(),
            _ => self.run(caller, false, now),
        };
        done.write |= has_ended;
        Ok(done)
    }

    fn started(&mut self, number: u64, task: AbortHandle) -> bool {
        let run = self.runs.iter_mut().find(|run| run.number == number);
        run.map(|run| run.task = Some(task)).is_some()
    }

    fn ended(&mut self, number: u64) -> Done {
        let before = self.runs.len();
        self.runs.retain(|run| run.number != number);
        Done {
            write: self.runs.len() < before,
            ..Done::default()
        }
    }

    fn end(&mut self) {
        self.runs.clear();
    }
}
