// SPDX-License-Identifier: Apache-2.0
//! Who is asked for, who asks, and in which form.
//!
//! The port asks nobody for a sign-in, and every page that is open in a
//! browser on this computer reaches it as well as a program does. But a
//! browser says so, nearly always (below). This is looked at first, before anything is done and before
//! the body of the request is there:
//!
//! | a request | because | or else |
//! |---|---|---|
//! | names this computer and the port in `Host` | the name of a page can lead to this computer, too; for the browser the port is then a part of that page | 403 |
//! | does not come from a page: no `Origin` and no `Sec-Fetch-Site`, or those of the port itself | with them a browser says which page has sent it (Fetch, "`Origin` header"; Fetch Metadata Request Headers, section 2.3) | 403 |
//! | has an object in it that says that it is one: JSON, YAML or a patch | a browser asks the port first before it sends one for a page (Fetch, "CORS-safelisted request-header"), and is not allowed to | 415 |
//!
//! No answer has a header that lets a page read it.
//!
//! At 127.0.0.1 a page gets no answer at all. At an address that a person has
//! opened to other computers there is one case in which a browser does not say
//! that a page asks: a plain `GET` or `HEAD` over http. It has no `Origin` then
//! (Fetch, "`Origin` header"), and `Sec-Fetch-Site` goes only to addresses that
//! browsers trust, which are those over https and those of the computer they run
//! on (Fetch Metadata Request Headers, section 3; Secure Contexts, section 3.1).
//! So such a request is answered like that of a program. The page cannot read
//! the answer, and nothing is changed: whatever changes something has a method
//! or a kind of object for which a browser says who asks, or asks first. What
//! such a page can have of the port is what one address can have
//! ([`super::limits`]).

use hyper::StatusCode;
use hyper::header::{CONTENT_TYPE, HOST, HeaderMap, HeaderName, ORIGIN};
use hyper::http::request::Parts;
use hyper::http::uri::{Authority, Scheme};
use hyper::{Method, Uri};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

const SITE: HeaderName = HeaderName::from_static("sec-fetch-site");

/// Why a request is not carried out.
#[derive(Debug)]
pub struct Refusal {
    pub status: StatusCode,
    /// A sentence for the person who has sent it.
    pub why: String,
}

impl Refusal {
    pub fn new(status: StatusCode, why: impl Into<String>) -> Self {
        Self {
            status,
            why: why.into(),
        }
    }
}

/// What this computer is called by those who reach the port, apart from
/// `localhost`.
#[derive(Debug)]
pub struct Names(Vec<String>);

impl Names {
    /// For a port that a person has opened on `chosen`, an address or a name,
    /// which became `address`. `own` is the name of this computer. It counts
    /// when others reach the port, also as they find it without a server for
    /// names (`hub.local`, RFC 6762, section 3).
    pub fn new(chosen: &str, address: IpAddr, own: impl FnOnce() -> String) -> Self {
        let mut names = vec![chosen.to_owned()];
        if !address.to_canonical().is_loopback() {
            let own = own();
            names.push(format!("{own}.local"));
            names.push(own);
        }
        Self(names)
    }

    fn contain(&self, name: &str) -> bool {
        let mut names = self.0.iter().map(String::as_str).chain(["localhost"]);
        names.any(|known| known.eq_ignore_ascii_case(name))
    }
}

/// Where a request has arrived.
pub struct Here<'a> {
    /// The address of this computer that the other side has connected to.
    pub address: SocketAddr,
    pub names: &'a Names,
    pub is_encrypted: bool,
}

impl Here<'_> {
    /// Whether the request with this `head` can be carried out, as far as the
    /// head says. The table is at the top of this module.
    ///
    /// # Errors
    /// Why it cannot.
    pub fn check(&self, head: &Parts, has_a_body: bool) -> Result<(), Refusal> {
        let asked = whom(head).ok_or_else(|| {
            let why = "this request does not say in a way your home understands whom it is for";
            Refusal::new(StatusCode::BAD_REQUEST, why)
        })?;
        let scheme = if self.is_encrypted { "https" } else { "http" };
        if !self.is_asked(&asked, &head.uri) {
            let own = SocketAddr::new(self.address.ip().to_canonical(), self.address.port());
            let why = format!("your home does not know this address: use {scheme}://{own} instead");
            return Err(Refusal::new(StatusCode::FORBIDDEN, why));
        }
        if !is_of_a_program(&head.headers, &format!("{scheme}://{}", asked.authority)) {
            let why = "a web page gets no answer here: this is for programs, and nothing was done";
            return Err(Refusal::new(StatusCode::FORBIDDEN, why));
        }
        // A page has to ask before it sends a `DELETE`, whatever is in it.
        let has_an_object = match head.method {
            Method::POST | Method::PUT | Method::PATCH => true,
            Method::DELETE => has_a_body,
            _ => false,
        };
        if has_an_object && !is_an_object(&head.headers) {
            let why = "your home reads JSON here: send it with `Content-Type: application/json`";
            return Err(Refusal::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, why));
        }
        Ok(())
    }

    /// Whether `asked` is this computer at this port, in the way `target` says.
    fn is_asked(&self, asked: &Asked, target: &Uri) -> bool {
        let (own, usual) = if self.is_encrypted {
            (Scheme::HTTPS, 443)
        } else {
            (Scheme::HTTP, 80)
        };
        let is_this_way = target.scheme().is_none_or(|scheme| *scheme == own);
        is_this_way && asked.port.unwrap_or(usual) == self.address.port() && self.is_called(asked)
    }

    fn is_called(&self, asked: &Asked) -> bool {
        let Some(address) = asked.address() else {
            return self.names.contain(asked.name());
        };
        // An IPv6 socket shows 192.0.2.7 as ::ffff:192.0.2.7.
        let address = address.to_canonical();
        address.is_loopback() || address == self.address.ip().to_canonical()
    }
}

/// Whom a request is for.
struct Asked {
    authority: Authority,
    /// `None` if it does not say.
    port: Option<u16>,
}

impl Asked {
    fn name(&self) -> &str {
        self.authority.host()
    }

    fn address(&self) -> Option<IpAddr> {
        let name = self.name();
        let v6 = name
            .strip_prefix('[')
            .and_then(|name| name.strip_suffix(']'));
        v6.map_or_else(
            || name.parse::<Ipv4Addr>().ok().map(IpAddr::V4),
            |v6| v6.parse::<Ipv6Addr>().ok().map(IpAddr::V6),
        )
    }
}

/// Whom the request with this `head` is for: the address in the first line if
/// there is a whole one, and `Host` otherwise, which has to be there once in
/// any case (RFC 9112, section 3.2). `None` if it does not say that, or in a
/// way that others may understand in another one.
fn whom(head: &Parts) -> Option<Asked> {
    let mut hosts = head.headers.get_all(HOST).iter();
    let host = hosts.next().filter(|_| hosts.next().is_none())?;
    let authority = match head.uri.authority() {
        Some(authority) => authority.clone(),
        None => Authority::try_from(host.as_bytes()).ok()?,
    };
    let text = authority.as_str();
    // Nobody signs in here in this way (RFC 9110, section 4.2.4).
    let rest = text.strip_prefix(authority.host())?;
    let port = match rest.strip_prefix(':') {
        Some(port) if port.bytes().all(|byte| byte.is_ascii_digit()) => Some(port.parse().ok()?),
        None if rest.is_empty() => None,
        _ => return None,
    };
    Some(Asked { authority, port })
}

/// Whether a request with these headers comes from a program, or from the port
/// at `own` itself: nobody has a page there, but a person can open an answer
/// in a browser and go on from it.
fn is_of_a_program(headers: &HeaderMap, own: &str) -> bool {
    let is_own = |origin: &str| origin.eq_ignore_ascii_case(own);
    // `none` is an address that a person has typed. No page can bring that
    // about.
    let is_here = |site: &str| ["same-origin", "none"].contains(&site);
    all(headers, &ORIGIN, is_own) && all(headers, &SITE, is_here)
}

/// Whether every value of the header `name` is as it should be.
fn all(headers: &HeaderMap, name: &HeaderName, is_right: impl Fn(&str) -> bool) -> bool {
    let mut values = headers.get_all(name).iter();
    values.all(|value| value.to_str().is_ok_and(&is_right))
}

/// Whether the body is an object in one of the forms Kubernetes has for them:
/// `application/json`, `application/yaml`, `application/merge-patch+json` and
/// so on.
fn is_an_object(headers: &HeaderMap) -> bool {
    let mut kinds = headers.get_all(CONTENT_TYPE).iter();
    let (Some(kind), None) = (kinds.next(), kinds.next()) else {
        return false;
    };
    let kind = kind.to_str().unwrap_or_default().to_ascii_lowercase();
    // What comes after `;` is about the form, and does not change which one it is.
    let kind = kind.split(';').next().unwrap_or_default().trim();
    let form = kind.strip_prefix("application/");
    form.and_then(|form| form.rsplit('+').next())
        .is_some_and(|form| ["json", "yaml"].contains(&form))
}

#[cfg(test)]
mod tests {
    //! What the tests over a real socket (`tests/own_port/who.rs`) cannot show:
    //! a port that other computers reach, and one that is encrypted.

    use super::{Here, Names, Refusal};
    use hyper::Request;
    use std::net::SocketAddr;

    type TestError = Box<dyn std::error::Error>;
    type TestResult = Result<(), TestError>;

    /// The status with which `GET` is refused, `None` if it is not, on a port
    /// that was opened on `chosen` and has been reached at `address`.
    struct Port {
        chosen: &'static str,
        listens_at: &'static str,
        address: &'static str,
        is_encrypted: bool,
    }

    impl Port {
        fn refuses(&self, host: &str, origin: Option<&str>) -> Result<Option<u16>, TestError> {
            let refusal = self.refusal(host, origin)?;
            Ok(refusal.map(|refusal| refusal.status.as_u16()))
        }

        fn refusal(&self, host: &str, origin: Option<&str>) -> Result<Option<Refusal>, TestError> {
            let address: SocketAddr = self.address.parse()?;
            let own = || "hub".to_owned();
            let names = Names::new(self.chosen, self.listens_at.parse()?, own);
            let here = Here {
                address,
                names: &names,
                is_encrypted: self.is_encrypted,
            };
            let mut request = Request::get("/healthz").header("Host", host);
            if let Some(origin) = origin {
                request = request.header("Origin", origin);
            }
            let (head, ()) = request.body(())?.into_parts();
            Ok(here.check(&head, false).err())
        }
    }

    #[test]
    fn others_ask_by_the_address_they_have_reached_or_by_the_name() -> TestResult {
        let port = Port {
            chosen: "0.0.0.0",
            listens_at: "0.0.0.0",
            address: "192.0.2.7:6443",
            is_encrypted: false,
        };
        for (host, expected) in [
            ("192.0.2.7:6443", None),
            ("[::ffff:192.0.2.7]:6443", None),
            ("hub:6443", None),
            ("HUB:6443", None),
            ("hub.local:6443", None),
            ("localhost:6443", None),
            ("127.0.0.1:6443", None),
            // Another address, also one this computer may have; another name,
            // also one that begins like it.
            ("192.0.2.8:6443", Some(403)),
            ("hub.example.net:6443", Some(403)),
            ("hub.local.example.net:6443", Some(403)),
            ("local:6443", Some(403)),
            ("hub", Some(403)),
            ("hub:8123", Some(403)),
        ] {
            assert_eq!(port.refuses(host, None)?, expected, "{host}");
        }
        for (origin, expected) in [
            ("http://hub:6443", None),
            ("http://HUB:6443", None),
            ("http://192.0.2.7:6443", Some(403)),
            ("http://hub:8123", Some(403)),
        ] {
            let refused = port.refuses("hub:6443", Some(origin))?;
            assert_eq!(refused, expected, "{origin}");
        }
        Ok(())
    }

    #[test]
    fn with_ipv6_it_is_the_same() -> TestResult {
        let port = Port {
            chosen: "::",
            listens_at: "::",
            address: "[2001:db8::7]:6443",
            is_encrypted: false,
        };
        for (host, expected) in [
            ("[2001:db8::7]:6443", None),
            ("[2001:DB8:0:0::7]:6443", None),
            ("hub:6443", None),
            ("[2001:db8::8]:6443", Some(403)),
            ("[2001:db8::7]", Some(403)),
        ] {
            assert_eq!(port.refuses(host, None)?, expected, "{host}");
        }
        Ok(())
    }

    /// Whoever has asked for something else has reached this address.
    #[test]
    fn a_refusal_says_which_address_to_use() -> TestResult {
        for (address, is_encrypted, expected) in [
            ("192.0.2.7:6443", false, "http://192.0.2.7:6443"),
            ("192.0.2.7:6443", true, "https://192.0.2.7:6443"),
            ("[::ffff:192.0.2.7]:6443", false, "http://192.0.2.7:6443"),
            ("[2001:db8::7]:6443", false, "http://[2001:db8::7]:6443"),
        ] {
            let port = Port {
                chosen: "::",
                listens_at: "::",
                address,
                is_encrypted,
            };
            let refusal = port.refusal("example.net:6443", None)?;
            let why = refusal.ok_or("it is not refused")?.why;
            assert!(why.contains(&format!("use {expected} instead")), "{why}");
        }
        Ok(())
    }

    #[test]
    fn a_person_can_choose_a_name_for_the_port() -> TestResult {
        let port = Port {
            chosen: "home.example.org",
            listens_at: "192.0.2.7",
            address: "192.0.2.7:6443",
            is_encrypted: false,
        };
        assert_eq!(port.refuses("home.example.org:6443", None)?, None);
        assert_eq!(port.refuses("example.org:6443", None)?, Some(403));
        // Nobody else gets there, so nobody else has a name for it.
        let here = Port {
            chosen: "127.0.0.1",
            listens_at: "127.0.0.1",
            address: "127.0.0.1:6443",
            is_encrypted: false,
        };
        for host in ["hub:6443", "hub.local:6443"] {
            assert_eq!(here.refuses(host, None)?, Some(403), "{host}");
        }
        Ok(())
    }

    /// Clients leave out the port that is usual for what they speak (RFC 9110,
    /// section 4.2).
    #[test]
    fn a_usual_port_need_not_be_said() -> TestResult {
        for (address, is_encrypted, is_left_out) in [
            ("127.0.0.1:80", false, true),
            ("127.0.0.1:443", true, true),
            ("127.0.0.1:443", false, false),
            ("127.0.0.1:80", true, false),
            ("127.0.0.1:6443", true, false),
        ] {
            let port = Port {
                chosen: "127.0.0.1",
                listens_at: "127.0.0.1",
                address,
                is_encrypted,
            };
            let expected = if is_left_out { None } else { Some(403) };
            assert_eq!(port.refuses("127.0.0.1", None)?, expected, "{address}");
            assert_eq!(port.refuses(address, None)?, None, "{address}");
        }
        Ok(())
    }

    #[test]
    fn an_encrypted_port_has_pages_of_its_own_only_encrypted() -> TestResult {
        let port = Port {
            chosen: "127.0.0.1",
            listens_at: "127.0.0.1",
            address: "127.0.0.1:6443",
            is_encrypted: true,
        };
        let host = "127.0.0.1:6443";
        let secure = Some("https://127.0.0.1:6443");
        assert_eq!(port.refuses(host, secure)?, None);
        let plain = Some("http://127.0.0.1:6443");
        assert_eq!(port.refuses(host, plain)?, Some(403));
        Ok(())
    }
}
