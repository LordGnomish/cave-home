// SPDX-License-Identifier: Apache-2.0
//! Which networks of this computer are those of the home.

use super::Net;
use if_addrs::{IfAddr, Interface};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;

/// Where to look for devices.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Interfaces {
    /// In every network at a cable or in the Wi-Fi. Not inside this computer,
    /// where containers have networks of their own, and not at the other end
    /// of a VPN.
    #[default]
    Home,
    /// Only in these, by the names the system has for them.
    Only(Vec<String>),
}

/// A network this computer is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// The number the system has for it.
    pub number: u32,
    pub name: String,
    /// The addresses of this computer there, in order.
    pub nets: Vec<Net>,
}

/// What the names of networks begin with that are not in the home: those of
/// containers and virtual machines, and VPNs. `br0` is one that people make
/// themselves, `br-…` is of Docker.
const NOT_AT_HOME: [&str; 29] = [
    "docker",
    "br-",
    "veth",
    "cni",
    "flannel",
    "cali",
    "cilium",
    "kube",
    "nodelocaldns",
    "podman",
    "lxc",
    "lxd",
    "virbr",
    "vnet",
    "vmnet",
    "vboxnet",
    "dummy",
    "ifb",
    "tun",
    "tap",
    "wg",
    "tailscale",
    "zt",
    "ppp",
    "utun",
    "awdl",
    "llw",
    "ap1",
    "bridge",
];

impl Interfaces {
    fn has(&self, interface: &Interface) -> bool {
        match self {
            Self::Only(names) => names.contains(&interface.name),
            Self::Home => {
                !interface.is_loopback()
                    && !interface.is_p2p()
                    && !NOT_AT_HOME
                        .iter()
                        .any(|begin| interface.name.starts_with(begin))
            }
        }
    }
}

/// The networks that are there now.
pub fn links(interfaces: &Interfaces) -> io::Result<Vec<Link>> {
    let mut links: BTreeMap<u32, Link> = BTreeMap::new();
    for interface in if_addrs::get_if_addrs()? {
        // Without a cable, or without a Wi-Fi, a network keeps its address.
        let is_there = interface.is_oper_up() && interfaces.has(&interface);
        let Some(number) = interface.index.filter(|_| is_there) else {
            continue;
        };
        let net = match &interface.addr {
            IfAddr::V4(at) => Net::new(at.ip.into(), at.prefixlen),
            IfAddr::V6(at) => Net::new(at.ip.into(), at.prefixlen),
        };
        let link = links.entry(number).or_insert_with(|| Link {
            number,
            name: interface.name.clone(),
            nets: Vec::new(),
        });
        link.nets.push(net);
        link.nets.sort();
    }
    Ok(links.into_values().collect())
}

/// Where Linux has a folder for each network, with its name.
pub const NAMES: &str = "/sys/class/net";

/// The names of all networks of this computer: those in `folder`, where they are
/// without a cable as well, and those with an address.
pub fn names_in(folder: &Path) -> BTreeSet<String> {
    let folders = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let folders = folders.filter_map(|entry| entry.file_name().into_string().ok());
    let with_address = if_addrs::get_if_addrs().unwrap_or_default();
    let with_address = with_address.into_iter().map(|interface| interface.name);
    folders.chain(with_address).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Folder, TestResult};
    use std::net::Ipv4Addr;

    fn interface(name: &str, address: [u8; 4]) -> Interface {
        Interface {
            name: name.to_owned(),
            addr: IfAddr::V4(if_addrs::Ifv4Addr {
                ip: Ipv4Addr::from(address),
                netmask: Ipv4Addr::new(255, 255, 255, 0),
                prefixlen: 24,
                broadcast: None,
            }),
            index: Some(2),
            oper_status: if_addrs::IfOperStatus::Up,
            is_p2p: false,
            mac_addr: None,
        }
    }

    #[test]
    fn cables_and_wifi_are_in_the_home_and_containers_and_vpns_are_not() {
        for (name, is_in) in [
            ("eth0", true),
            ("end0", true),
            ("enp3s0", true),
            ("wlan0", true),
            ("wlp2s0", true),
            ("eth0.20", true),
            ("br0", true),
            ("bond0", true),
            ("en0", true),
            ("br-0a1b2c3d", false),
            ("docker0", false),
            ("cni0", false),
            ("flannel.1", false),
            ("veth12ab", false),
            ("wg0", false),
            ("tun0", false),
            ("tailscale0", false),
            ("utun3", false),
        ] {
            let interface = interface(name, [192, 0, 2, 1]);
            assert_eq!(Interfaces::Home.has(&interface), is_in, "{name}");
        }
        assert!(!Interfaces::Home.has(&interface("lo", [127, 0, 0, 1])));
        let mut modem = interface("wwan0", [192, 0, 2, 1]);
        modem.is_p2p = true;
        assert!(!Interfaces::Home.has(&modem));
        let only = Interfaces::Only(vec!["docker0".to_owned()]);
        assert!(only.has(&interface("docker0", [192, 0, 2, 1])));
        assert!(!only.has(&interface("eth0", [192, 0, 2, 1])));
    }

    #[test]
    fn a_network_has_its_name_with_a_cable_and_without() -> TestResult {
        let folder = Folder::new()?;
        std::fs::create_dir(folder.path().join("eth7"))?;
        let names = names_in(folder.path());
        assert!(names.contains("eth7"), "the system has it");
        assert!(
            names.contains("lo") || names.contains("lo0"),
            "it has an address"
        );
        assert!(!names.contains("etho"));
        // Not every system has such a folder.
        assert!(!names_in(&folder.path().join("x")).is_empty());
        Ok(())
    }

    #[test]
    fn this_computer_is_in_a_network_with_itself() -> TestResult {
        let names = vec!["lo".to_owned(), "lo0".to_owned()];
        let links = links(&Interfaces::Only(names))?;
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].nets[0].address, Ipv4Addr::LOCALHOST);
        Ok(())
    }
}
