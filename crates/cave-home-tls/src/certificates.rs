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
use std::sync::Arc;
use std::time::SystemTime;
use time::Duration;
use tokio_rustls::TlsAcceptor;

/// So long before its end the log says that nobody has renewed the certificate of
/// the household. Those from the internet last for 90 days at most and are renewed a
/// month before.
const NEARLY_OVER: Duration = Duration::days(14);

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
    folder: PathBuf,
    own: Own,
    shown: Arc<Shown>,
    acceptor: TlsAcceptor,
}

/// The certificate that somebody has brought.
struct Household {
    files: Files,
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
        let mut of_the_household = files.map(|files| Household {
            files,
            good: None,
            before: None,
            said: None,
        });
        let folder = data_dir.join(FOLDER);
        let is_there = |household: &Household| household.files.certificate.exists();
        let was_brought = of_the_household.as_ref().is_some_and(is_there);
        let brought = of_the_household
            .as_mut()
            .and_then(|household| household.look(now, true, &mut say));
        let choice = Choice {
            own: own.certificate(names, written, now, &mut say)?,
            brought,
        };
        let shown = Arc::new(Shown(RwLock::new(choice)));
        let config = ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .map_err(|error| Trouble::NotMade(error.to_string()))?
            .with_no_client_auth()
            .with_cert_resolver(shown.clone());
        let mut certificates = Self {
            of_the_household,
            was_brought: folder.join(BROUGHT).exists(),
            folder,
            own,
            shown,
            acceptor: TlsAcceptor::from(Arc::new(config)),
        };
        if was_brought {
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

impl Household {
    /// The certificate to be shown, `None` if there is none that can be.
    fn look(&mut self, now: SystemTime, is_first: bool, say: impl FnMut(String)) -> Option<Pair> {
        let path = self.files.certificate.clone();
        let trouble = match Pair::read_in_time(&self.files, now) {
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
