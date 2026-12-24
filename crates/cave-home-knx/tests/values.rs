// SPDX-License-Identifier: Apache-2.0
//! What a sensor of `knx.yaml` can measure: the types by name and by number,
//! with the unit and the class Home Assistant gives them, and the values.

use cave_home_knx::dpt::{dpt9, dpt16, dpt17, dpt18, dpt20, dpt29, dpt232, dpt242, dpt251};
use cave_home_knx::value::{Reading, ValueType};
use cave_home_knx::{KnxError, Payload};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn read(name: &str, bytes: &[u8]) -> Result<Reading, KnxError> {
    ValueType::named(name)
        .ok_or_else(|| KnxError::Conversion(format!("no type {name}")))?
        .read(&Payload::Bytes(bytes.to_vec()))
}

fn shown(name: &str, bytes: &[u8]) -> Result<String, KnxError> {
    Ok(read(name, bytes)?.to_string())
}

/// By its name, its number, only the first part of the number, and in the
/// older way.
#[test]
fn a_type_has_a_name_and_a_number() -> TestResult {
    for (word, number) in [
        ("temperature", "9.001"),
        ("9.001", "9.001"),
        ("DPT-9.001", "9.001"),
        ("DPT 9.001", "9.001"),
        ("9.1", "9.001"),
        (" illuminance ", "9.004"),
        ("9", "9"),
        ("DPT-5", "5"),
        ("percent", "5.001"),
        ("active_energy_kwh", "13.013"),
        ("volume_flux_meter", "14.1200"),
        ("string", "16.000"),
        ("latin_1", "16.001"),
        ("16", "16.000"),
        ("scene_number", "17.001"),
        ("active_energy_8byte", "29.010"),
        ("character", "4.001"),
        ("4.002", "4.002"),
        ("fan_stage", "5.100"),
        ("language_code_alpha2", "234.001"),
        ("dpt-234.2", "234.002"),
        // What people write around a number.
        ("DPT9.001", "9.001"),
        ("dPt- 9.001 ", "9.001"),
        ("DPT--9.001", "9.001"),
        ("-9", "9"),
        ("9. 001", "9.001"),
    ] {
        let found = ValueType::named(word).ok_or(word)?;
        assert_eq!(found.number(), number, "{word}");
    }
    for word in [
        "",
        "temprature",
        "9.999",
        "99",
        "1.001",
        "switch",
        "9.001.1",
        "x.1",
        // Only the word itself is passed over, and only once.
        "P9",
        "T-9.001",
        "9-",
        "9.001DPT",
        "DPTDPT9.001",
        "DPT DPT 9.001",
        "DPT -9.001",
        // Of these every number has a second part.
        "4",
        "234",
    ] {
        assert_eq!(ValueType::named(word), None, "{word}");
    }
    Ok(())
}

#[test]
fn units_and_classes_are_those_of_home_assistant() -> TestResult {
    for (name, unit, device_class, state_class) in [
        (
            "temperature",
            Some("°C"),
            Some("temperature"),
            Some("measurement"),
        ),
        (
            "illuminance",
            Some("lx"),
            Some("illuminance"),
            Some("measurement"),
        ),
        ("percent", Some("%"), None, Some("measurement")),
        (
            "wind_speed_ms",
            Some("m/s"),
            Some("wind_speed"),
            Some("measurement"),
        ),
        (
            "active_energy_kwh",
            Some("kWh"),
            Some("energy"),
            Some("total"),
        ),
        (
            "reactive_energy",
            Some("varh"),
            Some("reactive_energy"),
            Some("total"),
        ),
        (
            "energy",
            Some("J"),
            Some("energy"),
            Some("total_increasing"),
        ),
        ("angle", Some("°"), None, Some("measurement_angle")),
        ("tariff", None, None, None),
        ("scene_number", None, None, None),
        ("string", None, None, None),
        ("pulse", Some("counter pulses"), None, Some("measurement")),
        ("fan_stage", None, None, Some("measurement")),
        ("character", None, None, None),
        ("character_latin_1", None, None, None),
        ("language_code_alpha2", None, None, None),
        ("region_code_alpha2", None, None, None),
    ] {
        let kind = ValueType::named(name).ok_or(name)?;
        assert_eq!(kind.unit, unit, "{name}");
        assert_eq!(kind.device_class, device_class, "{name}");
        assert_eq!(kind.state_class, state_class, "{name}");
    }
    Ok(())
}

/// Whole numbers without a point, the others as Python writes them.
#[test]
fn values_are_shown_as_home_assistant_shows_them() -> TestResult {
    for (name, bytes, text) in [
        ("temperature", &[0x0c, 0x1a][..], "21.0"),
        ("temperature", &[0x8a, 0x24], "-30.0"),
        ("temperature", &[0x0e, 0xe5], "35.3"),
        ("illuminance", &[0x7f, 0xfe], "670433.28"),
        ("temperature_difference_2byte", &[0xf8, 0x00], "-671088.64"),
        ("temperature_a", &[0xf8, 0x00], "-671088.64"),
        ("time_1", &[0xf8, 0x00], "-671088.64"),
        ("time_2", &[0xf8, 0x00], "-671088.64"),
        ("percent", &[0x80], "50"),
        ("percent", &[0xff], "100"),
        ("angle", &[0x40], "90"),
        ("percentU8", &[0x80], "128"),
        ("tariff", &[0xfe], "254"),
        ("fan_stage", &[0x03], "3"),
        ("percentV8", &[0xff], "-1"),
        ("pulse_2byte", &[0x01, 0x00], "256"),
        ("time_period_10msec", &[0x00, 0x05], "50"),
        ("time_period_100msec", &[0x00, 0x05], "500"),
        ("delta_time_100ms", &[0xff, 0xff], "-100"),
        ("percentV16", &[0x27, 0x10], "100.0"),
        ("pulse_4_ucount", &[0xff, 0xff, 0xff, 0xff], "4294967295"),
        ("active_energy", &[0xff, 0xff, 0xff, 0xfe], "-2"),
        ("power", &[0x43, 0x6b, 0x4c, 0xcd], "235.3"),
        ("power", &[0x00, 0x00, 0x00, 0x00], "0.0"),
        // Far from 1 with a power of ten.
        ("electric_charge", &[0x38, 0xd1, 0xb7, 0x17], "0.0001"),
        ("electric_charge", &[0x37, 0x7b, 0xa8, 0x82], "1.5e-05"),
        ("electric_charge", &[0xae, 0xdb, 0xe6, 0xff], "-1e-10"),
        ("resistance", &[0x55, 0xb5, 0xe6, 0x21], "25000000000000.0"),
        ("resistance", &[0x56, 0xb5, 0xe6, 0x21], "1e+14"),
        ("resistance", &[0x7e, 0xe1, 0xb1, 0xe6], "1.5e+38"),
        ("scene_number", &[0x00], "1"),
        (
            "active_energy_8byte",
            &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
            "-1",
        ),
        ("latin_1", b"Gr\xfc\xdfe\0\0\0\0\0\0\0\0\0", "Grüße"),
        ("string", b"Hello\0\0\0\0\0\0\0\0\0", "Hello"),
        // A byte that is zero is no character, wherever it stands.
        ("string", b"\0Hi\0 there\0\0\0\0", "Hi there"),
        ("character", b"A", "A"),
        ("character", b"\0", ""),
        ("character_latin_1", b"\xe7", "ç"),
        ("language_code_alpha2", b"DE", "de"),
        ("language_code_alpha2", b"tr", "tr"),
        ("region_code_alpha2", b"tR", "TR"),
    ] {
        assert_eq!(shown(name, bytes)?, text, "{name}");
    }
    Ok(())
}

/// Another length, a number the type does not have: the device is set up in
/// another way than the file says.
#[test]
fn a_value_that_does_not_fit_is_refused() {
    for (name, bytes) in [
        ("temperature", &[0x0c][..]),
        ("temperature", &[0x0c, 0x1a, 0x00]),
        // What a thermostat says that has no measurement.
        ("temperature", &[0x7f, 0xff]),
        // A device that cannot say its value says this.
        ("ppm", &[0x7f, 0xff]),
        ("voltage", &[0x7f, 0xff]),
        ("air_flow", &[0x7f, 0xff]),
        ("power_2byte", &[0x7f, 0xff]),
        // Below the absolute zero, less than no light.
        ("temperature", &[0xff, 0x80]),
        ("illuminance", &[0x87, 0xff]),
        ("ppm", &[0x87, 0xff]),
        ("percent", &[]),
        ("tariff", &[0xff]),
        ("scene_number", &[0x40]),
        ("power", &[0x7f, 0xc0, 0x00, 0x00]),
        ("active_energy_8byte", &[0x00; 7]),
        ("string", &[0x41; 13]),
        ("character", b"AB"),
        ("character", b""),
        ("language_code_alpha2", b"d1"),
        ("language_code_alpha2", b"\0\0"),
        ("region_code_alpha2", b"\xc4T"),
        ("region_code_alpha2", b"T"),
    ] {
        assert!(read(name, bytes).is_err(), "{name} {bytes:?}");
    }
    let kind = ValueType::named("percent");
    assert!(kind.is_some_and(|kind| kind.read(&Payload::Small(1)).is_err()));
    assert!(kind.is_some_and(|kind| kind.read(&Payload::None).is_err()));
}

#[test]
fn a_scene_is_called_by_its_number() -> TestResult {
    assert_eq!(dpt17::encode(1)?, 0);
    assert_eq!(dpt17::encode(64)?, 63);
    assert!(dpt17::encode(0).is_err());
    assert!(dpt17::encode(65).is_err());
    assert_eq!(dpt17::decode(&[63])?, 64);
    assert!(dpt17::decode(&[64]).is_err());
    let learn = dpt18::SceneControl {
        learn: true,
        number: 3,
    };
    assert_eq!(dpt18::encode(learn)?, 0x82);
    assert_eq!(dpt18::decode(&[0x82])?, learn);
    assert_eq!(
        dpt18::decode(&[0x02])?,
        dpt18::SceneControl {
            learn: false,
            number: 3
        }
    );
    Ok(())
}

#[test]
fn the_modes_of_a_thermostat() -> TestResult {
    use dpt20::{ControllerMode, OperationMode, Status};
    for (mode, byte) in [
        (OperationMode::Auto, 0),
        (OperationMode::Comfort, 1),
        (OperationMode::Standby, 2),
        (OperationMode::Economy, 3),
        (OperationMode::BuildingProtection, 4),
    ] {
        assert_eq!(mode.encode(), byte);
        assert_eq!(OperationMode::decode(&[byte])?, mode);
    }
    assert!(OperationMode::decode(&[5]).is_err());
    assert!(OperationMode::decode(&[]).is_err());
    for (mode, byte) in [
        (ControllerMode::Auto, 0),
        (ControllerMode::Heat, 1),
        (ControllerMode::Cool, 3),
        (ControllerMode::Off, 6),
        (ControllerMode::FanOnly, 9),
        (ControllerMode::Dehumidification, 14),
        (ControllerMode::NoDem, 20),
    ] {
        assert_eq!(mode.encode(), byte);
        assert_eq!(ControllerMode::decode(&[byte])?, mode);
    }
    assert!(ControllerMode::decode(&[18]).is_err());
    assert_eq!(ControllerMode::ALL.len(), 19);
    for (byte, mode, heating) in [
        (0x21, OperationMode::Comfort, true),
        (0x02, OperationMode::Standby, false),
        (0x24, OperationMode::Economy, true),
        (0x88, OperationMode::BuildingProtection, false),
        (0x00, OperationMode::Auto, false),
    ] {
        let status = Status::decode(&[byte])?;
        assert_eq!((status.mode, status.heating), (mode, heating));
        assert_eq!(status.encode(), byte);
    }
    Ok(())
}

/// Hundredths come out as they went in, not with a tail of nines.
#[test]
fn a_float_of_two_bytes_is_the_nearest_number() -> TestResult {
    for hundredths in -5000..5000 {
        let value = f64::from(hundredths) / 100.0;
        let read = dpt9::decode(&dpt9::encode(value)?)?;
        assert!(
            read.to_string().len() <= value.to_string().len().max(6),
            "{value} {read}"
        );
    }
    Ok(())
}

/// The largest number is not the last one: that one says that there is none.
#[test]
fn no_number_of_two_bytes_with_a_point_means_that_there_is_none() -> TestResult {
    assert!(dpt9::decode(&[0x7f, 0xff]).is_err());
    assert_eq!(dpt9::encode(dpt9::MAX)?, [0x7f, 0xfe]);
    assert_eq!(dpt9::decode(&[0x7f, 0xfe])?.to_string(), "670433.28");
    assert!(dpt9::encode(670_433.29).is_err());
    assert!(dpt9::encode(670_760.96).is_err());
    assert_eq!(dpt9::encode(dpt9::MIN)?, [0xf8, 0x00]);
    Ok(())
}

/// What is written is the nearest value there is: half a step away at most.
#[test]
fn a_float_of_two_bytes_is_rounded_once() -> TestResult {
    let nearest = dpt9::decode(&dpt9::encode(20_000.0)?)?;
    assert_eq!(nearest.to_string(), "19998.72");
    for whole in 0..670_000 {
        let value = f64::from(whole);
        let bytes = dpt9::encode(value)?;
        let step = 0.01 * f64::from(1_u32 << ((bytes[0] >> 3) & 0x0f));
        let off = (dpt9::decode(&bytes)? - value).abs();
        assert!(off <= step / 2.0 + 1e-6, "{value} is off by {off}");
    }
    Ok(())
}

#[test]
fn text_and_large_numbers() -> TestResult {
    assert_eq!(
        dpt16::decode_latin1(b"\xe7ay\0\0\0\0\0\0\0\0\0\0\0")?,
        "çay"
    );
    assert!(dpt16::decode_latin1(b"short").is_err());
    assert_eq!(dpt29::decode(&dpt29::encode(i64::MIN))?, i64::MIN);
    assert!(dpt29::decode(&[0; 4]).is_err());
    Ok(())
}

#[test]
fn colors_in_three_ways() -> TestResult {
    assert_eq!(dpt232::encode([1, 2, 3]), [1, 2, 3]);
    assert_eq!(dpt232::decode(&[1, 2, 3])?, [1, 2, 3]);
    assert!(dpt232::decode(&[1, 2]).is_err());

    // Each part says whether it is meant.
    let all = dpt251::Rgbw::all([1, 2, 3, 4]);
    assert_eq!(dpt251::encode(all), [1, 2, 3, 4, 0, 0x0f]);
    let blue = dpt251::Rgbw([None, None, Some(3), None]);
    assert_eq!(dpt251::encode(blue), [0, 0, 3, 0, 0, 0x02]);
    for color in [all, blue] {
        assert_eq!(dpt251::decode(&dpt251::encode(color))?, color);
    }
    assert!(dpt251::decode(&[1, 2, 3, 4]).is_err());

    let color = dpt242::Xyy {
        point: Some((0.5, 1.0)),
        brightness: None,
    };
    assert_eq!(dpt242::encode(color)?, [0x80, 0, 0xff, 0xff, 0, 0x02]);
    let read = dpt242::decode(&[0x80, 0, 0xff, 0xff, 7, 0x03])?;
    assert_eq!(read.point, Some((0.50001, 1.0)));
    assert_eq!(read.brightness, Some(7));
    let dimmed = dpt242::decode(&[1, 1, 1, 1, 7, 0x01])?;
    assert_eq!((dimmed.point, dimmed.brightness), (None, Some(7)));
    let outside = dpt242::Xyy {
        point: Some((1.1, 0.0)),
        brightness: None,
    };
    assert!(dpt242::encode(outside).is_err());
    assert!(dpt242::decode(&[0; 5]).is_err());
    Ok(())
}
