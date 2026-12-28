// SPDX-License-Identifier: Apache-2.0
//! Asking the home network which Hue bridges there are.
//!
//! A bridge answers to the name `_hue._tcp.local` (DNS-based service
//! discovery, RFC 6763, over multicast DNS, RFC 6762). The question goes out
//! from a port of its own, so that every answer comes back to this computer
//! alone (RFC 6762, section 6.7), and nobody else has to be disturbed.

use super::Heard;
use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::time::{Instant, interval, timeout_at};

/// Where the devices of a home network listen for such questions.
pub const EVERYBODY: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(224, 0, 0, 251)), 5353);

const SERVICE: &str = "_hue._tcp.local";

/// The types of the records that count here (RFC 1035, RFC 2782).
const A: u16 = 1;
const PTR: u16 = 12;
const TXT: u16 = 16;
const SRV: u16 = 33;

/// The most bytes of a message (RFC 6762, section 17), of its records that are
/// read, and of the letters of a name.
const LONGEST: usize = 9000;
const MOST_RECORDS: usize = 64;
const LONGEST_NAME: usize = 255;

/// The most places that are heard of, once among those that somebody looks for
/// and once among all others, and the most that one device can tell. A bridge has
/// one, and a router may pass on what several of them say.
const MOST_PLACES: usize = 64;
const MOST_OF_ONE: usize = 4;

/// Which bridges there are?
pub fn question() -> Vec<u8> {
    // One question, and nothing else.
    let mut message = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in SERVICE.split('.') {
        message.extend(u8::try_from(label.len()));
        message.extend_from_slice(label.as_bytes());
    }
    message.push(0);
    message.extend_from_slice(&PTR.to_be_bytes());
    message.extend_from_slice(&1_u16.to_be_bytes());
    message
}

/// Ask `network`, and listen for `time`. The question is asked several times
/// meanwhile: it may get lost.
///
/// What `is_wanted` finds its place whatever else is heard. What each device has
/// said first comes first.
///
/// # Errors
/// There is no network.
pub async fn ask(
    network: SocketAddr,
    time: Duration,
    is_wanted: impl Fn(&Heard) -> bool + Send + Sync,
) -> io::Result<Vec<Heard>> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    let question = question();
    // The first of them fails if there is no network.
    socket.send_to(&question, network).await?;
    let until = Instant::now() + time;
    let mut again = interval(time / 3);
    again.tick().await;
    // Each with how much its device had said before.
    let mut wanted: Vec<(usize, Heard)> = Vec::new();
    let mut others = Vec::new();
    let mut message = vec![0; LONGEST];
    let listening = async {
        let mut told: BTreeMap<IpAddr, usize> = BTreeMap::new();
        while wanted.len() < MOST_PLACES {
            let (length, from) = loop {
                tokio::select! {
                    // An error is about a question that nobody took.
                    received = socket.recv_from(&mut message) => if let Ok(received) = received {
                        break received;
                    },
                    _ = again.tick() => {
                        let _ = socket.send_to(&question, network).await;
                    }
                }
            };
            if told
                .get(&from.ip())
                .is_some_and(|told| *told >= MOST_OF_ONE)
            {
                // Nobody reads more of whoever has had their say.
                continue;
            }
            for bridge in read(&message[..length], from.ip()) {
                let places = if is_wanted(&bridge) {
                    &mut wanted
                } else {
                    &mut others
                };
                // Nobody takes the place of the others by saying a lot.
                let before = told.get(&from.ip()).copied().unwrap_or_default();
                if before < MOST_OF_ONE
                    && places.len() < MOST_PLACES
                    && places.iter().all(|(_, known)| *known != bridge)
                {
                    places.push((before, bridge));
                    told.insert(from.ip(), before + 1);
                }
            }
        }
    };
    let _ = timeout_at(until, listening).await;
    wanted.extend(others);
    wanted.sort_by_key(|(before, _)| *before);
    Ok(wanted.into_iter().map(|(_, heard)| heard).collect())
}

/// The bridges that `message` tells of. `from` is who has sent it.
fn read(message: &[u8], from: IpAddr) -> Vec<Heard> {
    let mut reader = Reader { message, at: 0 };
    let records = reader.records().unwrap_or_default();
    let mut places = BTreeMap::new();
    let mut about: BTreeMap<&str, &Vec<String>> = BTreeMap::new();
    let mut addresses = BTreeMap::new();
    for (name, record) in &records {
        match record {
            Record::Address(ip) => {
                addresses.insert(name.as_str(), *ip);
            }
            Record::Place(port, target) => {
                places.insert(name.as_str(), (*port, target.as_str()));
            }
            Record::About(texts) => {
                about.insert(name.as_str(), texts);
            }
        }
    }
    let bridges = places
        .into_iter()
        .filter(|(name, _)| name.strip_suffix(SERVICE).is_some_and(|n| n.ends_with('.')));
    bridges
        .map(|(name, (port, target))| {
            let said = |wanted: &str| {
                let mut texts = about.get(name).into_iter().flat_map(|texts| texts.iter());
                texts.find_map(|text| {
                    let (name, value) = text.split_once('=')?;
                    name.eq_ignore_ascii_case(wanted).then(|| value.to_owned())
                })
            };
            Heard {
                ip: addresses.get(target).map_or(from, |ip| IpAddr::V4(*ip)),
                port,
                bridge_id: said("bridgeid"),
                model: said("modelid"),
            }
        })
        .collect()
}

/// What a record says of the name it is about.
enum Record {
    Address(Ipv4Addr),
    /// Its port, and the name of the computer it is on.
    Place(u16, String),
    About(Vec<String>),
}

/// Reads a message from its beginning to its end.
struct Reader<'m> {
    message: &'m [u8],
    at: usize,
}

impl<'m> Reader<'m> {
    fn bytes(&mut self, count: usize) -> Option<&'m [u8]> {
        let end = self.at.checked_add(count)?;
        let bytes = self.message.get(self.at..end)?;
        self.at = end;
        Some(bytes)
    }

    fn number(&mut self) -> Option<u16> {
        let bytes = self.bytes(2)?;
        Some(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    /// The records that count, with the names they are about. `None` if it is
    /// no answer; one that ends too early has those before that.
    fn records(&mut self) -> Option<Vec<(String, Record)>> {
        let _id = self.number()?;
        let is_answer = self.number()? & 0x8000 != 0;
        let questions = self.number()?;
        let counts = [self.number()?, self.number()?, self.number()?];
        if !is_answer {
            return None;
        }
        for _ in 0..questions {
            self.name()?;
            self.bytes(4)?;
        }
        let count = counts.into_iter().map(usize::from).sum::<usize>();
        let mut records = Vec::new();
        for _ in 0..count.min(MOST_RECORDS) {
            let Some((name, record)) = self.record() else {
                break;
            };
            records.extend(record.map(|record| (name, record)));
        }
        Some(records)
    }

    fn record(&mut self) -> Option<(String, Option<Record>)> {
        let name = self.name()?;
        let kind = self.number()?;
        let _class_and_time = self.bytes(6)?;
        let length = usize::from(self.number()?);
        let end = self.at.checked_add(length)?;
        let mut data = Self {
            message: self.message.get(..end)?,
            at: self.at,
        };
        self.at = end;
        let record = match kind {
            A => data.bytes(4).map(|ip| {
                let ip = Ipv4Addr::new(ip[0], ip[1], ip[2], ip[3]);
                Record::Address(ip)
            }),
            SRV => data.bytes(4).and_then(|_order| {
                let port = data.number()?;
                Some(Record::Place(port, data.name()?))
            }),
            TXT => Some(Record::About(data.texts())),
            _ => None,
        };
        Some((name, record))
    }

    /// Texts up to the end, each with its length before it.
    fn texts(&mut self) -> Vec<String> {
        let mut texts = Vec::new();
        while let Some(text) = self
            .bytes(1)
            .and_then(|length| self.bytes(usize::from(length[0])))
        {
            texts.push(String::from_utf8_lossy(text).into_owned());
        }
        texts
    }

    /// A name, in small letters with points in it. Its end can be somewhere
    /// before, where the same end was written already.
    fn name(&mut self) -> Option<String> {
        let mut name = String::new();
        // Each step back goes further back than the one before, so it ends.
        let mut limit = self.at;
        let mut behind = None;
        loop {
            let length = self.bytes(1)?[0];
            match length {
                0 => break,
                1..=63 => {
                    let label = self.bytes(usize::from(length))?;
                    if !name.is_empty() {
                        name.push('.');
                    }
                    name.push_str(&String::from_utf8_lossy(label).to_lowercase());
                    if name.len() > LONGEST_NAME {
                        return None;
                    }
                }
                192.. => {
                    let low = self.bytes(1)?[0];
                    let to = usize::from(u16::from_be_bytes([length & 0x3f, low]));
                    if to >= limit {
                        return None;
                    }
                    behind.get_or_insert(self.at);
                    limit = to;
                    self.at = to;
                }
                _ => return None,
            }
        }
        if let Some(behind) = behind {
            self.at = behind;
        }
        Some(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FROM: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 7));

    /// An answer as a bridge writes it: names that were written already are
    /// only pointed to.
    fn answer() -> Vec<u8> {
        let mut message = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 3];
        // At 12: `_hue._tcp.local`.
        message.extend_from_slice(b"\x04_hue\x04_tcp\x05local\x00");
        message.extend_from_slice(b"\x00\x0c\x00\x01\x00\x00\x00\x78\x00\x09");
        // At 39: `One` in front of it.
        message.extend_from_slice(b"\x06Hue \xc3\xbc\xc0\x0c");
        message.extend_from_slice(b"\xc0\x27\x00\x21\x80\x01\x00\x00\x00\x78\x00\x0c");
        // At 60: its port, and at 66 the name of the computer.
        message.extend_from_slice(b"\x00\x00\x00\x00\x01\xbb\x03box\xc0\x16");
        message.extend_from_slice(b"\xc0\x27\x00\x10\x80\x01\x00\x00\x00\x78\x00\x2a");
        message.extend_from_slice(b"\x19bridgeid=00005efffe005301\x0fmodelid=BSB0025");
        message
            .extend_from_slice(b"\xc0\x42\x00\x01\x80\x01\x00\x00\x00\x78\x00\x04\xc0\x00\x02\x0a");
        message
    }

    #[test]
    fn an_answer_says_where_the_bridge_is() {
        let heard = Heard {
            ip: IpAddr::V4(Ipv4Addr::new(192, 0, 2, 10)),
            port: 443,
            bridge_id: Some("00005efffe005301".to_owned()),
            model: Some("BSB0025".to_owned()),
        };
        assert_eq!(read(&answer(), FROM), std::slice::from_ref(&heard));
        // Without its address it is where the answer has come from.
        let message = answer();
        let without = &message[..message.len() - 16];
        assert_eq!(read(without, FROM), [Heard { ip: FROM, ..heard }]);
    }

    #[test]
    fn what_is_no_answer_says_nothing() {
        let message = answer();
        for end in 0..60 {
            assert!(read(&message[..end], FROM).is_empty(), "{end}");
        }
        assert_eq!(read(&question(), FROM), []);
        for (at, byte) in message.iter().enumerate() {
            for other in [0, 63, 64, 0xc0, 0xff, byte.wrapping_add(1)] {
                let mut changed = message.clone();
                changed[at] = other;
                // Whatever it says, it comes to an end.
                assert!(read(&changed, FROM).len() <= MOST_RECORDS);
            }
        }
        // A name that is its own end.
        let mut circle = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0];
        circle.extend_from_slice(b"\xc0\x0c\x00\x01\x00\x01\x00\x00\x00\x00\x00\x00");
        assert_eq!(read(&circle, FROM), []);
    }

    #[test]
    fn a_question_is_for_bridges() {
        let question = question();
        let end = question.len() - 4;
        assert_eq!(&question[12..end], b"\x04_hue\x04_tcp\x05local\x00");
        assert_eq!(&question[end..], [0, 12, 0, 1]);
    }
}
