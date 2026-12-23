// SPDX-License-Identifier: Apache-2.0
//! Where devices listen.

/// The ports for searching and listening. The default ones are those of the
/// devices; other ones are for tests, where nobody else is to hear or be
/// heard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ports {
    pub mdns: u16,
    pub ssdp: u16,
    pub knx: u16,
    pub unifi: u16,
}

impl Default for Ports {
    fn default() -> Self {
        Self {
            mdns: 5353,
            ssdp: crate::ssdp::GROUP.port(),
            knx: crate::knx::GROUP.port(),
            unifi: crate::unifi::GROUP.port(),
        }
    }
}
