// SPDX-License-Identifier: Apache-2.0
//! What is known in one network.

use super::{
    Announced, Data, LARGEST_MESSAGE, MOST, MOST_MESSAGES, MOST_OF_ONE, Message, Name, Net, Pace,
    Txt, Wanted, kind, questions, resolving,
};
use fastrand::Rng;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::{IpAddr, SocketAddr, SocketAddrV6};
use std::time::{Duration, Instant};

const SECOND: Duration = Duration::from_secs(1);
/// A device is there this long at least after it was heard.
const SHORTEST: Duration = Duration::from_secs(600);
/// Nothing is valid for longer than this, whatever a device says.
const LONGEST: Duration = Duration::from_secs(24 * 3600);
/// When to ask for a device that has not been heard, in per cent of its time
/// (RFC 6762, 5.2).
const REFRESH: [u32; 4] = [80, 85, 90, 95];
/// How often is asked for what is missing, before it has to wait for a round.
const TRIES: u8 = 4;
/// The most devices whose missing parts are asked for at a time.
const MOST_MISSING: usize = 80;
/// The most devices that are named as known in a question. The ones left out
/// answer once more.
const MOST_KNOWN: usize = 200;
/// The most addresses of one device.
const MOST_ADDRESSES: usize = 16;
/// How long a message of our own can take to come back to us.
const ECHO: Duration = Duration::from_secs(2);

#[derive(Debug)]
pub(super) struct Link {
    number: u32,
    pub(super) nets: Vec<Net>,
    pub(super) pace: Pace,
    /// Until when it is remembered, while it is away.
    away_until: Option<Instant>,
    pub(super) instances: BTreeMap<Name, Instance>,
    hosts: HashMap<Name, Vec<Address>>,
    /// When somebody else has asked for a service, by its place in the list.
    asked_by_others: HashMap<usize, Instant>,
    sent: Vec<(Instant, Vec<u8>)>,
    pub(super) is_full: bool,
}

#[derive(Debug)]
pub(super) struct Instance {
    /// The place of its service in the list.
    service: usize,
    from: IpAddr,
    heard: Instant,
    /// What the device has said, for the known answers.
    ttl: Duration,
    ends: Instant,
    /// The next question for it, if it is not heard, and which one it is.
    refresh: Option<(usize, Instant)>,
    place: Option<Place>,
    txt: Option<(Txt, Instant)>,
    tries: u8,
    ask_at: Option<Instant>,
}

#[derive(Debug)]
struct Place {
    port: u16,
    host: Name,
    ends: Instant,
}

#[derive(Debug)]
struct Address {
    ip: IpAddr,
    heard: Instant,
    ends: Instant,
    /// The device has said that this one is not valid any more.
    is_leaving: bool,
}

fn later(now: Instant, ttl: Duration) -> Instant {
    now + ttl.min(LONGEST)
}

impl Link {
    pub fn new(number: u32, pace: Pace) -> Self {
        Self {
            number,
            nets: Vec::new(),
            pace,
            away_until: None,
            instances: BTreeMap::new(),
            hosts: HashMap::new(),
            asked_by_others: HashMap::new(),
            sent: Vec::new(),
            is_full: false,
        }
    }

    pub fn is_back(&mut self, nets: Vec<Net>, pace: Pace) {
        self.nets = nets;
        self.pace = pace;
        self.away_until = None;
    }

    pub fn is_away(&mut self, until: Instant) {
        self.away_until.get_or_insert(until);
    }

    pub fn is_over(&self, now: Instant) -> bool {
        self.away_until.is_some_and(|until| until <= now)
    }

    /// Whether this is a message of our own that came back.
    pub fn has_sent(&mut self, bytes: &[u8], now: Instant) -> bool {
        self.sent.retain(|(sent, _)| *sent + ECHO > now);
        self.sent.iter().any(|(_, sent)| sent == bytes)
    }

    // --- hearing -------------------------------------------------------------

    /// Somebody else asks. If all that hears the answer to that question too
    /// is new to us, ours is not needed (RFC 6762, 7.3).
    pub fn overhear(&mut self, wanted: &[(Wanted, Name)], message: &Message, now: Instant) {
        if message.goes_on {
            return;
        }
        for question in &message.questions {
            let Some(service) = wanted.iter().position(|(_, name)| *name == question.name) else {
                continue;
            };
            let knows_more = message.records.iter().any(|record| {
                record.name == question.name
                    && !matches!(&record.data, Data::Ptr(name) if self.instances.contains_key(name))
            });
            if question.kind == kind::PTR && !question.is_private && !knows_more {
                self.asked_by_others.insert(service, now);
            }
        }
    }

    /// An answer: first which devices there are, then where they are, then the
    /// addresses, in whatever order they are in the message. Says whether any
    /// of it is another than before.
    pub fn learn(
        &mut self,
        wanted: &[(Wanted, Name)],
        from: IpAddr,
        message: Message,
        now: Instant,
        random: &mut Rng,
    ) -> bool {
        let mut has_changed = false;
        let (pointers, rest): (Vec<_>, Vec<_>) = message
            .records
            .into_iter()
            .partition(|record| matches!(record.data, Data::Ptr(_)));
        let (addresses, services): (Vec<_>, Vec<_>) = rest
            .into_iter()
            .partition(|record| matches!(record.data, Data::A(_) | Data::Aaaa(_)));
        for record in pointers {
            let Data::Ptr(instance) = record.data else {
                continue;
            };
            let service = wanted.iter().position(|(_, name)| *name == record.name);
            let Some((at, (wanted, name))) = service.and_then(|at| Some((at, wanted.get(at)?)))
            else {
                continue;
            };
            if instance.is_directly_in(name) && wanted.wants(&instance.first()) {
                has_changed |= self.point(instance, at, from, record.ttl, now, random);
            }
        }
        for record in services {
            let Some(instance) = self.instances.get_mut(&record.name) else {
                continue;
            };
            let ends = later(now, record.ttl);
            match record.data {
                Data::Srv { .. } if record.ttl.is_zero() => instance.leaves(now),
                Data::Srv { port, host } => {
                    self.hosts.entry(host.clone()).or_default();
                    let is_as_before = |old: &Place| old.port == port && old.host == host;
                    has_changed |= !instance.place.as_ref().is_some_and(is_as_before);
                    instance.place = Some(Place { port, host, ends });
                }
                Data::Txt(txt) if !record.ttl.is_zero() => {
                    let is_as_before = |(old, _): &(Txt, Instant)| *old == txt;
                    has_changed |= !instance.txt.as_ref().is_some_and(is_as_before);
                    instance.txt = Some((txt, ends));
                }
                _ => {}
            }
        }
        for record in addresses {
            let ip = match record.data {
                Data::A(address) => address.into(),
                Data::Aaaa(address) => address.into(),
                _ => continue,
            };
            let is_here = self.nets.iter().any(|net| net.address.is_loopback());
            if !(leads_somewhere(ip) || (ip.is_loopback() && is_here)) || !self.is_at_home(ip) {
                continue;
            }
            if let Some(host) = self.hosts.get_mut(&record.name) {
                has_changed |= locate(host, ip, record.ttl, record.is_the_only_one, now);
            }
        }
        self.ask_for_missing(now, random);
        has_changed
    }

    /// There is a device, or not any more. Says whether it is one more.
    fn point(
        &mut self,
        name: Name,
        service: usize,
        from: IpAddr,
        ttl: Duration,
        now: Instant,
        random: &mut Rng,
    ) -> bool {
        if ttl.is_zero() {
            if let Some(instance) = self.instances.get_mut(&name) {
                instance.leaves(now);
            }
            return false;
        }
        if let Some(instance) = self.instances.get_mut(&name) {
            instance.is_heard(from, ttl, now, random);
            return false;
        }
        let of_one = self.instances.values().filter(|one| one.from == from);
        if self.instances.len() >= MOST || of_one.count() >= MOST_OF_ONE {
            self.is_full = true;
            return false;
        }
        let mut instance = Instance {
            service,
            from,
            heard: now,
            ttl,
            ends: now,
            refresh: None,
            place: None,
            txt: None,
            tries: 0,
            ask_at: None,
        };
        instance.is_heard(from, ttl, now, random);
        self.instances.insert(name, instance);
        true
    }

    fn ask_for_missing(&mut self, now: Instant, random: &mut Rng) {
        for instance in self.instances.values_mut() {
            let is_complete = instance.is_complete(&self.hosts);
            if is_complete {
                instance.ask_at = None;
                instance.tries = 0;
            } else if instance.tries == 0 && instance.ask_at.is_none() {
                // What is missing may be in the next message already.
                instance.ask_at = Some(now + Duration::from_millis(random.u64(20..=120)));
            }
        }
    }

    // --- asking --------------------------------------------------------------

    pub fn wake(&self) -> Instant {
        if let Some(until) = self.away_until {
            return until;
        }
        let instances = self.instances.values().flat_map(|instance| {
            [
                Some(instance.ends),
                instance.ask_at,
                instance.refresh.map(|(_, at)| at),
            ]
        });
        let leaving = self.hosts.values().flatten();
        let leaving = leaving.map(|address| address.is_leaving.then_some(address.ends));
        instances
            .chain(leaving)
            .flatten()
            .min()
            .map_or_else(|| self.pace.next(), |at| at.min(self.pace.next()))
    }

    pub fn due(&mut self, wanted: &[(Wanted, Name)], now: Instant, rng: &mut Rng) -> Vec<Vec<u8>> {
        if self.away_until.is_some() {
            return Vec::new();
        }
        self.forget(now);
        let window = self.pace.window();
        let is_round = self.pace.is_due(now, rng);
        let mut services: BTreeSet<usize> = BTreeSet::new();
        if is_round {
            services.extend(0..wanted.len());
            services.retain(|service| {
                let asked = self.asked_by_others.get(service);
                asked.is_none_or(|at| *at + window < now)
            });
        }
        for instance in self.instances.values_mut() {
            if let Some((step, _)) = instance.refresh.filter(|(_, at)| *at <= now) {
                services.insert(instance.service);
                instance.refresh = instance.refresh_after(step + 1, rng);
            }
        }
        let names: Vec<Name> = services
            .iter()
            .filter_map(|service| wanted.get(*service))
            .map(|(_, name)| name.clone())
            .collect();
        let known: Vec<_> = self
            .instances
            .iter()
            .filter(|(_, instance)| services.contains(&instance.service))
            .filter_map(|(name, instance)| {
                let service = wanted.get(instance.service)?.1.clone();
                Some((service, name.clone(), instance.fresh_for(now)?))
            })
            .take(MOST_KNOWN)
            .collect();
        let mut messages = if names.is_empty() {
            Vec::new()
        } else {
            questions(&names, &known)
        };
        messages.extend(resolving(&self.missing(is_round, now)));
        messages.truncate(MOST_MESSAGES);
        messages.retain(|bytes| bytes.len() <= LARGEST_MESSAGE);
        let sent = messages.iter().map(|bytes| (now, bytes.clone()));
        self.sent.extend(sent);
        messages
    }

    /// The names and types to ask for: what new devices have not said, and in
    /// a round what was said too long ago.
    fn missing(&mut self, is_round: bool, now: Instant) -> Vec<(Name, u16)> {
        let mut wanted: Vec<(Name, u16)> = Vec::new();
        let mut count = 0;
        for (name, instance) in &mut self.instances {
            let is_new = instance.ask_at.is_some_and(|at| at <= now);
            let is_waiting = instance.ask_at.is_some();
            if !is_new && (is_waiting || !is_round) {
                continue;
            }
            if count == MOST_MISSING {
                if is_new {
                    instance.ask_at = Some(now + SECOND);
                }
                continue;
            }
            if is_new {
                instance.ask_at = None;
                if instance.tries >= TRIES {
                    // It has had its time. From now on only the rounds ask.
                    instance.tries = u8::MAX;
                    continue;
                }
                instance.ask_at = Some(now + SECOND * (1 << instance.tries));
                instance.tries += 1;
            }
            let before = wanted.len();
            let mut ask = |name: &Name, kind: u16| {
                if !wanted.contains(&(name.clone(), kind)) {
                    wanted.push((name.clone(), kind));
                }
            };
            let place = instance.place.as_ref();
            if place.is_none_or(|place| place.ends <= now) {
                ask(name, kind::SRV);
            }
            if instance.txt.as_ref().is_none_or(|(_, ends)| *ends <= now) {
                ask(name, kind::TXT);
            }
            if let Some(place) = place {
                let addresses = self.hosts.get(&place.host).map_or(&[][..], Vec::as_slice);
                if !addresses.iter().any(|address| address.ends > now) {
                    ask(&place.host, kind::A);
                    ask(&place.host, kind::AAAA);
                }
            }
            count += usize::from(wanted.len() > before);
        }
        wanted
    }

    fn forget(&mut self, now: Instant) {
        self.instances.retain(|_, instance| instance.ends > now);
        for addresses in self.hosts.values_mut() {
            addresses.retain(|address| address.ends > now || !address.is_leaving);
        }
        let hosts: BTreeSet<&Name> = self
            .instances
            .values()
            .filter_map(|instance| Some(&instance.place.as_ref()?.host))
            .collect();
        self.hosts.retain(|name, _| hosts.contains(name));
        if self.instances.len() < MOST / 2 {
            self.is_full = false;
        }
    }

    // --- telling -------------------------------------------------------------

    pub fn announced(&self, wanted: &[(Wanted, Name)]) -> Vec<Announced> {
        self.instances
            .iter()
            .filter_map(|(name, instance)| {
                let place = instance.place.as_ref()?;
                let txt = match &instance.txt {
                    Some((txt, _)) => txt.clone(),
                    None if instance.tries == u8::MAX => Txt::default(),
                    None => return None,
                };
                let mut addresses: Vec<IpAddr> = self
                    .hosts
                    .get(&place.host)?
                    .iter()
                    .map(|address| address.ip)
                    .collect();
                addresses.sort_by_key(|ip| (self.rank(*ip), *ip));
                if addresses.is_empty() {
                    return None;
                }
                Some(Announced {
                    service: wanted.get(instance.service)?.0.service,
                    name: name.first(),
                    host: place.host.to_string(),
                    port: place.port,
                    txt,
                    addresses: addresses
                        .into_iter()
                        .map(|ip| self.reach(ip, place.port))
                        .collect(),
                    link: self.number,
                    heard: instance.heard,
                })
            })
            .collect()
    }

    /// Whether `ip` can be in the house: a device can say any address. For IPv6 that
    /// cannot be told, and nobody is sent there.
    fn is_at_home(&self, ip: IpAddr) -> bool {
        let IpAddr::V4(own) = ip else {
            return true;
        };
        let is_near = || self.nets.iter().any(|net| net.has(ip));
        own.is_private()
            || own.is_link_local()
            || own.is_loopback()
            || is_near()
            // Nobody knows yet which network this is.
            || self.nets.is_empty()
    }

    /// How good an address is, 0 for the best.
    fn rank(&self, ip: IpAddr) -> u8 {
        let is_near = self.nets.iter().any(|net| net.has(ip));
        match ip {
            IpAddr::V4(ip) if ip.is_link_local() => 5,
            IpAddr::V4(_) if is_near => 0,
            IpAddr::V6(ip) if ip.is_unicast_link_local() => 4,
            IpAddr::V6(_) if is_near => 1,
            // Without a router these are of no use: another network, or the
            // one inside a computer.
            IpAddr::V4(_) => 2,
            IpAddr::V6(_) => 3,
        }
    }

    fn reach(&self, ip: IpAddr, port: u16) -> SocketAddr {
        match ip {
            IpAddr::V6(ip) if ip.is_unicast_link_local() => {
                SocketAddrV6::new(ip, port, 0, self.number).into()
            }
            _ => SocketAddr::new(ip, port),
        }
    }
}

impl Instance {
    fn is_heard(&mut self, from: IpAddr, ttl: Duration, now: Instant, random: &mut Rng) {
        self.from = from;
        self.heard = now;
        self.ttl = ttl.min(LONGEST);
        self.ends = now + self.ttl.max(SHORTEST);
        self.refresh = self.refresh_after(0, random);
    }

    fn leaves(&mut self, now: Instant) {
        self.ends = self.ends.min(now + SECOND);
        self.refresh = None;
    }

    fn refresh_after(&self, step: usize, random: &mut Rng) -> Option<(usize, Instant)> {
        let percent = random.f64().mul_add(2.0, f64::from(*REFRESH.get(step)?));
        Some((
            step,
            self.heard + (self.ends - self.heard).mul_f64(percent / 100.0),
        ))
    }

    /// The seconds it is still valid for, if that is more than half of what
    /// the device has said (RFC 6762, 7.1).
    fn fresh_for(&self, now: Instant) -> Option<Duration> {
        let left = self.ttl.checked_sub(now - self.heard)?;
        (left > self.ttl / 2 && self.refresh.is_some()).then_some(left)
    }

    fn is_complete(&self, hosts: &HashMap<Name, Vec<Address>>) -> bool {
        self.txt.is_some()
            && self
                .place
                .as_ref()
                .and_then(|place| hosts.get(&place.host))
                .is_some_and(|addresses| !addresses.is_empty())
    }
}

const fn leads_somewhere(ip: IpAddr) -> bool {
    let is_everybody = matches!(ip, IpAddr::V4(ip) if ip.is_broadcast());
    !(ip.is_unspecified() || ip.is_multicast() || ip.is_loopback() || is_everybody)
}

/// Note that a device has this address. If it says so, the ones it had before
/// in the same family are over in a second; what was heard within the last one
/// belongs to the same announcement (RFC 6762, 10.2). Says whether it is one
/// more.
fn locate(
    host: &mut Vec<Address>,
    ip: IpAddr,
    ttl: Duration,
    is_the_only_one: bool,
    now: Instant,
) -> bool {
    if ttl.is_zero() {
        for address in host.iter_mut().filter(|address| address.ip == ip) {
            address.is_leaving = true;
            address.ends = address.ends.min(now + SECOND);
        }
        return false;
    }
    let ends = later(now, ttl);
    for address in host.iter_mut() {
        let is_older = address.heard + SECOND < now || address.ends <= now;
        let is_same_family = address.ip.is_ipv4() == ip.is_ipv4();
        if address.ip != ip && is_same_family && is_older && !address.is_leaving {
            // One whose time is over anyway was kept for want of a better one.
            if is_the_only_one || address.ends <= now {
                address.is_leaving = true;
                address.ends = now + SECOND;
            }
        }
    }
    let address = Address {
        ip,
        heard: now,
        ends,
        is_leaving: false,
    };
    if let Some(there) = host.iter_mut().find(|address| address.ip == ip) {
        *there = address;
        return false;
    }
    let has_room = host.len() < MOST_ADDRESSES;
    if has_room {
        host.push(address);
    }
    has_room
}
