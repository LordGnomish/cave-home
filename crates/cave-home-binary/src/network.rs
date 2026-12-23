// SPDX-License-Identifier: Apache-2.0
//! Where the phones and the devices of a home find this computer.
//!
//! A port on 0.0.0.0 is open on every address the computer has, and that is
//! nothing a person can type. What the others in the network need is the
//! address the system uses when it speaks to them. The system says which one
//! that is to a datagram socket that is connected to somebody far away: it
//! looks for the way there, and nothing is sent (connect(2)). The far addresses
//! are two of those for documentation (RFC 5737, RFC 3849), which belong to
//! nobody.
//!
//! On a computer that goes everywhere through a tunnel that is the address of
//! the tunnel. A person can name another one with `--portal-bind` and
//! `--device-bind`. One that knows no way out of its network is called by its
//! name.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};

const FAR_AWAY: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 1);
const FAR_AWAY_V6: Ipv6Addr = Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1);

/// Any port: nothing is sent there.
const SOME_PORT: u16 = 9;

/// What this computer is called if it does not say.
const NAMELESS: &str = "cave-home";

/// What others type to reach this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Host {
    Address(IpAddr),
    /// The name of the computer, because it does not know its address. The
    /// router of a home often knows its computers by their names.
    Name(String),
}

impl Host {
    /// Where others reach a port that is open on `address`.
    pub fn of(address: IpAddr) -> Self {
        Self::found(address, own_address, name_of_this_computer)
    }

    /// `own` finds the address of this computer that has a way to the given one.
    fn found(
        address: IpAddr,
        own: impl Fn(IpAddr) -> Option<IpAddr>,
        name: impl FnOnce() -> String,
    ) -> Self {
        // An IPv6 socket shows 192.0.2.7 as ::ffff:192.0.2.7.
        let address = address.to_canonical();
        if !address.is_unspecified() {
            return Self::Address(address);
        }
        // A port on every IPv6 address is open on those of IPv4 as well, and
        // these are easier to type.
        let far = [FAR_AWAY.into(), FAR_AWAY_V6.into()];
        let families = if address.is_ipv4() { 1 } else { 2 };
        let own = far.into_iter().take(families).find_map(own);
        own.map_or_else(|| Self::Name(name()), Self::Address)
    }

    /// Whether only programs on this computer get there.
    pub const fn is_only_here(&self) -> bool {
        matches!(self, Self::Address(address) if address.is_loopback())
    }
}

impl fmt::Display for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Address(address) => write!(f, "{address}"),
            Self::Name(name) => f.write_str(name),
        }
    }
}

/// A port of this computer, as others reach it. It is shown as it stands in the
/// address of a page: `192.0.2.7:8123`, `[2001:db8::7]:8123`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub host: Host,
    pub port: u16,
}

impl Place {
    /// Where others reach what listens at `address`.
    pub fn of(address: SocketAddr) -> Self {
        Self {
            host: Host::of(address.ip()),
            port: address.port(),
        }
    }
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.host {
            Host::Address(address) => write!(f, "{}", SocketAddr::new(*address, self.port)),
            Host::Name(name) => write!(f, "{name}:{}", self.port),
        }
    }
}

/// Where a port was found last.
///
/// The computer can be there before its network: after a power cut the router
/// often takes longer. And the router can give it another address.
#[derive(Debug)]
pub struct Known(Place);

impl Known {
    pub const fn new(place: Place) -> Self {
        Self(place)
    }

    pub const fn place(&self) -> &Place {
        &self.0
    }

    /// Take in that it is at `now`, and return whether that is news for
    /// somebody. A computer that has lost its address is no news: it is likely
    /// to get the same one again.
    pub fn is_now(&mut self, now: Place) -> bool {
        let is_news = matches!(now.host, Host::Address(_)) && now != self.0;
        if is_news {
            self.0 = now;
        }
        is_news
    }
}

/// The address of this computer that has a way to `far`, `None` if there is no
/// way. Nothing is sent.
fn own_address(far: IpAddr) -> Option<IpAddr> {
    let any: IpAddr = match far {
        IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        IpAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let own = address_towards(any, far)?;
    (!own.is_loopback()).then_some(own)
}

/// The address a socket at `from` has when it is connected to `far`.
fn address_towards(from: IpAddr, far: IpAddr) -> Option<IpAddr> {
    let socket = UdpSocket::bind((from, 0)).ok()?;
    socket.connect((far, SOME_PORT)).ok()?;
    let own = socket.local_addr().ok()?.ip();
    (!own.is_unspecified()).then_some(own)
}

/// What the system calls this computer (proc(5), `/proc/sys/kernel/hostname`).
fn name_of_this_computer() -> String {
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    match name.trim() {
        "" | "(none)" => NAMELESS.to_owned(),
        name => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Where others reach a port on `address`, for a computer that has these
    /// addresses of its own.
    fn host(address: &str, own: &[&str]) -> Result<Host, Box<dyn std::error::Error>> {
        let own: Vec<IpAddr> = own
            .iter()
            .map(|address| address.parse())
            .collect::<Result<_, _>>()?;
        let find = |far: IpAddr| {
            own.iter()
                .copied()
                .find(|own| own.is_ipv4() == far.is_ipv4())
        };
        Ok(Host::found(address.parse()?, find, || "hub".to_owned()))
    }

    #[test]
    fn an_address_that_was_chosen_is_the_one() -> TestResult {
        for (address, expected) in [
            ("192.0.2.7", "192.0.2.7"),
            ("127.0.0.1", "127.0.0.1"),
            ("2001:db8::7", "2001:db8::7"),
            ("::ffff:192.0.2.7", "192.0.2.7"),
        ] {
            let host = host(address, &["203.0.113.5"])?;
            assert_eq!(host.to_string(), expected);
            assert_eq!(host.is_only_here(), address == "127.0.0.1");
        }
        Ok(())
    }

    #[test]
    fn every_address_is_that_of_the_way_out() -> TestResult {
        let (v4, v6) = ("192.0.2.7", "2001:db8::7");
        for (address, own, expected) in [
            ("0.0.0.0", [v4, v6].as_slice(), v4),
            ("::", &[v6, v4], v4),
            // Nobody reaches a port of IPv4 there.
            ("0.0.0.0", &[v6], "hub"),
            ("::", &[v6], v6),
            ("0.0.0.0", &[], "hub"),
            ("::", &[], "hub"),
        ] {
            let host = host(address, own)?;
            assert_eq!(host.to_string(), expected, "{address} {own:?}");
            assert!(!host.is_only_here());
        }
        Ok(())
    }

    #[test]
    fn a_place_is_written_as_in_the_address_of_a_page() -> TestResult {
        for (host, expected) in [
            (host("192.0.2.7", &[])?, "192.0.2.7:8123"),
            (host("2001:db8::7", &[])?, "[2001:db8::7]:8123"),
            (host("0.0.0.0", &[])?, "hub:8123"),
        ] {
            let place = Place { host, port: 8123 };
            assert_eq!(place.to_string(), expected);
        }
        Ok(())
    }

    /// A power cut: the computer is there before the router, which then gives
    /// it an address, and another one a week later.
    #[test]
    fn a_home_says_where_it_is_when_that_has_changed() -> TestResult {
        let place = |own: &[&str]| -> Result<Place, Box<dyn std::error::Error>> {
            let host = host("0.0.0.0", own)?;
            Ok(Place { host, port: 8123 })
        };
        let (nowhere, first, second) =
            (place(&[])?, place(&["192.0.2.7"])?, place(&["192.0.2.20"])?);
        let mut known = Known::new(nowhere.clone());
        for (now, is_news) in [
            (&nowhere, false),
            (&first, true),
            (&first, false),
            // The cable is out. Where it was is where it will be again.
            (&nowhere, false),
            (&first, false),
            (&nowhere, false),
            (&second, true),
            (&first, true),
        ] {
            assert_eq!(known.is_now(now.clone()), is_news, "{now}");
            if is_news {
                assert_eq!(known.place(), now);
            }
        }
        assert_eq!(known.place(), &first);
        Ok(())
    }

    /// On this computer, where no way leads out.
    #[test]
    fn the_system_says_which_address_it_uses() -> TestResult {
        let (one, other): (IpAddr, IpAddr) = ("127.0.0.1".parse()?, "127.0.0.2".parse()?);
        assert_eq!(address_towards(one, other), Some(one));
        // There is no way from this family to the other one.
        assert_eq!(address_towards(one, FAR_AWAY_V6.into()), None);
        Ok(())
    }

    #[test]
    fn this_computer_has_a_name() {
        let name = name_of_this_computer();
        assert_ne!(name, "");
        assert!(!name.contains(char::is_whitespace), "{name:?}");
    }
}
