// SPDX-License-Identifier: Apache-2.0
//! What the tests of several parts need: devices that answer.

use crate::mdns::Wanted;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

pub type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The number of the network in the tests that have no real one.
pub const LINK: u32 = 7;

/// The address in `text`, or one that no test expects.
pub fn at(text: &str) -> IpAddr {
    text.parse().unwrap_or_else(|_| IpAddr::from([0, 0, 0, 0]))
}

pub fn wanted(services: &[&'static str]) -> Vec<Wanted> {
    services
        .iter()
        .map(|service| Wanted {
            service,
            names: &[],
        })
        .collect()
}

/// What a device answers over mDNS. The names are written without pointers.
#[derive(Debug, Clone)]
pub struct Answer {
    pub service: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    txt: Option<Vec<String>>,
    pub addresses: Vec<IpAddr>,
    ttl: u32,
    host_ttl: u32,
    /// Pointer, service with its text, addresses.
    parts: [bool; 3],
}

impl Answer {
    pub fn new(service: &str, name: &str, host: &str, port: u16) -> Self {
        Self {
            service: service.to_owned(),
            name: name.to_owned(),
            host: host.to_owned(),
            port,
            txt: Some(Vec::new()),
            addresses: Vec::new(),
            ttl: 4500,
            host_ttl: 4500,
            parts: [true; 3],
        }
    }

    pub fn txt(mut self, entries: &[&str]) -> Self {
        self.txt = Some(entries.iter().map(ToString::to_string).collect());
        self
    }

    pub fn without_txt(mut self) -> Self {
        self.txt = None;
        self
    }

    pub fn address(mut self, address: &str) -> Self {
        self.addresses.push(at(address));
        self
    }

    pub const fn ttl(mut self, seconds: u32) -> Self {
        self.ttl = seconds;
        self.host_ttl = seconds;
        self
    }

    pub const fn host_ttl(mut self, seconds: u32) -> Self {
        self.host_ttl = seconds;
        self
    }

    pub fn goodbye(&self) -> Self {
        self.clone().ttl(0)
    }

    fn only(&self, parts: [bool; 3]) -> Self {
        Self {
            parts,
            ..self.clone()
        }
    }

    pub fn only_pointer(&self) -> Self {
        self.only([true, false, false])
    }

    pub fn only_service(&self) -> Self {
        self.only([false, true, false])
    }

    pub fn only_address(&self) -> Self {
        self.only([false, false, true])
    }

    /// The message.
    pub fn bytes(&self) -> Vec<u8> {
        let instance = [&label(&self.name), dotted(&self.service).as_slice()].concat();
        let host = dotted(&self.host);
        let mut records: Vec<Vec<u8>> = Vec::new();
        if self.parts[0] {
            records.push(record(
                &dotted(&self.service),
                12,
                false,
                self.ttl,
                &instance,
            ));
        }
        if self.parts[1] {
            let service = [&[0, 0, 0, 0], &self.port.to_be_bytes()[..], &host].concat();
            records.push(record(&instance, 33, true, self.host_ttl, &service));
            if let Some(entries) = &self.txt {
                let mut text: Vec<u8> = entries.iter().flat_map(|entry| label(entry)).collect();
                if text.is_empty() {
                    text.push(0);
                }
                records.push(record(&instance, 16, true, self.host_ttl, &text));
            }
        }
        if self.parts[2] {
            for address in &self.addresses {
                let (kind, octets) = match address {
                    IpAddr::V4(address) => (1, address.octets().to_vec()),
                    IpAddr::V6(address) => (28, address.octets().to_vec()),
                };
                records.push(record(&host, kind, true, self.host_ttl, &octets));
            }
        }
        let count = u16::try_from(records.len())
            .unwrap_or(u16::MAX)
            .to_be_bytes();
        let mut bytes = vec![0, 0, 0x84, 0, 0, 0, count[0], count[1], 0, 0, 0, 0];
        bytes.extend(records.concat());
        bytes
    }
}

fn label(text: &str) -> Vec<u8> {
    let mut bytes = vec![u8::try_from(text.len()).unwrap_or(u8::MAX)];
    bytes.extend(text.as_bytes());
    bytes
}

fn dotted(text: &str) -> Vec<u8> {
    let mut bytes: Vec<u8> = text.split('.').flat_map(label).collect();
    bytes.push(0);
    bytes
}

fn record(name: &[u8], kind: u16, is_the_only_one: bool, ttl: u32, data: &[u8]) -> Vec<u8> {
    let class: u16 = if is_the_only_one { 0x8001 } else { 1 };
    let length = u16::try_from(data.len()).unwrap_or(u16::MAX);
    [
        name,
        &kind.to_be_bytes(),
        &class.to_be_bytes(),
        &ttl.to_be_bytes(),
        &length.to_be_bytes(),
        data,
    ]
    .concat()
}

/// A folder for one test. It is gone when the test is over.
#[derive(Debug)]
pub struct Folder(PathBuf);

impl Folder {
    pub fn new() -> std::io::Result<Self> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-finder-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        // What stays behind is in the folder for temporary files.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
