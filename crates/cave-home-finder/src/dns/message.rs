// SPDX-License-Identifier: Apache-2.0
//! Whole messages: reading all of them, writing questions.

use super::{Broken, LARGEST_MESSAGE, Name, Txt};
use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

/// The types of record that are of use here.
pub mod kind {
    pub const A: u16 = 1;
    pub const PTR: u16 = 12;
    pub const TXT: u16 = 16;
    pub const AAAA: u16 = 28;
    pub const SRV: u16 = 33;
}

/// The class "Internet".
const IN: u16 = 1;
/// In a record: it is the only one, forget the others (RFC 6762, 10.2). In a
/// question: the answer may go to the asker alone (5.4).
const TOP_BIT: u16 = 0x8000;
const IS_ANSWER: u16 = 0x8000;
const OPERATION: u16 = 0x7800;
const GOES_ON: u16 = 0x0200;
const ERROR: u16 = 0x000f;
const HEAD: usize = 12;

/// A question that the hub sends fits into one packet of every home network,
/// inside a tunnel as well.
const LARGEST_QUESTION: usize = 1400;

/// A question somebody asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub name: Name,
    pub kind: u16,
    /// The answer may go to the asker alone, so others do not hear it.
    pub is_private: bool,
}

/// What a record says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Data {
    A(Ipv4Addr),
    Aaaa(Ipv6Addr),
    Ptr(Name),
    Srv { port: u16, host: Name },
    Txt(Txt),
}

/// A record of a type that is of use here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub name: Name,
    pub ttl: Duration,
    /// There is no other record of this name and type beside the ones that
    /// come with it.
    pub is_the_only_one: bool,
    pub data: Data,
}

/// A message. The records are those of all sections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub is_answer: bool,
    /// More known answers follow in the next message (RFC 6762, 7.2).
    pub goes_on: bool,
    pub questions: Vec<Question>,
    pub records: Vec<Record>,
}

impl Message {
    /// What is in `bytes`. A message with an error code or for something else
    /// than asking and answering is read as one that says nothing.
    pub fn read(bytes: &[u8]) -> Result<Self, Broken> {
        if bytes.len() > LARGEST_MESSAGE {
            return Err(Broken::TooLarge);
        }
        let mut reader = Reader { bytes, at: 0 };
        let _id = reader.number()?;
        let flags = reader.number()?;
        let asked = reader.number()?;
        let mut records_said = 0_u32;
        for _ in 0..3 {
            records_said += u32::from(reader.number()?);
        }
        let mut message = Self {
            is_answer: flags & IS_ANSWER != 0,
            goes_on: flags & GOES_ON != 0,
            questions: Vec::new(),
            records: Vec::new(),
        };
        if flags & (OPERATION | ERROR) != 0 {
            return Ok(message);
        }
        for _ in 0..asked {
            let name = reader.name()?;
            let kind = reader.number()?;
            let class = reader.number()?;
            if class & !TOP_BIT == IN {
                message.questions.push(Question {
                    name,
                    kind,
                    is_private: class & TOP_BIT != 0,
                });
            }
        }
        for _ in 0..records_said {
            message.records.extend(reader.record()?);
        }
        Ok(message)
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], Broken> {
        let end = self.at + count;
        let taken = self.bytes.get(self.at..end).ok_or(Broken::CutOff)?;
        self.at = end;
        Ok(taken)
    }

    fn number(&mut self) -> Result<u16, Broken> {
        self.take(2)?
            .try_into()
            .map(u16::from_be_bytes)
            .map_err(|_| Broken::CutOff)
    }

    fn name(&mut self) -> Result<Name, Broken> {
        let (name, next) = Name::read(self.bytes, self.at)?;
        self.at = next;
        Ok(name)
    }

    /// The next record; none if it is of no use or its content is broken. The
    /// length in front of the content says where the next one begins.
    fn record(&mut self) -> Result<Option<Record>, Broken> {
        let name = self.name()?;
        let kind = self.number()?;
        let class = self.number()?;
        let ttl = u32::from(self.number()?) << 16 | u32::from(self.number()?);
        let length = usize::from(self.number()?);
        let begin = self.at;
        let content = self.take(length)?;
        if class & !TOP_BIT != IN {
            return Ok(None);
        }
        let Ok(Some(data)) = self.data(kind, begin, content) else {
            return Ok(None);
        };
        Ok(Some(Record {
            name,
            ttl: Duration::from_secs(ttl.into()),
            is_the_only_one: class & TOP_BIT != 0,
            data,
        }))
    }

    fn data(&self, kind: u16, begin: usize, content: &[u8]) -> Result<Option<Data>, Broken> {
        // A name in a record can point to anywhere before it, but its end is
        // the end of the record.
        let last_name = |at: usize| {
            let (name, next) = Name::read(self.bytes, at)?;
            if next == begin + content.len() {
                Ok(name)
            } else {
                Err(Broken::Record)
            }
        };
        Ok(Some(match kind {
            kind::A => {
                let octets: [u8; 4] = content.try_into().map_err(|_| Broken::Record)?;
                Data::A(octets.into())
            }
            kind::AAAA => {
                let octets: [u8; 16] = content.try_into().map_err(|_| Broken::Record)?;
                Data::Aaaa(octets.into())
            }
            kind::PTR => Data::Ptr(last_name(begin)?),
            kind::SRV => {
                let [_, _, _, _, high, low, ..] = *content else {
                    return Err(Broken::Record);
                };
                Data::Srv {
                    port: u16::from_be_bytes([high, low]),
                    host: last_name(begin + 6)?,
                }
            }
            kind::TXT => Data::Txt(Txt::read(content)?),
            _ => return Ok(None),
        }))
    }
}

/// A message that is being written. What was there before is pointed to.
struct Writer {
    bytes: Vec<u8>,
    places: HashMap<Vec<u8>, u16>,
    questions: u16,
    answers: u16,
}

impl Writer {
    fn new() -> Self {
        Self {
            bytes: vec![0; HEAD],
            places: HashMap::new(),
            questions: 0,
            answers: 0,
        }
    }

    fn number(&mut self, number: u16) {
        self.bytes.extend(number.to_be_bytes());
    }

    fn name(&mut self, name: &Name) {
        let mut rest = name.bytes();
        while let Some(length) = rest.first().map(|length| usize::from(*length)) {
            let small = rest.to_ascii_lowercase();
            if let Some(place) = self.places.get(&small) {
                self.number(0xc000 | *place);
                return;
            }
            // Only 14 bits are for the place.
            if let Ok(place @ ..=0x3fff) = u16::try_from(self.bytes.len()) {
                self.places.insert(small, place);
            }
            let Some((label, behind)) = rest.split_at_checked(length + 1) else {
                break;
            };
            self.bytes.extend(label);
            rest = behind;
        }
        self.bytes.push(0);
    }

    /// Write something, or nothing if the message would become too large.
    fn if_it_fits(&mut self, write: impl FnOnce(&mut Self)) -> bool {
        let length = self.bytes.len();
        write(self);
        if self.bytes.len() <= LARGEST_QUESTION {
            return true;
        }
        self.bytes.truncate(length);
        self.places.retain(|_, place| usize::from(*place) < length);
        false
    }

    fn question(&mut self, name: &Name, kind: u16) -> bool {
        let fits = self.if_it_fits(|writer| {
            writer.name(name);
            writer.number(kind);
            writer.number(IN);
        });
        self.questions += u16::from(fits);
        fits
    }

    fn pointer(&mut self, (service, instance, ttl): &(Name, Name, Duration)) -> bool {
        let fits = self.if_it_fits(|writer| {
            writer.name(service);
            writer.number(kind::PTR);
            writer.number(IN);
            let seconds = u32::try_from(ttl.as_secs()).unwrap_or(u32::MAX);
            writer.bytes.extend(seconds.to_be_bytes());
            let length_at = writer.bytes.len();
            writer.number(0);
            writer.name(instance);
            let length = writer.bytes.len() - length_at - 2;
            let length = u16::try_from(length).unwrap_or(u16::MAX).to_be_bytes();
            if let Some(place) = writer.bytes.get_mut(length_at..length_at + 2) {
                place.copy_from_slice(&length);
            }
        });
        self.answers += u16::from(fits);
        fits
    }

    const fn is_empty(&self) -> bool {
        self.questions == 0 && self.answers == 0
    }

    fn finish(mut self, goes_on: bool) -> Vec<u8> {
        let flags = if goes_on { GOES_ON } else { 0 };
        let head = [0, flags, self.questions, self.answers, 0, 0];
        for (place, number) in self.bytes.chunks_exact_mut(2).zip(head) {
            place.copy_from_slice(&number.to_be_bytes());
        }
        self.bytes
    }
}

/// Asking which instances there are of `services`. `known` are service,
/// instance and the seconds left of the ones that need not be said again. The
/// messages belong together and are sent one after the other.
pub fn questions(services: &[Name], known: &[(Name, Name, Duration)]) -> Vec<Vec<u8>> {
    let mut messages = Vec::new();
    let mut writer = Writer::new();
    for service in services {
        if !writer.question(service, kind::PTR) {
            messages.push(writer.finish(true));
            writer = Writer::new();
            writer.question(service, kind::PTR);
        }
    }
    for pointer in known {
        if !writer.pointer(pointer) {
            messages.push(writer.finish(true));
            writer = Writer::new();
            writer.pointer(pointer);
        }
    }
    if !writer.is_empty() {
        messages.push(writer.finish(false));
    }
    messages
}

/// Asking for single records, by name and type. Each message is complete.
pub fn resolving(wanted: &[(Name, u16)]) -> Vec<Vec<u8>> {
    let mut messages = Vec::new();
    let mut writer = Writer::new();
    for (name, kind) in wanted {
        if !writer.question(name, *kind) {
            messages.push(writer.finish(false));
            writer = Writer::new();
            writer.question(name, *kind);
        }
    }
    if !writer.is_empty() {
        messages.push(writer.finish(false));
    }
    messages
}
