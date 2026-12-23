// SPDX-License-Identifier: Apache-2.0
//! `cavehomectl unifi live` with a console on 127.0.0.1: which console it talks
//! to, and what it says about any other.

use assert_cmd::Command;
use cave_home_unifi::Fingerprint;
use cave_home_unifi::testing::console::{Console, Identity, NAME, PASSWORD, TOKEN};
use cave_home_unifi::testing::house::things;
use cave_home_unifi::testing::{TestError, TestResult};
use std::path::PathBuf;

const CONSOLE: &str = "CAVEHOME_UNIFI_CERTIFICATE";
const DOORS: &str = "CAVEHOME_ACCESS_CERTIFICATE";

/// A console, and a computer with a data folder in which there is no home yet.
struct Place {
    console: Console,
    folder: PathBuf,
}

/// What somebody reads.
#[derive(Debug)]
struct Said {
    code: Option<i32>,
    out: String,
    err: String,
}

impl Place {
    async fn new(name: &str) -> Result<Self, TestError> {
        let folder = format!("cave-home-cli-unifi-{}-{name}", std::process::id());
        let folder = std::env::temp_dir().join(folder);
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder)?;
        let console = Console::start(things()).await?;
        Ok(Self { console, folder })
    }

    fn address(&self) -> String {
        self.console.address.to_string()
    }

    fn certificate(&self) -> String {
        Fingerprint::of(&self.console.identity.certificate).to_string()
    }

    /// `cavehomectl unifi live` for `what`, with `more` than the address and
    /// how to sign in.
    fn live(&self, what: &str, more: &[(&str, &str)]) -> Result<Said, TestError> {
        let mut command = Command::cargo_bin("cavehomectl")?;
        command
            .env_clear()
            .env("CAVEHOME_DATA_DIR", &self.folder)
            .env("CAVEHOME_UNIFI_HOST", self.address())
            .env("CAVEHOME_UNIFI_USER", NAME)
            .env("CAVEHOME_UNIFI_PASS", PASSWORD)
            .env("CAVEHOME_ACCESS_HOST", self.address())
            .env("CAVEHOME_ACCESS_TOKEN", TOKEN)
            .envs(more.iter().copied())
            .args(["unifi", "live", what]);
        // The console runs meanwhile, on another thread.
        let output = tokio::task::block_in_place(|| command.output())?;
        let said = Said {
            code: output.status.code(),
            out: String::from_utf8(output.stdout)?,
            err: String::from_utf8(output.stderr)?,
        };
        let all = format!("{said:?}");
        assert!(!all.contains(PASSWORD) && !all.contains(TOKEN), "{all}");
        Ok(said)
    }

    /// Whether the console was asked for anything for which one has to say who
    /// one is.
    fn is_told(&self) -> bool {
        let asked = ["/api", "/proxy"].map(|path| self.console.mind.asked(path).len());
        asked != [0, 0]
    }

    async fn leave(self) -> TestResult {
        self.console.stop().await?;
        std::fs::remove_dir_all(self.folder)?;
        Ok(())
    }
}

/// Nobody has said yet that this is the right console.
#[tokio::test(flavor = "multi_thread")]
async fn the_first_time_a_sentence_says_what_to_do() -> TestResult {
    for (what, variable, thing) in [
        ("clients", CONSOLE, "Mira's phone"),
        ("doors", DOORS, "Street door"),
    ] {
        let place = Place::new(what).await?;
        let (address, certificate) = (place.address(), place.certificate());
        let said = place.live(what, &[])?;
        assert_eq!((said.code, said.out.as_str()), (Some(2), ""), "{said:?}");
        for part in ["first time", &address, &certificate, variable] {
            assert!(said.err.contains(part), "{part}: {said:?}");
        }
        assert!(!place.is_told(), "{what}");
        // The person does what it says.
        let said = place.live(what, &[(variable, &certificate.to_uppercase())])?;
        assert_eq!((said.code, said.err.as_str()), (Some(0), ""), "{said:?}");
        assert!(said.out.contains(thing), "{said:?}");
        place.leave().await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_console_that_the_home_knows_is_no_new_one() -> TestResult {
    let place = Place::new("known").await?;
    let (address, certificate) = (place.address(), place.certificate());
    let text = format!(r#"{{"certificates":{{"{address}":"{certificate}"}}}}"#);
    std::fs::write(place.folder.join("unifi.json"), text)?;
    for (what, thing) in [("clients", "Jonas's phone"), ("doors", "Cellar door")] {
        let said = place.live(what, &[])?;
        assert_eq!((said.code, said.err.as_str()), (Some(0), ""), "{said:?}");
        assert!(said.out.contains(thing), "{said:?}");
    }
    place.leave().await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_console_with_another_certificate_is_told_nothing() -> TestResult {
    let place = Place::new("other").await?;
    let other = Fingerprint::of(&Identity::new()?.certificate).to_string();
    for (what, variable) in [("clients", CONSOLE), ("doors", DOORS)] {
        let said = place.live(what, &[(variable, &other)])?;
        assert_eq!((said.code, said.out.as_str()), (Some(1), ""), "{said:?}");
        for part in ["another certificate", &place.certificate(), variable] {
            assert!(said.err.contains(part), "{part}: {said:?}");
        }
        // Nor is one with something that is no fingerprint.
        let said = place.live(what, &[(variable, "4711")])?;
        assert_eq!((said.code, said.out.as_str()), (Some(2), ""), "{said:?}");
        for part in [variable, "64 digits"] {
            assert!(said.err.contains(part), "{part}: {said:?}");
        }
    }
    assert_eq!(place.console.mind.asked("/"), []);
    place.leave().await
}
