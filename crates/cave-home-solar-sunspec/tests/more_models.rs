// SPDX-License-Identifier: Apache-2.0
//! Batteries (124, 713, 802), the strings of a roof (160), the newer model
//! for inverters (701), and what an inverter says is wrong. The places of the
//! values are those of <https://github.com/sunspec/models>, counted from the
//! first register behind the head of the model.

use cave_home_solar_sunspec::battery::{BatteryReading, ChargeState, decode_battery};
use cave_home_solar_sunspec::strings::{StringReading, decode_strings};
use cave_home_solar_sunspec::{
    DecodeError, InverterPhase, OperatingState, decode_inverter, inverter_events,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A model of `length` registers that has none of its values, with these.
fn model<const N: usize>(length: usize, values: [(usize, i32); N]) -> Vec<u16> {
    // Not there: this is that for most types, and the tests put in the others.
    let mut registers = vec![0xFFFF; length];
    for (at, value) in values {
        registers[at] = u16::from_le_bytes([value.to_le_bytes()[0], value.to_le_bytes()[1]]);
    }
    registers
}

const NOT_THERE: i32 = 0x8000;

#[test]
fn a_battery_of_the_basic_model() -> TestResult {
    let registers = model(24, [(6, 7350), (9, 4), (20, -2)]);
    assert_eq!(
        decode_battery(124, &registers)?,
        BatteryReading {
            charge_percent: Some(73.5),
            power_w: None,
            state: Some(ChargeState::Charging),
            has_fault: None,
        }
    );
    // An inverter that could have a battery and has none.
    let none = decode_battery(124, &model(24, []))?;
    assert_eq!(none, BatteryReading::default());
    Ok(())
}

#[test]
fn a_battery_bank_says_which_way_its_power_goes() -> TestResult {
    let bank = |state: i32, power: i32| {
        let registers = model(
            62,
            [
                (9, 455),
                (14, state),
                (20, 3),
                (45, power),
                (54, -1),
                (61, 1),
            ],
        );
        decode_battery(802, &registers).map(|battery| battery.power_w)
    };
    // The model does not say what is above 0, so the state decides.
    assert_eq!(bank(3, 250)?, Some(2500.0));
    assert_eq!(bank(3, -250)?, Some(2500.0));
    assert_eq!(bank(4, 250)?, Some(-2500.0));
    assert_eq!(bank(6, 1)?, Some(0.0));
    assert_eq!(bank(7, 250)?, None);
    assert_eq!(bank(3, NOT_THERE)?, None);
    let registers = model(62, [(9, 455), (20, 99), (54, -1), (61, 0)]);
    let battery = decode_battery(802, &registers)?;
    for (says, state) in (0..).zip([
        None,
        Some(ChargeState::Off),
        Some(ChargeState::Empty),
        Some(ChargeState::Discharging),
        Some(ChargeState::Charging),
        Some(ChargeState::Full),
        Some(ChargeState::Holding),
        Some(ChargeState::Testing),
        None,
    ]) {
        assert_eq!(ChargeState::from_register(says), state);
    }
    assert_eq!(battery.charge_percent, Some(45.5));
    assert_eq!(battery.has_fault, Some(true));
    assert_eq!(battery.state, None);
    Ok(())
}

#[test]
fn a_battery_of_the_newer_model() -> TestResult {
    let registers = model(7, [(2, 88), (4, 0), (6, 0)]);
    let battery = decode_battery(713, &registers)?;
    assert_eq!(battery.charge_percent, Some(88.0));
    assert_eq!(battery.has_fault, Some(false));
    let registers = model(7, [(2, 88), (4, 2), (6, 0)]);
    assert_eq!(decode_battery(713, &registers)?.has_fault, Some(true));
    Ok(())
}

#[test]
fn a_battery_model_that_is_too_short_or_another_one() {
    let too_short = decode_battery(802, &[0; 61]);
    assert!(matches!(too_short, Err(DecodeError::OutOfBounds { .. })));
    assert_eq!(
        decode_battery(103, &[0; 80]),
        Err(DecodeError::UnsupportedModel { model_id: 103 })
    );
}

#[test]
fn the_strings_of_a_roof() -> TestResult {
    let mut registers = model(48, [(0, -2), (1, -1), (2, 0), (3, 1), (6, 2)]);
    let south = [
        1, 0x536F, 0x7574, 0x6800, 0, 0, 0, 0, 0, 812, 4100, 3329, 0, 1500, 0, 0, 0, 4, 0, 0,
    ];
    registers[8..28].copy_from_slice(&south);
    registers[28] = 2;
    registers[29..37].fill(0);
    let strings = decode_strings(&registers)?;
    assert_eq!(
        strings,
        [
            StringReading {
                name: "South".to_owned(),
                power_w: Some(3329.0),
                energy_wh: Some(15_000.0),
                voltage_v: Some(410.0),
                current_a: Some(8.120_000_000_000_001),
            },
            StringReading {
                name: String::new(),
                // All bits set is no counter, but a number.
                energy_wh: Some(42_949_672_950.0),
                ..StringReading::default()
            },
        ]
    );
    // It says that it has three, and there is room for two.
    registers[6] = 3;
    assert!(decode_strings(&registers).is_err());
    assert!(decode_strings(&registers[..7]).is_err());
    Ok(())
}

#[test]
fn an_inverter_of_the_newer_model() -> TestResult {
    let mut registers = model(
        153,
        [
            (0, 2),
            (2, 3),
            (4, 0),
            (5, 0),
            (8, -1200),
            (12, 52),
            (14, 2304),
            (15, 0),
            (16, 5001),
            (34, 415),
            (111, -1),
            (112, -1),
            (113, -2),
            (114, 0),
            (118, 0),
            (120, -1),
        ],
    );
    registers[17..21].copy_from_slice(&[0, 0, 0x0012, 0xD687]);
    let reading = decode_inverter(701, &registers)?;
    assert_eq!(reading.phase, InverterPhase::Three);
    assert_eq!(reading.ac_power_w, Some(-1200.0));
    assert_eq!(reading.lifetime_energy_wh, Some(1_234_567.0));
    assert_eq!(reading.state, OperatingState::Mppt);
    let near = |value: Option<f64>, is: f64| value.is_some_and(|value| (value - is).abs() < 1e-9);
    assert!(near(reading.ac_current_a, 5.2));
    assert!(near(reading.ac_voltage_v, 230.4));
    assert!(near(reading.frequency_hz, 50.01));
    assert!(near(reading.temperature_c, 41.5));
    assert_eq!(reading.dc_power_w, None);
    for (says, state) in [
        (0, OperatingState::Off),
        (1, OperatingState::Sleeping),
        (6, OperatingState::Fault),
        (7, OperatingState::Standby),
    ] {
        registers[2] = says;
        assert_eq!(decode_inverter(701, &registers)?.state, state);
    }
    assert!(decode_inverter(701, &registers[..120]).is_err());
    Ok(())
}

#[test]
fn what_an_inverter_says_is_wrong() -> TestResult {
    let mut registers = model(50, []);
    // Nothing is said about it.
    assert_eq!(inverter_events(103, &registers)?, [""; 0]);
    registers[38] = 0;
    registers[39] = 0b1000_0001;
    assert_eq!(
        inverter_events(103, &registers)?,
        ["ground_fault", "over_temperature"]
    );
    let mut registers = model(60, []);
    registers[48..50].copy_from_slice(&[0, 1 << 15]);
    assert_eq!(inverter_events(113, &registers)?, ["hardware_test_failed"]);
    let mut registers = model(153, []);
    // The newer model has one more, for whatever else the maker knows.
    registers[4..6].copy_from_slice(&[1, 0]);
    assert_eq!(inverter_events(701, &registers)?, ["other"]);
    assert!(inverter_events(1, &registers).is_err());
    Ok(())
}

/// No inverter has more than these.
#[test]
fn only_so_many_strings_are_read() -> TestResult {
    let mut registers = vec![0; 8 + 20 * 100];
    registers[6] = 100;
    assert_eq!(decode_strings(&registers)?.len(), 64);
    Ok(())
}
