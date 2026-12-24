// SPDX-License-Identifier: Apache-2.0
//! What the household reads. All tests of this process share the log; the
//! sentences of one console are told by its address.

use crate::console::{Console, Fault, Identity, KEY, PASSWORD, TOKEN};
use crate::house::{House, config, fingerprint, things, with_key};
use crate::support::{Scratch, TestResult, call, until, until_it_is, within};
use cave_home_unifi::Fingerprint;
use cave_home_unifi::home::{FILE_NAME, LineStatus, NetworkSettings, Trouble, Unifi};
use parking_lot::Mutex;
use serde_json::json;
use std::fmt;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

/// Every line of this process: how important it is, and its text with
/// everything in it.
type Lines = Arc<Mutex<Vec<(Level, String)>>>;

struct Log(Lines);

struct Text(String);

impl Visit for Text {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}{}", self.0);
        } else {
            self.0 = format!("{} {}={value:?}", self.0, field.name());
        }
    }
}

impl Subscriber for Log {
    fn enabled(&self, about: &Metadata<'_>) -> bool {
        about.target().starts_with("cave_home")
    }
    fn event(&self, event: &Event<'_>) {
        let mut text = Text(String::new());
        event.record(&mut text);
        self.0.lock().push((*event.metadata().level(), text.0));
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

fn lines() -> &'static Lines {
    static LINES: OnceLock<Lines> = OnceLock::new();
    LINES.get_or_init(|| {
        let lines = Lines::default();
        // It fails if there is a log already, and there is none.
        let _ = tracing::subscriber::set_global_default(Log(lines.clone()));
        lines
    })
}

/// The sentences about the console at `address` until now.
fn sentences(address: &str) -> Vec<String> {
    let mut lines = lines().lock().clone();
    lines.retain(|(level, line)| *level <= Level::INFO && line.contains(address));
    lines.into_iter().map(|(_, line)| line).collect()
}

/// Wait until something has been said about the console at `address`.
async fn is_said(address: &str, what: &str) -> TestResult {
    within(what, async {
        while !sentences(address).iter().any(|line| line.contains(what)) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .map_err(|error| format!("{error}: {:?}", sentences(address)).into())
}

/// Nothing of what is for the console only, no word that a household does not
/// know, and nothing that is only there for whoever asks for details.
fn is_plain(address: &str) {
    for (level, line) in lines().lock().iter() {
        let is_in_the_log = !line.contains(address) || *level != Level::INFO;
        assert!(is_in_the_log, "{line}");
    }
    for (_, line) in lines().lock().iter() {
        for secret in [KEY, PASSWORD, TOKEN, "session-", "a-secret"] {
            assert!(!line.contains(secret), "{line}");
        }
    }
    for line in sentences(address) {
        // Any number can be in the address, in a fingerprint and in the path
        // of the file.
        let line = line.replace(address, "");
        let is_word = |word: &&str| {
            word.trim_end_matches('.').parse::<Fingerprint>().is_err() && !word.contains(FILE_NAME)
        };
        let words = line.split_whitespace().filter(is_word);
        let line = words.collect::<Vec<_>>().join(" ");
        for word in [
            "HTTP",
            "socket",
            "WebSocket",
            "TLS",
            "API",
            "401",
            "JSON",
            "token",
        ] {
            assert!(!line.contains(word), "{line}");
        }
    }
}

#[tokio::test]
async fn a_console_that_goes_and_comes_back_is_said_once() -> TestResult {
    lines();
    let house = House::start().await?;
    house.is_ready().await?;
    let address = house.console.address.to_string();
    let home = house.home.clone();
    assert_eq!(sentences(&address), [""; 0]);
    // A short gap is nothing to talk about.
    house.console.mind.hang_up(crate::console::ACCESS);
    house
        .console
        .mind
        .is_asked(crate::console::ACCESS, 2)
        .await?;

    let (mind, identity, place) = house.console.stop().await?;
    until_it_is(&home, "lock.street_door", "unavailable").await?;
    // It tries again meanwhile.
    tokio::time::sleep(Duration::from_secs(4)).await;
    for missing in ["by their phones", "who rings", "how the doors are"] {
        is_said(&address, missing).await?;
    }
    let console = Console::again(mind, identity, place).await?;
    let house = House { console, ..house };
    house.is_ready().await?;
    for known in [
        "by their phones again",
        "cameras see again",
        "doors are again",
    ] {
        is_said(&address, known).await?;
    }
    let said = sentences(&address);
    assert_eq!(said.len(), 6, "{said:?}");
    let gone = said.iter().filter(|line| line.contains("does not answer"));
    assert_eq!(gone.count(), 3, "{said:?}");
    is_plain(&address);
    house.stop().await
}

/// The certificate stands in the settings, and that is where the new one goes.
#[tokio::test]
async fn a_certificate_from_the_settings_is_corrected_there() -> TestResult {
    lines();
    let scratch = Scratch::new()?;
    let console = Console::start(things()).await?;
    let address = console.address.to_string();
    let home = scratch.home()?;
    let mut settings = config(&scratch, &console);
    settings.certificate = Some(fingerprint(&Identity::new()?));
    settings.protect = false;
    settings.access = None;
    let unifi = Unifi::start(settings, &home)?;
    is_said(&address, &fingerprint(&console.identity).to_string()).await?;
    let said = sentences(&address);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("in the settings of your home"), "{said:?}");
    assert!(!said[0].contains(FILE_NAME), "{said:?}");
    is_plain(&address);
    within("the stop", unifi.stop()).await?;
    home.stop().await?;
    console.stop().await?;
    Ok(())
}

/// A console of tomorrow may say things in another way. The log says that much,
/// and not what they were.
#[tokio::test]
async fn an_answer_that_cannot_be_read_is_not_repeated() -> TestResult {
    lines();
    let scratch = Scratch::new()?;
    let mut things = things();
    things.wifi.truncate(1);
    let console = Console::start(things).await?;
    let address = console.address.to_string();
    let wifi = "/proxy/network/api/s/default/rest/wlanconf";
    console.mind.fails(wifi, Some(Fault::OtherForm));
    let home = scratch.home()?;
    let mut settings = config(&scratch, &console);
    settings.protect = false;
    settings.access = None;
    let unifi = Unifi::start(settings, &home)?;
    is_said(&address, "by their phones").await?;
    is_plain(&address);
    within("the stop", unifi.stop()).await?;
    home.stop().await?;
    console.stop().await?;
    Ok(())
}

/// Nobody is followed, so nobody reads that the home does not know who is there.
#[tokio::test]
async fn a_home_that_follows_nobody_says_nothing_about_phones() -> TestResult {
    lines();
    let scratch = Scratch::new()?;
    let console = Console::start(things()).await?;
    let address = console.address.to_string();
    let wifi = "/proxy/network/api/s/default/rest/wlanconf";
    console.mind.fails(wifi, Some(Fault::Status(403)));
    let home = scratch.home()?;
    let mut settings = config(&scratch, &console);
    settings.network = Some(NetworkSettings::default());
    settings.protect = false;
    settings.access = None;
    let unifi = Unifi::start(settings, &home)?;
    // It wants nothing but the switch, and may not even see the Wi-Fi.
    is_said(&address, "may not use Network").await?;
    is_said(&address, "who may use your Wi-Fi").await?;
    let said = sentences(&address);
    assert!(
        !said.iter().any(|line| line.contains("by their phones")),
        "{said:?}"
    );
    is_plain(&address);
    within("the stop", unifi.stop()).await?;
    home.stop().await?;
    console.stop().await?;
    Ok(())
}

/// An account that asks for a code of a telephone as well is of no use to a
/// home, and nobody is to look for another password.
#[tokio::test]
async fn an_account_with_a_second_factor_is_said() -> TestResult {
    lines();
    let scratch = Scratch::new()?;
    let console = Console::start(things()).await?;
    let address = console.address.to_string();
    console
        .mind
        .fails("/api/auth/login", Some(Fault::Status(499)));
    let home = scratch.home()?;
    let mut settings = config(&scratch, &console);
    settings.protect = false;
    settings.access = None;
    let unifi = Unifi::start(settings, &home)?;
    is_said(&address, "make an account for your home there").await?;
    let network = unifi.status().network;
    assert_eq!(network, Some(LineStatus::Away(Trouble::SecondFactor)));
    is_plain(&address);
    within("the stop", unifi.stop()).await?;
    home.stop().await?;
    console.stop().await?;
    Ok(())
}

#[tokio::test]
async fn what_the_household_can_do_about_it_is_said() -> TestResult {
    lines();
    let house = House::with(things(), |config| {
        with_key(config);
        config.sign_in = cave_home_unifi::Credentials::api_key(format!("no-{KEY}"));
    })
    .await?;
    let address = house.console.address.to_string();
    is_said(&address, "check them in the settings of your home").await?;
    is_said(&address, "only starting").await?;
    until_it_is(&house.home, "lock.street_door", "locked").await?;
    // A command that goes wrong tells nothing either.
    let door = "/api/v1/developer/doors/door-1";
    house.console.mind.fails(door, Some(Fault::Status(401)));
    let refused = call(&house.home, "lock.unlock", "lock.street_door", json!({})).await;
    let refused = refused.err().ok_or("it was opened")?.to_string();
    assert!(refused.contains("does not allow that"), "{refused}");
    is_plain(&address);

    let (mind, _, place) = house.console.stop().await?;
    let other = Identity::new()?;
    let found = fingerprint(&other).to_string();
    let console = Console::again(mind, other, place).await?;
    is_said(&address, &found).await?;
    is_said(&address, FILE_NAME).await?;
    let unifi = &house.unifi;
    until(&house.home, "the status says it as well", || {
        matches!(
            unifi.status().access,
            Some(LineStatus::Away(Trouble::OtherCertificate(_)))
        )
    })
    .await?;
    is_plain(&address);
    let house = House { console, ..house };
    house.stop().await
}
