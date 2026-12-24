// SPDX-License-Identifier: Apache-2.0
//! Which certificate a home shows.

use crate::authority::Authority;
use crate::files::{self, FOLDER};
use crate::name::Name;
use crate::own::Own;
use crate::pair::{Files, Pair};
use crate::trouble::Trouble;
use cave_home_tls_provider::provider;
use parking_lot::RwLock;
use rustls::ServerConfig;
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::SystemTime;
use time::Duration;
use tokio_rustls::TlsAcceptor;

/// So long before its end the log says that nobody has renewed the certificate of
/// the household. Those from the internet last for 90 days at most and are renewed a
/// month before.
const NEARLY_OVER: Duration = Duration::days(14);

/// Files that do not answer for so long are on a drive in the network that is not
/// there.
pub const PATIENCE: std::time::Duration = std::time::Duration::from_secs(5);

/// This file is in the folder since the household has brought a certificate for the
/// first time.
const BROUGHT: &str = "brought";

/// What a new connection is shown.
#[derive(Debug)]
struct Shown(RwLock<Choice>);

/// That of the home is always there. A device that has been set up with it goes on
/// when the household brings another one.
#[derive(Debug)]
struct Choice {
    own: Pair,
    brought: Option<Pair>,
}

impl Choice {
    /// The one for somebody who asks for the name `asked`. Whoever opens an address
    /// says none (RFC 6066, section 3).
    fn of(&self, asked: Option<&Name>) -> &Pair {
        let brought = self.brought.as_ref().filter(|brought| {
            let names = brought.names();
            // One that does not say for whom it is has been brought for everybody.
            names.is_empty()
                || asked.map_or_else(
                    || names.iter().any(Name::is_address),
                    |asked| names.iter().any(|name| name.covers(asked)),
                )
        });
        brought.unwrap_or(&self.own)
    }
}

impl ResolvesServerCert for Shown {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let asked = hello.server_name().and_then(|name| name.parse().ok());
        Some(self.0.read().of(asked.as_ref()).shown.clone())
    }
}

/// The certificates of a home.
pub struct Certificates {
    of_the_household: Option<Household>,
    /// Whether its file is there, or was at any time before.
    was_brought: bool,
    /// Whether its files did not answer when the home started.
    was_silent: bool,
    folder: PathBuf,
    own: Own,
    shown: Arc<Shown>,
    acceptor: TlsAcceptor,
}

/// Reads the files of the household, as [`Pair::read_in_time`].
type Read = fn(&Files, SystemTime) -> Result<Pair, Trouble>;

/// The certificate that somebody has brought.
struct Household {
    files: Files,
    read: Read,
    /// The last one that was all right.
    good: Option<Pair>,
    /// Why the files were no good when they were looked at last. The two of them do
    /// not change at the same moment, so one look is not enough.
    before: Option<String>,
    /// What the log has said last.
    said: Option<String>,
}

impl Certificates {
    /// Those of the home in `data_dir`, which is called `names`: the one in `files`,
    /// if the household has brought one, and its own. Those of the names that somebody
    /// has `written` can lead to a proxy, so nothing is said if its own is not for
    /// them. What there is to say to the person at the hub is told to `say`, a line for
    /// each.
    ///
    /// # Errors
    /// This computer cannot make a certificate at all.
    pub fn prepare(
        data_dir: &Path,
        files: Option<Files>,
        names: &[Name],
        written: &[Name],
        now: SystemTime,
        say: impl FnMut(String),
    ) -> Result<Self, Trouble> {
        let household = files.map(|files| Household::of(files, Pair::read_in_time));
        Self::with(data_dir, household, (names, written), now, say)
    }

    fn with(
        data_dir: &Path,
        of_the_household: Option<Household>,
        (names, written): (&[Name], &[Name]),
        now: SystemTime,
        mut say: impl FnMut(String),
    ) -> Result<Self, Trouble> {
        let mut own = match Own::load_or_create(data_dir, names) {
            Ok(own) => own,
            Err(trouble) => {
                say(format!(
                    "{trouble} — until then your home makes a certificate that no phone knows, at \
                     every start"
                ));
                Own::for_now(names)?
            }
        };
        let folder = data_dir.join(FOLDER);
        let first = of_the_household.map(|household| household.first_look(now));
        let first = first.unwrap_or_default();
        first.lines.into_iter().for_each(&mut say);
        let choice = Choice {
            own: own.certificate(names, written, now, &mut say)?,
            brought: first.brought,
        };
        let shown = Arc::new(Shown(RwLock::new(choice)));
        let config = ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .map_err(|error| Trouble::NotMade(error.to_string()))?
            .with_no_client_auth()
            .with_cert_resolver(shown.clone());
        let mut certificates = Self {
            of_the_household: first.household,
            was_silent: first.is_silent,
            was_brought: folder.join(BROUGHT).exists(),
            folder,
            own,
            shown,
            acceptor: TlsAcceptor::from(Arc::new(config)),
        };
        if first.is_there {
            certificates.is_brought();
        }
        Ok(certificates)
    }

    /// Look at the files, at the date and at what the home is called now, and show
    /// another certificate from here on if that is right.
    pub fn look(
        &mut self,
        names: &[Name],
        written: &[Name],
        now: SystemTime,
        mut say: impl FnMut(String),
    ) {
        let brought = self
            .of_the_household
            .as_mut()
            .and_then(|household| household.look(now, false, &mut say));
        if brought.is_some() {
            self.is_brought();
        }
        let own = self.own.certificate(names, written, now, &mut say);
        let mut shown = self.shown.0.write();
        shown.brought = brought;
        match own {
            Ok(own) => shown.own = own,
            // The one from before is still better than nothing.
            Err(trouble) => {
                drop(shown);
                say(trouble.to_string());
            }
        }
    }

    /// Takes encrypted connections. It always shows the certificate that is the
    /// right one at that moment.
    #[must_use]
    pub fn acceptor(&self) -> TlsAcceptor {
        self.acceptor.clone()
    }

    /// The names in the certificate of the household.
    #[must_use]
    pub fn names_of_the_household(&self) -> Vec<Name> {
        let good = self.of_the_household.as_ref();
        let good = good.and_then(|household| household.good.as_ref());
        good.map(|good| good.names().to_vec()).unwrap_or_default()
    }

    /// The file of the household is there. That is kept: a drive that is missing after
    /// a power cut does not make it one that has never been there.
    fn is_brought(&mut self) {
        if !self.was_brought {
            self.was_brought = true;
            // Without it on the disk it is seen at the next start again.
            let _ = files::keep(&self.folder, BROUGHT, "");
        }
    }

    /// Whether the household has ever brought the certificate it has written down. If
    /// not, the settings have come along from another computer, where the file is.
    #[must_use]
    pub const fn was_brought(&self) -> bool {
        self.of_the_household.is_some() && self.was_brought
    }

    /// Whether the files of the household did not answer when the home started. That
    /// has been said.
    #[must_use]
    pub const fn was_silent(&self) -> bool {
        self.was_silent
    }

    /// Whether the household has brought a certificate that can be shown.
    #[must_use]
    pub fn is_of_the_household(&self) -> bool {
        self.shown.0.read().brought.is_some()
    }

    /// Who signs the certificate that the home makes for itself.
    #[must_use]
    pub const fn authority(&self) -> &Authority {
        self.own.authority()
    }
}

/// What the files of the household were like when the home started.
#[derive(Default)]
struct FirstLook {
    /// `None` if the home has none.
    household: Option<Household>,
    is_there: bool,
    is_silent: bool,
    brought: Option<Pair>,
    lines: Vec<String>,
}

/// What comes of `work`, `None` if that takes too long. It is on a thread of its own
/// then, for as long as it likes, and does not keep the program from ending.
fn in_time<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (told, answer) = mpsc::channel();
    let work = move || drop(told.send(work()));
    let started = thread::Builder::new().name("certificates".to_owned());
    started.spawn(work).ok()?;
    answer.recv_timeout(PATIENCE).ok()
}

impl Household {
    const fn of(files: Files, read: Read) -> Self {
        Self {
            files,
            read,
            good: None,
            before: None,
            said: None,
        }
    }

    /// The files as they are at the start, which does not wait for them for long.
    fn first_look(mut self, now: SystemTime) -> FirstLook {
        let again = Self::of(self.files.clone(), self.read);
        let look = move || {
            let mut lines = Vec::new();
            FirstLook {
                is_there: self.files.certificate.exists(),
                is_silent: false,
                brought: self.look(now, true, |line| lines.push(line)),
                household: Some(self),
                lines,
            }
        };
        in_time(look).unwrap_or_else(|| {
            let line = format!(
                "the certificate in `{}` does not answer: if it is on a drive in the network, look \
                 whether that is there — until then your home shows a certificate of its own",
                again.files.certificate.display()
            );
            FirstLook {
                household: Some(again),
                is_silent: true,
                lines: vec![line],
                ..FirstLook::default()
            }
        })
    }

    /// The certificate to be shown, `None` if there is none that can be.
    fn look(&mut self, now: SystemTime, is_first: bool, say: impl FnMut(String)) -> Option<Pair> {
        let path = self.files.certificate.clone();
        let trouble = match (self.read)(&self.files, now) {
            Ok(pair) => {
                self.before = None;
                let ends = pair.ends();
                let mut line = format!(
                    "your home shows the certificate in `{}`, which ends on {}",
                    path.display(),
                    ends.date()
                );
                if ends - NEARLY_OVER < now {
                    line.push_str(": it is time to renew it");
                }
                self.say(line, say);
                // An unchanged one stays the same one.
                let is_another = |good: &Pair| good.shown.cert != pair.shown.cert;
                if self.good.as_ref().is_none_or(is_another) {
                    self.good = Some(pair);
                }
                return self.good.clone();
            }
            Err(trouble) => trouble.to_string(),
        };
        self.good = self.good.take().filter(|good| !good.has_ended(now));
        let is_news = self.before.replace(trouble.clone()).as_ref() != Some(&trouble);
        if !is_news || is_first {
            let what_now = self.good.as_ref().map_or_else(
                || {
                    "until that is put right, your home shows a certificate of its own, and a \
                     phone that does not know that one warns you before it opens the page"
                        .to_owned()
                },
                |good| {
                    let date = good.ends().date();
                    format!("your home goes on with the one from before, which ends on {date}")
                },
            );
            self.say(format!("{trouble} — {what_now}"), say);
        }
        self.good.clone()
    }

    /// Say `line`, unless it was the last one.
    fn say(&mut self, line: String, mut say: impl FnMut(String)) {
        if self.said.as_ref() != Some(&line) {
            self.said = Some(line.clone());
            say(line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    static IS_THERE: AtomicBool = AtomicBool::new(false);

    /// Files on a drive in the network, which does not answer at first.
    fn slowly(files: &Files, now: SystemTime) -> Result<Pair, Trouble> {
        let begun = Instant::now();
        while !IS_THERE.load(Ordering::Relaxed) && begun.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        Pair::read_in_time(files, now)
    }

    /// The home starts all the same, and shows them as soon as they are there.
    #[test]
    fn a_start_does_not_wait_for_files_that_do_not_answer() -> TestResult {
        let folder = std::env::temp_dir().join(format!("cave-home-slow-{}", std::process::id()));
        std::fs::create_dir_all(&folder)?;
        let made = rcgen::generate_simple_self_signed(["home.example.org".to_owned()])?;
        let files = Files {
            certificate: folder.join("fullchain.pem"),
            key: folder.join("privkey.pem"),
        };
        std::fs::write(&files.certificate, made.cert.pem())?;
        std::fs::write(&files.key, made.signing_key.serialize_pem())?;
        let (names, now) = (["hub.local".parse()?], SystemTime::now());
        let mut said = Vec::new();
        let begun = Instant::now();
        let household = Some(Household::of(files, slowly));
        let certificates = Certificates::with(&folder, household, (&names, &[]), now, |line| {
            said.push(line);
        });
        let waited = begun.elapsed();
        let mut certificates = certificates?;
        let is_shown = certificates.is_of_the_household();
        IS_THERE.store(true, Ordering::Relaxed);
        certificates.look(&names, &[], now, |line| said.push(line));
        let is_shown_then = certificates.is_of_the_household();
        std::fs::remove_dir_all(&folder)?;
        assert!(waited.as_secs() < 8, "{waited:?}");
        assert!(!is_shown);
        assert!(is_shown_then);
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said[0].contains("does not answer"), "{said:?}");
        assert!(
            said[1].contains("your home shows the certificate in"),
            "{said:?}"
        );
        Ok(())
    }
}
