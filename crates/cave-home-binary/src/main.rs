// SPDX-License-Identifier: Apache-2.0
//! cave-home unified binary entry point (Charter §5).
//!
//! Every cave-home stack on a node compiles into this one binary. This entry
//! point is intentionally thin: it parses the command line and dispatches into
//! the tested pure-logic library ([`cave_home_binary`]). `run` boots the real
//! in-process runtime (tokio + apiserver + reconcile loop, and on a hub device
//! messaging and the home core with the rules of the household) via
//! [`server::run`]; `server` is the same start, `agent` and `etcd` are the
//! other K3s-style roles. `run --plan` prints the bring-up plan and boots
//! nothing.

use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use cave_home_binary::automations;
use cave_home_binary::bootstrap::Plan;
use cave_home_binary::certificate;
use cave_home_binary::cli::{self, Command, ServeRole, SignInOrOut};
use cave_home_binary::config::{Config, ConfigLayer, Layer};
use cave_home_binary::configuration::{self, HomeSettings, Reading};
use cave_home_binary::copies;
use cave_home_binary::found;
use cave_home_binary::log;
use cave_home_binary::memory;
use cave_home_binary::names;
use cave_home_binary::options;
use cave_home_binary::orders;
use cave_home_binary::pairing::{self, Person};
use cave_home_binary::phones;
use cave_home_binary::server::{self, RuntimeConfig};
use cave_home_binary::version::BuildInfo;

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match cli::parse(&argv) {
        Ok(command) => dispatch(&command),
        Err(err) => {
            eprintln!("cave-home: {err}");
            eprintln!("Try `cave-home help`.");
            ExitCode::FAILURE
        }
    }
}

fn dispatch(command: &Command) -> ExitCode {
    match command {
        Command::Help { topic } => {
            println!("{}", cli::help_text(topic.as_deref()));
            ExitCode::SUCCESS
        }
        Command::Version => {
            println!("{}", BuildInfo::current().line());
            ExitCode::SUCCESS
        }
        Command::ConfigShow => match of_the_household() {
            Ok(cfg) => {
                println!("{}", cfg.summary());
                ExitCode::SUCCESS
            }
            Err(code) => code,
        },
        Command::Run { flags } => match resolve(Some(flags)) {
            Ok(cfg) => boot(ServeRole::Server, &cfg),
            Err(code) => code,
        },
        Command::Plan { flags } => match resolve(Some(flags)) {
            Ok(cfg) => show_plan(&cfg),
            Err(code) => code,
        },
        Command::Serve { role, flags } => match resolve(Some(flags)) {
            Ok(cfg) => boot(*role, &cfg),
            Err(code) => code,
        },
        // These look at the files of a home that may be running.
        Command::Devices { flags } => match resolve(Some(flags)) {
            Ok(cfg) => say(names::list(Path::new(&cfg.data_dir))),
            Err(code) => code,
        },
        Command::CheckAutomations { file, flags } => match resolve(Some(flags)) {
            Ok(cfg) => {
                let folder = Path::new(&cfg.data_dir);
                let file = file.as_ref().map(PathBuf::from);
                let file = file.unwrap_or_else(|| folder.join(automations::FILE_NAME));
                // A rule by the sun needs to know where the home is.
                let mut reading = Reading::of(folder);
                let clock = HomeSettings::read(&mut reading).clock();
                let is_read = reading.has_its_rules_in(&file);
                say(automations::check(&file, &clock, is_read))
            }
            Err(code) => code,
        },
        Command::CheckConfig { flags } => check_config(flags),
        Command::Certificate { language, flags } => match the_home(flags) {
            Ok(cfg) => say(certificate::explain(&cfg, *language)),
            Err(code) => code,
        },
        Command::Found { wanted, flags } => match resolve(Some(flags)) {
            Ok(cfg) => say(found::answer(Path::new(&cfg.data_dir), wanted)),
            Err(code) => code,
        },
        Command::PairHue { flags, .. }
        | Command::FindHue { flags, .. }
        | Command::ForgetHue { flags, .. } => match resolve(Some(flags)) {
            Ok(cfg) => about_bridges(command, Path::new(&cfg.data_dir)),
            Err(code) => code,
        },
        Command::UnifiPhones { flags } => unifi_phones(flags),
        Command::Vicare { what, flags } => vicare(flags, *what),
        Command::Order {
            to,
            words,
            asks,
            flags,
        } => in_the_folder(flags, |folder| give_an_order(folder, to, words, asks)),
        Command::OrderAfterAsking { to, words, flags } => {
            in_the_folder(flags, |folder| order_after_asking(folder, to, words))
        }
        Command::HistoryRemove { id, flags } => {
            in_the_folder(flags, |folder| say(memory::remove(folder, id)))
        }
        Command::HistoryRename { from, to, flags } => {
            in_the_folder(flags, |folder| say(memory::rename(folder, from, to)))
        }
        // The following surfaces are modelled in the pure-logic core but not
        // yet wired to a *running* home (they need a client to the live
        // apiserver rather than an in-process call).
        Command::Status => not_ready(
            "`status` is not ready yet: it cannot say how your home is doing, and nothing was \
             changed",
        ),
        Command::NodeList => not_ready(
            "`node list` is not ready yet: it cannot show the parts of your home, and nothing was \
             changed",
        ),
        Command::NodeJoin { .. } => not_ready(
            "`node join` is not ready yet: this part was not added to another home, and nothing \
             was changed",
        ),
        Command::Backup { flags, .. }
        | Command::BackupCheck { flags, .. }
        | Command::BackupNewKey { flags, .. }
        | Command::BackupKeep { flags, .. }
        | Command::BackupStatus { flags }
        | Command::Restore { flags, .. } => match resolve(Some(flags)) {
            Ok(cfg) => say(about_copies(command, &cfg)),
            Err(code) => code,
        },
    }
}

/// Where a new key is shown: a person sees it on a terminal, or `is_wanted`.
fn screen(out: &mut io::Stdout, is_wanted: bool) -> copies::Screen<'_> {
    let is_seen = is_wanted || out.is_terminal();
    copies::Screen { out, is_seen }
}

/// Do what `command` says about the Hue bridges of the home with its data in
/// `folder`.
fn about_bridges(command: &Command, folder: &Path) -> ExitCode {
    match command {
        Command::PairHue {
            address, ask_hue, ..
        } => pair_hue(folder, address.as_deref(), *ask_hue),
        Command::ForgetHue { bridge, .. } => {
            say(pairing::forget_hue(folder, bridge.as_deref(), &mut ask))
        }
        _ => {
            let ask_hue = matches!(command, Command::FindHue { ask_hue: true, .. });
            at_the_bridge(async |mut say| pairing::find_hue(folder, ask_hue, &mut say).await)
        }
    }
}

/// Do `work` in the data folder that `flags` lead to.
fn in_the_folder(flags: &ConfigLayer, work: impl FnOnce(&Path) -> ExitCode) -> ExitCode {
    resolve(Some(flags)).map_or_else(|code| code, |cfg| work(Path::new(&cfg.data_dir)))
}

/// Do what `command` says about the copies of the home.
fn about_copies(command: &Command, cfg: &Config) -> Result<String, String> {
    let (data_dir, home) = (Path::new(&cfg.data_dir), &cfg.node_name);
    match command {
        Command::BackupCheck { file, .. } => copies::check(file, &mut io::stdin().lock()),
        Command::BackupKeep { keep, .. } => copies::keep(data_dir, home, *keep),
        Command::BackupNewKey { print_key, .. } => {
            copies::new_key(data_dir, home, screen(&mut io::stdout(), *print_key))
        }
        Command::Restore { src, replace, .. } => {
            copies::restore(data_dir, src, *replace, &mut io::stdin().lock())
        }
        Command::Backup {
            dest, print_key, ..
        } => {
            let mut out = io::stdout();
            copies::make(
                data_dir,
                home,
                dest.as_deref(),
                screen(&mut out, *print_key),
            )
        }
        _ => copies::status(data_dir, home),
    }
}

/// End a command that cannot do its work yet with `sentence`, which says so.
/// That is a failure: what the command is for has not happened.
fn not_ready(sentence: &str) -> ExitCode {
    eprintln!("cave-home: {sentence}");
    ExitCode::FAILURE
}

/// Look for mistakes in how the home is started as a service, and in what is
/// in it. Whoever names another data folder asks about that home alone.
fn check_config(flags: &ConfigLayer) -> ExitCode {
    let is_the_service = flags.data_dir.is_none();
    let started = if is_the_service {
        of_the_household().and_then(|cfg| {
            let refused = options::refused_port(&cfg, options::first_port());
            refused.map_or(Ok(cfg), |refused| {
                eprintln!("cave-home: in {}: {refused}", options::PATH);
                Err(ExitCode::FAILURE)
            })
        })
    } else {
        resolve(Some(flags))
    };
    let folder = started
        .as_ref()
        .map_or_else(|_| resolve(Some(flags)), |cfg| Ok(cfg.clone()));
    let in_it = match folder {
        Ok(cfg) => say(configuration::check(Path::new(&cfg.data_dir))),
        Err(code) => code,
    };
    started.map_or_else(|code| code, |_| in_it)
}

/// The settings a home has as a service: those of the household in
/// [`options::PATH`], if there is that file, and the built-in ones.
fn of_the_household() -> Result<Config, ExitCode> {
    let of_the_household = options::read(Path::new(options::PATH));
    let failed = |trouble: &dyn std::fmt::Display| {
        eprintln!("cave-home: in {}: {trouble}", options::PATH);
        ExitCode::FAILURE
    };
    let Some(flags) = of_the_household.map_err(|trouble| failed(&trouble))? else {
        return resolve(None);
    };
    Config::from_layers(&[ConfigLayer::defaults(), flags]).map_err(|error| failed(&error))
}

/// The home that `flags` mean: that of the service, unless they name another one.
fn the_home(flags: &ConfigLayer) -> Result<Config, ExitCode> {
    if flags.data_dir.is_none() {
        of_the_household()
    } else {
        resolve(Some(flags))
    }
}

/// Resolve the layered config. File and environment layers are empty here (the
/// loaders are Phase 1b); CLI flags are merged on top of the built-in defaults.
fn resolve(flags: Option<&ConfigLayer>) -> Result<Config, ExitCode> {
    let empty_flags = ConfigLayer::empty(Layer::Flags);
    let flags = flags.unwrap_or(&empty_flags);
    Config::resolve_standard(
        &ConfigLayer::empty(Layer::File),
        &ConfigLayer::empty(Layer::Env),
        flags,
    )
    .map_err(|e| {
        eprintln!("cave-home: {e}");
        ExitCode::FAILURE
    })
}

/// Boot the cluster runtime in the requested K3s-style role. Builds the tokio
/// runtime, then blocks on [`server::run`] until a shutdown signal arrives.
fn boot(role: ServeRole, cfg: &Config) -> ExitCode {
    log::open(cfg.log_level);
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("cave-home: could not start the runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    let begins = match role {
        // Also what `run` prints: nothing about roles for the household.
        ServeRole::Server => "Starting your home (Ctrl-C to stop)…".to_owned(),
        ServeRole::Agent | ServeRole::Etcd => format!(
            "Starting your home as an {} node (Ctrl-C to stop)…",
            role.as_str()
        ),
    };
    // Where there is no room for it, as in a file on a full disk, this line is
    // lost like those of the log, and the home starts.
    let _ = writeln!(io::stdout(), "{begins}");
    let ended = runtime.block_on(server::run(RuntimeConfig::for_role(role, cfg)));
    log::close();
    match ended {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let _ = writeln!(io::stderr(), "cave-home: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Make a Hue bridge a part of the home, with somebody at the bridge.
fn pair_hue(folder: &Path, address: Option<&str>, ask_hue: bool) -> ExitCode {
    at_the_bridge(async |mut say| {
        if let Some(address) = address {
            return pairing::pair_hue_at(folder, address, &mut say).await;
        }
        pairing::pair_hue(folder, ask_hue, &mut Person { say, ask }).await
    })
}

/// Ask the person at the command something.
fn ask(question: &str) -> Option<String> {
    println!("{question}");
    pairing::typed()
}

/// Do something with Hue bridges, and print what comes of it. `work` is given
/// the way to tell somebody something meanwhile.
fn at_the_bridge(work: impl AsyncFnOnce(fn(&str)) -> Result<String, String>) -> ExitCode {
    match tokio::runtime::Runtime::new() {
        Ok(runtime) => say(runtime.block_on(work(|words| println!("{words}")))),
        Err(error) => say(Err(format!("cave-home cannot ask the bridge: {error}"))),
    }
}

/// Give the home an order that cannot be taken back. It says first what that
/// means, and somebody has to agree.
fn order_after_asking(folder: &Path, to: &str, words: &[String]) -> ExitCode {
    let give = |words: &[String]| orders::give(folder, to, words, |line| println!("{line}"));
    match give(words) {
        Ok(said) => println!("{said}"),
        Err(why) => return say(Err(why)),
    }
    let answer = ask("Go on? Type `yes` or `no`:").unwrap_or_default();
    if !cli::agrees(&answer) {
        return say(Err("Nothing has been changed.".to_owned()));
    }
    let agreed = [words, &[cli::AGREED.to_owned()]].concat();
    say(give(&agreed))
}

/// Ask the `UniFi` console of the home which phones there are.
fn unifi_phones(flags: &ConfigLayer) -> ExitCode {
    let cfg = match resolve(Some(flags)) {
        Ok(cfg) => cfg,
        Err(code) => return code,
    };
    match tokio::runtime::Runtime::new() {
        Ok(runtime) => say(runtime.block_on(phones::list(Path::new(&cfg.data_dir)))),
        Err(error) => say(Err(format!("cave-home cannot ask the console: {error}"))),
    }
}

/// Sign in with the maker of the heat pump, with somebody at a browser, or out.
fn vicare(flags: &ConfigLayer, what: SignInOrOut) -> ExitCode {
    let cfg = match resolve(Some(flags)) {
        Ok(cfg) => cfg,
        Err(code) => return code,
    };
    let folder = Path::new(&cfg.data_dir);
    if what == SignInOrOut::Out {
        return say(pairing::sign_out_vicare(folder));
    }
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => return say(Err(format!("cave-home cannot ask the maker: {error}"))),
    };
    let ask = |what: &str| println!("{what}");
    let typed = pairing::typed_at(io::stdin());
    say(runtime.block_on(pairing::sign_in_vicare(folder, ask, typed)))
}

/// Tell a part of the home that runs to do something, with what a person
/// answers to the questions in `asks`, and print what it says to that.
fn give_an_order(folder: &Path, to: &str, words: &[String], asks: &[&str]) -> ExitCode {
    // Nobody answers something for a home that is not there.
    if let Some(Err(why)) = asks.first().map(|_| orders::is_there(folder)) {
        return say(Err(why));
    }
    let answers = asks.iter().map(|question| ask_for(question));
    let answers: Result<Vec<String>, String> = answers.collect();
    let line = |line: &str| println!("{line}");
    say(answers.and_then(|answers| {
        let words = [words, &answers].concat();
        orders::give(folder, to, &words, line)
    }))
}

/// Ask the person at the terminal, or take a line of whatever is given instead.
fn ask_for(question: &str) -> Result<String, String> {
    // It is no part of what the command finds out.
    eprint!("{question}");
    let mut answer = String::new();
    let read = std::io::stdin().read_line(&mut answer);
    match read {
        Ok(_) if !answer.trim().is_empty() => Ok(answer.trim().to_owned()),
        _ => Err("Without that there is nothing to do. Nothing has been changed.".to_owned()),
    }
}

/// Print what a command has found out. What a person has to do something about
/// is an error.
fn say(answer: Result<String, String>) -> ExitCode {
    match answer {
        Ok(said) => {
            println!("{said}");
            ExitCode::SUCCESS
        }
        Err(said) => {
            eprintln!("{said}");
            ExitCode::FAILURE
        }
    }
}

/// Print which parts belong to the home, in the order they start, and which
/// of them a home does not start yet. This starts nothing.
fn show_plan(cfg: &Config) -> ExitCode {
    match Plan::compute(cfg) {
        Ok(plan) => {
            println!(
                "The parts of your home `{}`, in the order they start:",
                cfg.node_name
            );
            for (i, part) in plan.steps().iter().enumerate() {
                let mark = if server::starts(*part) {
                    ""
                } else {
                    " (not ready yet)"
                };
                println!("  {}. {}{mark}", i + 1, part.friendly_name());
            }
            println!("They stop in the reverse order. Parts that are not ready yet are left out.");
            println!("Nothing has been started: leave out `--plan` to start your home.");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("cave-home: {e}");
            ExitCode::FAILURE
        }
    }
}
