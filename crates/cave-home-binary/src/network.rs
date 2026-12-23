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

    /// The table of the system (proc(5), `/proc/net/route`) for these ways: the
    /// card, the network, its mask and the flags. The system writes an address
    /// as one number.
    fn table(ways: &[(&str, [u8; 4], [u8; 4], u16)]) -> String {
        let mut table =
            "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\n".to_owned();
        for (card, network, mask, flags) in ways {
            let [network, mask] = [network, mask].map(|number| u32::from_ne_bytes(*number));
            let gateway = if flags & 2 == 0 { 0 } else { network | 1 };
            table += &format!(
                "{card}\t{network:08X}\t{gateway:08X}\t{flags:04X}\t0\t0\t50\t{mask:08X}\t0\n"
            );
        }
        table
    }

    #[test]
    fn the_networks_of_a_computer_are_those_it_reaches_without_a_router() {
        let (all, home) = ([0; 4], [192, 0, 2, 0]);
        let table = table(&[
            ("wg0", all, all, 1),
            ("eth0", all, all, 3),
            ("eth0", home, [255, 255, 255, 0], 1),
            ("wg0", [198, 51, 100, 128], [255, 255, 255, 128], 1),
            // One computer, a way that is closed, and one that is down.
            ("wg0", [203, 0, 113, 9], [255; 4], 5),
            ("lo", [203, 0, 113, 0], [255, 255, 255, 0], 0x201),
            ("wlan0", [203, 0, 113, 0], [255, 255, 255, 0], 0),
            // Behind a router.
            ("eth0", [203, 0, 113, 0], [255, 255, 255, 0], 3),
        ]);
        let found: Vec<_> = networks_in(&table).collect();
        let expected = [
            ("eth0", Ipv4Addr::new(192, 0, 2, 1)),
            ("wg0", Ipv4Addr::new(198, 51, 100, 129)),
        ];
        assert_eq!(found, expected);
        for nothing in ["", "Iface\n", "eth0\nwg0 x y z\n", "eth0 0 0 1 0 0 0 zz\n"] {
            assert_eq!(networks_in(nothing).count(), 0, "{nothing}");
        }
    }

    const HOME: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 7);
    const WLAN: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 8);
    const TUNNEL: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 2);
    const CONTAINERS: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 1);

    /// The networks of a computer: its address in each, and whether the card is
    /// a real one.
    fn networks(all: &[(Ipv4Addr, bool)]) -> Vec<Network> {
        let all = all.iter();
        all.map(|&(address, is_real)| Network { address, is_real })
            .collect()
    }

    /// A phone and a lamp are in the network of the home, and not in the
    /// tunnel through which the computer goes out.
    #[test]
    fn the_address_is_the_one_in_the_home_and_the_others_are_named() {
        let (real, made_up) = (true, false);
        for (way_out, networks, address, others) in [
            (Some(HOME), networks(&[(HOME, real)]), Some(HOME), vec![]),
            (
                Some(TUNNEL),
                networks(&[(HOME, real), (TUNNEL, made_up), (CONTAINERS, made_up)]),
                Some(HOME),
                vec![TUNNEL],
            ),
            // A tunnel that is no network by itself.
            (
                Some(TUNNEL),
                networks(&[(HOME, real)]),
                Some(HOME),
                vec![TUNNEL],
            ),
            // By cable and by Wi-Fi.
            (
                Some(WLAN),
                networks(&[(HOME, real), (WLAN, real)]),
                Some(WLAN),
                vec![HOME],
            ),
            // A network without a way out, and a computer that is none itself.
            (None, networks(&[(HOME, real)]), Some(HOME), vec![]),
            (
                Some(CONTAINERS),
                networks(&[(CONTAINERS, made_up)]),
                Some(CONTAINERS),
                vec![],
            ),
            (None, networks(&[(CONTAINERS, made_up)]), None, vec![]),
            (None, vec![], None, vec![]),
        ] {
            let found = Addresses::of(way_out, &networks);
            assert_eq!(found.in_the_home, address);
            assert_eq!(found.others, others);
        }
    }

    #[test]
    fn a_card_is_real_if_it_or_one_below_it_is_a_device() -> TestResult {
        let name = format!("cave-home-cards-{}", std::process::id());
        let cards = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&cards);
        for folder in [
            "eth0/device",
            "eth1/device",
            "br0/lower_eth0",
            "vlan5/lower_br0",
            "docker0/lower_veth1",
            "veth1",
            "wg0",
        ] {
            std::fs::create_dir_all(cards.join(folder))?;
        }
        let real: Vec<&str> = [
            "eth0", "eth1", "br0", "vlan5", "docker0", "veth1", "wg0", "none",
        ]
        .into_iter()
        .filter(|card| is_real(&cards, card))
        .collect();
        std::fs::remove_dir_all(&cards)?;
        assert_eq!(real, ["eth0", "eth1", "br0", "vlan5"]);
        Ok(())
    }

    /// Whatever this computer has: each address is one of its own.
    #[test]
    fn the_addresses_found_are_those_of_this_computer() -> TestResult {
        let found = Addresses::of_this_computer();
        for address in found.in_the_home.iter().chain(&found.others) {
            UdpSocket::bind((*address, 0))?;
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
