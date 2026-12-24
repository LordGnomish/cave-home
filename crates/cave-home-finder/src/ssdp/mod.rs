// SPDX-License-Identifier: Apache-2.0
//! Searching with SSDP and listening to announcements (`UPnP` device
//! architecture 1.1, chapter 1), without a socket and without a clock.
//!
//! An answer says little more than where the description of the device is.
//! That is fetched (`fetch`) from the address the answer came from and from no
//! other, over HTTP, once.

mod description;
pub mod fetch;

pub use description::Description;

use crate::table::Described;
use hyper::Uri;
use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::{Duration, Instant};

/// Where devices listen and announce themselves.
pub const GROUP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), 1900);

/// The most devices that are remembered.
const MOST: usize = 500;
/// The most of one address. A computer can be several devices.
const MOST_OF_ONE: usize = 20;
/// The most descriptions that are fetched at the same time.
const MOST_AT_ONCE: usize = 4;
/// Shorter times are not counted: the hub asks every half an hour, and one
/// lost answer is no reason to say that a device is gone.
const SHORTEST: Duration = Duration::from_secs(75 * 60);
const LONGEST: Duration = Duration::from_secs(24 * 3600);
/// The pauses after a description that could not be fetched.
const PAUSES: [Duration; 2] = [Duration::from_secs(5), Duration::from_secs(60)];
/// How long a fetch can take before it counts as lost.
const ON_ITS_WAY: Duration = Duration::from_secs(30);

/// "Who is there? Answer within three seconds, not all at once."
pub fn search() -> Vec<u8> {
    format!(
        "M-SEARCH * HTTP/1.1\r\nHOST: {GROUP}\r\nMAN: \"ssdp:discover\"\r\nMX: 3\r\n\
         ST: upnp:rootdevice\r\n\r\n"
    )
    .into_bytes()
}

/// A description to fetch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub uuid: String,
    pub place: SocketAddr,
    pub path: String,
}

#[derive(Debug)]
struct Root {
    link: u32,
    place: SocketAddr,
    path: String,
    hue_bridge: Option<String>,
    heard: Instant,
    ends: Instant,
    description: Option<Description>,
    tries: usize,
    /// When to fetch the description; none when there is nothing to do.
    fetch_at: Option<Instant>,
    is_on_its_way: bool,
}

/// The devices that have answered or announced themselves.
#[derive(Debug, Default)]
pub struct Neighbours {
    roots: BTreeMap<String, Root>,
}

/// What a message says about one root device.
struct Said {
    uuid: String,
    is_goodbye: bool,
    location: Option<(SocketAddr, String)>,
    lasts: Duration,
    hue_bridge: Option<String>,
}

impl Neighbours {
    /// Something arrived from `from` in the network `link`. What is of no use is left out.
    /// Says whether what is known is another than before; that something was
    /// heard once more is no difference.
    pub fn hear(&mut self, link: u32, from: IpAddr, bytes: &[u8], now: Instant) -> bool {
        let Some(said) = read(bytes, from) else {
            return false;
        };
        if said.is_goodbye {
            let is_its_own = |root: &Root| root.place.ip() == from;
            let goes = self.roots.get(&said.uuid).is_some_and(is_its_own);
            if goes {
                self.roots.remove(&said.uuid);
            }
            return goes;
        }
        let Some((place, path)) = said.location else {
            return false;
        };
        let ends = now + said.lasts;
        if let Some(root) = self.roots.get_mut(&said.uuid) {
            root.link = link;
            root.heard = now;
            root.ends = ends;
            let is_another_bridge = said.hue_bridge.is_some() && said.hue_bridge != root.hue_bridge;
            if is_another_bridge {
                root.hue_bridge = said.hue_bridge;
            }
            let is_elsewhere = (root.place, &root.path) != (place, &path);
            if is_elsewhere {
                root.place = place;
                root.path = path;
                root.description = None;
                root.tries = 0;
                root.fetch_at = Some(now);
                root.is_on_its_way = false;
            }
            return is_another_bridge || is_elsewhere;
        }
        let of_one = self.roots.values().filter(|root| root.place.ip() == from);
        if self.roots.len() >= MOST || of_one.count() >= MOST_OF_ONE {
            return false;
        }
        let root = Root {
            link,
            place,
            path,
            hue_bridge: said.hue_bridge,
            heard: now,
            ends,
            description: None,
            tries: 0,
            fetch_at: Some(now),
            is_on_its_way: false,
        };
        self.roots.insert(said.uuid, root);
        true
    }

    /// The descriptions to fetch now.
    pub fn fetch(&mut self, now: Instant) -> Vec<Job> {
        for root in self.roots.values_mut() {
            if root.is_on_its_way && root.fetch_at.is_some_and(|at| at <= now) {
                root.is_on_its_way = false;
            }
        }
        let busy = self.roots.values().filter(|root| root.is_on_its_way);
        let free = MOST_AT_ONCE.saturating_sub(busy.count());
        let is_due = |root: &Root| !root.is_on_its_way && root.fetch_at.is_some_and(|at| at <= now);
        self.roots
            .iter_mut()
            .filter(|(_, root)| is_due(root))
            .take(free)
            .map(|(uuid, root)| {
                root.is_on_its_way = true;
                root.fetch_at = Some(now + ON_ITS_WAY);
                Job {
                    uuid: uuid.clone(),
                    place: root.place,
                    path: root.path.clone(),
                }
            })
            .collect()
    }

    /// A job is done; none if it did not work.
    pub fn fetched(&mut self, job: &Job, description: Option<Description>, now: Instant) {
        let Some(root) = self.roots.get_mut(&job.uuid) else {
            return;
        };
        if (root.place, &root.path) != (job.place, &job.path) {
            return;
        }
        root.is_on_its_way = false;
        root.fetch_at = if description.is_some() {
            None
        } else {
            PAUSES.get(root.tries).map(|pause| now + *pause)
        };
        root.tries += 1;
        root.description = description;
    }

    /// Forget who has not been heard for too long.
    pub fn forget(&mut self, now: Instant) {
        self.roots.retain(|_, root| root.ends > now);
    }

    /// The network is away for too long.
    pub fn link_is_gone(&mut self, link: u32) {
        self.roots.retain(|_, root| root.link != link);
    }

    /// When there is something to do again.
    pub fn wake(&self) -> Option<Instant> {
        let busy = self.roots.values().filter(|root| root.is_on_its_way);
        let has_room = busy.count() < MOST_AT_ONCE;
        // Without room for another one, the ones on their way come first.
        let fetch_at = |root: &Root| root.fetch_at.filter(|_| has_room || root.is_on_its_way);
        self.roots
            .values()
            .flat_map(|root| [Some(root.ends), fetch_at(root)])
            .flatten()
            .min()
    }

    /// The devices about which enough is known to say what they are.
    pub fn seen(&self) -> Vec<Described<'_>> {
        self.roots
            .iter()
            .filter(|(_, root)| root.description.is_some() || root.hue_bridge.is_some())
            .map(|(uuid, root)| Described {
                uuid,
                place: root.place,
                description: root.description.as_ref(),
                hue_bridge: root.hue_bridge.as_deref(),
                heard: root.heard,
            })
            .collect()
    }
}

fn read(bytes: &[u8], from: IpAddr) -> Option<Said> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut lines = text.split("\r\n");
    let first = lines.next()?.to_ascii_uppercase();
    let headers: HashMap<String, &str> = lines
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim()))
        .collect();
    let is_goodbye = if first.starts_with("NOTIFY * HTTP/1.") {
        match *headers.get("nts")? {
            "ssdp:alive" | "ssdp:update" => false,
            "ssdp:byebye" => true,
            _ => return None,
        }
    } else if first.starts_with("HTTP/1.") && first.split(' ').nth(1) == Some("200") {
        false
    } else {
        return None;
    };
    // Each device announces its services and parts as well.
    let uuid = headers
        .get("usn")?
        .strip_prefix("uuid:")?
        .strip_suffix("::upnp:rootdevice")?;
    let lasts = headers
        .get("cache-control")
        .and_then(|control| {
            let (_, age) = control.split_once("max-age")?;
            let age = age.trim_start().strip_prefix('=')?.trim_start();
            let end = age.find(|c: char| !c.is_ascii_digit());
            age.get(..end.unwrap_or(age.len()))?.parse().ok()
        })
        .map_or(SHORTEST, Duration::from_secs);
    Some(Said {
        uuid: crate::text::clean(uuid)?.to_lowercase(),
        is_goodbye,
        location: headers.get("location").and_then(|url| locate(url, from)),
        lasts: lasts.clamp(SHORTEST, LONGEST),
        hue_bridge: headers.get("hue-bridgeid").map(ToString::to_string),
    })
}

/// Where a description is, if it is at `from`.
fn locate(url: &str, from: IpAddr) -> Option<(SocketAddr, String)> {
    let url: Uri = url.parse().ok()?;
    let authority = url.authority()?;
    if url.scheme_str() != Some("http") {
        return None;
    }
    let ip: Ipv4Addr = authority.host().parse().ok()?;
    let port = authority.port_u16().unwrap_or(80);
    let path = url.path_and_query().map_or("/", |path| path.as_str());
    (IpAddr::V4(ip) == from && port != 0).then(|| (SocketAddr::new(from, port), path.to_owned()))
}

#[cfg(test)]
mod tests;
