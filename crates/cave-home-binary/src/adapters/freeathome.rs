// SPDX-License-Identifier: Apache-2.0
//! `freeathome:`: a Busch-Jaeger free@home system, with the address of its central
//! unit and the sign-in for its local API. Everything in it comes from there, with
//! the names and rooms of the free@home app ([`cave_home_freeathome`]).
//!
//! Home Assistant has none of its own. The fields are those of the integration
//! that many add to it
//! (<https://github.com/kingsleyadam/local-abbfreeathome-hass>, MIT): `host`,
//! `username` and `password`. `certificate` and `locks` are of this home.

use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::log_line;
use cave_home_configuration::{Block, Expected, Node, Value};
use cave_home_finder::{Kind, Known};
use cave_home_freeathome::{
    Credentials, Fingerprint, FreeAtHomeConfig, FreeAtHomeError, FreeAtHomeStatus, Lang, is_address,
};
use std::future::{Future, ready};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio::time::sleep;

pub struct FreeAtHome;

/// How often somebody looks how it is with the system.
const LOOK: Duration = Duration::from_secs(2);

/// What the integration for Home Assistant has as well. A certificate needs no
/// file here: it is remembered.
const UNUSED: [&str; 6] = [
    "create_subdevices",
    "create_unresponsive_repairs",
    "include_orphan_channels",
    "include_virtual_devices",
    "ssl_cert_file_path",
    "verify_ssl",
];

/// What `check-config` says to somebody who wants the door openers.
const LOCKS_ARE_NEW: &str = "door openers of free@home have not been tried with a real one yet; \
                             try yours at an open door before you rely on it";

pub struct Settings {
    address: String,
    credentials: Credentials,
    certificate: Option<Fingerprint>,
    language: Lang,
    locks: Option<bool>,
}

pub struct Running {
    system: Arc<cave_home_freeathome::FreeAtHome>,
    /// Tells of the system, and ends with it.
    watching: JoinHandle<()>,
}

impl Adapter for FreeAtHome {
    const NAME: &'static str = "your free@home system";
    type Settings = Settings;
    type Running = Running;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<Settings> {
        let language = home.language.as_deref().unwrap_or_default();
        let language = language.split(['-', '_']).next().unwrap_or_default();
        let language = match language.to_ascii_lowercase().as_str() {
            "de" => Lang::De,
            "tr" => Lang::Tr,
            _ => Lang::En,
        };
        reading.section("freeathome", |section| settings(section, language))
    }

    fn start(
        settings: &Settings,
        with: &With,
    ) -> impl Future<Output = Result<Running, NotNow>> + Send {
        ready(connect(settings, with))
    }

    /// A home can have one, so nobody has to add another.
    fn known(_: &Settings, _: &Path) -> Vec<Known> {
        vec![Known {
            kind: Some(Kind::FreeAtHome),
            ..Known::default()
        }]
    }

    async fn stop(running: Running) {
        running.watching.abort();
        // It says that it was aborted, which is no news.
        let _ = running.watching.await;
        if let Some(system) = Arc::into_inner(running.system) {
            system.stop().await;
        }
    }
}

fn connect(settings: &Settings, with: &With) -> Result<Running, NotNow> {
    let credentials = settings.credentials.clone();
    let config = FreeAtHomeConfig {
        certificate: settings.certificate,
        language: settings.language,
        locks: settings.locks,
        ..FreeAtHomeConfig::new(&*settings.address, credentials, &with.folder)
    };
    let system = cave_home_freeathome::FreeAtHome::start(&config, &with.home);
    let system = system.map_err(|error| match error {
        // Somebody may put the file right while the home runs.
        FreeAtHomeError::Stored { .. } => NotNow::Later(Some(error.to_string())),
        error => NotNow::Never(error.to_string()),
    })?;
    let line = format!(
        "your home connects to your free@home system at {}",
        settings.address
    );
    log_line(&with.hiding.without_secrets(&line));
    let system = Arc::new(system);
    let watching = tokio::spawn(watch(system.clone()));
    Ok(Running { system, watching })
}

/// Tells how it is with the system whenever that changes, in the words for the
/// person who can do something about it. It begins after a moment: the first try
/// may come too early.
async fn watch(system: Arc<cave_home_freeathome::FreeAtHome>) {
    let mut before = FreeAtHomeStatus::Connecting;
    loop {
        sleep(LOOK).await;
        let now = system.status();
        if now != before {
            for line in about(before, now, system.certificate()) {
                log_line(&line);
            }
            before = now;
        }
    }
}

/// The lines about a system that was `before` and is `now`, if there is something
/// to say. `found` is the certificate of whoever answers.
fn about(
    before: FreeAtHomeStatus,
    now: FreeAtHomeStatus,
    found: Option<Fingerprint>,
) -> Vec<String> {
    // The log is in one language.
    let message = now.message(Lang::En).map(str::to_owned);
    let more = match (now, found) {
        (FreeAtHomeStatus::Connected, _) if before != FreeAtHomeStatus::Connecting => {
            Some("your free@home system is there again".to_owned())
        }
        (FreeAtHomeStatus::OtherAccessPoint, Some(found)) => Some(format!(
            "if you have replaced or reset your free@home system, write `certificate: {found}` \
             below `freeathome:` in configuration.yaml, and start your home again"
        )),
        _ => None,
    };
    message.into_iter().chain(more).collect()
}

fn settings(section: &Section<'_>, language: Lang) -> Option<Settings> {
    let node = section.one()?;
    if matches!(node.value, Value::List(_)) {
        if let [_, second, ..] = node.items() {
            let what = "there can be one free@home system in your home";
            section.found.problem(&second.place, what);
            return None;
        }
    }
    let node = match node.items() {
        [only] => only,
        _ => node,
    };
    let block = node.block("your free@home system", section.found)?;
    let address = address(&block, section);
    let username = block.needed("username", |node| not_empty(node, NAME_NEEDED));
    // It ends at the first colon where it is sent.
    let username = username.filter(|name| {
        let is_fine = !name.contains(':');
        if let (false, Some(field)) = (is_fine, block.field("username")) {
            let what = "`username` cannot have a colon in it";
            section.found.problem(&field.value.place, what);
        }
        is_fine
    });
    let password = block.needed("password", |node| not_empty(node, "a password"));
    let certificate = block.take("certificate", |node| {
        node.to_parsed("the 64 digits and letters that your home has told you")
    });
    let locks = block.take("locks", Node::to_bool);
    if let Some(field) = block.field("locks").filter(|_| locks == Some(true)) {
        section.found.note(&field.place, LOCKS_ARE_NEW);
    }
    block.unused(&UNUSED);
    block.finish();
    Some(Settings {
        address: address?,
        credentials: Credentials::new(username?, password?),
        certificate,
        language,
        locks,
    })
}

const NAME_NEEDED: &str = "the name on the page about the local API in the free@home app";

/// The text in `node`, as it is: a password can begin with a space.
fn not_empty(node: &Node, expected: &'static str) -> Result<String, Expected> {
    let text = node.to_text().ok().filter(|text| !text.trim().is_empty());
    text.map(str::to_owned).ok_or(Expected::Said(expected))
}

/// The address of the system. One with a sign-in in it is not repeated.
fn address(block: &Block<'_>, section: &Section<'_>) -> Option<String> {
    let field = block.field("host");
    let has_a_sign_in = field.filter(|field| {
        let text = field.value.to_text();
        text.is_ok_and(|text| text.contains('@'))
    });
    if let Some(field) = has_a_sign_in {
        let what = "`host` has a sign-in in it; it is the address alone, and the sign-in stands \
                    behind `username` and `password`";
        section.found.problem(&field.value.place, what);
        return None;
    }
    block.needed("host", |node| {
        let text = node.to_text().map(str::trim).unwrap_or_default();
        let expected = Expected::Said("the address of your free@home system, such as `192.0.2.10`");
        is_address(text).then(|| text.to_owned()).ok_or(expected)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const FINE: &str = "host: 192.0.2.10, username: a-name, password: a-word";

    fn read(section: &str) -> std::io::Result<(Option<Settings>, Vec<String>)> {
        let mut reading = home_with(&format!("freeathome: {section}\n"))?;
        let settings = FreeAtHome::read(&mut reading, &HomeSettings::default());
        Ok((settings, told(reading)))
    }

    #[test]
    fn a_system_is_its_address_and_a_sign_in() -> TestResult {
        let certificate = "ab".repeat(32);
        for (more, address, expected) in [
            ("", "192.0.2.10", None),
            (
                &*format!(", certificate: {certificate}"),
                "192.0.2.10",
                Some(certificate.parse()?),
            ),
        ] {
            for section in [format!("{{{FINE}{more}}}"), format!("[{{{FINE}{more}}}]")] {
                let (settings, told) = read(&section)?;
                let settings = settings.ok_or("no settings")?;
                assert_eq!(settings.address, address);
                assert_eq!(settings.credentials, Credentials::new("a-name", "a-word"));
                assert_eq!(settings.certificate, expected);
                assert_eq!(told, [""; 0]);
            }
        }
        Ok(())
    }

    #[test]
    fn a_mistake_is_said_and_no_sign_in_is_repeated() -> TestResult {
        let needs_a_name = format!("line 1: `username` needs {NAME_NEEDED}, not ``");
        for (section, expected) in [
            (
                "",
                &[
                    "line 1: your free@home system needs `host`",
                    "line 1: your free@home system needs `username`",
                    "line 1: your free@home system needs `password`",
                ][..],
            ),
            (
                "{host: \"https://a-name:a-word@192.0.2.10\", username: a-name, password: a-word}",
                &[
                    "line 1: `host` has a sign-in in it; it is the address alone, and the sign-in \
                     stands behind `username` and `password`",
                ],
            ),
            (
                "{host: 192.0.2.10/x, username: a-name, password: a-word}",
                &[
                    "line 1: `host` needs the address of your free@home system, such as \
                     `192.0.2.10`, not `192.0.2.10/x`",
                ],
            ),
            (
                "{host: 192.0.2.10, username: \"a-name:a-word\", password: a-word}",
                &["line 1: `username` cannot have a colon in it"],
            ),
            (
                "{host: 192.0.2.10, username: \" \", pasword: a-word, certificate: 12}",
                &[
                    "line 1: your free@home system needs `password`",
                    &*needs_a_name,
                    "line 1: `pasword` is not a field of your free@home system; did you mean \
                     `password`?",
                    "line 1: `certificate` needs the 64 digits and letters that your home has \
                     told you, not `12`",
                ],
            ),
            (
                "[{host: 192.0.2.10}, {host: 192.0.2.11}]",
                &["line 1: there can be one free@home system in your home"],
            ),
        ] {
            let (settings, told) = read(section)?;
            assert!(settings.is_none(), "{section}");
            assert_eq!(told, expected, "{section}");
            assert!(!told.concat().contains("a-word"), "{told:?}");
        }
        Ok(())
    }

    #[test]
    fn what_the_other_integration_has_as_well_is_not_used_yet() -> TestResult {
        let (settings, told) = read(&format!("{{{FINE}, verify_ssl: false}}"))?;
        assert!(settings.is_some());
        let line = "line 1: `verify_ssl` of your free@home system is not used yet";
        assert_eq!(told, [line]);
        Ok(())
    }

    /// They have not been tried with a real one, and somebody who wants them reads
    /// that.
    #[test]
    fn door_openers_are_there_when_somebody_asks_for_them() -> TestResult {
        let note = format!("line 1: {LOCKS_ARE_NEW}");
        for (more, expected, said) in [
            ("", None, None),
            (", locks: false", Some(false), None),
            (", locks: true", Some(true), Some(note)),
        ] {
            let (settings, told) = read(&format!("{{{FINE}{more}}}"))?;
            assert_eq!(settings.map(|settings| settings.locks), Some(expected));
            assert_eq!(told, Vec::from_iter(said), "{more}");
        }
        Ok(())
    }

    #[test]
    fn the_names_are_in_the_language_of_the_home() -> TestResult {
        for (language, expected) in [
            (None, Lang::En),
            (Some("de-AT"), Lang::De),
            (Some("TR"), Lang::Tr),
            (Some("fr"), Lang::En),
        ] {
            let home = HomeSettings {
                language: language.map(str::to_owned),
                ..HomeSettings::default()
            };
            let mut reading = home_with(&format!("freeathome: {{{FINE}}}\n"))?;
            let settings = FreeAtHome::read(&mut reading, &home).ok_or("no settings")?;
            assert_eq!(settings.language, expected, "{language:?}");
        }
        Ok(())
    }

    /// Each time, also when it has been so before.
    #[test]
    fn a_person_reads_what_is_wrong_and_that_it_is_over() -> TestResult {
        use FreeAtHomeStatus::{Away, Connected, Connecting, NotSignedIn, OtherAccessPoint};
        let found: Fingerprint = "ab".repeat(32).parse()?;
        let mut before = Connecting;
        for (now, expected) in [
            (Connected, None),
            (Away, Some("is not responding")),
            (Connected, Some("your free@home system is there again")),
            (Away, Some("is not responding")),
            (Connected, Some("your free@home system is there again")),
            (
                NotSignedIn,
                Some("does not accept the name or the password"),
            ),
        ] {
            let lines = about(before, now, Some(found));
            assert_eq!(lines.len(), usize::from(expected.is_some()), "{lines:?}");
            let line = lines.concat();
            assert!(line.contains(expected.unwrap_or_default()), "{line}");
            before = now;
        }
        let lines = about(Connecting, OtherAccessPoint, Some(found));
        let certificate = format!("`certificate: {found}`");
        for (line, expected) in lines
            .iter()
            .zip(["This is not the free@home system", &*certificate])
        {
            assert!(line.contains(expected), "{line}");
        }
        assert_eq!(lines.len(), 2);
        Ok(())
    }
}
