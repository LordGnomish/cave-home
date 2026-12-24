// SPDX-License-Identifier: Apache-2.0
//! What the devices of a roof have in their registers. Makers, names and
//! numbers are made up.

use crate::device::Device;
use cave_home_energy::testing::{TestError, TestHome, quick};
use cave_home_energy::{Address, Pace};
use cave_home_solar_forecast::Site;
use cave_home_solar_sunspec::home::{Place, SunSpec, SunSpecConfig};
use time::OffsetDateTime;
use time::macros::datetime;

/// Where most devices begin.
pub const BASE: u16 = 40_000;

/// A summer noon in Berlin.
pub const NOON: OffsetDateTime = datetime!(2021-06-21 13:00 +2);

/// The registers of a chain of models.
pub struct Chain(Vec<u16>);

const fn low(value: i32) -> u16 {
    let bytes = value.to_le_bytes();
    u16::from_le_bytes([bytes[0], bytes[1]])
}

/// `value` in two registers.
pub const fn long(value: u32) -> [u16; 2] {
    let bytes = value.to_be_bytes();
    [
        u16::from_be_bytes([bytes[0], bytes[1]]),
        u16::from_be_bytes([bytes[2], bytes[3]]),
    ]
}

fn text(text: &str, registers: usize) -> Vec<u16> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.resize(registers * 2, 0);
    let words = bytes.chunks_exact(2);
    words
        .map(|bytes| u16::from_be_bytes([bytes[0], bytes[1]]))
        .collect()
}

impl Chain {
    pub fn new() -> Self {
        Self(vec![0x5375, 0x6E53])
    }

    pub fn model(mut self, number: u16, values: &[u16]) -> Self {
        self.0.push(number);
        self.0.push(low(i32::try_from(values.len()).unwrap_or(0)));
        self.0.extend(values);
        self
    }

    /// Model 1.
    pub fn who(self, maker: &str, model: &str, serial: &str) -> Self {
        let mut values = text(maker, 16);
        values.extend(text(model, 16));
        values.extend(text("", 8));
        values.extend(text("1.2.3", 8));
        values.extend(text(serial, 16));
        values.extend([1, 0x8000]);
        self.model(1, &values)
    }

    pub fn end(mut self) -> Vec<u16> {
        self.0.extend([0xFFFF, 0]);
        self.0
    }
}

/// Model 103: `power` in W, `energy` in Wh, and a state.
pub fn inverter(power: i32, energy: u32, state: u16) -> Vec<u16> {
    let mut values = vec![0xFFFF; 50];
    for (at, value) in [
        (0, 326),
        (4, -1),
        (8, 2301),
        (11, -1),
        (12, power),
        (13, 0),
        (14, 5001),
        (15, -2),
        (24, 0),
        (29, 0x8000),
        (31, 415),
        (35, -1),
    ] {
        values[at] = low(value);
    }
    values[22..24].copy_from_slice(&long(energy));
    values[36] = state;
    values[38..40].fill(0);
    values
}

/// Model 203: `power` in W, and the counters in Wh.
pub fn meter(power: i32, taken: u32, given: u32) -> Vec<u16> {
    let mut values = vec![0xFFFF; 105];
    values[16] = low(power);
    values[20] = 0;
    values[52] = 0;
    values[36..38].copy_from_slice(&long(given));
    values[44..46].copy_from_slice(&long(taken));
    values[103..105].fill(0);
    values
}

pub const SLEEPING: u16 = 2;
pub const RUNNING: u16 = 4;

/// A roof that gives `power`, and a meter that sees `grid`.
pub fn roof(power: i32, energy: u32, state: u16, grid: [i32; 3]) -> Vec<u16> {
    let [grid, taken, given] = grid;
    let counter = |value: i32| u32::try_from(value).unwrap_or(0);
    Chain::new()
        .who("Sunmaker", "Roof 8", "R-1000")
        .model(103, &inverter(power, energy, state))
        .who("Sunmaker", "Meter", "M-1000")
        .model(203, &meter(grid, counter(taken), counter(given)))
        .end()
}

pub fn place(device: &Device, units: &[u8]) -> Result<Place, TestError> {
    Ok(Place {
        address: Address::read(&device.address.to_string(), 502)?,
        units: units.to_vec(),
        pace: quick(),
    })
}

pub fn berlin() -> Result<Option<Site>, TestError> {
    Ok(Some(Site::new(52.5, 13.4)?))
}

/// The adapter for these places.
pub fn look_after(home: &TestHome, places: Vec<Place>) -> Result<SunSpec, TestError> {
    let config = SunSpecConfig {
        places,
        site: berlin()?,
        ..SunSpecConfig::default()
    };
    Ok(SunSpec::start(config, &home.home)?)
}

pub fn at_pace(home: &TestHome, mut places: Vec<Place>, pace: Pace) -> Result<SunSpec, TestError> {
    for place in &mut places {
        place.pace = pace;
    }
    look_after(home, places)
}

pub fn home() -> Result<TestHome, TestError> {
    TestHome::at(NOON, "Europe/Berlin")
}
