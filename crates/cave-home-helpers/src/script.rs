// SPDX-License-Identifier: Apache-2.0
//! `script`: steps that are run when somebody asks for them
//! (`components/script/__init__.py` and the class `Script` in
//! `helpers/script.py`, release 2026.5.2).
//!
//! The steps are run by cave-home-automation. Here is decided how often a
//! script runs at the same time, and who waits for whom.

use crate::config::{Thing, named};
use crate::kinds::{
    Act, Data, Done, Form, Helper, Kind, Saved, Service, Settings as Any, data, given, only,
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
use tokio::sync::watch;
use tokio::task::AbortHandle;

pub const DOMAIN: &str = "script";

pub const KIND: Kind = Kind {
    domain: DOMAIN,
    form: Form::Own(read),
    services: &[
        Service {
            name: "turn_on",
            check: variables,
            answers: false,
        },
        Service {
            name: "turn_off",
            check: variables,
            answers: false,
        },
        Service {
            name: "toggle",
            check: variables,
            answers: false,
        },
    ],
};

/// A script cannot have the name of a service that is for all scripts.
const TAKEN: [&str; 4] = ["reload", "toggle", "turn_off", "turn_on"];

/// The service of one script: `script.good_night`.
pub const BY_NAME: &str = "by_name";

fn variables(given_data: &Data) -> Result<Data, String> {
    only(given_data, &["variables"])?;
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
}

impl std::fmt::Debug for Run {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Run({} of {})", self.number, self.steps.name)
    }
}

/// A run that has begun, or waits for others.
struct Begun {
    number: u64,
    /// Whose call it belongs to.
    context: String,
    over: watch::Receiver<()>,
    task: Option<AbortHandle>,
}

impl Drop for Begun {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

pub struct Script {
    settings: Settings,
    runs: Vec<Begun>,
    number: u64,
    last_triggered: Option<String>,
}

impl Script {
    pub const fn new(settings: Settings) -> Self {
        Self {
            settings,
            runs: Vec::new(),
            number: 0,
            last_triggered: None,
        }
    }

    /// Whether one of the runs may be where the call `context` comes from.
    fn has_run_of(&self, context: &str) -> bool {
        self.runs.iter().any(|run| run.context == context)
    }

    /// Begin a run for the call `context`, if the mode has room for one.
    fn run(&mut self, context: &str, is_waited_for: bool, now: &Now) -> Done {
        let Settings {
            mode,
            max,
            is_silent,
            ..
        } = self.settings;
        let name = &self.settings.steps.name;
        // As in Home Assistant this is said in any case.
        let events = vec![("script_started", data([("name", json!(name))]))];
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
        let is_itself = self.has_run_of(context);
        if is_waited_for && is_itself && matches!(mode, Mode::Restart | Mode::Queued) {
            tracing::warn!(
                target: "cave_home_helpers",
                "the script `{name}` asks for itself while it runs, and does not run once more"
            );
            return refused;
        }
        let ends_caller = mode == Mode::Restart && is_itself;
        if mode == Mode::Restart {
            self.runs.clear();
        }
        self.number += 1;
        let before = match mode {
            Mode::Queued => self.runs.iter().map(|run| run.over.clone()).collect(),
            _ => Vec::new(),
        };
        let (over, is_over) = watch::channel(());
        self.runs.push(Begun {
            number: self.number,
            context: context.to_owned(),
            over: is_over,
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
            })),
            ends_caller,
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
        self.serve_for("", service, now)
    }

    fn serve_for(&mut self, context: &str, service: &str, now: &Now) -> Result<Done, String> {
        let is_on = !self.runs.is_empty();
        Ok(match service {
            BY_NAME => self.run(context, true, now),
            "turn_off" | "toggle" if is_on => {
                let ends_caller = self.has_run_of(context);
                self.runs.clear();
                Done {
                    write: true,
                    ends_caller,
                    ..Done::default()
                }
            }
            "turn_off" => Done::default(),
            _ => self.run(context, false, now),
        })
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
