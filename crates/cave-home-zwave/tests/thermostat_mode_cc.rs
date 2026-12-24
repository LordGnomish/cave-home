// SPDX-License-Identifier: Apache-2.0
//! The **Thermostat Mode Command Class (0x40)**.
//!
//! ## Wire layout (public Z-Wave CC spec, SDS13781 family)
//!
//! Command Class id `0x40` (`THERMOSTAT_MODE`). Within the class:
//!   * Set    cmd `0x01`: `[0x40, 0x01, mode]`  (mode = low 5 bits)
//!   * Get    cmd `0x02`: `[0x40, 0x02]`        (no body)
//!   * Report cmd `0x03`: `[0x40, 0x03, mode]`
//!
//! These reuse the crate's shared `SET=0x01 / GET=0x02 / REPORT=0x03` command
//! ids, exactly like Basic / Binary Switch / Multilevel Switch.
//!
//! ## Unknown-mode convention (documented choice)
//!
//! The crate rejects *unmodelled discrete values* with
//! `ZwaveError::OutOfRange { field, value }` (see Battery rejecting
//! 101..=254). A
//! thermostat mode byte of `0x1E` is unassigned by the spec — it is neither one
//! of the named modes nor the `0x1F` `ManufacturerSpecific` sentinel — so this
//! test asserts the same `OutOfRange` rejection rather than fabricating a mode.
//! `0x1F` IS modelled (`ManufacturerSpecific`) and must decode successfully.

use cave_home_zwave::command_class::ThermostatModes;
use cave_home_zwave::{Command, CommandClass, ThermostatMode, ZwaveError};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn set(mode: ThermostatMode) -> Command {
    Command::ThermostatMode(ThermostatModes::Set(mode.into()))
}

fn report(mode: ThermostatMode) -> Command {
    Command::ThermostatMode(ThermostatModes::Report(mode.into()))
}

/// Round-trip helper: encode then decode must return the original command.
fn roundtrip(cmd: &Command) -> TestResult {
    let bytes = cmd.encode();
    let back = Command::decode(&bytes)?;
    assert_eq!(
        &back, cmd,
        "round-trip mismatch for {cmd:?} via {bytes:02x?}"
    );
    Ok(())
}

#[test]
fn command_class_id_maps_to_thermostat_mode() {
    // 0x40 is THERMOSTAT_MODE.
    assert_eq!(
        CommandClass::from_u8(0x40),
        Some(CommandClass::ThermostatMode)
    );
    assert_eq!(CommandClass::ThermostatMode.to_u8(), 0x40);
}

#[test]
fn mode_enum_byte_mapping() {
    // Each named mode maps to its spec byte and back.
    for (mode, byte) in [
        (ThermostatMode::Off, 0x00u8),
        (ThermostatMode::Heat, 0x01),
        (ThermostatMode::Cool, 0x02),
        (ThermostatMode::Auto, 0x03),
        (ThermostatMode::EnergySaveHeat, 0x0B),
        (ThermostatMode::EnergySaveCool, 0x0C),
        (ThermostatMode::ManufacturerSpecific, 0x1F),
    ] {
        assert_eq!(mode.to_u8(), byte);
        assert_eq!(ThermostatMode::from_u8(byte), Some(mode));
    }
    // 0x1E is unassigned — not a known mode.
    assert_eq!(ThermostatMode::from_u8(0x1E), None);
}

#[test]
fn decode_report_heat() -> TestResult {
    // [0x40, 0x03, 0x01] : CC=THERMOSTAT_MODE, cmd=REPORT, mode byte 0x01 = Heat.
    assert_eq!(
        Command::decode(&[0x40, 0x03, 0x01])?,
        report(ThermostatMode::Heat)
    );
    Ok(())
}

#[test]
fn decode_report_cool() -> TestResult {
    // mode byte 0x02 = Cool.
    assert_eq!(
        Command::decode(&[0x40, 0x03, 0x02])?,
        report(ThermostatMode::Cool)
    );
    Ok(())
}

#[test]
fn decode_report_off() -> TestResult {
    // mode byte 0x00 = Off.
    assert_eq!(
        Command::decode(&[0x40, 0x03, 0x00])?,
        report(ThermostatMode::Off)
    );
    Ok(())
}

#[test]
fn decode_report_auto() -> TestResult {
    // mode byte 0x03 = Auto.
    assert_eq!(
        Command::decode(&[0x40, 0x03, 0x03])?,
        report(ThermostatMode::Auto)
    );
    Ok(())
}

#[test]
fn encode_set_heat_known_bytes() {
    // Set(Heat): CC 0x40, cmd SET 0x01, mode 0x01 => [0x40, 0x01, 0x01].
    assert_eq!(set(ThermostatMode::Heat).encode(), vec![0x40, 0x01, 0x01]);
}

#[test]
fn encode_get_known_bytes() {
    // Get carries no body: CC 0x40, cmd GET 0x02 => [0x40, 0x02].
    assert_eq!(
        Command::ThermostatMode(ThermostatModes::Get).encode(),
        vec![0x40, 0x02]
    );
}

#[test]
fn set_and_report_roundtrip() -> TestResult {
    // Set round-trips: encode([0x40,0x01,mode]) decodes back to the same Set.
    roundtrip(&set(ThermostatMode::Heat))?;
    roundtrip(&set(ThermostatMode::Cool))?;
    roundtrip(&set(ThermostatMode::Off))?;
    roundtrip(&set(ThermostatMode::Auto))?;
    roundtrip(&set(ThermostatMode::EnergySaveHeat))?;
    roundtrip(&set(ThermostatMode::EnergySaveCool))?;
    roundtrip(&set(ThermostatMode::ManufacturerSpecific))?;

    // Report round-trips likewise.
    roundtrip(&report(ThermostatMode::Heat))?;
    roundtrip(&report(ThermostatMode::Auto))?;

    // Get round-trips (no body).
    roundtrip(&Command::ThermostatMode(ThermostatModes::Get))?;
    Ok(())
}

#[test]
fn decode_truncated_report_missing_mode_is_error_not_panic() {
    // [0x40, 0x03] has the CC + REPORT cmd but no mode byte: must be Truncated,
    // and must NOT panic.
    assert!(matches!(
        Command::decode(&[0x40, 0x03]),
        Err(ZwaveError::Truncated { .. })
    ));
}

#[test]
fn decode_unknown_mode_is_out_of_range() {
    // 0x1E is an unassigned mode byte (not a named mode, not the 0x1F
    // ManufacturerSpecific sentinel). Per the crate's convention for unmodelled
    // discrete values, this is rejected with OutOfRange — see module docs.
    assert!(matches!(
        Command::decode(&[0x40, 0x03, 0x1E]),
        Err(ZwaveError::OutOfRange { .. })
    ));
}
