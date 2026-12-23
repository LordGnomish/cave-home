// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
//
//! `cavehomectl unifi` — `UniFi` ecosystem command surface (ADR-009).
//!
//! Sub-trees mirror the four sub-crates:
//!   * `cavehomectl unifi network ...` — switches, APs, ports, clients.
//!   * `cavehomectl unifi protect ...` — Protect NVR + cameras + events.
//!   * `cavehomectl unifi access ...`  — door state, unlock, emergency.
//!   * `cavehomectl unifi talk ...`    — phones, calls, control.
//!
//! Charter v6 §6.3 / ADR-007 rendering rules apply: default output is
//! grandma-friendly; raw fields (MAC, port id, vlan, GUIDs) appear
//! only with `--verbose`.

use clap::{Arg, ArgAction, ArgMatches, Command};

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cave_home_unifi::access::{AccessClient, AccessConfig};
use cave_home_unifi::console::{Console, ConsoleKind};
use cave_home_unifi::home::remembered_certificate;
use cave_home_unifi::network::NetworkApi;
use cave_home_unifi::protect::ProtectApi;
use cave_home_unifi::render::{self, Lang, Section};
use cave_home_unifi::transport::{ReqwestTransport, certificate_at};
use cave_home_unifi::{ConsoleCertificate, ConsoleClient, Credentials, Fingerprint, UnifiError};

/// Build the top-level `unifi` command.
#[must_use]
pub fn cmd() -> Command {
    // No `arg_required_else_help` — the cross-agent dispatch contract
    // calls `unifi::run()` when no sub is given, and that prints a
    // summary and returns 0.
    Command::new("unifi")
        .about("Control your UniFi network, cameras, doors and intercoms")
        .subcommand(network_cmd())
        .subcommand(protect_cmd())
        .subcommand(access_cmd())
        .subcommand(talk_cmd())
        .subcommand(live_cmd())
}

/// `cavehomectl unifi live <target>` — connect to a real console (configured
/// via environment) and print live data through the `cave-home-unifi` client.
fn live_cmd() -> Command {
    Command::new("live")
        .about("Connect to a real UniFi console and show live data")
        .long_about(
            "Reads connection settings from the environment and talks to a real \
             UniFi console via the cave-home-unifi client:\n\
             \n  CAVEHOME_UNIFI_HOST      console host/IP (Network + Protect)\
             \n  CAVEHOME_UNIFI_API_KEY   API key, or USER+PASS below\
             \n  CAVEHOME_UNIFI_USER / CAVEHOME_UNIFI_PASS\
             \n  CAVEHOME_UNIFI_KIND      unifios (default) | legacy\
             \n  CAVEHOME_UNIFI_SITE      site name (default: default)\
             \n  CAVEHOME_ACCESS_HOST / CAVEHOME_ACCESS_TOKEN  (for doors)\
             \n  CAVEHOME_UNIFI_CERTIFICATE / CAVEHOME_ACCESS_CERTIFICATE\
             \n                           fingerprint of the certificate of your\
             \n                           console; the first time you read here\
             \n                           what to set\
             \n  CAVEHOME_DATA_DIR        where the home on this computer has its\
             \n                           data (default: /var/lib/cave-home); it\
             \n                           may know the certificate already",
        )
        .arg_required_else_help(true)
        .arg(
            Arg::new("target")
                .required(true)
                .value_parser(["devices", "clients", "cameras", "doors"])
                .help("Which live view to fetch"),
        )
}

fn network_cmd() -> Command {
    Command::new("network")
        .about("UniFi Network — switches, Wi-Fi noktası, ports, clients")
        .arg_required_else_help(true)
        .subcommand(Command::new("status").about("Show network health overview"))
        .subcommand(Command::new("devices").about("List switches + access points"))
        .subcommand(Command::new("clients").about("List connected devices (phones, laptops)"))
        .subcommand(
            Command::new("block")
                .about("Block a client by MAC address")
                .arg(Arg::new("mac").required(true)),
        )
        .subcommand(
            Command::new("unblock")
                .about("Unblock a client by MAC address")
                .arg(Arg::new("mac").required(true)),
        )
        .subcommand(
            Command::new("outlet")
                .about("Toggle a PoE outlet on a switch port")
                .arg(Arg::new("device").required(true))
                .arg(Arg::new("idx").required(true))
                .arg(
                    Arg::new("on")
                        .long("on")
                        .action(ArgAction::SetTrue)
                        .help("Turn the outlet on (default: off)"),
                ),
        )
}

fn protect_cmd() -> Command {
    Command::new("protect")
        .about("UniFi Protect — kamera ve kapı zili olayları")
        .arg_required_else_help(true)
        .subcommand(Command::new("status").about("Show NVR health"))
        .subcommand(Command::new("cameras").about("List adopted cameras"))
        .subcommand(Command::new("events").about("Show the last N events"))
        .subcommand(
            Command::new("seam")
                .about("Show the Protect ↔ Frigate ownership table")
                .subcommand(Command::new("list"))
                .subcommand(
                    Command::new("assign")
                        .arg(Arg::new("camera").required(true))
                        .arg(Arg::new("subsystem").required(true).value_parser([
                            "native",
                            "frigate-ml",
                            "frigate-only",
                        ])),
                ),
        )
}

fn access_cmd() -> Command {
    Command::new("access")
        .about("UniFi Access — kapı kilitleri ve geçiş kayıtları")
        .arg_required_else_help(true)
        .subcommand(Command::new("status").about("Show hub + emergency status"))
        .subcommand(Command::new("doors").about("List doors and lock state"))
        .subcommand(Command::new("events").about("Show the last N door events"))
        .subcommand(
            Command::new("unlock")
                .about("Temporarily unlock a door (lock-rule type=unlock)")
                .arg(Arg::new("door").required(true))
                .arg(
                    Arg::new("minutes")
                        .long("minutes")
                        .default_value("10")
                        .value_parser(clap::value_parser!(u32)),
                ),
        )
        .subcommand(
            Command::new("lockdown")
                .about("Trigger / clear emergency lockdown")
                .arg(
                    Arg::new("on")
                        .long("on")
                        .action(ArgAction::SetTrue)
                        .help("Activate lockdown; omit to clear"),
                ),
        )
}

fn talk_cmd() -> Command {
    Command::new("talk")
        .about("UniFi Talk — interkom telefon listesi ve çağrıları")
        .arg_required_else_help(true)
        .subcommand(Command::new("status").about("Show Talk hub roster summary"))
        .subcommand(Command::new("phones").about("List TalkPhones in the roster"))
        .subcommand(Command::new("incoming").about("Show active incoming calls"))
        .subcommand(
            Command::new("control")
                .about("Issue a control verb against a call")
                .arg(Arg::new("call").required(true))
                .arg(
                    Arg::new("verb")
                        .required(true)
                        .value_parser(["answer", "decline", "transfer", "end"]),
                ),
        )
}

/// Default dispatcher signature kept compatible with the cross-agent
/// stub in `cli/src/main.rs`.
#[must_use]
pub fn run() -> i32 {
    println!(
        "unifi: subcommand required. Try 'cavehomectl unifi network status', \
             'cavehomectl unifi protect cameras', or '--help'."
    );
    0
}

/// Verbose-aware dispatcher (Phase 1: prints help-style summaries
/// since the wire client isn't connected yet). Phase 2 ticket: pass
/// each subcommand to the matching crate's `XxxClient`.
#[must_use]
pub fn run_matched(matches: &ArgMatches, verbose: bool) -> i32 {
    match matches.subcommand() {
        Some(("network", sub)) => dispatch_network(sub, verbose),
        Some(("protect", sub)) => dispatch_protect(sub, verbose),
        Some(("access", sub)) => dispatch_access(sub, verbose),
        Some(("talk", sub)) => dispatch_talk(sub, verbose),
        Some(("live", sub)) => dispatch_live(sub, verbose),
        // No sub-pillar: keep the cross-agent contract — print the summary and
        // succeed (the same behaviour the bare `unifi::run()` gives).
        None => run(),
        Some((other, _)) => {
            eprintln!("unifi: unknown sub-pillar '{other}'.");
            2
        }
    }
}

fn dispatch_network(sub: &ArgMatches, verbose: bool) -> i32 {
    match sub.subcommand() {
        Some(("status", _)) => {
            println!("UniFi Network: Wi-Fi sağlıklı (demo).");
            if verbose {
                println!("  controller: not connected (Phase 2 wire-up pending)");
            }
            0
        }
        Some(("devices", _)) => {
            println!("Cihazlar:");
            println!("  • Salon switch (Switch)");
            println!("  • Üst kat Wi-Fi noktası (Wi-Fi noktası)");
            if verbose {
                println!("  ^-- demo data; wire-side fetch is Phase 2");
            }
            0
        }
        Some(("clients", _)) => {
            println!("Bağlı cihazlar:");
            println!("  • Anne iPhone");
            println!("  • Salon TV");
            0
        }
        Some(("block" | "unblock", m)) => {
            let mac = m.get_one::<String>("mac").map_or("", String::as_str);
            let verb = if sub.subcommand_name() == Some("block") {
                "engellendi"
            } else {
                "engel kaldırıldı"
            };
            println!("Cihaz {verb} (Phase 1 stub).");
            if verbose {
                println!("  raw mac: {mac}");
            }
            0
        }
        Some(("outlet", m)) => {
            let on = m.get_flag("on");
            let device = m.get_one::<String>("device").map_or("", String::as_str);
            let idx = m.get_one::<String>("idx").map_or("", String::as_str);
            println!(
                "Outlet {} (Phase 1 stub).",
                if on { "açıldı" } else { "kapandı" }
            );
            if verbose {
                println!("  raw device {device} port {idx}");
            }
            0
        }
        _ => 2,
    }
}

fn dispatch_protect(sub: &ArgMatches, verbose: bool) -> i32 {
    match sub.subcommand() {
        Some(("status", _)) => {
            println!("UniFi Protect: NVR ulaşılabilir (demo).");
            if verbose {
                println!("  REST bootstrap: Phase 2 wire-up pending");
            }
            0
        }
        Some(("cameras", _)) => {
            println!("Kameralar:");
            println!("  • Salon kamerası");
            println!("  • Ön kapı kamerası");
            0
        }
        Some(("events", _)) => {
            println!("Son olaylar: (demo)");
            println!("  • Ön kapı zili çaldı");
            println!("  • Salon kamerasında hareket");
            0
        }
        Some(("seam", seam_sub)) => match seam_sub.subcommand() {
            Some(("list", _)) => {
                println!("Frigate seam (kamera→sistem):");
                println!("  • Salon kamerası → UniFi Protect (Native)");
                println!("  • Garaj RTSP    → Frigate ML");
                0
            }
            Some(("assign", m)) => {
                let cam = m.get_one::<String>("camera").map_or("", String::as_str);
                let sys = m.get_one::<String>("subsystem").map_or("", String::as_str);
                println!("Kamera '{cam}' → '{sys}' atandı (Phase 1 stub).");
                if verbose {
                    println!("  persistence: in-memory only, M2 ticket");
                }
                0
            }
            _ => 2,
        },
        _ => 2,
    }
}

fn dispatch_access(sub: &ArgMatches, verbose: bool) -> i32 {
    match sub.subcommand() {
        Some(("status", _)) => {
            println!("UniFi Access: hub bağlı, acil durum yok (demo).");
            0
        }
        Some(("doors", _)) => {
            println!("Kapılar:");
            println!("  • Ön kapı (kilitli)");
            println!("  • Garaj kapısı (kilitli)");
            0
        }
        Some(("events", _)) => {
            println!("Son geçiş olayları: (demo)");
            println!("  • Ön kapı zili çaldı");
            println!("  • Garaj kapısı açıldı (Burak)");
            0
        }
        Some(("unlock", m)) => {
            let door = m.get_one::<String>("door").map_or("", String::as_str);
            let minutes = m.get_one::<u32>("minutes").copied().unwrap_or(10);
            println!("Kapı '{door}' {minutes} dakika açık kalacak (Phase 1 stub).");
            if verbose {
                println!("  lock_rule: type=unlock interval={minutes}");
            }
            0
        }
        Some(("lockdown", m)) => {
            let on = m.get_flag("on");
            println!(
                "Acil durum kilitlemesi {}.",
                if on { "etkin" } else { "kaldırıldı" }
            );
            0
        }
        _ => 2,
    }
}

fn dispatch_talk(sub: &ArgMatches, verbose: bool) -> i32 {
    match sub.subcommand() {
        Some(("status", _)) => {
            println!("UniFi Talk: hub bağlı, aktif çağrı yok (demo).");
            0
        }
        Some(("phones", _)) => {
            println!("Telefonlar:");
            println!("  • Mutfak interkomu (dahili 100)");
            println!("  • Salon interkomu (dahili 101)");
            0
        }
        Some(("incoming", _)) => {
            println!("Gelen çağrı yok (demo).");
            0
        }
        Some(("control", m)) => {
            let call = m.get_one::<String>("call").map_or("", String::as_str);
            let verb = m.get_one::<String>("verb").map_or("", String::as_str);
            println!("Çağrı '{call}' için '{verb}' isteği gönderildi (Phase 1 stub).");
            if verbose {
                println!("  Phase 1: TalkClient::control_call returns Unavailable");
            }
            0
        }
        _ => 2,
    }
}

// ---------------------------------------------------------------------------
// live — the real cave-home-unifi client path (4-track integration).
// ---------------------------------------------------------------------------

/// Where a home has its data, unless `CAVEHOME_DATA_DIR` says otherwise.
const DATA_DIR: &str = "/var/lib/cave-home";

/// How long a console may take to answer.
const ANSWER_LIMIT: Duration = Duration::from_secs(15);

/// What to tell the person, and the exit code.
struct Failure(i32, String);

impl Failure {
    /// There is something to set first.
    fn unset(what: impl Into<String>) -> Self {
        Self(2, what.into())
    }
}

/// A setting from the environment. An empty one is none.
fn setting(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// The way to one port of a console, which has a certificate of its own.
struct Way {
    /// The address with the port.
    place: String,
    /// The setting with its certificate.
    variable: &'static str,
    certificate: Arc<ConsoleCertificate>,
}

impl Way {
    /// The way to the console at `place`, if its certificate is known: from the
    /// setting `variable`, or because the home on this computer remembers it.
    ///
    /// Otherwise the console is told nothing. The person has to say first that
    /// it is the right one, and reads how.
    async fn to(place: String, url: &str, variable: &'static str) -> Result<Self, Failure> {
        let known = if let Some(text) = setting(variable) {
            let known = text.parse::<Fingerprint>();
            Some(known.map_err(|why| Failure::unset(format!("{variable}: {why}")))?)
        } else {
            let folder = setting("CAVEHOME_DATA_DIR").unwrap_or_else(|| DATA_DIR.to_owned());
            // Whoever cannot read that does not know the console yet.
            remembered_certificate(Path::new(&folder), &place).unwrap_or_default()
        };
        let Some(known) = known else {
            let found = certificate_at(url).await;
            let found = found.map_err(|error| Failure(1, error.to_string()))?;
            return Err(Failure::unset(format!(
                "this is the first time with the console at `{place}`, so it was not told who you \
                 are yet. Its certificate has the fingerprint {found}. If this is your console, \
                 set {variable} to that and do the same again"
            )));
        };
        Ok(Self {
            place,
            variable,
            certificate: ConsoleCertificate::known(known),
        })
    }

    fn transport(&self) -> Result<ReqwestTransport, Failure> {
        ReqwestTransport::trusting(&self.certificate, ANSWER_LIMIT)
            .map_err(|error| Failure(1, error.to_string()))
    }

    /// What to tell about `error`.
    fn failure(&self, error: &UnifiError) -> Failure {
        let Some(found) = self.certificate.other() else {
            return Failure(1, error.to_string());
        };
        let Self {
            place, variable, ..
        } = self;
        Failure(
            1,
            format!(
                "the console at `{place}` has another certificate than the one that is known, so \
                 it was not told who you are. If you have replaced it or set it up anew, set \
                 {variable} to the fingerprint of the new one, {found}, and do the same again"
            ),
        )
    }
}

/// How to sign in at the console, from the environment.
fn credentials() -> Result<Credentials, Failure> {
    if let Some(key) = setting("CAVEHOME_UNIFI_API_KEY") {
        return Ok(Credentials::api_key(key));
    }
    let user = setting("CAVEHOME_UNIFI_USER").ok_or_else(|| {
        Failure::unset("set CAVEHOME_UNIFI_API_KEY, or CAVEHOME_UNIFI_USER + CAVEHOME_UNIFI_PASS")
    })?;
    let pass = setting("CAVEHOME_UNIFI_PASS");
    let pass = pass.ok_or_else(|| Failure::unset("set CAVEHOME_UNIFI_PASS"))?;
    Ok(Credentials::password(user, pass))
}

fn dispatch_live(sub: &ArgMatches, verbose: bool) -> i32 {
    let target = sub
        .get_one::<String>("target")
        .map_or("devices", String::as_str);
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("unifi live: could not start async runtime: {e}");
            return 1;
        }
    };
    let shown = runtime.block_on(async {
        if target == "doors" {
            show_doors().await
        } else {
            show_console(target, verbose).await
        }
    });
    match shown {
        Ok(()) => 0,
        Err(Failure(code, why)) => {
            eprintln!("unifi live: {why}");
            code
        }
    }
}

/// Show what Network or Protect knows.
async fn show_console(target: &str, verbose: bool) -> Result<(), Failure> {
    let host = setting("CAVEHOME_UNIFI_HOST")
        .ok_or_else(|| Failure::unset("set CAVEHOME_UNIFI_HOST to your console IP/hostname"))?;
    let kind = match setting("CAVEHOME_UNIFI_KIND") {
        Some(kind) if kind.eq_ignore_ascii_case("legacy") => ConsoleKind::Legacy,
        _ => ConsoleKind::UnifiOs,
    };
    let console = Console::at(&host, kind);
    let console = console.map_err(|error| Failure::unset(error.to_string()))?;
    let site = setting("CAVEHOME_UNIFI_SITE").unwrap_or_else(|| "default".to_owned());
    let credentials = credentials()?;

    let (place, url) = (console.place(), console.base_url());
    let way = Way::to(place, &url, "CAVEHOME_UNIFI_CERTIFICATE").await?;
    let client = ConsoleClient::new(console, way.transport()?, credentials);
    let failure = |error: UnifiError| way.failure(&error);
    client.login().await.map_err(failure)?;
    let lang = Lang::Tr;
    match target {
        "clients" => {
            let clients = NetworkApi::new(&client).clients(&site).await;
            let clients = clients.map_err(failure)?;
            println!("{}", render::header(Section::Clients, lang));
            for client in &clients {
                println!("{}", render::client_line(client, lang));
            }
        }
        "cameras" => {
            let cameras = ProtectApi::new(&client).cameras().await;
            let cameras = cameras.map_err(failure)?;
            println!("{}", render::header(Section::Cameras, lang));
            for camera in &cameras {
                println!("{}", render::camera_line(camera, lang));
            }
        }
        _ => {
            let devices = NetworkApi::new(&client).devices(&site).await;
            let devices = devices.map_err(failure)?;
            println!("{}", render::header(Section::Devices, lang));
            for device in &devices {
                println!("{}", render::device_line(device, lang));
            }
            if verbose {
                println!("  ({} devices on site {site})", devices.len());
            }
        }
    }
    Ok(())
}

/// Show what Access knows, which has a port, a certificate and a token of its
/// own.
async fn show_doors() -> Result<(), Failure> {
    let set = || Failure::unset("set CAVEHOME_ACCESS_HOST + CAVEHOME_ACCESS_TOKEN");
    let host = setting("CAVEHOME_ACCESS_HOST").ok_or_else(set)?;
    let token = setting("CAVEHOME_ACCESS_TOKEN").ok_or_else(set)?;
    let config = AccessConfig::at(&host, token);
    let config = config.map_err(|error| Failure::unset(error.to_string()))?;
    let (place, url) = (config.place(), config.base_url());
    let way = Way::to(place, &url, "CAVEHOME_ACCESS_CERTIFICATE").await?;
    let access = AccessClient::new(config, way.transport()?);
    let doors = access.doors().await.map_err(|error| way.failure(&error))?;
    let lang = Lang::Tr;
    println!("{}", render::header(Section::Doors, lang));
    for door in &doors {
        println!("{}", render::door_line(door, lang));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn top_level_has_four_sub_pillars() {
        let c = cmd();
        let names: Vec<_> = c.get_subcommands().map(Command::get_name).collect();
        for p in ["network", "protect", "access", "talk"] {
            assert!(names.contains(&p), "missing pillar '{p}'");
        }
    }

    #[test]
    fn network_has_block_subcommand() -> TestResult {
        let c = cmd();
        let net = c
            .find_subcommand("network")
            .ok_or("`unifi` has no `network` subcommand")?;
        let names: Vec<_> = net.get_subcommands().map(Command::get_name).collect();
        assert!(names.contains(&"block"));
        assert!(names.contains(&"unblock"));
        assert!(names.contains(&"outlet"));
        Ok(())
    }

    #[test]
    fn protect_has_seam_subcommand() -> TestResult {
        let c = cmd();
        let p = c
            .find_subcommand("protect")
            .ok_or("`unifi` has no `protect` subcommand")?;
        let seam = p
            .find_subcommand("seam")
            .ok_or("`unifi protect` has no `seam` subcommand")?;
        let names: Vec<_> = seam.get_subcommands().map(Command::get_name).collect();
        assert!(names.contains(&"list"));
        assert!(names.contains(&"assign"));
        Ok(())
    }

    #[test]
    fn access_has_unlock_with_minutes() -> TestResult {
        let c = cmd();
        let a = c
            .find_subcommand("access")
            .ok_or("`unifi` has no `access` subcommand")?;
        let unlock = a
            .find_subcommand("unlock")
            .ok_or("`unifi access` has no `unlock` subcommand")?;
        let m = unlock
            .clone()
            .try_get_matches_from(["unlock", "front", "--minutes", "25"])?;
        assert_eq!(m.get_one::<u32>("minutes").copied(), Some(25));
        Ok(())
    }

    #[test]
    fn live_target_is_validated() -> TestResult {
        let c = cmd();
        let live = c
            .find_subcommand("live")
            .ok_or("`unifi` has no `live` subcommand")?;
        assert!(
            live.clone()
                .try_get_matches_from(["live", "devices"])
                .is_ok()
        );
        assert!(
            live.clone()
                .try_get_matches_from(["live", "cameras"])
                .is_ok()
        );
        assert!(
            live.clone()
                .try_get_matches_from(["live", "teleport"])
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn live_without_host_env_reports_config_error() -> TestResult {
        // With no CAVEHOME_UNIFI_HOST set, the live path must fail cleanly (2),
        // never panic — exercising the real cave-home-unifi link.
        if std::env::var("CAVEHOME_UNIFI_HOST").is_err() {
            let c = cmd();
            let m = c.try_get_matches_from(["unifi", "live", "devices"])?;
            assert_eq!(run_matched(&m, false), 2);
        }
        Ok(())
    }

    #[test]
    fn talk_control_validates_verb() -> TestResult {
        let c = cmd();
        let t = c
            .find_subcommand("talk")
            .ok_or("`unifi` has no `talk` subcommand")?;
        let ctl = t
            .find_subcommand("control")
            .ok_or("`unifi talk` has no `control` subcommand")?;
        assert!(
            ctl.clone()
                .try_get_matches_from(["control", "c1", "answer"])
                .is_ok()
        );
        assert!(
            ctl.clone()
                .try_get_matches_from(["control", "c1", "shoutAtIt"])
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn dispatch_network_status_zero() -> TestResult {
        let c = cmd();
        let m = c.try_get_matches_from(["unifi", "network", "status"])?;
        assert_eq!(run_matched(&m, false), 0);
        Ok(())
    }

    #[test]
    fn dispatch_protect_seam_list() -> TestResult {
        let c = cmd();
        let m = c.try_get_matches_from(["unifi", "protect", "seam", "list"])?;
        assert_eq!(run_matched(&m, false), 0);
        Ok(())
    }

    #[test]
    fn dispatch_access_unlock_with_minutes() -> TestResult {
        let c = cmd();
        let m =
            c.try_get_matches_from(["unifi", "access", "unlock", "front", "--minutes", "15"])?;
        assert_eq!(run_matched(&m, true), 0);
        Ok(())
    }

    #[test]
    fn dispatch_talk_control() -> TestResult {
        let c = cmd();
        let m = c.try_get_matches_from(["unifi", "talk", "control", "c1", "decline"])?;
        assert_eq!(run_matched(&m, false), 0);
        Ok(())
    }
}
