// SPDX-License-Identifier: Apache-2.0
//! How the connection is, for the log and for whoever shows the console.

use crate::error::UnifiError;
use crate::tls::{ConsoleCertificate, Fingerprint};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::watch;

/// How the connection to one application of the console is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineStatus {
    /// It has not been made yet.
    Connecting,
    /// The home knows how everything is.
    Connected,
    /// It is not there, for this reason. The adapter goes on trying.
    Away(Trouble),
}

/// Why a connection is not there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// The console does not answer, or not in a way that can be understood. It
    /// may be starting.
    NoAnswer,
    /// It does not take the name and the password, or the key.
    NotSignedIn,
    /// There have been too many attempts to sign in.
    TooManyAttempts,
    /// The account asks for a second factor.
    SecondFactor,
    /// It has another certificate than before, or than the one that was given.
    OtherCertificate(Fingerprint),
    /// The account or the key may not see this.
    NotAllowed,
    /// The console does not have this application.
    NotThere,
    /// The console does not have the site that the settings name.
    NoSuchSite,
}

/// Which application of the console it is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Application {
    Network { follows_somebody: bool },
    Protect,
    Access,
}

impl Application {
    const fn name(self) -> &'static str {
        match self {
            Self::Network { .. } => "Network",
            Self::Protect => "Protect",
            Self::Access => "Access",
        }
    }

    /// What the home does not know without it.
    const fn missing(self) -> &'static str {
        match self {
            Self::Network {
                follows_somebody: true,
            } => "who is at home by their phones",
            Self::Network { .. } => "who may use your Wi-Fi",
            Self::Protect => "who rings and what the cameras see",
            Self::Access => "how the doors are",
        }
    }
}

/// Says how a connection is: once each time that something begins.
pub struct Report {
    pub application: Application,
    /// Where the console is, as the household has written it.
    pub address: String,
    pub certificate: Arc<ConsoleCertificate>,
    /// The file with the certificate that was remembered. `None` if it stands in
    /// the settings.
    pub file: Option<PathBuf>,
    pub status: watch::Sender<LineStatus>,
    trouble: Option<Trouble>,
    /// What the log has said last.
    said: Option<Trouble>,
}

impl Report {
    pub fn new(
        application: Application,
        address: String,
        certificate: Arc<ConsoleCertificate>,
        file: Option<PathBuf>,
    ) -> Self {
        Self {
            application,
            address,
            certificate,
            file,
            status: watch::Sender::new(LineStatus::Connecting),
            trouble: None,
            said: None,
        }
    }

    /// The connection is lost or could not be made. `is_away`: the home does
    /// not know any more how things are.
    pub fn trouble(&mut self, error: &UnifiError, is_away: bool) {
        tracing::debug!(
            target: "cave_home_unifi",
            "UniFi {}: {error}",
            self.application.name()
        );
        self.trouble = Some(self.kind(error));
        if is_away {
            self.is_away();
        }
    }

    /// The home does not know any more how things are.
    pub fn is_away(&mut self) {
        let Some(trouble) = self.trouble else {
            return;
        };
        self.status.send_replace(LineStatus::Away(trouble));
        if self.said != Some(trouble) {
            self.said = Some(trouble);
            tracing::warn!(target: "cave_home_unifi", "{}", self.sentence(trouble, false));
        }
    }

    /// The connection is there. Whoever has read that it was not reads that as
    /// well: the log of a home begins with warnings.
    pub fn is_fine(&mut self) {
        self.trouble = None;
        self.status.send_replace(LineStatus::Connected);
        if self.said.take().is_some() {
            tracing::warn!(
                target: "cave_home_unifi",
                "your UniFi console at `{}` is back: your home knows {} again",
                self.address,
                self.application.missing()
            );
        }
    }

    fn kind(&self, error: &UnifiError) -> Trouble {
        if let Some(other) = self.certificate.other() {
            return Trouble::OtherCertificate(other);
        }
        match error {
            UnifiError::Login(_) | UnifiError::Unauthorized(_) => Trouble::NotSignedIn,
            UnifiError::RateLimited { .. } => Trouble::TooManyAttempts,
            UnifiError::SecondFactor => Trouble::SecondFactor,
            UnifiError::NoSuchSite(_) => Trouble::NoSuchSite,
            UnifiError::Forbidden(_) => Trouble::NotAllowed,
            UnifiError::Http { status: 404, .. } => Trouble::NotThere,
            _ => Trouble::NoAnswer,
        }
    }

    /// What is the matter with the console, for somebody who has asked it once and
    /// waits for the answer: nobody goes on trying, and the home knows what it knew
    /// before.
    pub fn answer(&self, error: &UnifiError) -> String {
        self.sentence(self.kind(error), true)
    }

    /// `is_answer`: it is not for the log ([`answer`](Self::answer)).
    fn sentence(&self, trouble: Trouble, is_answer: bool) -> String {
        let console = format!("your UniFi console at `{}`", self.address);
        let name = self.application.name();
        let (lost, again) = if is_answer {
            (String::new(), "try it again in a few minutes")
        } else {
            let missing = self.application.missing();
            let lost = format!(", so your home does not know {missing}");
            (lost, "your home tries it again after a few minutes")
        };
        match trouble {
            Trouble::NoAnswer if is_answer => format!(
                "{console} does not answer; is that its address, and is it switched on? It needs \
                 a few minutes to start"
            ),
            Trouble::NoAnswer => format!("{console} does not answer{lost}; it goes on trying"),
            Trouble::NotSignedIn => format!(
                "{console} does not accept the name and the password, or the key, that your home \
                 has for {name}{lost}; check them in the settings of your home. If they are \
                 right, the console was only starting: {again}"
            ),
            Trouble::SecondFactor => format!(
                "the account that your home has for {console} asks for a second factor, and your \
                 home cannot give one{lost}; make an account for your home there that can only \
                 be used in your house and has none"
            ),
            Trouble::TooManyAttempts => {
                let again = if is_answer {
                    "try it again in a quarter of an hour"
                } else {
                    "your home tries again later"
                };
                format!(
                    "{console} wants to be left alone for a while, because there were too many \
                     attempts to sign in; {again}"
                )
            }
            Trouble::OtherCertificate(found) => {
                let (than, what_to_do) = self.file.as_ref().map_or_else(
                    || {
                        let there = "write the fingerprint of the new one there";
                        ("the one in the settings of your home", there.to_owned())
                    },
                    |file| ("before", format!("delete the file `{}`", file.display())),
                );
                format!(
                    "the console at `{}` cannot show that it is your UniFi console: its \
                     certificate is another one than {than}, so your home does not talk to it. If \
                     you have replaced it or set it up anew, {what_to_do} and start your home \
                     again. The new certificate has the fingerprint {found}",
                    self.address
                )
            }
            Trouble::NotAllowed => format!(
                "the name or the key that your home has for {console} may not use {name}{lost}; \
                 allow it in the settings of the console"
            ),
            Trouble::NoSuchSite => format!(
                "{console} does not have the site that the settings of your home name{lost}; \
                 leave `site` out if you have only one"
            ),
            Trouble::NotThere => {
                let again = if is_answer {
                    again
                } else {
                    "your home goes on trying"
                };
                format!("{console} does not have {name}, or {name} is starting; {again}")
            }
        }
    }
}
