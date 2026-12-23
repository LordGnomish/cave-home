// SPDX-License-Identifier: Apache-2.0
//! Devices as a home may have them. What they say is put together from the
//! Zigbee specification R23 (05-3474-23), 2.4, and the Zigbee Cluster Library
//! revision 8 (07-5123-08). All names and addresses are made up.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

/// The address of the stick.
pub const HUB: u64 = 0x0200_0000_0000_0001;

/// The short address of a device that is in no network.
pub const NOWHERE: u16 = 0xfffe;

/// An attribute: its type and its bytes.
type Attribute = (u8, Vec<u8>);

#[derive(Clone, Debug)]
pub struct Endpoint {
    pub id: u8,
    /// The profile it names. It listens to Home Automation in any case.
    pub profile: u16,
    pub kind: u16,
    pub inputs: Vec<u16>,
    pub outputs: Vec<u16>,
}

#[derive(Clone, Debug)]
pub struct Device {
    pub address: u64,
    pub short: u16,
    /// Whether it sleeps. One that does not passes on messages of others.
    pub sleepy: bool,
    /// Whether it hears anything at the moment. One that sleeps does not, nor
    /// one without power.
    pub listens: bool,
    /// How long it thinks before it answers.
    pub delay: Duration,
    /// The key from the code on its label, if it joins with that alone.
    pub code_key: Option<[u8; 16]>,
    /// Whether it reports, or refuses to.
    pub reports: bool,
    /// Commands of the foundation that it takes and never answers.
    pub ignores: Vec<u8>,
    /// Commands of clusters that it does not know, with their cluster.
    pub refuses: Vec<(u16, u8)>,
    pub endpoints: Vec<Endpoint>,
    pub attributes: BTreeMap<(u8, u16, u16), Attribute>,
    pub bindings: BTreeSet<(u8, u16)>,
    pub reporting: BTreeSet<(u8, u16, u16)>,
    /// The address its sensor tells its alarms to. It takes a number from there
    /// alone (ZCL revision 8, 8.2.2.2.3).
    pub hub: Option<u64>,
    /// The number the hub has given its sensor.
    pub zone: Option<u8>,
    /// How many questions it has been asked.
    pub asked: u32,
    /// The commands it has got: cluster, command, payload.
    pub commands: Vec<(u16, u8, Vec<u8>)>,
    /// What the hub has answered to what it said: frame control, command,
    /// payload.
    pub answers: Vec<(u8, u8, Vec<u8>)>,
    pub sequence: u8,
}

/// Something a device says: profile, cluster, its endpoint, message.
pub type Said = (u16, u16, u8, Vec<u8>);

fn text(name: &str) -> Attribute {
    let mut bytes = vec![u8::try_from(name.len()).unwrap_or(0)];
    bytes.extend_from_slice(name.as_bytes());
    (0x42, bytes)
}

impl Device {
    fn new(address: u64, model: &str, endpoints: Vec<Endpoint>) -> Self {
        let mut attributes = BTreeMap::new();
        for endpoint in &endpoints {
            attributes.insert((endpoint.id, 0, 0), (0x20, vec![8]));
            attributes.insert((endpoint.id, 0, 4), text("Example"));
            attributes.insert((endpoint.id, 0, 5), text(model));
        }
        Self {
            address,
            short: NOWHERE,
            sleepy: false,
            listens: true,
            delay: Duration::ZERO,
            code_key: None,
            reports: true,
            ignores: Vec::new(),
            refuses: Vec::new(),
            endpoints,
            attributes,
            bindings: BTreeSet::new(),
            reporting: BTreeSet::new(),
            hub: None,
            zone: None,
            asked: 0,
            commands: Vec::new(),
            answers: Vec::new(),
            sequence: 0,
        }
    }

    fn with(mut self, place: (u8, u16, u16), kind: u8, bytes: &[u8]) -> Self {
        self.attributes.insert(place, (kind, bytes.to_vec()));
        self
    }

    fn asleep(mut self) -> Self {
        self.sleepy = true;
        // It is awake while it joins.
        self.with((1, 1, 0x21), 0x20, &[180])
    }

    /// A lamp with all colours, 153 to 500 mired.
    pub fn lamp(address: u64) -> Self {
        let endpoint = Endpoint {
            id: 11,
            profile: 0x0104,
            kind: 0x010d,
            inputs: vec![0, 3, 4, 5, 6, 8, 0x300],
            outputs: vec![0x19],
        };
        Self::new(address, "Colour lamp", vec![endpoint])
            .with((11, 6, 0), 0x10, &[0])
            .with((11, 8, 0), 0x20, &[254])
            .with((11, 8, 2), 0x20, &[1])
            .with((11, 0x300, 3), 0x21, &[0x00, 0x60])
            .with((11, 0x300, 4), 0x21, &[0x00, 0x60])
            .with((11, 0x300, 7), 0x21, &[0x72, 0x01])
            .with((11, 0x300, 8), 0x30, &[2])
            .with((11, 0x300, 0x4002), 0x20, &[0])
            .with((11, 0x300, 0x400a), 0x19, &[0x1f, 0])
            .with((11, 0x300, 0x400b), 0x21, &[153, 0])
            .with((11, 0x300, 0x400c), 0x21, &[0xf4, 0x01])
    }

    /// One from the time before points of the CIE diagram: it knows hue and
    /// saturation alone, no whites and no effects.
    pub fn older_lamp(address: u64) -> Self {
        let mut lamp = Self::lamp(address);
        lamp.attributes
            .retain(|(_, cluster, _), _| *cluster != 0x300);
        lamp.with((11, 0x300, 0), 0x20, &[0])
            .with((11, 0x300, 1), 0x20, &[0])
            .with((11, 0x300, 8), 0x30, &[0])
            .with((11, 0x300, 0x400a), 0x19, &[0x01, 0])
    }

    pub fn plug(address: u64) -> Self {
        let endpoint = Endpoint {
            id: 1,
            profile: 0x0104,
            kind: 0x010a,
            inputs: vec![0, 3, 4, 5, 6],
            outputs: vec![],
        };
        Self::new(address, "Plug", vec![endpoint]).with((1, 6, 0), 0x10, &[0])
    }

    pub fn button(address: u64) -> Self {
        let endpoint = Endpoint {
            id: 1,
            profile: 0x0104,
            kind: 0x0001,
            inputs: vec![0, 1, 3],
            outputs: vec![3, 6, 8],
        };
        Self::new(address, "Button", vec![endpoint]).asleep()
    }

    /// Temperature, humidity and light: 21.5 °C, 45.6 %, 100 lx.
    pub fn climate(address: u64) -> Self {
        let endpoint = Endpoint {
            id: 1,
            profile: 0x0104,
            kind: 0x0302,
            inputs: vec![0, 1, 3, 0x400, 0x402, 0x405],
            outputs: vec![],
        };
        Self::new(address, "Climate", vec![endpoint])
            .asleep()
            .with((1, 0x402, 0), 0x29, &2150_i16.to_le_bytes())
            .with((1, 0x405, 0), 0x21, &4560_u16.to_le_bytes())
            .with((1, 0x400, 0), 0x21, &20001_u16.to_le_bytes())
    }

    /// A sensor with an IAS Zone of `kind`.
    pub fn zone(address: u64, kind: u16) -> Self {
        let endpoint = Endpoint {
            id: 1,
            profile: 0x0104,
            kind: 0x0402,
            inputs: vec![0, 1, 3, 0x500],
            outputs: vec![],
        };
        Self::new(address, "Sensor", vec![endpoint])
            .asleep()
            .with((1, 0x500, 1), 0x31, &kind.to_le_bytes())
            .with((1, 0x500, 2), 0x19, &[0, 0])
    }

    pub fn occupancy(address: u64) -> Self {
        let endpoint = Endpoint {
            id: 2,
            profile: 0x0104,
            kind: 0x0107,
            inputs: vec![0, 1, 3, 0x406],
            outputs: vec![],
        };
        Self::new(address, "Occupancy", vec![endpoint])
            .asleep()
            .with((2, 0x406, 0), 0x18, &[0])
    }

    pub fn value(&self, endpoint: u8, cluster: u16, attribute: u16) -> Option<&[u8]> {
        let place = (endpoint, cluster, attribute);
        self.attributes
            .get(&place)
            .map(|(_, bytes)| bytes.as_slice())
    }

    const fn next(&mut self) -> u8 {
        self.sequence = self.sequence.wrapping_add(1);
        self.sequence
    }

    /// Change a value, and report it if it has been told to.
    pub fn set(&mut self, endpoint: u8, cluster: u16, attribute: u16, bytes: &[u8]) -> Vec<Said> {
        let place = (endpoint, cluster, attribute);
        let Some(kept) = self.attributes.get_mut(&place) else {
            return Vec::new();
        };
        if kept.1 == bytes {
            return Vec::new();
        }
        kept.1 = bytes.to_vec();
        self.report(endpoint, cluster, attribute)
    }

    pub fn report(&mut self, endpoint: u8, cluster: u16, attribute: u16) -> Vec<Said> {
        let place = (endpoint, cluster, attribute);
        let is_wanted =
            self.bindings.contains(&(endpoint, cluster)) && self.reporting.contains(&place);
        let Some((kind, bytes)) = self.attributes.get(&place).cloned() else {
            return Vec::new();
        };
        if !is_wanted {
            return Vec::new();
        }
        // From the server, and no answer is wanted.
        let mut message = vec![0x18, self.next(), 0x0a];
        message.extend_from_slice(&attribute.to_le_bytes());
        message.push(kind);
        message.extend_from_slice(&bytes);
        vec![(0x0104, cluster, endpoint, message)]
    }

    /// Say what a button says when it is pressed, if it is bound to the hub.
    pub fn press(&mut self, cluster: u16, command: u8, payload: &[u8]) -> Vec<Said> {
        if !self.bindings.contains(&(1, cluster)) {
            return Vec::new();
        }
        let mut message = vec![0x01, self.next(), command];
        message.extend_from_slice(payload);
        vec![(0x0104, cluster, 1, message)]
    }

    /// Tell a new `ZoneStatus`, if the hub has given it a number.
    pub fn alarm(&mut self, status: u16) -> Vec<Said> {
        let Some(zone) = self.zone else {
            return Vec::new();
        };
        let [low, high] = status.to_le_bytes();
        self.attributes
            .insert((1, 0x500, 2), (0x19, vec![low, high]));
        // Zone status, extended status, zone id, delay.
        let message = vec![0x09, self.next(), 0, low, high, 0, zone, 0, 0];
        vec![(0x0104, 0x500, 1, message)]
    }

    /// Ask the hub for a number, as a sensor does that does not wait for it.
    pub fn ask_for_zone(&mut self) -> Vec<Said> {
        let kind = self.value(1, 0x500, 1).unwrap_or_default().to_vec();
        let mut message = vec![0x09, self.next(), 1];
        message.extend(kind);
        message.extend_from_slice(&[0, 0]);
        vec![(0x0104, 0x500, 1, message)]
    }

    /// Back to how it was made.
    pub fn reset(&mut self) {
        self.bindings.clear();
        self.reporting.clear();
        self.hub = None;
        self.zone = None;
        self.short = NOWHERE;
    }

    /// What it says to a message of the hub.
    pub fn hear(&mut self, profile: u16, cluster: u16, endpoint: u8, message: &[u8]) -> Vec<Said> {
        self.asked += 1;
        if profile == 0 {
            return self.about_itself(cluster, message);
        }
        if profile != 0x0104 || !self.endpoints.iter().any(|known| known.id == endpoint) {
            return Vec::new();
        }
        let (control, rest) = match message {
            // The code of a maker stands behind the frame control.
            [control, _, _, rest @ ..] if control & 4 != 0 => (control, rest),
            [control, rest @ ..] => (control, rest),
            [] => return Vec::new(),
        };
        let [sequence, command, payload @ ..] = rest else {
            return Vec::new();
        };
        // An answer of the foundation: Read Attributes Response, Default
        // Response.
        if control.trailing_zeros() >= 2 && matches!(command, 0x01 | 0x0b) {
            let answer = (*control, *command, payload.to_vec());
            self.answers.push(answer);
            return Vec::new();
        }
        let mut said = Vec::new();
        let answer = if control.trailing_zeros() >= 2 {
            // Frame type 0, a command of the foundation.

            self.general(cluster, endpoint, *command, payload)
        } else {
            self.commands.push((cluster, *command, payload.to_vec()));
            if self.refuses.contains(&(cluster, *command)) {
                // There is no such command (ZCL revision 8, Table 2-12).
                Some((0x0b, vec![*command, 0x81]))
            } else {
                said = self.obey(cluster, endpoint, *command, payload);
                // "Disable Default Response"
                (control & 0x10 == 0).then(|| (0x0b, vec![*command, 0]))
            }
        };
        if let Some((command, payload)) = answer {
            let mut message = vec![0x18, *sequence, command];
            message.extend(payload);
            said.insert(0, (profile, cluster, endpoint, message));
        }
        said
    }

    fn about_itself(&mut self, cluster: u16, message: &[u8]) -> Vec<Said> {
        let sequence = message[0];
        let mut answer = vec![sequence, 0];
        let short = self.short.to_le_bytes();
        match cluster {
            0x0001 => {
                answer.extend(self.address.to_le_bytes());
                answer.extend(short);
            }
            0x0002 => {
                answer.extend(short);
                // Logical type, band, capabilities, a manufacturer code of
                // nobody, sizes and masks.
                answer.push(if self.sleepy { 2 } else { 1 });
                answer.push(0x40);
                answer.push(if self.sleepy { 0x80 } else { 0x8e });
                answer.extend([0xff, 0xff, 82, 82, 0, 0, 0, 82, 0, 0]);
            }
            0x0004 => {
                answer.extend(short);
                let id = message[3];
                let Some(endpoint) = self.endpoints.iter().find(|known| known.id == id) else {
                    return Vec::new();
                };
                let mut simple = vec![id];
                simple.extend(endpoint.profile.to_le_bytes());
                simple.extend(endpoint.kind.to_le_bytes());
                simple.push(1);
                for clusters in [&endpoint.inputs, &endpoint.outputs] {
                    simple.push(u8::try_from(clusters.len()).unwrap_or(0));
                    simple.extend(clusters.iter().flat_map(|cluster| cluster.to_le_bytes()));
                }
                answer.push(u8::try_from(simple.len()).unwrap_or(0));
                answer.extend(simple);
            }
            0x0005 => {
                answer.extend(short);
                answer.push(u8::try_from(self.endpoints.len()).unwrap_or(0));
                answer.extend(self.endpoints.iter().map(|endpoint| endpoint.id));
            }
            0x0021 => {
                if message[1..9] == self.address.to_le_bytes() {
                    let cluster = u16::from_le_bytes([message[10], message[11]]);
                    self.bindings.insert((message[9], cluster));
                } else {
                    answer[1] = 0x82;
                }
            }
            0x0034 => {}
            _ => return Vec::new(),
        }
        vec![(0, cluster | 0x8000, 0, answer)]
    }

    fn general(
        &mut self,
        cluster: u16,
        endpoint: u8,
        command: u8,
        payload: &[u8],
    ) -> Option<(u8, Vec<u8>)> {
        match command {
            ignored if self.ignores.contains(&ignored) => None,
            0x00 => {
                let records = payload.chunks_exact(2).flat_map(|id| {
                    let attribute = u16::from_le_bytes([id[0], id[1]]);
                    let mut record = id.to_vec();
                    match self.attributes.get(&(endpoint, cluster, attribute)) {
                        Some((kind, bytes)) => {
                            record.extend([0, *kind]);
                            record.extend(bytes);
                        }
                        None => record.push(0x86),
                    }
                    record
                });
                Some((0x01, records.collect()))
            }
            0x02 => {
                // Only the address of the hub is ever written.
                let hub = [0x10, 0x00, 0xf0];
                let is_hub = cluster == 0x500 && payload.starts_with(&hub) && payload.len() == 11;
                if let Some(address) = payload.get(3..11).filter(|_| is_hub) {
                    self.hub = address.try_into().ok().map(u64::from_le_bytes);
                }
                Some((0x04, vec![if is_hub { 0 } else { 0x86 }]))
            }
            0x06 if !self.reports => Some((0x0b, vec![0x06, 0x82])),
            0x06 => {
                let mut rest = payload;
                while let [_, low, high, kind, _, _, _, _, more @ ..] = rest {
                    let attribute = u16::from_le_bytes([*low, *high]);
                    self.reporting.insert((endpoint, cluster, attribute));
                    // The reportable change of a number.
                    let change = match kind {
                        0x20..=0x2f => usize::from((kind & 7) + 1),
                        _ => 0,
                    };
                    rest = &more[change..];
                }
                // A record that is cut short is a mistake of the hub.
                Some((0x07, vec![if rest.is_empty() { 0 } else { 0x80 }]))
            }
            _ => None,
        }
    }

    fn obey(&mut self, cluster: u16, endpoint: u8, command: u8, payload: &[u8]) -> Vec<Said> {
        let is_on = self.value(endpoint, 6, 0) == Some(&[1]);
        match (cluster, command, payload) {
            (6, 0..=2, _) => {
                let on = u8::from(command == 1 || (command == 2 && !is_on));
                self.set(endpoint, 6, 0, &[on])
            }
            // Move to Level, and the same with On/Off.
            (8, 0 | 4, [level, ..]) => {
                if command == 0 && !is_on {
                    return Vec::new();
                }
                let mut said = self.set(endpoint, 8, 0, &[*level]);
                if command == 4 {
                    said.extend(self.set(endpoint, 6, 0, &[u8::from(*level > 1)]));
                }
                said
            }
            // Color Loop Set, with "Update Action" alone. While it is active no
            // other command changes the colour (5.2.2.3.1, 5.2.2.3.19).
            (0x300, 0x44, [1, action, 0, 0, 0, 0, 0]) if is_on => {
                self.set(endpoint, 0x300, 0x4002, &[u8::from(*action > 0)])
            }
            (0x300, _, _) if self.value(endpoint, 0x300, 0x4002) == Some(&[1]) => Vec::new(),
            (0x300, 0x06, [hue, saturation, ..]) if is_on => {
                let mut said = self.set(endpoint, 0x300, 0, &[*hue]);
                said.extend(self.set(endpoint, 0x300, 1, &[*saturation]));
                said.extend(self.set(endpoint, 0x300, 8, &[0]));
                said
            }
            (0x300, 0x07, [x0, x1, y0, y1, ..]) if is_on => {
                let mut said = self.set(endpoint, 0x300, 3, &[*x0, *x1]);
                said.extend(self.set(endpoint, 0x300, 4, &[*y0, *y1]));
                said.extend(self.set(endpoint, 0x300, 8, &[1]));
                said
            }
            (0x300, 0x0a, [low, high, ..]) if is_on => {
                let mut said = self.set(endpoint, 0x300, 7, &[*low, *high]);
                said.extend(self.set(endpoint, 0x300, 8, &[2]));
                said
            }
            (0x500, 0, [0, zone]) if self.hub == Some(HUB) => {
                self.zone = Some(*zone);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}
