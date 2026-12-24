// SPDX-License-Identifier: Apache-2.0
//! What a device has: its models, one behind the other in its registers.
//!
//! They begin at one of three addresses, with the four letters `SunS`. Each
//! model has a number and a length before its values. The model 1 says who the
//! device is, and what comes behind it belongs to that device until there is
//! another model 1: an inverter often tells of its meter this way.

use crate::common::CommonModel;
use crate::discovery::{SUNSPEC_END_MODEL_ID, SUNSPEC_MARKER};
use crate::modbus::{Client, MOST_READ, ModbusError, Refusal};
use crate::strings::StringReading;
use crate::{SUNSPEC_BASE_REGISTERS, point};

/// More models than any device has. A device that never comes to an end is not
/// read for ever.
const MOST_MODELS: usize = 100;

/// Why there is nothing to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// The device does not answer as it should.
    Away,
    /// It answers, and has no such models.
    Unknown,
}

impl From<ModbusError> for Trouble {
    fn from(_: ModbusError) -> Self {
        Self::Away
    }
}

/// One model: its number, and where its values are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    pub model: u16,
    first: u16,
    length: u16,
}

/// Who a device is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Identity {
    pub maker: String,
    pub model: String,
    pub version: String,
    pub serial: String,
}

/// A device in the chain.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    pub identity: Identity,
    pub blocks: Vec<Block>,
}

/// What goes into a battery, and what comes out of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Flows {
    pub taken: StringReading,
    pub given: StringReading,
}

impl Flows {
    /// Above 0 the battery gives.
    pub fn power_w(&self) -> Option<f64> {
        Some(self.given.power_w? - self.taken.power_w?)
    }
}

/// Look for the models of `unit`.
pub async fn find(client: &Client, unit: u8) -> Result<Vec<Found>, Trouble> {
    let mut trouble = Trouble::Unknown;
    for base in SUNSPEC_BASE_REGISTERS {
        match client.read_holding(unit, *base, 2).await {
            Ok(begin) if is_marker(&begin) => return walk(client, unit, base + 2).await,
            Ok(_)
            | Err(ModbusError::Refused(
                Refusal::NoSuchAddress | Refusal::NoSuchValue | Refusal::NoSuchFunction,
            )) => {}
            Err(ModbusError::NoConnection) => return Err(Trouble::Away),
            // Some do not answer at all where they have nothing.
            Err(_) => trouble = Trouble::Away,
        }
    }
    Err(trouble)
}

fn is_marker(begin: &[u16]) -> bool {
    let words = begin.iter().map(|word| word.to_be_bytes());
    words.flatten().eq(SUNSPEC_MARKER.to_be_bytes())
}

async fn walk(client: &Client, unit: u8, mut at: u16) -> Result<Vec<Found>, Trouble> {
    let mut found: Vec<Found> = Vec::new();
    for _ in 0..MOST_MODELS {
        let head = match client.read_holding(unit, at, 2).await {
            // Not every device has something behind its last model.
            Err(ModbusError::Refused(Refusal::NoSuchAddress)) => break,
            head => head?,
        };
        let [model, length] = head[..] else {
            return Err(Trouble::Away);
        };
        let next = at.checked_add(2).and_then(|first| {
            let next = first.checked_add(length)?;
            Some((first, next))
        });
        let Some((first, next)) = next else {
            break;
        };
        if model == SUNSPEC_END_MODEL_ID || (model, length) == (0, 0) {
            break;
        }
        let block = Block {
            model,
            first,
            length,
        };
        if model == CommonModel::MODEL_ID {
            let identity = identify(&read(client, unit, block).await?);
            found.push(Found {
                identity,
                blocks: Vec::new(),
            });
        } else {
            if found.is_empty() {
                found.push(Found::default());
            }
            if let Some(device) = found.last_mut() {
                device.blocks.push(block);
            }
        }
        at = next;
    }
    Ok(found)
}

fn identify(common: &[u16]) -> Identity {
    let text = |offset, length| point::text(common, offset, length).unwrap_or_default();
    Identity {
        maker: text(0, 16),
        model: text(16, 16),
        version: text(40, 8),
        serial: text(48, 16),
    }
}

/// The values of `block`.
pub async fn read(client: &Client, unit: u8, block: Block) -> Result<Vec<u16>, ModbusError> {
    let mut values = Vec::with_capacity(block.length.into());
    let (mut first, mut left) = (block.first, block.length);
    while left > 0 {
        let count = left.min(MOST_READ);
        values.extend(client.read_holding(unit, first, count).await?);
        first = first.saturating_add(count);
        left -= count;
    }
    Ok(values)
}

impl Found {
    /// The first model there is of `models`, in their order.
    fn one_of(&self, models: &[u16]) -> Option<Block> {
        let block = |model: &u16| self.blocks.iter().find(|block| block.model == *model);
        models.iter().find_map(block).copied()
    }

    /// The model that says what the inverter does. Newer ones have it twice,
    /// in the older form and in the newer one.
    pub fn inverter(&self) -> Option<Block> {
        self.one_of(&[101, 102, 103, 111, 112, 113, 701])
    }

    pub fn meter(&self) -> Option<Block> {
        self.one_of(&[201, 202, 203, 204, 211, 212, 213, 214])
    }

    /// The one that says most comes first.
    pub fn battery(&self) -> Option<Block> {
        self.one_of(&[802, 713, 124])
    }

    pub fn strings(&self) -> Option<Block> {
        self.one_of(&[160])
    }

    /// An inverter of Fronius with a battery has two more strings: the last but
    /// one is what goes into the battery, and the last one what comes out
    /// (<https://manuals.fronius.com/html/4204102649/en-US.html>, "Multiple MPPT
    /// Inverter Extension Model"). The model 124 is there only with a battery.
    ///
    /// They are taken out of `strings`.
    pub fn flows_among(&self, strings: &mut Vec<StringReading>) -> Option<Flows> {
        let is_one = self.identity.maker.starts_with("Fronius")
            && self.one_of(&[124]).is_some()
            && strings.len() > 2;
        if !is_one {
            return None;
        }
        let (given, taken) = (strings.pop()?, strings.pop()?);
        Some(Flows { taken, given })
    }

    /// Whether it has something the home can show.
    pub fn is_understood(&self) -> bool {
        let blocks = [
            self.inverter(),
            self.meter(),
            self.battery(),
            self.strings(),
        ];
        blocks.iter().any(Option::is_some)
    }
}
