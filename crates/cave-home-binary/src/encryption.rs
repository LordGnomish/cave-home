// SPDX-License-Identifier: Apache-2.0
//! The encrypted connections of the home that runs: which certificate the page and
//! the port for the devices show, and under which names the home is known
//! ([`cave_home_tls`], docs/adr/ADR-037).
//!
//! What a computer is called can change while the home runs, and so can the files of
//! a certificate. [`Encryption::look`] is called every few seconds and sees to both.

use crate::configuration::PageSettings;
use crate::log::log_line;
use crate::network::{Addresses, Place, name_of_this_computer};
use cave_home_portal_server::{Entrance, Known, KnownNames, Plain, Trust};
use cave_home_tls::{Certificates, Name, Network, PATIENCE};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::SystemTime;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;

/// Where the system keeps the ending that the router gives to the names in its
/// network (resolv.conf(5)).
const ENDINGS: &str = "/etc/resolv.conf";

/// The encryption of a home.
pub struct Encryption {
    certificates: Certificates,
    page: PageSettings,
    /// The names that the household has written.
    written: Vec<Name>,
    /// Where the page and the port of the devices were opened, if that is not
    /// everywhere.
    bound: Vec<IpAddr>,
    known: KnownNames,
    is_https_only: bool,
}

impl Encryption {
    /// See to the certificates in `data_dir`, for a page that is reached as `page`
    /// says, under the names that are `written` and at the addresses `bound`. What
    /// there is to say goes to `say`.
    ///
    /// # Errors
    /// This computer cannot make a certificate, as a sentence for the person at the
    /// hub.
    pub fn prepare(
        data_dir: &Path,
        page: PageSettings,
        written: Vec<Name>,
        bound: Vec<IpAddr>,
        mut say: impl FnMut(String),
    ) -> io::Result<Self> {
        let names = names_of_the_home(&written, &bound);
        let files = page.certificate.clone();
        let now = SystemTime::now();
        let certificates = Certificates::prepare(data_dir, files, &names, &written, now, &mut say);
        let certificates = certificates.map_err(io::Error::other)?;
        let own = Addresses::of_this_computer().in_the_home;
        for network in with_the_home(&page.proxies, own) {
            say(format!(
                "`trusted_proxies` has {network}, and your home is in that network itself: every \
                 device there is believed when it says who somebody is — write only the address of \
                 the proxy"
            ));
        }
        // Nobody is led to a page that warns for a file that was never on this computer.
        let is_for_real = page.https_only.is_some() || certificates.was_brought();
        Ok(Self {
            certificates,
            is_https_only: page.is_https_only() && is_for_real,
            page,
            written,
            bound,
            known: KnownNames::default(),
        })
    }

    pub fn acceptor(&self) -> TlsAcceptor {
        self.certificates.acceptor()
    }

    /// How the page is reached, which is at `place`.
    pub fn entrance(&self, place: &Place) -> Entrance {
        self.tell_the_page(place);
        let authority = self.certificates.authority();
        Entrance {
            encryption: Some(self.acceptor()),
            plain: if self.is_https_only {
                Plain::LedOn
            } else {
                Plain::Answered
            },
            proxies: self.page.proxies.clone(),
            remembers_https: self.page.transport_security,
            known: self.known.clone(),
            trust: Some(Arc::new(match authority.path() {
                Some(_) => Trust::Kept {
                    certificate: authority.der().to_vec(),
                    title: authority.title(),
                    fingerprint: authority.fingerprint(),
                    thumbprint: authority.thumbprint(),
                },
                None => Trust::Missing,
            })),
            ..Entrance::default()
        }
    }

    /// Look whether something is another one than before. The page is at `place` now,
    /// if the home has one.
    pub fn look(&mut self, place: Option<&Place>, say: impl FnMut(String)) {
        let names = names_of_the_home(&self.written, &self.bound);
        self.certificates
            .look(&names, &self.written, SystemTime::now(), say);
        if let Some(place) = place {
            self.tell_the_page(place);
        }
    }

    fn tell_the_page(&self, place: &Place) {
        let mut names = names_of_the_home(&self.written, &self.bound);
        let of_the_certificate = self.certificates.names_of_the_household();
        // Whoever has written down one name of the internet has written them all. One
        // that is only for the home says nothing about how it is called outside.
        let is_for_all = |name: &Name| !name.is_only_in_a_home();
        let are_all = self.written.iter().any(is_for_all) || !of_the_certificate.is_empty();
        names.extend(of_the_certificate);
        self.known.are_now(Known {
            names,
            are_all,
            address: self.name_of_the_household().map_or_else(
                || place.to_string(),
                |name| format!("{name}:{}", place.port),
            ),
            vouched_for: self.certificates.names_of_the_household(),
        });
    }

    /// The name for which the certificate of the household is, if the page is shown
    /// with that one.
    fn name_of_the_household(&self) -> Option<Name> {
        if !self.certificates.is_of_the_household() {
            return None;
        }
        let names = self.certificates.names_of_the_household();
        let is_whole = |name: &Name| matches!(name, Name::Word(name) if !name.starts_with("*."));
        names.into_iter().find(is_whole)
    }

    pub fn wording(&self) -> Wording {
        Wording {
            is_https_only: self.is_https_only,
            name: self.name_of_the_household(),
        }
    }

    /// What the log says when this start has made the authority of a home that was there
    /// before: without a word its phones would only show a warning.
    pub fn about_the_phones(&self) -> Option<String> {
        let authority = self.certificates.authority();
        let path = authority.path().filter(|_| authority.is_new())?;
        Some(format!(
            "a new certificate for your phones is in {}: one that was set up for the encrypted \
             page of your home before has to be set up once more",
            path.display()
        ))
    }

    /// What the log says about the encrypted page at `place`, for a home that has the
    /// plain one as well or that phones have to be told about.
    pub fn about_the_page(&self, place: &Place) -> Option<String> {
        if place.host.is_only_here() || self.certificates.is_of_the_household() {
            return None;
        }
        Some(format!(
            "https://{place} is the same page over a connection that nobody can read along — \
             `sudo cave-home certificate` says what each phone needs for it, once"
        ))
    }
}

/// How the log writes the address of the page.
#[derive(Debug, Clone, Default)]
pub struct Wording {
    is_https_only: bool,
    /// Under which name it is opened, if that is not its address.
    name: Option<Name>,
}

impl Wording {
    /// `line`, in which the address of the page stands as that of a plain one, as it
    /// is for this home.
    pub fn corrected(&self, line: &str) -> String {
        let parts = line.split_once("http://");
        let parts = parts.filter(|_| self.is_https_only);
        let Some((before, (at, after))) =
            parts.and_then(|(before, rest)| Some((before, rest.split_once(' ')?)))
        else {
            return line.to_owned();
        };
        let port = at.rsplit(':').next().unwrap_or_default();
        let name = self.name.as_ref();
        let at = name.map_or_else(|| at.to_owned(), |name| format!("{name}:{port}"));
        // Where it was before can stand there as well.
        let after = after.replace("http://", "https://");
        format!("{before}https://{at} {after}")
    }
}

/// Somebody who looks at the certificates again and again, aside from everything else.
/// Their files can be on a drive in the network, and one that is gone keeps whoever
/// reads from it for as long as it likes.
pub struct Lookout {
    /// Where the page is now, for the next look.
    places: mpsc::Sender<Option<Place>>,
    looked: UnboundedReceiver<Wording>,
    wording: Wording,
    is_waiting: bool,
    /// Whether the log has said that they do not answer.
    has_said: bool,
}

impl Lookout {
    pub fn on(mut encryption: Box<Encryption>) -> Self {
        let has_said = encryption.certificates.was_silent();
        let lookout = Self::with(encryption.wording(), move |place| {
            encryption.look(place.as_ref(), |line| log_line(&line));
            encryption.wording()
        });
        Self {
            has_said,
            ..lookout
        }
    }

    /// The same for anything that can be looked at.
    fn with(
        wording: Wording,
        mut look: impl FnMut(Option<Place>) -> Wording + Send + 'static,
    ) -> Self {
        let (places, next) = mpsc::channel();
        let (told, looked) = unbounded_channel();
        let work = move || {
            for place in next {
                if told.send(look(place)).is_err() {
                    break;
                }
            }
        };
        // Not a task: the program would wait for one before it ends.
        let started = thread::Builder::new().name("certificates".to_owned());
        if let Err(error) = started.spawn(work) {
            log_line(&format!(
                "your home cannot look after its certificates until its next start ({error})"
            ));
        }
        Self {
            places,
            looked,
            wording,
            is_waiting: false,
            has_said: false,
        }
    }

    /// Look once, with the page at `place`. If that takes long, it goes on without
    /// anybody who waits.
    pub async fn look(&mut self, place: Option<&Place>, say: impl FnOnce(&str)) {
        let was_waiting = self.is_waiting;
        if !was_waiting && self.places.send(place.cloned()).is_err() {
            return;
        }
        let looked = timeout(PATIENCE, self.looked.recv()).await;
        self.is_waiting = looked.is_err();
        if let Ok(wording) = looked {
            self.wording = wording.unwrap_or_else(|| self.wording.clone());
            self.has_said = false;
        } else if !std::mem::replace(&mut self.has_said, true) {
            say(
                "the files with the certificates of your home do not answer: if they are on a \
                 drive in the network, look whether that is there — until then your home goes on \
                 with the certificates it has",
            );
        }
    }

    pub const fn wording(&self) -> &Wording {
        &self.wording
    }
}

/// Those of the `proxies` that are a whole network, with this computer in it, whose
/// address is `own`.
fn with_the_home(proxies: &[Network], own: Option<Ipv4Addr>) -> impl Iterator<Item = &Network> {
    proxies.iter().filter(move |network| {
        let has = |address: IpAddr| network.has(address);
        // An own IPv6 address is not known, but `::/0` has every one.
        let is_everything = has(Ipv6Addr::LOCALHOST.into()) && has(Ipv6Addr::UNSPECIFIED.into());
        !network.is_single() && (own.is_some_and(|own| has(own.into())) || is_everything)
    })
}

/// What the home is called: what the household has `written`, what the computer is
/// called and what its addresses are, and where it was `bound` to.
fn names_of_the_home(written: &[Name], bound: &[IpAddr]) -> Vec<Name> {
    let mut names = written.to_vec();
    let addresses = Addresses::of_this_computer();
    names.extend(names_of(
        &name_of_this_computer(),
        &std::fs::read_to_string(ENDINGS).unwrap_or_default(),
    ));
    let own = addresses.in_the_home.into_iter().chain(addresses.others);
    let own = own.map(IpAddr::V4).chain([Ipv4Addr::LOCALHOST.into()]);
    let bound = bound.iter().copied().filter(|one| !one.is_unspecified());
    names.extend(own.chain(bound).map(Name::from));
    names.sort();
    names.dedup();
    names
}

/// The names of a computer that calls itself `own`. `endings` is what the system
/// knows of those in its network.
fn names_of(own: &str, endings: &str) -> Vec<Name> {
    let own = own.split('.').next().unwrap_or_default();
    let mut names = vec![
        "localhost".to_owned(),
        own.to_owned(),
        format!("{own}.local"),
    ];
    for line in endings.lines() {
        let mut words = line.split_whitespace();
        if matches!(words.next(), Some("search" | "domain")) {
            names.extend(words.map(|ending| format!("{own}.{ending}")));
        }
    }
    names.iter().filter_map(|name| name.parse().ok()).collect()
}

/// The host in the address of a page, `https://home.example.org:8123`.
pub fn host_in(address: &str) -> Option<Name> {
    let rest = address
        .strip_prefix("https://")
        .or_else(|| address.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?;
    Name::before_the_port(host).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_computer_has_the_ending_of_its_network() {
        let names = |own, endings| {
            let names = names_of(own, endings);
            names.iter().map(ToString::to_string).collect::<Vec<_>>()
        };
        let table = "# by the router\nnameserver 192.0.2.1\nsearch fritz.box home.example.org\n";
        assert_eq!(
            names("Hub", table),
            [
                "localhost",
                "hub",
                "hub.local",
                "hub.fritz.box",
                "hub.home.example.org"
            ]
        );
        assert_eq!(names("hub.lan", ""), ["localhost", "hub", "hub.local"]);
        // A name that no page can have.
        assert_eq!(names("my hub", ""), ["localhost"]);
    }

    /// Everybody in the living room would be believed.
    #[test]
    fn a_network_of_proxies_with_the_home_in_it_is_found() -> Result<(), Box<dyn std::error::Error>>
    {
        let proxies = [
            "192.0.2.0/24",
            "192.0.2.7",
            "192.0.2.9",
            "198.51.100.0/24",
            "0.0.0.0/0",
            "::/0",
            "2001:db8::/64",
            "::1",
        ];
        let proxies = proxies.map(str::parse).into_iter();
        let proxies = proxies.collect::<Result<Vec<Network>, _>>()?;
        let found = |own| {
            let found = with_the_home(&proxies, own).map(ToString::to_string);
            found.collect::<Vec<_>>()
        };
        let own = Ipv4Addr::new(192, 0, 2, 7);
        assert_eq!(found(Some(own)), ["192.0.2.0/24", "0.0.0.0/0", "::/0"]);
        assert_eq!(found(None), ["::/0"]);
        Ok(())
    }

    /// The drive with the files is gone, and then there again.
    #[tokio::test(start_paused = true)]
    async fn nobody_waits_for_files_that_do_not_answer() -> Result<(), Box<dyn std::error::Error>> {
        let (answer, answers) = mpsc::channel::<()>();
        let mut lookout = Lookout::with(Wording::default(), move |_| {
            let _ = answers.recv();
            Wording {
                is_https_only: true,
                name: None,
            }
        });
        let mut said = Vec::new();
        for _ in 0..3 {
            lookout.look(None, |line| said.push(line.to_owned())).await;
        }
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(!lookout.wording().is_https_only);
        answer.send(())?;
        // The clock of this test does not wait for a thread.
        tokio::time::resume();
        lookout.look(None, |line| said.push(line.to_owned())).await;
        assert!(lookout.wording().is_https_only);
        assert_eq!(said.len(), 1, "{said:?}");
        Ok(())
    }

    /// The start has said it already.
    #[tokio::test(start_paused = true)]
    async fn files_that_did_not_answer_at_the_start_are_told_once() {
        let (_answer, answers) = mpsc::channel::<()>();
        let mut lookout = Lookout {
            has_said: true,
            ..Lookout::with(Wording::default(), move |_| {
                let _ = answers.recv();
                Wording::default()
            })
        };
        let mut said = Vec::new();
        for _ in 0..3 {
            lookout.look(None, |line| said.push(line.to_owned())).await;
        }
        assert_eq!(said, [""; 0]);
    }

    #[test]
    fn the_name_of_a_page_stands_in_its_address() {
        for (address, expected) in [
            ("https://home.example.org", Some("home.example.org")),
            ("https://home.example.org:8123/", Some("home.example.org")),
            ("http://192.0.2.7:8123/lovelace?a=b", Some("192.0.2.7")),
            ("http://[2001:db8::7]:8123", Some("2001:db8::7")),
            ("home.example.org", None),
            ("ftp://home.example.org", None),
            ("https://", None),
        ] {
            let host = host_in(address).map(|name| name.to_string());
            assert_eq!(host.as_deref(), expected, "{address}");
        }
    }
}
