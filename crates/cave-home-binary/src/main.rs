// SPDX-License-Identifier: Apache-2.0
//! cave-home unified binary entry point (Charter §5).
//!
//! Every cave-home stack on a node compiles into this one binary. This entry
//! point is intentionally thin: it parses the command line and dispatches into
//! the tested pure-logic library ([`cave_home_binary`]). `serve <role>` boots
//! the real in-process runtime (tokio + apiserver + reconcile loop) via
//! [`server::run`]; `run` prints the bring-up plan the boot executes.

use std::process::ExitCode;

use cave_home_binary::bootstrap::Plan;
use cave_home_binary::cli::{self, Command, ServeRole};
use cave_home_binary::config::{Config, ConfigLayer, Layer};
use cave_home_binary::server::{self, RuntimeConfig};
use cave_home_binary::shutdown::ShutdownPlan;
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
        Command::ConfigCheck => match resolve(None) {
            Ok(_) => {
                println!("Your settings look good.");
                ExitCode::SUCCESS
            }
            Err(code) => code,
        },
        Command::ConfigShow => match resolve(None) {
            Ok(cfg) => {
                println!("{}", cfg.summary());
                ExitCode::SUCCESS
            }
            Err(code) => code,
        },
        Command::Run { flags } => match resolve(Some(flags)) {
            Ok(cfg) => report_plan(&cfg),
            Err(code) => code,
        },
        Command::Serve { role, flags } => match resolve(Some(flags)) {
            Ok(cfg) => boot(*role, &cfg),
            Err(code) => code,
        },
        // The following surfaces are modelled in the pure-logic core but not
        // yet wired to a *running* home (they need a client to the live
        // apiserver rather than an in-process call).
        Command::Status => {
            println!("Status reporting needs a running home; start it with `cave-home run`.");
            ExitCode::SUCCESS
        }
        Command::NodeList
        | Command::NodeJoin { .. }
        | Command::Backup { .. }
        | Command::Restore { .. } => {
            println!("This needs a running home; start it with `cave-home run`.");
            ExitCode::SUCCESS
        }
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
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("cave-home: could not start the runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!(
        "Starting your home as a {} node (Ctrl-C to stop)…",
        role.as_str()
    );
    match runtime.block_on(server::run(RuntimeConfig::for_role(role, cfg))) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("cave-home: {e}");
            ExitCode::FAILURE
        }
    }
}

fn report_plan(cfg: &Config) -> ExitCode {
    match Plan::compute(cfg) {
        Ok(plan) => {
            println!(
                "Your home `{}` would start these parts, in order:",
                cfg.node_name
            );
            for (i, c) in plan.steps().iter().enumerate() {
                println!("  {}. {}", i + 1, c.friendly_name());
            }
            let down = ShutdownPlan::from_bootstrap(&plan);
            println!(
                "(On stop it winds down in the reverse order: {} parts.)",
                down.len()
            );
            println!("Start it for real with `cave-home serve server`.");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("cave-home: {e}");
            ExitCode::FAILURE
        }
    }
}
