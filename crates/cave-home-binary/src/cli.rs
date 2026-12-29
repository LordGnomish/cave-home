// SPDX-License-Identifier: Apache-2.0
//! Hand-rolled argument parsing into a typed [`Command`].
//!
//! No `clap` (std-only). `argv` (the program name already stripped) is parsed
//! into one of the supported subcommands plus its options. Help text is written
//! in plain, grandma-friendly language (Charter §6.3): it talks about *your
//! home*, not about pods, brokers, or manifests. Only the pages of `server`,
//! `agent` and `etcd` name the parts under the hood; the overview does not
//! list these commands.

use crate::automations::FILE_NAME as RULES;
use crate::certificate;
use crate::config::{ConfigLayer, Layer, LogLevel, NodeRole};
use crate::messaging::SIGN_INS;
use cave_home_configuration::FILE_NAME as SETTINGS;
use cave_home_portal::label::Lang;
use std::fmt;

/// A fully-parsed command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Start the home and keep it running: the start of [`Serve`](Self::Serve)
    /// in the role [`ServeRole::Server`], under the name the household knows.
    /// Carries the CLI-flag config layer so [`crate::config`] can merge it on
    /// top of file + env.
    Run { flags: Box<ConfigLayer> },
    /// Show which parts [`Run`](Self::Run) would start, in which order, and
    /// start nothing (`run --plan`).
    Plan { flags: Box<ConfigLayer> },
    /// Boot the cluster runtime in a K3s-style role (`cmd/k3s server|agent|etcd`).
    /// Carries the same CLI-flag config layer as [`Run`](Self::Run).
    Serve {
        role: ServeRole,
        flags: Box<ConfigLayer>,
    },
    /// Show what the devices of the home are called in its rules.
    Devices { flags: Box<ConfigLayer> },
    /// Look for mistakes in the rules of the home without starting anything:
    /// in `file`, or in the one in the data folder.
    CheckAutomations {
        file: Option<String>,
        flags: Box<ConfigLayer>,
    },
    /// Show a short summary of how the home is doing. Not ready yet, like the
    /// other commands that say so here: the program ends with a sentence that
    /// says it and a failing exit code.
    Status,
    /// Look for mistakes in `configuration.yaml` and the files it includes,
    /// without starting anything.
    CheckConfig { flags: Box<ConfigLayer> },
    /// `certificate`: how a phone comes to trust the home, in this language, or in
    /// the one of the computer.
    Certificate {
        language: Option<Lang>,
        flags: Box<ConfigLayer>,
    },
    /// Show the devices that the home has found, or say that one of them is of no
    /// interest.
    Found {
        wanted: Found,
        flags: Box<ConfigLayer>,
    },
    /// Make the Hue bridge at `address` a part of the home, or one that is
    /// found. With `ask_hue` it is Hue on the internet that is asked for it.
    PairHue {
        address: Option<String>,
        ask_hue: bool,
        flags: Box<ConfigLayer>,
    },
    /// List the Hue bridges in the network of the home.
    FindHue {
        ask_hue: bool,
        flags: Box<ConfigLayer>,
    },
    /// Have the home forget a Hue bridge.
    ForgetHue {
        bridge: Option<String>,
        flags: Box<ConfigLayer>,
    },
    /// Sign in with the maker of the heat pump, or forget the sign-in.
    Vicare {
        what: SignInOrOut,
        flags: Box<ConfigLayer>,
    },
    /// Give the home that runs an order: `words`, for the part `to`
    /// ([`crate::orders`]).
    Order {
        to: &'static str,
        words: Vec<String>,
        /// What the person is asked first. The answers are the last words. They
        /// are none of the command line, which everybody on this computer can
        /// read.
        asks: &'static [&'static str],
        flags: Box<ConfigLayer>,
    },
    /// The same, for an order that cannot be taken back. The home says what it
    /// would do, and does it when a person agrees: that is [`AGREED`] behind the
    /// words.
    OrderAfterAsking {
        to: &'static str,
        words: Vec<String>,
        flags: Box<ConfigLayer>,
    },
    /// Take what the home remembers about `id` out of its files.
    HistoryRemove { id: String, flags: Box<ConfigLayer> },
    /// Have what the home remembers about `from` go on under the name `to`.
    HistoryRename {
        from: String,
        to: String,
        flags: Box<ConfigLayer>,
    },
    /// Show what is on the Wi-Fi of the `UniFi` console, for whoever chooses whom
    /// the home follows.
    UnifiPhones { flags: Box<ConfigLayer> },
    /// Print the resolved configuration.
    ConfigShow,
    /// Join this node to an existing home (carries the invite the wizard
    /// gives). Not ready yet.
    NodeJoin { invite: String },
    /// List the nodes that make up this home. Not ready yet.
    NodeList,
    /// Make a copy of the home, in the folder `dest` from now on if one is
    /// named.
    Backup {
        dest: Option<String>,
        /// Show a new key although nobody seems to be there to see it.
        print_key: bool,
        flags: Box<ConfigLayer>,
    },
    /// See whether the copy `file` is whole.
    BackupCheck {
        file: String,
        flags: Box<ConfigLayer>,
    },
    /// Say how many copies are kept: of days, weeks and months.
    BackupKeep {
        keep: [u16; 3],
        flags: Box<ConfigLayer>,
    },
    /// Make up another key for the copies from now on.
    BackupNewKey {
        print_key: bool,
        flags: Box<ConfigLayer>,
    },
    /// Say how the copies are doing.
    BackupStatus { flags: Box<ConfigLayer> },
    /// Restore the home from the copy `src`, in the place of one that is there
    /// if `replace` says so.
    Restore {
        src: String,
        replace: bool,
        flags: Box<ConfigLayer>,
    },
    /// Print version and build information.
    Version,
    /// Print help. `topic` is `None` for the top-level help.
    Help { topic: Option<String> },
}

/// What a person wants of the account with the maker of the heat pump.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInOrOut {
    In,
    Out,
}

/// What [`Command::Found`] does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// The new devices, for a person.
    List,
    /// All of them, for a program.
    Json,
    /// This one is of no interest.
    Ignore(String),
    /// It is again.
    Notice(String),
}

/// The K3s-style cluster role a [`Command::Serve`] boots in (`cmd/k3s` has the
/// matching `server`, `agent` and `etcd` subcommands).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServeRole {
    /// A control-plane node: hosts the apiserver and every controller.
    Server,
    /// A worker node: runs the node-side components, joins a remote server.
    Agent,
    /// A dedicated datastore (etcd/kine) member.
    Etcd,
}

impl ServeRole {
    /// The lowercase subcommand token.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::Agent => "agent",
            Self::Etcd => "etcd",
        }
    }
}

/// Why a command line could not be parsed. No panics — every bad input maps
/// to one of these, with a friendly message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// No subcommand was given.
    NoCommand,
    /// The first word is not a command we know.
    UnknownCommand(String),
    /// An option needs a value but none followed it (e.g. `--name` at the end).
    MissingValue(String),
    /// A required positional argument was absent (e.g. `restore` with no file).
    MissingArgument(&'static str),
    /// An option's value could not be understood (bad port, role, level).
    BadValue { flag: String, value: String },
    /// An unexpected flag for this subcommand.
    UnknownFlag(String),
    /// More positional arguments than the command accepts.
    UnexpectedArgument(String),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoCommand => write!(
                f,
                "please tell cave-home what to do — try `cave-home help` to see the options"
            ),
            Self::UnknownCommand(c) => {
                write!(
                    f,
                    "`{c}` is not something cave-home knows — try `cave-home help`"
                )
            }
            Self::MissingValue(flag) => write!(f, "`{flag}` needs a value after it"),
            Self::MissingArgument(what) => write!(f, "this command needs you to say which {what}"),
            Self::BadValue { flag, value } => {
                write!(f, "`{value}` is not a valid value for `{flag}`")
            }
            Self::UnknownFlag(flag) => write!(f, "`{flag}` is not an option for this command"),
            Self::UnexpectedArgument(a) => write!(f, "did not expect `{a}` here"),
        }
    }
}

impl std::error::Error for ParseError {}

/// Parse `argv` (program name already removed) into a [`Command`].
///
/// # Errors
/// Returns a [`ParseError`] describing the first problem found.
pub fn parse(argv: &[String]) -> Result<Command, ParseError> {
    let Some((head, rest)) = argv.split_first() else {
        return Err(ParseError::NoCommand);
    };
    // Top-level help flags map to the help command.
    if head == "-h" || head == "--help" {
        return Ok(Command::Help { topic: None });
    }
    if head == "-V" || head == "--version" {
        return Ok(Command::Version);
    }

    match head.as_str() {
        "run" => parse_run(rest),
        "server" | "serve" => parse_serve(ServeRole::Server, rest),
        "agent" => parse_serve(ServeRole::Agent, rest),
        "etcd" => parse_serve(ServeRole::Etcd, rest),
        "devices" => parse_look(rest, Look::Devices),
        "check-automations" => parse_look(rest, Look::Rules),
        "check-config" => parse_look(rest, Look::Settings),
        "certificate" => parse_certificate(rest),
        "found" => parse_found(rest),
        "hue" => parse_hue(rest),
        "matter" => parse_matter(rest),
        "unifi" => parse_unifi(rest),
        "vicare" => parse_vicare(rest),
        "zigbee" => parse_zigbee(rest),
        SIGN_INS => parse_sign_ins(rest),
        "history" => parse_history(rest),
        "status" => no_args(rest, Command::Status),
        "version" => no_args(rest, Command::Version),
        "help" => Ok(Command::Help {
            topic: rest.first().cloned(),
        }),
        "config" => parse_config(rest),
        "node" => parse_node(rest),
        "backup" => parse_backup(rest),
        "restore" => parse_restore(rest),
        other => Err(ParseError::UnknownCommand(other.to_string())),
    }
}

/// A subcommand that takes no further arguments.
fn no_args(rest: &[String], cmd: Command) -> Result<Command, ParseError> {
    if let Some(extra) = rest.first() {
        // A trailing help flag is still help-friendly.
        if is_help_flag(extra) {
            return Ok(Command::Help {
                topic: command_topic(&cmd).map(str::to_string),
            });
        }
        return Err(ParseError::UnexpectedArgument(extra.clone()));
    }
    Ok(cmd)
}

fn is_help_flag(arg: &str) -> bool {
    arg == "-h" || arg == "--help"
}

/// The page of the help that explains `cmd`, for the commands without
/// arguments of their own.
const fn command_topic(cmd: &Command) -> Option<&'static str> {
    match cmd {
        Command::Status => Some("status"),
        Command::Version => Some("version"),
        Command::ConfigShow => Some("config"),
        Command::NodeList => Some("node"),
        _ => None,
    }
}

fn parse_run(rest: &[String]) -> Result<Command, ParseError> {
    match parse_flags(rest, "run")? {
        FlagParse::Help(topic) => Ok(Command::Help { topic: Some(topic) }),
        FlagParse::Flags { flags, plan } => {
            let flags = Box::new(flags);
            Ok(if plan {
                Command::Plan { flags }
            } else {
                Command::Run { flags }
            })
        }
    }
}

fn parse_serve(role: ServeRole, rest: &[String]) -> Result<Command, ParseError> {
    match parse_flags(rest, role.as_str())? {
        FlagParse::Help(topic) => Ok(Command::Help { topic: Some(topic) }),
        FlagParse::Flags { flags, .. } => Ok(Command::Serve {
            role,
            flags: Box::new(flags),
        }),
    }
}

/// The outcome of parsing a flag list: either a help request, or the merged
/// config layer and whether `--plan` was there.
enum FlagParse {
    Help(String),
    Flags { flags: ConfigLayer, plan: bool },
}

/// Parse the shared `--name/--role/--data-dir/--bind/--port/--device-bind/
/// --device-port/--portal-bind/--portal-port/--log-level` flags used by both
/// `run` and the K3s-style `server/agent/etcd` commands, and `--plan`, which
/// only `run` has. `command` is also the topic of its help page.
fn parse_flags(rest: &[String], command: &str) -> Result<FlagParse, ParseError> {
    let mut flags = ConfigLayer::empty(Layer::Flags);
    let mut plan = false;
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                return Ok(FlagParse::Help(command.to_string()));
            }
            "--name" => flags.node_name = Some(take(&mut it, arg)?),
            "--role" => {
                let v = take(&mut it, arg)?;
                let role = NodeRole::from_str_ci(&v).ok_or_else(|| ParseError::BadValue {
                    flag: arg.clone(),
                    value: v.clone(),
                })?;
                flags.role = Some(role);
            }
            "--data-dir" => flags.data_dir = Some(take(&mut it, arg)?),
            "--bind" => flags.bind_addr = Some(take(&mut it, arg)?),
            "--port" => flags.bind_port = Some(take_port(&mut it, arg)?),
            "--device-bind" => flags.device_addr = Some(take(&mut it, arg)?),
            "--device-port" => flags.device_port = Some(take_port(&mut it, arg)?),
            "--portal-bind" => flags.portal_addr = Some(take(&mut it, arg)?),
            "--portal-port" => flags.portal_port = Some(take_port(&mut it, arg)?),
            "--log-level" => {
                let v = take(&mut it, arg)?;
                let lvl = LogLevel::from_str_ci(&v).ok_or_else(|| ParseError::BadValue {
                    flag: arg.clone(),
                    value: v.clone(),
                })?;
                flags.log_level = Some(lvl);
            }
            "--plan" if command == "run" => plan = true,
            other if other.starts_with('-') => {
                return Err(ParseError::UnknownFlag(other.to_string()));
            }
            other => return Err(ParseError::UnexpectedArgument(other.to_string())),
        }
    }
    Ok(FlagParse::Flags { flags, plan })
}

/// What a command looks at that needs no running home.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Devices,
    /// In a file of its own, if one is named.
    Rules,
    Settings,
    /// For a Hue bridge, or at the one with the address that is named.
    Pair,
    Find,
    /// At the bridge that is named.
    Forget,
    /// At what is on the Wi-Fi.
    Phones,
}

/// `--data-dir`, which is that of `run`, and one file or none for the rules, or the
/// address or the digits of a bridge.
fn parse_look(rest: &[String], look: Look) -> Result<Command, ParseError> {
    let mut flags = ConfigLayer::empty(Layer::Flags);
    let mut file = None;
    let mut ask_hue = false;
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                let topic = match look {
                    Look::Devices => "devices",
                    Look::Rules => "check-automations",
                    Look::Settings => "check-config",
                    Look::Pair | Look::Find | Look::Forget => "hue",
                    Look::Phones => "unifi",
                };
                return Ok(Command::Help {
                    topic: Some(topic.to_string()),
                });
            }
            "--data-dir" => flags.data_dir = Some(take(&mut it, arg)?),
            "--ask-hue" if matches!(look, Look::Pair | Look::Find) => ask_hue = true,
            other if other.starts_with('-') => {
                return Err(ParseError::UnknownFlag(other.to_string()));
            }
            other if matches!(look, Look::Rules | Look::Pair | Look::Forget) && file.is_none() => {
                file = Some(other.to_string());
            }
            other => return Err(ParseError::UnexpectedArgument(other.to_string())),
        }
    }
    if ask_hue && file.is_some() {
        // Nobody has to be asked for an address that is there.
        return Err(ParseError::UnexpectedArgument("--ask-hue".to_string()));
    }
    let flags = Box::new(flags);
    Ok(match look {
        Look::Devices => Command::Devices { flags },
        Look::Rules => Command::CheckAutomations { file, flags },
        Look::Settings => Command::CheckConfig { flags },
        Look::Pair => Command::PairHue {
            address: file,
            ask_hue,
            flags,
        },
        Look::Phones => Command::UnifiPhones { flags },
        Look::Find => Command::FindHue { ask_hue, flags },
        Look::Forget => Command::ForgetHue {
            bridge: file,
            flags,
        },
    })
}

/// `--data-dir` and `--language`.
fn parse_certificate(rest: &[String]) -> Result<Command, ParseError> {
    let mut flags = ConfigLayer::empty(Layer::Flags);
    let mut language = None;
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                return Ok(Command::Help {
                    topic: Some("certificate".to_string()),
                });
            }
            "--data-dir" => flags.data_dir = Some(take(&mut it, arg)?),
            "--language" => {
                let value = take(&mut it, arg)?;
                let known = certificate::language(&value);
                language = Some(known.ok_or_else(|| ParseError::BadValue {
                    flag: arg.clone(),
                    value,
                })?);
            }
            other if other.starts_with('-') => {
                return Err(ParseError::UnknownFlag(other.to_string()));
            }
            other => return Err(ParseError::UnexpectedArgument(other.to_string())),
        }
    }
    Ok(Command::Certificate {
        language,
        flags: Box::new(flags),
    })
}

fn parse_found(rest: &[String]) -> Result<Command, ParseError> {
    let mut flags = ConfigLayer::empty(Layer::Flags);
    let mut wanted = Found::List;
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        let next = match arg.as_str() {
            "-h" | "--help" => {
                return Ok(Command::Help {
                    topic: Some("found".to_string()),
                });
            }
            "--data-dir" => {
                flags.data_dir = Some(take(&mut it, arg)?);
                continue;
            }
            "--json" => Found::Json,
            "--ignore" => Found::Ignore(take(&mut it, arg)?),
            "--notice" => Found::Notice(take(&mut it, arg)?),
            other if other.starts_with('-') => {
                return Err(ParseError::UnknownFlag(other.to_string()));
            }
            other => return Err(ParseError::UnexpectedArgument(other.to_string())),
        };
        // One thing at a time.
        if wanted != Found::List {
            return Err(ParseError::UnexpectedArgument(arg.clone()));
        }
        wanted = next;
    }
    let flags = Box::new(flags);
    Ok(Command::Found { wanted, flags })
}

fn parse_hue(rest: &[String]) -> Result<Command, ParseError> {
    let Some((sub, tail)) = rest.split_first() else {
        return Err(ParseError::MissingArgument(
            "hue action (pair, find or forget)",
        ));
    };
    match sub.as_str() {
        "pair" => parse_look(tail, Look::Pair),
        "find" => parse_look(tail, Look::Find),
        "forget" => parse_look(tail, Look::Forget),
        other if is_help_flag(other) => Ok(Command::Help {
            topic: Some("hue".to_string()),
        }),
        other => Err(ParseError::UnknownCommand(format!("hue {other}"))),
    }
}

/// The word that says in an order that a person has agreed.
pub const AGREED: &str = "--yes";

/// Whether somebody who was asked has said yes with this line.
#[must_use]
pub fn agrees(answer: &str) -> bool {
    matches!(answer.trim().to_lowercase().as_str(), "y" | "yes")
}

/// What a person types who adds a Matter device.
const CODE: &[&str] = &["The code of the device: "];

/// What a person wants of the Matter devices. The words are for the adapter in
/// the home that runs, which knows whether they are right.
fn parse_matter(rest: &[String]) -> Result<Command, ParseError> {
    let Some((sub, tail)) = rest.split_first() else {
        return Err(ParseError::MissingArgument(
            "matter action (add, devices or remove)",
        ));
    };
    let help = || Command::Help {
        topic: Some("matter".to_string()),
    };
    let sub = sub.as_str();
    if is_help_flag(sub) {
        return Ok(help());
    }
    if !matches!(sub, "add" | "devices" | "remove") {
        return Err(ParseError::UnknownCommand(format!("matter {sub}")));
    }
    let mut flags = ConfigLayer::empty(Layer::Flags);
    let (mut names, mut has_agreed) = (Vec::new(), false);
    let mut it = tail.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(help()),
            "--data-dir" => flags.data_dir = Some(take(&mut it, arg)?),
            AGREED if sub == "remove" => has_agreed = true,
            other if other.starts_with('-') => {
                return Err(ParseError::UnknownFlag(other.to_string()));
            }
            // The digits often stand on the box in groups.
            other if sub == "add" || (sub == "remove" && names.is_empty()) => names.push(other),
            other => return Err(ParseError::UnexpectedArgument(other.to_string())),
        }
    }
    if names.is_empty() && sub == "remove" {
        return Err(ParseError::MissingArgument(
            "device: `cave-home matter devices` shows them",
        ));
    }
    let is_to_be_typed = names.is_empty() && sub == "add";
    let name = Some(names.join(" ")).filter(|name| !name.is_empty());
    let agreed = has_agreed.then(|| AGREED.to_string());
    let words = [Some(sub.to_string()), name, agreed];
    let words = words.into_iter().flatten().collect();
    let (to, flags) = ("matter", Box::new(flags));
    Ok(if sub == "remove" && !has_agreed {
        Command::OrderAfterAsking { to, words, flags }
    } else {
        Command::Order {
            to,
            words,
            asks: if is_to_be_typed { CODE } else { &[] },
            flags,
        }
    })
}

fn parse_unifi(rest: &[String]) -> Result<Command, ParseError> {
    let Some((sub, tail)) = rest.split_first() else {
        return Err(ParseError::MissingArgument("unifi action (phones)"));
    };
    match sub.as_str() {
        "phones" => parse_look(tail, Look::Phones),
        other if is_help_flag(other) => Ok(Command::Help {
            topic: Some("unifi".to_string()),
        }),
        other => Err(ParseError::UnknownCommand(format!("unifi {other}"))),
    }
}

fn parse_vicare(rest: &[String]) -> Result<Command, ParseError> {
    let Some((sub, tail)) = rest.split_first() else {
        return Err(ParseError::MissingArgument(
            "vicare action (sign-in or sign-out)",
        ));
    };
    let help = || Command::Help {
        topic: Some("vicare".to_string()),
    };
    let what = match sub.as_str() {
        "sign-in" => SignInOrOut::In,
        "sign-out" => SignInOrOut::Out,
        other if is_help_flag(other) => return Ok(help()),
        other => return Err(ParseError::UnknownCommand(format!("vicare {other}"))),
    };
    let mut flags = ConfigLayer::empty(Layer::Flags);
    let mut it = tail.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(help()),
            "--data-dir" => flags.data_dir = Some(take(&mut it, arg)?),
            other if other.starts_with('-') => {
                return Err(ParseError::UnknownFlag(other.to_string()));
            }
            other => return Err(ParseError::UnexpectedArgument(other.to_string())),
        }
    }
    Ok(Command::Vicare {
        what,
        flags: Box::new(flags),
    })
}

/// What a person wants of the sign-ins of single devices.
fn parse_sign_ins(rest: &[String]) -> Result<Command, ParseError> {
    let mut flags = ConfigLayer::empty(Layer::Flags);
    let mut words = Vec::new();
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            flag if is_help_flag(flag) => {
                return Ok(Command::Help {
                    topic: Some(SIGN_INS.to_string()),
                });
            }
            "--data-dir" => flags.data_dir = Some(take(&mut it, arg)?),
            other if other.starts_with('-') => {
                return Err(ParseError::UnknownFlag(other.to_string()));
            }
            other => words.push(other.to_string()),
        }
    }
    let known: Vec<&str> = words.iter().map(String::as_str).collect();
    match *known {
        [] => words.push("list".to_string()),
        ["add" | "remove", _] => {}
        ["add" | "remove"] => return Err(ParseError::MissingArgument("name of the device")),
        ["add" | "remove", _, more, ..] => {
            return Err(ParseError::UnexpectedArgument(more.to_string()));
        }
        [other, ..] => {
            return Err(ParseError::UnknownCommand(format!("{SIGN_INS} {other}")));
        }
    }
    Ok(Command::Order {
        to: SIGN_INS,
        words,
        asks: &[],
        flags: Box::new(flags),
    })
}

/// What is on the label of a device that joins with a code.
const LABEL: &[&str] = &["The code on the label: ", "The address on the label: "];

/// What a person wants of the Zigbee network. The words are for the adapter in
/// the home that runs, which knows whether they are right.
fn parse_zigbee(rest: &[String]) -> Result<Command, ParseError> {
    let Some((sub, tail)) = rest.split_first() else {
        return Err(ParseError::MissingArgument(
            "zigbee action (join, devices, remove or new-network)",
        ));
    };
    let help = || Command::Help {
        topic: Some("zigbee".to_string()),
    };
    let sub = sub.as_str();
    if is_help_flag(sub) {
        return Ok(help());
    }
    if !matches!(sub, "join" | "devices" | "remove" | "new-network") {
        return Err(ParseError::UnknownCommand(format!("zigbee {sub}")));
    }
    let mut flags = ConfigLayer::empty(Layer::Flags);
    let (mut has_code, mut entity, mut agreed) = (false, None, None);
    let mut it = tail.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(help()),
            "--data-dir" => flags.data_dir = Some(take(&mut it, arg)?),
            "--code" if sub == "join" => has_code = true,
            "--forget-devices" if sub == "new-network" => agreed = Some(arg.clone()),
            other if other.starts_with('-') => {
                return Err(ParseError::UnknownFlag(other.to_string()));
            }
            other if sub == "remove" && entity.is_none() => entity = Some(other.to_string()),
            other => return Err(ParseError::UnexpectedArgument(other.to_string())),
        }
    }
    if sub == "remove" && entity.is_none() {
        return Err(ParseError::MissingArgument(
            "device: `cave-home zigbee devices` shows them",
        ));
    }
    let words = [Some(sub.to_string()), entity, agreed];
    Ok(Command::Order {
        to: "zigbee",
        words: words.into_iter().flatten().collect(),
        asks: if has_code { LABEL } else { &[] },
        flags: Box::new(flags),
    })
}

fn parse_history(rest: &[String]) -> Result<Command, ParseError> {
    let help = || Command::Help {
        topic: Some("history".to_string()),
    };
    let Some((sub, tail)) = rest.split_first() else {
        return Err(ParseError::MissingArgument(
            "history action (remove or rename)",
        ));
    };
    let most = match sub.as_str() {
        "remove" => 1,
        "rename" => 2,
        other if is_help_flag(other) => return Ok(help()),
        other => return Err(ParseError::UnknownCommand(format!("history {other}"))),
    };
    let mut flags = ConfigLayer::empty(Layer::Flags);
    let mut names = Vec::new();
    let mut it = tail.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(help()),
            "--data-dir" => flags.data_dir = Some(take(&mut it, arg)?),
            other if other.starts_with('-') => {
                return Err(ParseError::UnknownFlag(other.to_string()));
            }
            other if names.len() < most => names.push(other.to_string()),
            other => return Err(ParseError::UnexpectedArgument(other.to_string())),
        }
    }
    let (flags, mut names) = (Box::new(flags), names.into_iter());
    let from = names
        .next()
        .ok_or(ParseError::MissingArgument("device, such as light.hall"))?;
    if most == 1 {
        return Ok(Command::HistoryRemove { id: from, flags });
    }
    let to = names
        .next()
        .ok_or(ParseError::MissingArgument("new name, such as light.hall"))?;
    Ok(Command::HistoryRename { from, to, flags })
}

fn parse_config(rest: &[String]) -> Result<Command, ParseError> {
    let Some((sub, tail)) = rest.split_first() else {
        return Err(ParseError::MissingArgument("config action (check or show)"));
    };
    match sub.as_str() {
        // Once this said that all was well without looking.
        "check" => parse_look(tail, Look::Settings),
        "show" => no_args(tail, Command::ConfigShow),
        "-h" | "--help" => Ok(Command::Help {
            topic: Some("config".to_string()),
        }),
        other => Err(ParseError::UnknownCommand(format!("config {other}"))),
    }
}

fn parse_node(rest: &[String]) -> Result<Command, ParseError> {
    let Some((sub, tail)) = rest.split_first() else {
        return Err(ParseError::MissingArgument("node action (join or list)"));
    };
    match sub.as_str() {
        "list" => no_args(tail, Command::NodeList),
        "join" if tail.first().is_some_and(|arg| is_help_flag(arg)) => Ok(Command::Help {
            topic: Some("node".to_string()),
        }),
        "join" => {
            let invite = tail
                .first()
                .cloned()
                .ok_or(ParseError::MissingArgument("invite code"))?;
            if let Some(extra) = tail.get(1) {
                return Err(ParseError::UnexpectedArgument(extra.clone()));
            }
            Ok(Command::NodeJoin { invite })
        }
        "-h" | "--help" => Ok(Command::Help {
            topic: Some("node".to_string()),
        }),
        other => Err(ParseError::UnknownCommand(format!("node {other}"))),
    }
}

fn parse_backup(rest: &[String]) -> Result<Command, ParseError> {
    let copies = match parse_copies(rest, "backup")? {
        CopiesParse::Help(help) => return Ok(help),
        CopiesParse::Words(copies) => copies,
    };
    let (mut words, flags, print_key) = (copies.words.into_iter(), copies.flags, copies.option);
    let dest = words.next();
    let command = match dest.as_deref() {
        Some("check") => Command::BackupCheck {
            file: words
                .next()
                .ok_or(ParseError::MissingArgument("copy to check"))?,
            flags,
        },
        Some("keep") => {
            let mut many = || {
                let value = words
                    .next()
                    .ok_or(ParseError::MissingArgument("days, weeks and months"))?;
                value.parse().map_err(|_| ParseError::BadValue {
                    flag: "keep".to_string(),
                    value,
                })
            };
            Command::BackupKeep {
                keep: [many()?, many()?, many()?],
                flags,
            }
        }
        Some("new-key") => Command::BackupNewKey { print_key, flags },
        Some("status") => Command::BackupStatus { flags },
        _ => Command::Backup {
            dest,
            print_key,
            flags,
        },
    };
    words.next().map_or(Ok(command), |extra| {
        Err(ParseError::UnexpectedArgument(extra))
    })
}

fn parse_restore(rest: &[String]) -> Result<Command, ParseError> {
    let copies = match parse_copies(rest, "restore")? {
        CopiesParse::Help(help) => return Ok(help),
        CopiesParse::Words(copies) => copies,
    };
    let mut words = copies.words.into_iter();
    let src = words
        .next()
        .ok_or(ParseError::MissingArgument("backup file"))?;
    if let Some(extra) = words.next() {
        return Err(ParseError::UnexpectedArgument(extra));
    }
    Ok(Command::Restore {
        src,
        replace: copies.option,
        flags: copies.flags,
    })
}

/// What stands behind `backup` or `restore`.
enum CopiesParse {
    Help(Command),
    Words(Copies),
}

struct Copies {
    words: Vec<String>,
    /// `--replace`, or `--print-key`.
    option: bool,
    flags: Box<ConfigLayer>,
}

/// `--data-dir`, which is that of `run`, `--replace` for `restore`, `--print-key`
/// for `backup`, and the words between them.
fn parse_copies(rest: &[String], command: &str) -> Result<CopiesParse, ParseError> {
    let mut copies = Copies {
        words: Vec::new(),
        option: false,
        flags: Box::new(ConfigLayer::empty(Layer::Flags)),
    };
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                return Ok(CopiesParse::Help(Command::Help {
                    topic: Some(command.to_string()),
                }));
            }
            "--data-dir" => copies.flags.data_dir = Some(take(&mut it, arg)?),
            "--replace" if command == "restore" => copies.option = true,
            "--print-key" if command == "backup" => copies.option = true,
            other if other.starts_with('-') => {
                return Err(ParseError::UnknownFlag(other.to_string()));
            }
            other => copies.words.push(other.to_string()),
        }
    }
    Ok(CopiesParse::Words(copies))
}

/// Consume the next iterator item as the value for `flag`, or error.
fn take(it: &mut std::slice::Iter<'_, String>, flag: &str) -> Result<String, ParseError> {
    it.next()
        .cloned()
        .ok_or_else(|| ParseError::MissingValue(flag.to_string()))
}

/// Consume the next iterator item as the port number for `flag`, or error.
fn take_port(it: &mut std::slice::Iter<'_, String>, flag: &str) -> Result<u16, ParseError> {
    let value = take(it, flag)?;
    value.parse().map_err(|_| ParseError::BadValue {
        flag: flag.to_string(),
        value,
    })
}

// What the pages of the commands that start something say about their options.
// The text begins right after the quote, or the first line loses its indent.

const NAME: &str = "    --name <name>        a name for this computer (the letters a to z, numbers,
                         dashes); the name on the page of your home is one of
                         its settings: `cave-home help check-config`
";
const KIND_AND_DATA: &str =
    "    --role <role>        hub, secondary, or ml (the kind of node this is)
    --data-dir <path>    where to keep your home's data (/var/lib/cave-home
                         unless you say otherwise)
";
const OWN_PORT: &str = "    --bind <address>     the network address of your home itself (127.0.0.1
                         unless you say otherwise: only programs on this
                         computer reach it, and no web page). Whoever reaches
                         it can change your home. It answers to its address,
                         to localhost, to what you say here and to the name of
                         this computer, and to no other name
    --port <number>      the network port of your home itself (6443 unless you
                         say otherwise). It has to have the same number for
                         those who come from elsewhere
";
const DEVICES_PAGE_AND_DETAIL: &str = "    --device-bind <address>
                         the network address your devices connect to (0.0.0.0
                         unless you say otherwise: every address of this
                         computer)
    --device-port <number>
                         the network port your devices connect to (1883 unless
                         you say otherwise)
    --portal-bind <address>
                         the network address of the page of your home (0.0.0.0
                         unless you say otherwise: every address of this
                         computer)
    --portal-port <number>
                         the network port of the page of your home (8123 unless
                         you say otherwise)
    --log-level <level>  how much detail to record: error, warn, info, debug or
                         trace (warn unless you say otherwise)
";

/// The end of the pages of `agent` and `etcd`, which open no port for the
/// devices and write nothing.
const NO_DIFFERENCE: &str =
    "  The other options of `cave-home server` are accepted and make no difference
  here: `--role`, `--data-dir`, `--device-bind`, `--device-port`,
  `--portal-bind`, `--portal-port` and `--log-level`.
";

/// The page of a command that starts something in a K3s-style role. Who looks
/// for one of them knows what these words mean; the page of `run` is the one
/// for the household.
fn role_page(role: ServeRole) -> String {
    match role {
        ServeRole::Server => format!(
            "\
cave-home server — start your home as a server node

  This is `cave-home run` under the name for people who know clusters;
  `cave-home serve` is one more name for it. It starts the apiserver, on the
  port of your home itself, the control plane, the parts of a worker node
  and, unless the role is ml, the port for your devices. Only a hub has the
  page of your home. What the apiserver holds is not written to disk yet: it
  is gone when the program ends.

  Options:
{NAME}{KIND_AND_DATA}{OWN_PORT}{DEVICES_PAGE_AND_DETAIL}"
        ),
        ServeRole::Agent => format!(
            "\
cave-home agent — start the parts of a worker node

  It does not join another home yet. It starts the parts of a worker node
  and an apiserver of its own, which no other node knows.

  Options:
{NAME}{OWN_PORT}
{NO_DIFFERENCE}"
        ),
        ServeRole::Etcd => format!(
            "\
cave-home etcd — start a server node without the port for your devices

  It is not a datastore of its own yet: it starts what `cave-home server`
  starts, without the port for your devices, without your rules and
  without the page of your home.

  Options:
{NAME}{OWN_PORT}
{NO_DIFFERENCE}"
        ),
    }
}

/// The page of the command that starts the home, for the household.
fn run_page() -> String {
    format!(
        "\
cave-home run — start your home

  This keeps your home running until you press Ctrl-C: leave it running.

  Your family opens the page of your home on a phone, a tablet or a
  computer. Your home says where it is when it has started. The name and the
  password for it are in the file portal-sign-in.txt.

  Lamps, plugs and switches with Tasmota appear on the page as soon as they
  connect to your home. The name and the password for them are in the file
  device-sign-in.txt. The first start puts both files in the data folder, and
  each of them says how you can choose another password. For other devices,
  `cave-home found` says which new ones your home has noticed, and what to do
  with each.

  Your home follows the rules you write for it: `cave-home help
  check-automations` says in which file. Where your home is, who lives there
  and what else is in it stands in another one: `cave-home help check-config`.
  Pictures of cameras and voice control are not ready yet.

  Options:
{NAME}{KIND_AND_DATA}{OWN_PORT}{DEVICES_PAGE_AND_DETAIL}    --plan               show which parts would start, in which order, and
                         start nothing
"
    )
}

/// The page about what the devices are called in a rule.
const DEVICES_PAGE: &str = "\
cave-home devices — show what your devices are called in your rules

  In a rule every device has a name that never changes, light.porch for
  example. Your home chooses it when the device connects for the first time.
  This command lists these names, each with the name and the room you see on
  the page of your home.

  It changes nothing, and your home can keep running. Its files are for the
  user it runs as: if the system started your home, put `sudo` in front.

  Options:
    --data-dir <path>    where your home's data is (/var/lib/cave-home unless
                         you say otherwise)
";

/// The page about the certificate of the home.
const CERTIFICATE_PAGE: &str = "\
cave-home certificate — have your phones trust your home

  The page of your home is also there over a connection that nobody else in
  your network can read along. Your home signs for it by itself, and a phone,
  a tablet or a computer believes that once you have installed a file on it.
  This command says how, and shows the letters and digits by which you know
  that it is the right file.

  It changes nothing, and your home can keep running. Its files are for the
  user it runs as: if the system started your home, put `sudo` in front.

  Options:
    --language <tag>     en, de or tr (the language of this computer unless
                         you say otherwise)
    --data-dir <path>    where your home's data is (/var/lib/cave-home unless
                         you say otherwise)
";

/// The page about the rules of the home.
fn rules_page() -> String {
    format!(
        "\
cave-home check-automations [file] — look for mistakes in your rules

  Your home follows the rules in the file {RULES} in its data
  folder. They are written as in Home Assistant, and your home reads them
  when it starts: start it again after a change.

  This command reads them in the same way and says what you have to change,
  with the line and the rule. It changes nothing, and your home can keep
  running. The rules are for the user it runs as: if the system started your
  home, put `sudo` in front.

  It cannot say whether your home has the devices in the rules: the log says
  that when your home starts, and `cave-home devices` shows what they are
  called.

  It ends with a failing exit code if there is a mistake or no file.

  Options:
    --data-dir <path>    where your home's data is (/var/lib/cave-home unless
                         you say otherwise), if you name no file
"
    )
}

const BACKUP_PAGE: &str = "\
cave-home backup — keep a copy of your home for the day its disk breaks

  backup <folder>      make a copy in this folder, on a USB stick for example,
                       and keep the next ones there as well
  backup               make another copy there now
  backup status        say when the last good copy was made, and what is wrong
  backup check <file>  see whether a copy is whole and your key opens it
                       (changes nothing)
  backup keep <days> <weeks> <months>
                       keep the last copy of each of so many days, weeks and
                       months (7, 4 and 12 unless you say otherwise)
  backup new-key       make up another key for the copies from now on

  Everything is in a copy: rooms, names, rules, sign-ins, paired bridges and
  the history. Your home can keep running meanwhile.

  Each copy is locked. The first time you see a key: write it down on paper.
  Nobody can open a copy without it, not even you.

  Your home does not make copies by itself yet: say `cave-home backup` now
  and then. Old copies are removed by themselves. All of the last two days
  stay, and always the last one that has everything in it.

  Options:
    --print-key          show a new key also where no person seems to read it,
                         in a script for example
    --data-dir <path>    where your home's data is (/var/lib/cave-home unless
                         you say otherwise)
";

/// The page about the settings of the home.
fn settings_page() -> String {
    format!(
        "\
cave-home check-config — look for mistakes in the settings of your home

  What your home is called, where it is, who lives there, its rules and its
  devices stand in the file {SETTINGS} in its data folder, or in
  files that are named in there. It is written as in Home Assistant, and your
  home reads it when it starts: start it again after a change. Without the file
  your home has its rules, the devices with Tasmota and those that introduce
  themselves in the same way, and what you have added with a command: a Hue
  bridge and Matter devices. What else can be in it needs a few lines there.

  This command reads it in the same way and says what you have to change,
  with the file and the line. It changes nothing, and your home can keep
  running. The settings are for the user it runs as: if the system started
  your home, put `sudo` in front.

  It also looks at the options with which the system starts your home, in
  /etc/default/cave-home, and at the two files with the passwords. With a
  mistake in one of these your home does not start.

  Any other mistake does not stop your home: until you have corrected it, your
  home goes on with what stood there before.

  It ends with a failing exit code if there is a mistake.

  Options:
    --data-dir <path>    where your home's data is (/var/lib/cave-home unless
                         you say otherwise)
"
    )
}

/// The page about the devices that were found.
const FOUND_PAGE: &str = "\
cave-home found — see which new devices your home has found

  While your home runs, it looks around in your network and at the USB ports
  of your hub. This command says for each new device what it is, where it is
  and what to do to take it in. It asks no device for anything.

  It changes nothing, and your home can keep running. Its files are for the
  user it runs as: if the system started your home, put `sudo` in front.

  Options:
    --ignore <name>      you do not want this device: take it out of the list,
                         also after a restart. The name is the first word of
                         its line
    --notice <name>      put it into the list again
    --json               everything that was found, for a program
    --data-dir <path>    where your home's data is (/var/lib/cave-home unless
                         you say otherwise)

  `finder: false` in the file configuration.yaml ends the looking around.
";

/// The page about a Hue bridge.
const HUE_PAGE: &str = "\
cave-home hue pair — make your Hue bridge a part of your home

  The command looks for the bridge in your network and says when to press
  the big button on it. If there are several, it asks for the number of one.
  If it finds none, put the address behind the command, 192.0.2.20 for
  example: the Hue app shows it.

  A minute later the lamps, sensors and buttons of the bridge are in your
  home, also if it is running. Its files are for the user it runs as: if the
  system started your home, put `sudo` in front.

  A home can have several bridges. A new one never takes the place of
  another one by itself.

    hue find              show the bridges in your network
    hue forget <digits>   have your home forget a bridge, by the last six
                          digits of what is printed on it

  Options:
    --ask-hue            have Hue on the internet say which bridges you have,
                         for a network where none is found. Without it, nothing
                         leaves your home.
    --data-dir <path>    where your home's data is (/var/lib/cave-home unless
                         you say otherwise)
";

/// The page about Matter devices.
const MATTER_PAGE: &str = "\
cave-home matter — add Matter devices to your home, or remove them

  The device has to be in your network already: at the cable, in your Wi-Fi,
  or shared by the app that it is in now. The home has to run while you use
  these commands, and they are for the user it runs as: if the system started
  your home, put `sudo` in front.

  matter add               add a device. It asks for the code: the digits on
                           the box or in the app of the device, or the text of
                           the square code, which begins with MT:. Once begun,
                           it goes on if you press Ctrl-C
  matter add <code>        the same without a question. The code is then in the
                           list of programs, in what your shell remembers, and
                           with `sudo` in the log of this computer
  matter devices           show your Matter devices, and which of them cannot
                           be reached
  matter remove <device>   remove a device and everything that belongs to it.
                           One of its names is enough, light.porch for example.
                           It says first what goes with it, and asks

  Options:
    --yes                only with remove: do not ask
    --data-dir <path>    where your home's data is (/var/lib/cave-home unless
                         you say otherwise)

  If a device is not found: a code often works for some minutes only. Switch the
  device off and on, or let its app show you a new code.
";

/// The page about the phones that a `UniFi` console knows.
const UNIFI_PAGE: &str = "\
cave-home unifi phones — see which phones are on the Wi-Fi of your UniFi console

  Your home follows only the phones that stand in its settings. This command
  shows what is on the Wi-Fi at this moment, with the lines to copy for each.
  Take only those of the people who have agreed.

  The console has to stand in the file configuration.yaml already, below
  `unifi:`: its address, and the name and the password for your home.

  Your home can keep running. Its files are for the user it runs as: if the
  system started your home, put `sudo` in front.

  Options:
    --data-dir <path>    where your home's data is (/var/lib/cave-home unless
                         you say otherwise)
";

/// The page about the heat pump.
const VICARE_PAGE: &str = "\
cave-home vicare — the account with the maker of your heat pump, Viessmann

  The settings of your home need `vicare:` with your `client_id` first. The
  page docs/devices/heat-pump.md says how to get it.

  vicare sign-in     sign in once. The command shows an address: open it in
                     any browser and sign in there. Then the browser goes to
                     another address. If it cannot show that page, copy the
                     whole address and paste it here
  vicare sign-out    forget the sign-in. Your home asks the maker nothing any
                     more. Switch extra heat off before

  A home that has read `vicare:` at its start finds the sign-in within a
  minute. It never sees your password. Its files are for the user it runs
  as: if the system started your home, put `sudo` in front.

  Options:
    --data-dir <path>    where your home's data is (/var/lib/cave-home unless
                         you say otherwise)
";

/// The page about the sign-ins of single devices.
const SIGN_INS_PAGE: &str = "\
cave-home device-sign-in — give a device a name and a password of its own

  All your devices can share one name and one password. A garage door or a lock
  is better off with its own: nobody else can then speak in its name, whatever
  another device in your home does. The home has to run while you use these
  commands, and they are for the user it runs as: if the system started your
  home, put `sudo` in front.

  device-sign-in                  show which devices have their own, and which
                                  share one
  device-sign-in add <name>       make one for a device, and show it once. The
                                  device has to be called the same in its topics
  device-sign-in remove <name>    take it away again

  Options:
    --data-dir <path>    where your home's data is (/var/lib/cave-home unless
                         you say otherwise)

  A program that speaks for many devices, such as Zigbee2MQTT, keeps the one
  that is shared.
";

/// The page about Zigbee devices.
const ZIGBEE_PAGE: &str = "\
cave-home zigbee — let Zigbee devices join your home, or remove them

  Your home needs a Zigbee stick for them, and the settings of your home say
  where it is. The home has to run while you use these commands, and they are
  for the user it runs as: if the system started your home, put `sudo` in
  front.

  zigbee join              let new devices join for 4 minutes. Reset the
                           device, as its manual says, and wait: this shows
                           what has joined, and what it is called in a rule.
                           Ctrl-C ends it earlier.
  zigbee devices           show your Zigbee devices, and which of them cannot
                           be reached
  zigbee remove <device>   remove a device and everything that belongs to it.
                           One of its names is enough, light.porch for example,
                           or its address if it has none
  zigbee new-network       begin again, if your stick is broken or has the
                           network of another home. It says first what you lose

  Options:
    --code               only with join: let one device in, with the code on
                         its label. The command asks for the code, and for the
                         address of the device: 16 digits from 0 to F on the
                         same label.
    --data-dir <path>    where your home's data is (/var/lib/cave-home unless
                         you say otherwise)

  If a device does not join: bring it closer to the stick, keep the stick away
  from other plugs with a cable, and reset the device once more. One that was
  in another home does not join before it is reset.
";

/// The page about what the home remembers.
const HISTORY_PAGE: &str = "\
cave-home history — change what your home remembers

  If `recorder:` stands in its settings, your home remembers what happens.

  history remove <name>        take everything about a device out of it
  history rename <old> <new>   have it go on under another name: a new lamp
                               is there in the place of an old one

  The names are those in your rules, light.hall for example: `cave-home
  devices` shows them. What is taken out does not come back.

  Stop your home before, and start it again afterwards: `sudo systemctl stop
  cave-home`, `sudo systemctl start cave-home`. Its files are for the user it
  runs as: if the system starts your home, put `sudo` in front.

  Options:
    --data-dir <path>    where your home's data is (/var/lib/cave-home unless
                         you say otherwise)
";

const RESTORE_PAGE: &str = "\
cave-home restore <file> — put your home back from a copy

  Stop your home first. The command asks for the key on your paper. Then it
  looks at the whole copy, and only if that is good it puts your home back:
  all of it, or nothing.

  Options:
    --replace            put the copy in the place of a home that is there;
                         that one is kept next to it
    --data-dir <path>    where to put your home (/var/lib/cave-home unless you
                         say otherwise)
";

/// Grandma-friendly help text. `topic` selects a per-command page; `None` is
/// the top-level overview. Pure: returns the string, never prints.
#[must_use]
pub fn help_text(topic: Option<&str>) -> String {
    match topic {
        Some("run") => run_page(),
        Some("devices") => DEVICES_PAGE.to_string(),
        Some("check-automations") => rules_page(),
        Some("check-config") => settings_page(),
        Some("certificate") => CERTIFICATE_PAGE.to_string(),
        Some("found") => FOUND_PAGE.to_string(),
        Some("hue") => HUE_PAGE.to_string(),
        Some("matter") => MATTER_PAGE.to_string(),
        Some("unifi") => UNIFI_PAGE.to_string(),
        Some("vicare") => VICARE_PAGE.to_string(),
        Some("zigbee") => ZIGBEE_PAGE.to_string(),
        Some(SIGN_INS) => SIGN_INS_PAGE.to_string(),
        Some("history") => HISTORY_PAGE.to_string(),
        Some("server" | "serve") => role_page(ServeRole::Server),
        Some("agent") => role_page(ServeRole::Agent),
        Some("etcd") => role_page(ServeRole::Etcd),
        Some("status") => "\
cave-home status — see how your home is doing

  Not ready yet: for now this command only says so, and changes nothing.

  It will show a short, plain summary: everything fine, something needs a
  look, or a part is down.
"
        .to_string(),
        Some("config") => "\
cave-home config — see how your home is started

  config show    print the addresses, ports and folders your home has as a
                 service: with the options in /etc/default/cave-home, if
                 that file is there
  config check   the same as `cave-home check-config`
"
        .to_string(),
        Some("node") => "\
cave-home node — work with the parts of your home

  Not ready yet: for now these commands only say so, and change nothing.

  node list           show the parts that make up your home
  node join <invite>  add this part to an existing home using an invite
"
        .to_string(),
        Some("backup") => BACKUP_PAGE.to_string(),
        Some("restore") => RESTORE_PAGE.to_string(),
        Some("version") => "\
cave-home version — show which build of cave-home you are running
"
        .to_string(),
        _ => "\
cave-home — your home, in one place

  Usage: cave-home <what-to-do> [options]

  What you can do:
    run                start your home and keep it running
    devices            show what your devices are called in your rules
    check-automations  look for mistakes in your rules
    check-config       look for mistakes in the settings of your home
    certificate        have your phones trust your home
    found              see which new devices your home has found
    device-sign-in     give a device a name and a password of its own
    hue pair           make your Hue bridge a part of your home
    hue find           show the Hue bridges in your network
    hue forget         have your home forget a Hue bridge
    matter add         add a Matter device to your home
    matter devices     show your Matter devices
    matter remove      remove a Matter device
    unifi phones       see which phones are on the Wi-Fi of your UniFi console
    vicare sign-in     let your home ask the maker of your heat pump
    zigbee join        let a Zigbee device join your home
    zigbee devices     show your Zigbee devices
    zigbee remove      remove a Zigbee device
    history remove     take a device out of what your home remembers
    history rename     have that go on under another name
    config show        show how your home is started
    backup             keep a copy of your home for the day its disk breaks
    restore            put your home back from a copy
    version            show which build you are running
    help <topic>       explain one of these commands

  Not ready yet (each of these only says so, and changes nothing):
    status             see how your home is doing
    node list          show the parts that make up your home
    node join          add this part to an existing home

  Everything runs as one program on this node — one thing to install,
  one thing to update.
"
        .to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn what_the_home_remembers_can_be_taken_out_or_go_on() -> TestResult {
        let id = || "light.hall".to_owned();
        let parsed = parse(&argv(&["history", "remove", "light.hall"]))?;
        let flags = Box::new(ConfigLayer::empty(Layer::Flags));
        assert_eq!(
            parsed,
            Command::HistoryRemove {
                id: id(),
                flags: flags.clone()
            }
        );
        let line = ["history", "rename", "light.old", "light.hall"];
        let from = "light.old".to_owned();
        let expected = Command::HistoryRename {
            from,
            to: id(),
            flags,
        };
        assert_eq!(parse(&argv(&line))?, expected);
        let elsewhere = parse(&argv(&[
            "history",
            "remove",
            "a.b",
            "--data-dir",
            "/srv/ch",
        ]))?;
        let Command::HistoryRemove { flags, .. } = elsewhere else {
            return Err("expected HistoryRemove".into());
        };
        assert_eq!(flags.data_dir.as_deref(), Some("/srv/ch"));
        for line in [
            &["history"][..],
            &["history", "remove"],
            &["history", "rename", "a.b"],
            &["history", "remove", "a.b", "c.d"],
            &["history", "rename", "a.b", "c.d", "e.f"],
            &["history", "burn", "a.b"],
            &["history", "remove", "--all"],
        ] {
            assert!(parse(&argv(line)).is_err(), "{line:?}");
        }
        for line in [&["history", "--help"][..], &["history", "remove", "-h"]] {
            let topic = Some("history".to_owned());
            assert_eq!(parse(&argv(line))?, Command::Help { topic });
        }
        assert!(help_text(Some("history")).contains("history remove"));
        Ok(())
    }

    #[test]
    fn empty_argv_is_no_command() {
        assert_eq!(parse(&[]).err(), Some(ParseError::NoCommand));
    }

    #[test]
    fn run_with_no_flags_parses() -> TestResult {
        let cmd = parse(&argv(&["run"]))?;
        match cmd {
            Command::Run { flags } => assert_eq!(*flags, ConfigLayer::empty(Layer::Flags)),
            other => return Err(format!("expected Run, got {other:?}").into()),
        }
        Ok(())
    }

    #[test]
    fn the_plan_of_run_is_a_command_of_its_own_with_the_options_of_run() -> TestResult {
        let mut flags = ConfigLayer::empty(Layer::Flags);
        assert_eq!(
            parse(&argv(&["run", "--plan"]))?,
            Command::Plan {
                flags: Box::new(flags.clone())
            }
        );
        flags.bind_port = Some(4001);
        flags.role = Some(NodeRole::Ml);
        // Wherever it stands.
        for line in [
            ["run", "--plan", "--port", "4001", "--role", "ml"],
            ["run", "--port", "4001", "--plan", "--role", "ml"],
            ["run", "--port", "4001", "--role", "ml", "--plan"],
        ] {
            assert_eq!(
                parse(&argv(&line))?,
                Command::Plan {
                    flags: Box::new(flags.clone())
                },
                "{line:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn the_plan_belongs_to_run_only() {
        for command in ["server", "serve", "agent", "etcd"] {
            assert_eq!(
                parse(&argv(&[command, "--plan"])).err(),
                Some(ParseError::UnknownFlag("--plan".to_string())),
                "{command}"
            );
        }
    }

    #[test]
    fn run_takes_every_option_of_server() -> TestResult {
        let options = [
            ["--name", "home1"],
            ["--role", "secondary"],
            ["--data-dir", "/srv/ch"],
            ["--bind", "127.0.0.2"],
            ["--port", "4001"],
            ["--device-bind", "127.0.0.3"],
            ["--device-port", "4002"],
            ["--portal-bind", "127.0.0.4"],
            ["--portal-port", "4003"],
            ["--log-level", "debug"],
        ];
        for [option, value] in options {
            let flags = flags_of(&["run", option, value])?;
            assert_ne!(flags, ConfigLayer::empty(Layer::Flags), "{option}");
            assert_eq!(flags, flags_of(&["server", option, value])?, "{option}");
        }
        Ok(())
    }

    #[test]
    fn server_boots_the_control_plane_role() -> TestResult {
        assert!(matches!(
            parse(&argv(&["server"]))?,
            Command::Serve {
                role: ServeRole::Server,
                ..
            }
        ));
        Ok(())
    }

    #[test]
    fn serve_is_an_alias_for_server() -> TestResult {
        assert!(matches!(
            parse(&argv(&["serve"]))?,
            Command::Serve {
                role: ServeRole::Server,
                ..
            }
        ));
        Ok(())
    }

    #[test]
    fn agent_and_etcd_roles_parse() -> TestResult {
        assert!(matches!(
            parse(&argv(&["agent"]))?,
            Command::Serve {
                role: ServeRole::Agent,
                ..
            }
        ));
        assert!(matches!(
            parse(&argv(&["etcd"]))?,
            Command::Serve {
                role: ServeRole::Etcd,
                ..
            }
        ));
        Ok(())
    }

    #[test]
    fn server_accepts_the_shared_flags() -> TestResult {
        let cmd = parse(&argv(&["server", "--port", "6443", "--bind", "0.0.0.0"]))?;
        let Command::Serve { role, flags } = cmd else {
            return Err("expected Serve".into());
        };
        assert_eq!(role, ServeRole::Server);
        assert_eq!(flags.bind_port, Some(6443));
        assert_eq!(flags.bind_addr.as_deref(), Some("0.0.0.0"));
        Ok(())
    }

    #[test]
    fn server_bad_port_errors() {
        assert!(parse(&argv(&["server", "--port", "not-a-port"])).is_err());
    }

    #[test]
    fn run_parses_all_flags() -> TestResult {
        let cmd = parse(&argv(&[
            "run",
            "--name",
            "home1",
            "--role",
            "secondary",
            "--data-dir",
            "/srv/ch",
            "--bind",
            "127.0.0.1",
            "--port",
            "9001",
            "--log-level",
            "debug",
        ]))?;
        let Command::Run { flags } = cmd else {
            return Err("expected run".into());
        };
        assert_eq!(flags.node_name.as_deref(), Some("home1"));
        assert_eq!(flags.role, Some(NodeRole::Secondary));
        assert_eq!(flags.data_dir.as_deref(), Some("/srv/ch"));
        assert_eq!(flags.bind_addr.as_deref(), Some("127.0.0.1"));
        assert_eq!(flags.bind_port, Some(9001));
        assert_eq!(flags.log_level, Some(LogLevel::Debug));
        Ok(())
    }

    #[test]
    fn run_missing_flag_value_errors() -> TestResult {
        let err = parse(&argv(&["run", "--name"]))
            .err()
            .ok_or("parse accepted an invalid command line")?;
        assert_eq!(err, ParseError::MissingValue("--name".to_string()));
        Ok(())
    }

    #[test]
    fn run_bad_port_errors() -> TestResult {
        let err = parse(&argv(&["run", "--port", "notaport"]))
            .err()
            .ok_or("parse accepted an invalid command line")?;
        assert_eq!(
            err,
            ParseError::BadValue {
                flag: "--port".to_string(),
                value: "notaport".to_string()
            }
        );
        Ok(())
    }

    #[test]
    fn run_bad_role_errors() -> TestResult {
        let err = parse(&argv(&["run", "--role", "worker"]))
            .err()
            .ok_or("parse accepted an invalid command line")?;
        assert!(matches!(err, ParseError::BadValue { .. }));
        Ok(())
    }

    #[test]
    fn run_unknown_flag_errors() -> TestResult {
        let err = parse(&argv(&["run", "--turbo"]))
            .err()
            .ok_or("parse accepted an invalid command line")?;
        assert_eq!(err, ParseError::UnknownFlag("--turbo".to_string()));
        Ok(())
    }

    #[test]
    fn status_and_version_parse() -> TestResult {
        assert_eq!(parse(&argv(&["status"]))?, Command::Status);
        assert_eq!(parse(&argv(&["version"]))?, Command::Version);
        Ok(())
    }

    #[test]
    fn status_rejects_extra_argument() -> TestResult {
        let err = parse(&argv(&["status", "now"]))
            .err()
            .ok_or("parse accepted an invalid command line")?;
        assert_eq!(err, ParseError::UnexpectedArgument("now".to_string()));
        Ok(())
    }

    #[test]
    fn config_check_and_show_parse() -> TestResult {
        let flags = Box::new(ConfigLayer::empty(Layer::Flags));
        assert_eq!(
            parse(&argv(&["config", "check"]))?,
            Command::CheckConfig { flags }
        );
        assert_eq!(parse(&argv(&["config", "show"]))?, Command::ConfigShow);
        Ok(())
    }

    #[test]
    fn config_without_subcommand_errors() {
        assert!(matches!(
            parse(&argv(&["config"])),
            Err(ParseError::MissingArgument(_))
        ));
    }

    #[test]
    fn config_unknown_subcommand_errors() {
        assert!(matches!(
            parse(&argv(&["config", "edit"])),
            Err(ParseError::UnknownCommand(_))
        ));
    }

    #[test]
    fn the_rules_to_check_are_a_file_or_those_in_the_data_folder() -> TestResult {
        let command = |file: Option<&str>, data_dir: Option<&str>| {
            let mut flags = ConfigLayer::empty(Layer::Flags);
            flags.data_dir = data_dir.map(str::to_string);
            Command::CheckAutomations {
                file: file.map(str::to_string),
                flags: Box::new(flags),
            }
        };
        let cases: [(&[&str], Command); 5] = [
            (&[], command(None, None)),
            (&["rules.yaml"], command(Some("rules.yaml"), None)),
            (&["--data-dir", "/srv/ch"], command(None, Some("/srv/ch"))),
            (
                &["--data-dir", "/srv/ch", "rules.yaml"],
                command(Some("rules.yaml"), Some("/srv/ch")),
            ),
            (
                &["rules.yaml", "--data-dir", "/srv/ch"],
                command(Some("rules.yaml"), Some("/srv/ch")),
            ),
        ];
        for (arguments, expected) in cases {
            let line = [&["check-automations"], arguments].concat();
            assert_eq!(parse(&argv(&line))?, expected, "{line:?}");
        }
        Ok(())
    }

    #[test]
    fn a_check_of_the_rules_takes_one_file_and_no_other_option() {
        let refused = |arguments: &[&str]| {
            let line = [&["check-automations"], arguments].concat();
            parse(&argv(&line)).err()
        };
        assert_eq!(
            refused(&["a.yaml", "b.yaml"]),
            Some(ParseError::UnexpectedArgument("b.yaml".to_string()))
        );
        assert_eq!(
            refused(&["--port", "4001"]),
            Some(ParseError::UnknownFlag("--port".to_string()))
        );
        assert_eq!(
            refused(&["--data-dir"]),
            Some(ParseError::MissingValue("--data-dir".to_string()))
        );
    }

    #[test]
    fn the_devices_are_those_of_the_home_in_the_data_folder() -> TestResult {
        let mut flags = ConfigLayer::empty(Layer::Flags);
        let command = |flags: &ConfigLayer| Command::Devices {
            flags: Box::new(flags.clone()),
        };
        assert_eq!(parse(&argv(&["devices"]))?, command(&flags));
        flags.data_dir = Some("/srv/ch".to_string());
        let line = ["devices", "--data-dir", "/srv/ch"];
        assert_eq!(parse(&argv(&line))?, command(&flags));

        let refused = |arguments: &[&str]| parse(&argv(&[&["devices"], arguments].concat())).err();
        assert_eq!(
            refused(&["lamp"]),
            Some(ParseError::UnexpectedArgument("lamp".to_string()))
        );
        assert_eq!(
            refused(&["--port", "4001"]),
            Some(ParseError::UnknownFlag("--port".to_string()))
        );
        assert_eq!(
            refused(&["--data-dir"]),
            Some(ParseError::MissingValue("--data-dir".to_string()))
        );
        Ok(())
    }

    #[test]
    fn what_a_person_wants_of_matter_goes_to_the_home() -> TestResult {
        let flags = |data_dir: Option<&str>| {
            let mut flags = ConfigLayer::empty(Layer::Flags);
            flags.data_dir = data_dir.map(str::to_string);
            Box::new(flags)
        };
        let order = |words: &[&str], data_dir| Command::Order {
            to: "matter",
            words: argv(words),
            asks: &[],
            flags: flags(data_dir),
        };
        let cases: [(&[&str], Command); 7] = [
            // The digits as they stand on the box, in one piece or in several.
            (
                &["add", "3497-011-2332"],
                order(&["add", "3497-011-2332"], None),
            ),
            (
                &["add", "3497", "011", "--data-dir", "/srv/ch", "2332"],
                order(&["add", "3497 011 2332"], Some("/srv/ch")),
            ),
            (&["add", "MT:Y.K9"], order(&["add", "MT:Y.K9"], None)),
            // Without it somebody is asked: what stands in a command is in the
            // list of programs, and in what the shell remembers.
            (
                &["add", "--data-dir", "/srv/ch"],
                Command::Order {
                    to: "matter",
                    words: argv(&["add"]),
                    asks: CODE,
                    flags: flags(Some("/srv/ch")),
                },
            ),
            (&["devices"], order(&["devices"], None)),
            (
                &["remove", "light.porch"],
                Command::OrderAfterAsking {
                    to: "matter",
                    words: argv(&["remove", "light.porch"]),
                    flags: flags(None),
                },
            ),
            (
                &["remove", "--yes", "light.porch"],
                order(&["remove", "light.porch", "--yes"], None),
            ),
        ];
        for (arguments, expected) in cases {
            let line = [&["matter"], arguments].concat();
            assert_eq!(parse(&argv(&line))?, expected, "{line:?}");
        }
        let topic = Some("matter".to_string());
        assert_eq!(
            parse(&argv(&["matter", "--help"]))?,
            Command::Help { topic }
        );
        Ok(())
    }

    #[test]
    fn only_a_yes_is_a_yes() {
        for answer in ["y\n", "yes\r\n", " Yes "] {
            assert!(agrees(answer), "{answer:?}");
        }
        for answer in ["", "\n", "n", "no", "yesterday", "y n"] {
            assert!(!agrees(answer), "{answer:?}");
        }
    }

    #[test]
    fn an_order_for_matter_is_complete_and_has_nothing_else() {
        let refused = |arguments: &[&str]| parse(&argv(&[&["matter"], arguments].concat())).err();
        for arguments in [&[][..], &["remove"], &["remove", "--yes"]] {
            let error = refused(arguments);
            assert!(
                matches!(error, Some(ParseError::MissingArgument(_))),
                "{arguments:?}: {error:?}"
            );
        }
        assert_eq!(
            refused(&["leave"]),
            Some(ParseError::UnknownCommand("matter leave".to_string()))
        );
        for arguments in [["add", "--yes"], ["devices", "--yes"]] {
            assert_eq!(
                refused(&arguments),
                Some(ParseError::UnknownFlag("--yes".to_string()))
            );
        }
        for arguments in [&["devices", "lamp"][..], &["remove", "a", "lamp"]] {
            assert_eq!(
                refused(arguments),
                Some(ParseError::UnexpectedArgument("lamp".to_string()))
            );
        }
    }

    #[test]
    fn what_a_person_wants_of_the_sign_ins_goes_to_the_home() -> TestResult {
        let parsed = |words: &[&str]| parse(&argv(&[&["device-sign-in"], words].concat()));
        for (words, expected) in [
            (&[][..], &["list"][..]),
            (&["add", "garage"], &["add", "garage"]),
            (&["remove", "garage"], &["remove", "garage"]),
        ] {
            let order = Command::Order {
                to: "device-sign-in",
                words: argv(expected),
                asks: &[],
                flags: Box::new(ConfigLayer::empty(Layer::Flags)),
            };
            assert_eq!(parsed(words)?, order);
        }
        for words in [&["add"][..], &["remove"]] {
            let error = parsed(words).err();
            assert!(matches!(error, Some(ParseError::MissingArgument(_))));
        }
        let error = parsed(&["add", "garage", "door"]).err();
        assert_eq!(error, Some(ParseError::UnexpectedArgument("door".into())));
        let error = parsed(&["show"]).err();
        let unknown = ParseError::UnknownCommand("device-sign-in show".into());
        assert_eq!(error, Some(unknown));
        Ok(())
    }

    #[test]
    fn what_a_person_wants_of_zigbee_goes_to_the_home() -> TestResult {
        let order = |words: &[&str], data_dir: Option<&str>| {
            let mut flags = ConfigLayer::empty(Layer::Flags);
            flags.data_dir = data_dir.map(str::to_string);
            Command::Order {
                to: "zigbee",
                words: argv(words),
                asks: &[],
                flags: Box::new(flags),
            }
        };
        let with_a_code = Command::Order {
            to: "zigbee",
            words: argv(&["join"]),
            asks: LABEL,
            flags: Box::new(ConfigLayer::empty(Layer::Flags)),
        };
        let cases: [(&[&str], Command); 7] = [
            (&["join"], order(&["join"], None)),
            (
                &["join", "--data-dir", "/srv/ch"],
                order(&["join"], Some("/srv/ch")),
            ),
            (&["join", "--code"], with_a_code),
            (&["devices"], order(&["devices"], None)),
            (
                &["remove", "light.porch"],
                order(&["remove", "light.porch"], None),
            ),
            (&["new-network"], order(&["new-network"], None)),
            (
                &["new-network", "--forget-devices"],
                order(&["new-network", "--forget-devices"], None),
            ),
        ];
        for (arguments, expected) in cases {
            let line = [&["zigbee"], arguments].concat();
            assert_eq!(parse(&argv(&line))?, expected, "{line:?}");
        }
        let topic = Some("zigbee".to_string());
        for line in [&["zigbee", "--help"][..], &["zigbee", "join", "-h"]] {
            let topic = topic.clone();
            assert_eq!(parse(&argv(line))?, Command::Help { topic });
        }
        Ok(())
    }

    #[test]
    fn an_order_for_zigbee_is_complete_and_has_nothing_else() {
        let refused = |arguments: &[&str]| parse(&argv(&[&["zigbee"], arguments].concat())).err();
        for arguments in [&[][..], &["remove"]] {
            let error = refused(arguments);
            assert!(
                matches!(error, Some(ParseError::MissingArgument(_))),
                "{arguments:?}: {error:?}"
            );
        }
        // Everybody on this computer can read a command line.
        assert_eq!(
            refused(&["join", "--code", "83 fe"]),
            Some(ParseError::UnexpectedArgument("83 fe".to_string()))
        );
        assert_eq!(
            refused(&["leave"]),
            Some(ParseError::UnknownCommand("zigbee leave".to_string()))
        );
        for (arguments, flag) in [
            (["devices", "--code"], "--code"),
            (["join", "--forget-devices"], "--forget-devices"),
        ] {
            assert_eq!(
                refused(&arguments),
                Some(ParseError::UnknownFlag(flag.to_string()))
            );
        }
        for arguments in [&["join", "lamp"][..], &["remove", "a", "lamp"]] {
            assert_eq!(
                refused(arguments),
                Some(ParseError::UnexpectedArgument("lamp".to_string()))
            );
        }
    }

    #[test]
    fn node_list_and_join_parse() -> TestResult {
        assert_eq!(parse(&argv(&["node", "list"]))?, Command::NodeList);
        assert_eq!(
            parse(&argv(&["node", "join", "INVITE-123"]))?,
            Command::NodeJoin {
                invite: "INVITE-123".to_string()
            }
        );
        Ok(())
    }

    #[test]
    fn node_join_without_invite_errors() {
        assert!(matches!(
            parse(&argv(&["node", "join"])),
            Err(ParseError::MissingArgument(_))
        ));
    }

    #[test]
    fn node_join_extra_argument_errors() -> TestResult {
        let err = parse(&argv(&["node", "join", "a", "b"]))
            .err()
            .ok_or("parse accepted an invalid command line")?;
        assert_eq!(err, ParseError::UnexpectedArgument("b".to_string()));
        Ok(())
    }

    #[test]
    fn backup_with_and_without_dest() -> TestResult {
        let flags = || Box::new(ConfigLayer::empty(Layer::Flags));
        assert_eq!(
            parse(&argv(&["backup"]))?,
            Command::Backup {
                dest: None,
                print_key: false,
                flags: flags()
            }
        );
        assert_eq!(
            parse(&argv(&["backup", "/tmp/b"]))?,
            Command::Backup {
                dest: Some("/tmp/b".to_string()),
                print_key: false,
                flags: flags()
            }
        );
        Ok(())
    }

    #[test]
    fn restore_requires_source() -> TestResult {
        assert!(matches!(
            parse(&argv(&["restore"])),
            Err(ParseError::MissingArgument(_))
        ));
        assert_eq!(
            parse(&argv(&["restore", "/tmp/b"]))?,
            Command::Restore {
                src: "/tmp/b".to_string(),
                replace: false,
                flags: Box::new(ConfigLayer::empty(Layer::Flags)),
            }
        );
        Ok(())
    }

    #[test]
    fn the_words_and_options_about_copies() -> TestResult {
        let mut flags = Box::new(ConfigLayer::empty(Layer::Flags));
        flags.data_dir = Some("/data".to_string());
        let with = |words: &[&str]| parse(&argv(&[words, &["--data-dir", "/data"]].concat()));
        let command = with(&["restore", "--replace", "/tmp/b"])?;
        assert_eq!(
            command,
            Command::Restore {
                src: "/tmp/b".to_string(),
                replace: true,
                flags: flags.clone(),
            }
        );
        assert_eq!(
            with(&["backup", "check", "/tmp/b"])?,
            Command::BackupCheck {
                file: "/tmp/b".to_string(),
                flags: flags.clone(),
            }
        );
        let new_key = |print_key| Command::BackupNewKey {
            print_key,
            flags: flags.clone(),
        };
        assert_eq!(with(&["backup", "new-key"])?, new_key(false));
        assert_eq!(with(&["backup", "new-key", "--print-key"])?, new_key(true));
        let keep = Command::BackupKeep {
            keep: [3, 2, 1],
            flags: flags.clone(),
        };
        assert_eq!(with(&["backup", "keep", "3", "2", "1"])?, keep);
        assert!(matches!(
            with(&["backup", "keep", "3", "2"]),
            Err(ParseError::MissingArgument(_))
        ));
        assert!(matches!(
            with(&["backup", "keep", "3", "2", "-1"]),
            Err(ParseError::UnknownFlag(_))
        ));
        assert!(matches!(
            with(&["backup", "keep", "3", "2", "many"]),
            Err(ParseError::BadValue { .. })
        ));
        let unknown = ParseError::UnknownFlag("--print-key".to_string());
        assert_eq!(with(&["restore", "a", "--print-key"]), Err(unknown));
        assert_eq!(
            with(&["backup", "status"])?,
            Command::BackupStatus { flags }
        );
        let unknown = ParseError::UnknownFlag("--replace".to_string());
        assert_eq!(with(&["backup", "--replace"]), Err(unknown));
        for (words, extra) in [
            (&["backup", "a", "b"][..], "b"),
            (&["backup", "check", "a", "b"], "b"),
            (&["backup", "new-key", "b"], "b"),
            (&["restore", "a", "b"], "b"),
        ] {
            let error = ParseError::UnexpectedArgument(extra.to_string());
            assert_eq!(with(words), Err(error), "{words:?}");
        }
        assert!(matches!(
            with(&["backup", "check"]),
            Err(ParseError::MissingArgument(_))
        ));
        Ok(())
    }

    #[test]
    fn unknown_command_errors() -> TestResult {
        let err = parse(&argv(&["frobnicate"]))
            .err()
            .ok_or("parse accepted an invalid command line")?;
        assert_eq!(err, ParseError::UnknownCommand("frobnicate".to_string()));
        Ok(())
    }

    #[test]
    fn top_level_help_and_version_flags() -> TestResult {
        assert_eq!(parse(&argv(&["--help"]))?, Command::Help { topic: None });
        assert_eq!(parse(&argv(&["-h"]))?, Command::Help { topic: None });
        assert_eq!(parse(&argv(&["--version"]))?, Command::Version);
        assert_eq!(parse(&argv(&["-V"]))?, Command::Version);
        Ok(())
    }

    #[test]
    fn help_with_topic_parses() -> TestResult {
        assert_eq!(
            parse(&argv(&["help", "run"]))?,
            Command::Help {
                topic: Some("run".to_string())
            }
        );
        assert_eq!(parse(&argv(&["help"]))?, Command::Help { topic: None });
        Ok(())
    }

    #[test]
    fn per_command_help_flag_routes_to_help() -> TestResult {
        assert_eq!(
            parse(&argv(&["run", "--help"]))?,
            Command::Help {
                topic: Some("run".to_string())
            }
        );
        Ok(())
    }

    #[test]
    fn help_text_is_grandma_friendly() {
        // Top-level and every topic must avoid implementation jargon (§6.3).
        let banned = [
            "pod",
            "kubelet",
            "etcd",
            "namespace",
            "rbac",
            "mqtt",
            "k3s",
            "container",
            "manifest",
            "yaml",
        ];
        let topics = [
            None,
            Some("run"),
            Some("devices"),
            Some("status"),
            Some("config"),
            Some("node"),
            Some("backup"),
            Some("restore"),
            Some("version"),
        ];
        for t in topics {
            let text = help_text(t).to_ascii_lowercase();
            for b in banned {
                assert!(!text.contains(b), "help topic {t:?} leaks jargon `{b}`");
            }
        }
    }

    /// What the overview calls each command that cannot do its work yet, and
    /// the page that explains it.
    const NOT_READY: [(&str, &str); 3] = [
        ("status", "status"),
        ("node list", "node"),
        ("node join", "node"),
    ];

    #[test]
    fn the_overview_marks_the_commands_that_are_not_ready_yet() -> TestResult {
        let overview = help_text(None);
        let (ready, not_ready) = overview
            .split_once("Not ready yet")
            .ok_or("nothing is marked")?;
        let lists = |part: &str, command: &str| {
            part.lines().any(|line| {
                line.trim_start()
                    .strip_prefix(command)
                    .is_some_and(|rest| rest.starts_with("  "))
            })
        };
        for (command, _) in NOT_READY {
            assert!(!lists(ready, command), "{command}: {overview}");
            assert!(lists(not_ready, command), "{command}: {overview}");
        }
        for command in [
            "run",
            "devices",
            "check-automations",
            "check-config",
            "found",
            "hue pair",
            "hue find",
            "hue forget",
            "matter add",
            "matter devices",
            "matter remove",
            "unifi phones",
            "vicare sign-in",
            "config show",
            "backup",
            "restore",
            "version",
        ] {
            assert!(lists(ready, command), "{command}: {overview}");
            assert!(!lists(not_ready, command), "{command}: {overview}");
        }
        Ok(())
    }

    #[test]
    fn the_page_of_a_command_that_is_not_ready_yet_says_so() {
        for (_, topic) in NOT_READY {
            let page = help_text(Some(topic));
            assert!(page.contains("Not ready yet"), "{page}");
        }
        for topic in [
            "run",
            "devices",
            "check-automations",
            "check-config",
            "found",
            "hue",
            "matter",
            "unifi",
            "vicare",
            "zigbee",
            "config",
            "version",
        ] {
            let page = help_text(Some(topic));
            assert!(!page.contains("Not ready yet"), "{page}");
        }
    }

    #[test]
    fn unknown_help_topic_falls_back_to_overview() {
        let overview = help_text(None);
        assert_eq!(help_text(Some("nonsense")), overview);
    }

    #[test]
    fn the_device_port_is_an_option_of_every_start() -> TestResult {
        for command in ["run", "server", "serve", "agent", "etcd"] {
            let flags = match parse(&argv(&[command, "--device-port", "2883"]))? {
                Command::Run { flags } | Command::Serve { flags, .. } => flags,
                other => return Err(format!("{command}: got {other:?}").into()),
            };
            assert_eq!(flags.device_port, Some(2883), "{command}");
            assert_eq!(flags.bind_port, None, "{command}");
        }
        Ok(())
    }

    #[test]
    fn a_device_port_that_is_no_port_errors() {
        for value in ["", "lamp", "-1", "65536", "1883x"] {
            assert_eq!(
                parse(&argv(&["server", "--device-port", value])).err(),
                Some(ParseError::BadValue {
                    flag: "--device-port".to_string(),
                    value: value.to_string()
                })
            );
        }
        assert_eq!(
            parse(&argv(&["server", "--device-port"])).err(),
            Some(ParseError::MissingValue("--device-port".to_string()))
        );
    }

    /// The settings on the command line of a command that starts something.
    fn flags_of(parts: &[&str]) -> Result<ConfigLayer, Box<dyn std::error::Error>> {
        match parse(&argv(parts))? {
            Command::Run { flags } | Command::Serve { flags, .. } => Ok(*flags),
            other => Err(format!("{parts:?}: got {other:?}").into()),
        }
    }

    #[test]
    fn the_address_for_the_devices_is_an_option_of_every_start() -> TestResult {
        for command in ["run", "server", "serve", "agent", "etcd"] {
            let flags = flags_of(&[command, "--device-bind", "127.0.0.3"])?;
            assert_eq!(flags.device_addr.as_deref(), Some("127.0.0.3"), "{command}");
            assert_eq!(flags.bind_addr, None, "{command}");
            // The address of the home itself is another option.
            let flags = flags_of(&[command, "--bind", "127.0.0.2"])?;
            assert_eq!(flags.device_addr, None, "{command}");
            assert_eq!(flags.bind_addr.as_deref(), Some("127.0.0.2"), "{command}");
        }
        Ok(())
    }

    #[test]
    fn an_address_for_the_devices_that_is_missing_errors() {
        assert_eq!(
            parse(&argv(&["server", "--device-bind"])).err(),
            Some(ParseError::MissingValue("--device-bind".to_string()))
        );
    }

    #[test]
    fn the_place_of_the_page_is_an_option_of_every_start() -> TestResult {
        for command in ["run", "server", "serve", "agent", "etcd"] {
            let line = [
                command,
                "--portal-bind",
                "127.0.0.4",
                "--portal-port",
                "4123",
            ];
            let expected = ConfigLayer {
                portal_addr: Some("127.0.0.4".to_string()),
                portal_port: Some(4123),
                ..ConfigLayer::empty(Layer::Flags)
            };
            assert_eq!(flags_of(&line)?, expected, "{command}");
        }
        for option in ["--portal-bind", "--portal-port"] {
            assert_eq!(
                parse(&argv(&["run", option])).err(),
                Some(ParseError::MissingValue(option.to_string()))
            );
        }
        for value in ["", "page", "-1", "65536"] {
            assert_eq!(
                parse(&argv(&["run", "--portal-port", value])).err(),
                Some(ParseError::BadValue {
                    flag: "--portal-port".to_string(),
                    value: value.to_string()
                })
            );
        }
        Ok(())
    }

    #[test]
    fn the_help_explains_the_address_for_the_devices() {
        let help = help_text(Some("run"));
        assert!(help.contains("--device-bind <address>"), "{help}");
    }

    /// What `help` says about `option`: its line and those that go on with it.
    fn about(help: &str, option: &str) -> Option<String> {
        let mut lines = help.lines().skip_while(|line| {
            line.trim_start()
                .strip_prefix(option)
                .is_none_or(|rest| !rest.starts_with(' '))
        });
        let mut text = lines.next()?.to_string();
        for line in lines.take_while(|line| !line.trim_start().starts_with("--")) {
            text.push_str(line);
        }
        Some(text)
    }

    #[test]
    fn the_help_names_what_applies_when_an_option_is_left_out() -> TestResult {
        let defaults = ConfigLayer::defaults();
        let options = [
            ("--data-dir", defaults.data_dir),
            ("--bind", defaults.bind_addr),
            ("--port", defaults.bind_port.map(|port| port.to_string())),
            ("--device-bind", defaults.device_addr),
            (
                "--device-port",
                defaults.device_port.map(|port| port.to_string()),
            ),
            ("--portal-bind", defaults.portal_addr),
            (
                "--portal-port",
                defaults.portal_port.map(|port| port.to_string()),
            ),
            (
                "--log-level",
                defaults
                    .log_level
                    .map(|level| format!("{} unless you say", level.as_str())),
            ),
        ];
        for (option, default) in options {
            let default = default.ok_or_else(|| format!("no default for `{option}`"))?;
            for page in ["run", "server", "serve"] {
                let text = about(&help_text(Some(page)), option)
                    .ok_or_else(|| format!("{page}: nothing on `{option}`"))?;
                assert!(text.contains(&default), "{default} is not in: {text}");
            }
        }
        Ok(())
    }

    /// The options that `page` explains, one after the other.
    fn options_on(page: &str) -> Vec<&str> {
        page.lines()
            .filter_map(|line| line.split_whitespace().next())
            .filter(|word| word.starts_with("--"))
            .collect()
    }

    #[test]
    fn the_pages_of_run_and_server_explain_every_option() {
        let options = [
            "--name",
            "--role",
            "--data-dir",
            "--bind",
            "--port",
            "--device-bind",
            "--device-port",
            "--portal-bind",
            "--portal-port",
            "--log-level",
        ];
        for topic in ["server", "serve"] {
            assert_eq!(options_on(&help_text(Some(topic))), options, "{topic}");
        }
        let run = help_text(Some("run"));
        assert_eq!(options_on(&run), [&options[..], &["--plan"]].concat());
    }

    /// An option four columns from the left, what it is about in the 26th.
    #[test]
    fn the_options_stand_in_columns() -> TestResult {
        for topic in [
            "run",
            "devices",
            "check-automations",
            "server",
            "agent",
            "etcd",
        ] {
            let page = help_text(Some(topic));
            let (_, options) = page.split_once("Options:\n").ok_or("no options")?;
            for line in options.lines().take_while(|line| !line.is_empty()) {
                let text = line.trim_start();
                let column = if text.starts_with("--") { 4 } else { 25 };
                assert_eq!(line.len() - text.len(), column, "{topic}: {line}");
            }
        }
        Ok(())
    }

    /// `agent` and `etcd` take every option of `server`, but only these three
    /// make a difference to them.
    #[test]
    fn the_pages_of_agent_and_etcd_say_what_they_do_not_do() {
        for (topic, not_done) in [
            ("agent", "does not join another home yet"),
            ("etcd", "without the port for your devices"),
            ("etcd", "without the page of your home"),
        ] {
            let page = help_text(Some(topic));
            assert!(page.contains(not_done), "{page}");
            assert_eq!(options_on(&page), ["--name", "--bind", "--port"], "{page}");
            for option in [
                "--role",
                "--data-dir",
                "--device-bind",
                "--device-port",
                "--portal-bind",
                "--portal-port",
                "--log-level",
            ] {
                assert!(page.contains(&format!("`{option}`")), "{option}: {page}");
            }
        }
    }

    #[test]
    fn every_command_shows_a_page_of_its_own_when_it_is_asked_for_help() -> TestResult {
        let commands: [(&[&str], &str); 35] = [
            (&["run"], "run"),
            (&["devices"], "devices"),
            (&["check-automations"], "check-automations"),
            (&["check-automations", "rules.yaml"], "check-automations"),
            (&["check-config"], "check-config"),
            (&["certificate"], "certificate"),
            (&["found"], "found"),
            (&["hue"], "hue"),
            (&["hue", "pair"], "hue"),
            (&["hue", "find"], "hue"),
            (&["hue", "forget"], "hue"),
            (&["matter"], "matter"),
            (&["matter", "add"], "matter"),
            (&["unifi"], "unifi"),
            (&["unifi", "phones"], "unifi"),
            (&["vicare"], "vicare"),
            (&["vicare", "sign-in"], "vicare"),
            (&["zigbee"], "zigbee"),
            (&["zigbee", "join"], "zigbee"),
            (&["device-sign-in"], "device-sign-in"),
            (&["device-sign-in", "add"], "device-sign-in"),
            (&["server"], "server"),
            (&["serve"], "server"),
            (&["agent"], "agent"),
            (&["etcd"], "etcd"),
            (&["status"], "status"),
            (&["config"], "config"),
            // Two names for one command.
            (&["config", "check"], "check-config"),
            (&["config", "show"], "config"),
            (&["node"], "node"),
            (&["node", "list"], "node"),
            (&["node", "join"], "node"),
            (&["backup"], "backup"),
            (&["restore"], "restore"),
            (&["version"], "version"),
        ];
        let overview = help_text(None);
        for (command, topic) in commands {
            for flag in ["-h", "--help"] {
                let line = [command, &[flag]].concat();
                let help = Command::Help {
                    topic: Some(topic.to_string()),
                };
                assert_eq!(parse(&argv(&line))?, help, "{line:?}");
            }
            assert_ne!(help_text(Some(topic)), overview, "{topic}");
            // `help` with the command as it is typed.
            if command != ["config", "check"] {
                assert_eq!(help_text(Some(command[0])), help_text(Some(topic)));
            }
        }
        Ok(())
    }

    #[test]
    fn the_help_only_names_commands_that_there_are() -> TestResult {
        let mut named = 0;
        for topic in [
            None,
            Some("run"),
            Some("devices"),
            Some("check-automations"),
            Some("check-config"),
            Some("certificate"),
            Some("hue"),
            Some("matter"),
            Some("unifi"),
            Some("vicare"),
            Some("zigbee"),
            Some("device-sign-in"),
            Some("server"),
            Some("agent"),
            Some("etcd"),
            Some("status"),
            Some("config"),
            Some("node"),
            Some("backup"),
            Some("restore"),
            Some("version"),
        ] {
            let page = help_text(topic);
            // What stands between two backquotes, on one line or on two.
            for quoted in page.split('`').skip(1).step_by(2) {
                let mut words = quoted.split_whitespace();
                if words.next() == Some("cave-home") {
                    let line: Vec<String> = words.map(str::to_string).collect();
                    parse(&line).map_err(|error| format!("`{quoted}`: {error}"))?;
                    named += 1;
                }
            }
        }
        assert!(named > 0, "the help names no command");
        Ok(())
    }

    /// What needs no line in the settings, by the first table of
    /// `docs/devices/README.md`.
    #[test]
    fn the_page_of_the_settings_says_what_is_there_without_them() -> TestResult {
        let page = help_text(Some("check-config"));
        let page = page.split_whitespace().collect::<Vec<_>>().join(" ");
        let (_, without) = page.split_once("Without the file ").ok_or("no such part")?;
        let (without, _) = without.split_once(". ").ok_or("no end")?;
        for expected in ["Tasmota", "introduce themselves", "Hue", "Matter", "rules"] {
            assert!(without.contains(expected), "{expected}: {without}");
        }
        Ok(())
    }

    #[test]
    fn the_page_of_run_says_how_more_than_lamps_gets_into_the_home() -> TestResult {
        let page = help_text(Some("run"));
        let (intro, _) = page.split_once("Options:").ok_or("no options")?;
        assert!(intro.contains("`cave-home found`"), "{intro}");
        Ok(())
    }

    /// The program has cameras of `UniFi` without their pictures, and no voice
    /// control yet (`crate::server::starts`).
    #[test]
    fn the_page_of_run_does_not_promise_what_is_not_there_yet() -> TestResult {
        let page = help_text(Some("run"));
        let (intro, _) = page.split_once("Options:").ok_or("no options")?;
        let intro = intro.split_whitespace().collect::<Vec<_>>().join(" ");
        for sentence in intro.split(". ") {
            let missing = ["camera", "voice"]
                .iter()
                .any(|part| sentence.to_ascii_lowercase().contains(part));
            assert!(!missing || sentence.contains("not ready yet"), "{sentence}");
            assert!(
                !sentence.starts_with("Cameras"),
                "there are some: {sentence}"
            );
        }
        // What there is: the page and its sign-in, the devices and theirs, and
        // the rules.
        for expected in [
            "the page of your home",
            "portal-sign-in.txt",
            "Tasmota",
            crate::sign_in::FILE_NAME,
            "follows the rules",
            "`cave-home help check-automations`",
            "`cave-home help check-config`",
        ] {
            assert!(intro.contains(expected), "{expected}: {intro}");
        }
        Ok(())
    }

    /// Nobody is to wonder why the page does not show it.
    #[test]
    fn the_name_on_the_page_is_said_to_stand_somewhere_else() -> TestResult {
        for topic in ["run", "server", "agent", "etcd"] {
            let page = help_text(Some(topic));
            let text = about(&page, "--name").ok_or("not explained")?;
            assert!(text.contains("check-config"), "{topic}: {text}");
        }
        Ok(())
    }

    #[test]
    fn the_page_about_the_rules_says_where_they_are_and_what_the_check_does() -> TestResult {
        let page = help_text(Some("check-automations"));
        let words = page.split_whitespace().collect::<Vec<_>>().join(" ");
        for expected in [
            crate::automations::FILE_NAME,
            "in its data folder",
            "Home Assistant",
            "when it starts",
            "changes nothing",
            "failing exit code",
            "`cave-home devices`",
            "put `sudo` in front",
        ] {
            assert!(words.contains(expected), "{expected}: {page}");
        }
        assert_eq!(options_on(&page), ["--data-dir"]);
        let folder = ConfigLayer::defaults().data_dir.ok_or("no default")?;
        let text = about(&page, "--data-dir").ok_or("not explained")?;
        assert!(text.contains(&folder), "{text}");
        // The words of the home, but for the name of the file.
        let lower = page.to_ascii_lowercase();
        let lower = lower.replace(crate::automations::FILE_NAME, "");
        for word in [
            "yaml", "mqtt", "server", "node", "config", "parse", "syntax", "trigger", "entity",
        ] {
            assert!(!lower.contains(word), "`{word}` in: {page}");
        }
        Ok(())
    }

    #[test]
    fn the_help_names_every_level_of_detail() -> TestResult {
        for topic in ["run", "server"] {
            let text = about(&help_text(Some(topic)), "--log-level").ok_or("not explained")?;
            for level in ["error", "warn", "info", "debug", "trace"] {
                assert!(text.contains(level), "{level}: {text}");
            }
            assert!(!text.contains("no difference"), "{text}");
        }
        Ok(())
    }

    /// The service of the package has a file for its options.
    #[test]
    fn the_page_of_config_says_which_settings_it_shows_and_who_looks_at_the_others() {
        let page = help_text(Some("config"));
        for expected in [crate::options::PATH, "`cave-home check-config`"] {
            assert!(page.contains(expected), "{expected}: {page}");
        }
    }

    #[test]
    fn the_page_about_the_settings_says_where_they_are_and_what_the_check_does() {
        let page = help_text(Some("check-config"));
        let words = page.split_whitespace().collect::<Vec<_>>().join(" ");
        for expected in [
            "configuration.yaml",
            "in its data folder",
            "Home Assistant",
            "when it starts",
            "changes nothing",
            "failing exit code",
            "put `sudo` in front",
            "goes on with what stood there before",
        ] {
            assert!(words.contains(expected), "{expected}: {page}");
        }
        assert_eq!(options_on(&page), ["--data-dir"]);
        // The words of the home, but for the names of the file and the command.
        let lower = page.to_ascii_lowercase();
        let lower = lower
            .replace("configuration.yaml", "")
            .replace("check-config", "");
        for word in [
            "yaml", "mqtt", "server", "node", "config", "section", "syntax",
        ] {
            assert!(!lower.contains(word), "`{word}` in: {page}");
        }
    }

    #[test]
    fn somebody_signs_in_with_the_maker_and_out_again() -> TestResult {
        for (word, what) in [("sign-in", SignInOrOut::In), ("sign-out", SignInOrOut::Out)] {
            let mut flags = ConfigLayer::empty(Layer::Flags);
            let command = parse(&argv(&["vicare", word]))?;
            let expected = |flags: &ConfigLayer| Command::Vicare {
                what,
                flags: Box::new(flags.clone()),
            };
            assert_eq!(command, expected(&flags));
            flags.data_dir = Some("/srv/ch".to_string());
            let command = parse(&argv(&["vicare", word, "--data-dir", "/srv/ch"]))?;
            assert_eq!(command, expected(&flags));
        }
        for (arguments, expected) in [
            (
                &[][..],
                ParseError::MissingArgument("vicare action (sign-in or sign-out)"),
            ),
            (
                &["pair"],
                ParseError::UnknownCommand("vicare pair".to_string()),
            ),
            (
                &["sign-in", "a-name"],
                ParseError::UnexpectedArgument("a-name".to_string()),
            ),
            (
                &["sign-in", "--password"],
                ParseError::UnknownFlag("--password".to_string()),
            ),
        ] {
            let line = [&["vicare"], arguments].concat();
            assert_eq!(parse(&argv(&line)).err(), Some(expected), "{arguments:?}");
        }
        Ok(())
    }

    #[test]
    fn what_was_found_is_shown_and_ignored_one_thing_at_a_time() -> TestResult {
        let parsed = |arguments: &[&str]| parse(&argv(&[&["found"], arguments].concat()));
        let mut flags = Box::new(ConfigLayer::empty(Layer::Flags));
        flags.data_dir = Some("/srv/home".to_string());
        for (arguments, wanted) in [
            (&[][..], Found::List),
            (&["--json"], Found::Json),
            (&["--ignore", "wled:1"], Found::Ignore("wled:1".to_string())),
            (&["--notice", "wled:1"], Found::Notice("wled:1".to_string())),
        ] {
            let arguments = [&["--data-dir", "/srv/home"], arguments].concat();
            let flags = flags.clone();
            assert_eq!(parsed(&arguments)?, Command::Found { wanted, flags });
        }
        for (arguments, error) in [
            (
                &["--ignore"][..],
                ParseError::MissingValue("--ignore".to_string()),
            ),
            (
                &["--json", "--ignore", "x"],
                ParseError::UnexpectedArgument("--ignore".to_string()),
            ),
            (&["x"], ParseError::UnexpectedArgument("x".to_string())),
            (&["--port"], ParseError::UnknownFlag("--port".to_string())),
        ] {
            assert_eq!(parsed(arguments).err(), Some(error), "{arguments:?}");
        }
        Ok(())
    }

    #[test]
    fn the_phones_of_a_console_are_shown() -> TestResult {
        let parsed = |arguments: &[&str]| parse(&argv(&[&["unifi"], arguments].concat()));
        let mut flags = ConfigLayer::empty(Layer::Flags);
        flags.data_dir = Some("/srv/ch".to_string());
        let command = Command::UnifiPhones {
            flags: Box::new(flags),
        };
        assert_eq!(parsed(&["phones", "--data-dir", "/srv/ch"])?, command);
        for (arguments, expected) in [
            (
                &[][..],
                ParseError::MissingArgument("unifi action (phones)"),
            ),
            (
                &["phones", "192.0.2.1"],
                ParseError::UnexpectedArgument("192.0.2.1".to_string()),
            ),
            (
                &["doors"],
                ParseError::UnknownCommand("unifi doors".to_string()),
            ),
        ] {
            assert_eq!(parsed(arguments).err(), Some(expected), "{arguments:?}");
        }
        Ok(())
    }

    #[test]
    fn a_hue_bridge_is_found_or_named_and_can_be_forgotten() -> TestResult {
        let flags = |data_dir: Option<&str>| {
            let mut flags = ConfigLayer::empty(Layer::Flags);
            flags.data_dir = data_dir.map(str::to_string);
            Box::new(flags)
        };
        let pair = |address: Option<&str>, ask_hue, data_dir| Command::PairHue {
            address: address.map(str::to_string),
            ask_hue,
            flags: flags(data_dir),
        };
        let find = |ask_hue, data_dir| Command::FindHue {
            ask_hue,
            flags: flags(data_dir),
        };
        let forget = |bridge: Option<&str>, data_dir| Command::ForgetHue {
            bridge: bridge.map(str::to_string),
            flags: flags(data_dir),
        };
        let parsed = |arguments: &[&str]| parse(&argv(&[&["hue"], arguments].concat()));
        let folder = Some("/srv/ch");
        for (arguments, expected) in [
            // Hue on the internet is asked only by whoever says so.
            (&["pair"][..], pair(None, false, None)),
            (&["pair", "--ask-hue"], pair(None, true, None)),
            (
                &["pair", "192.0.2.20"],
                pair(Some("192.0.2.20"), false, None),
            ),
            (
                &["pair", "--data-dir", "/srv/ch", "bridge"],
                pair(Some("bridge"), false, folder),
            ),
            (&["find"], find(false, None)),
            (
                &["find", "--ask-hue", "--data-dir", "/srv/ch"],
                find(true, folder),
            ),
            (&["forget"], forget(None, None)),
            (
                &["forget", "005301", "--data-dir", "/srv/ch"],
                forget(Some("005301"), folder),
            ),
        ] {
            assert_eq!(parsed(arguments)?, expected, "{arguments:?}");
        }
        let unexpected = |argument: &str| ParseError::UnexpectedArgument(argument.to_string());
        for (arguments, expected) in [
            (
                &[][..],
                ParseError::MissingArgument("hue action (pair, find or forget)"),
            ),
            (&["pair", "a", "b"], unexpected("b")),
            (&["pair", "a", "--ask-hue"], unexpected("--ask-hue")),
            (&["pair", "--ask-hue", "a"], unexpected("--ask-hue")),
            (&["find", "a"], unexpected("a")),
            (&["forget", "a", "b"], unexpected("b")),
            (
                &["forget", "--ask-hue"],
                ParseError::UnknownFlag("--ask-hue".to_string()),
            ),
            (
                &["press"],
                ParseError::UnknownCommand("hue press".to_string()),
            ),
        ] {
            assert_eq!(parsed(arguments).err(), Some(expected), "{arguments:?}");
        }
        Ok(())
    }

    #[test]
    fn the_help_explains_the_device_port_in_the_words_of_the_home() {
        let help = help_text(Some("run"));
        assert!(help.contains("--device-port <number>"), "{help}");
        // The words docs/ui-language.md keeps out of sight for the
        // messages of devices, on top of those of the test above.
        let banned = [
            "mqtt",
            "broker",
            "topic",
            "client",
            "publish",
            "subscribe",
            "credential",
            "token",
        ];
        let lower = help.to_ascii_lowercase();
        for word in banned {
            assert!(!lower.contains(word), "the help of `run` says `{word}`");
        }
    }
}
