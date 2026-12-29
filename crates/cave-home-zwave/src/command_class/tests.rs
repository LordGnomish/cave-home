// SPDX-License-Identifier: Apache-2.0
use super::*;
use crate::sensor_decode::FixedPoint;
use crate::value::{TemperatureUnit, Value};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const fn switch(on: bool) -> Command {
    Command::BinarySwitch(BinarySwitch::Set { on, duration: None })
}

const fn dim(level: u8) -> Command {
    Command::MultilevelSwitch(MultilevelSwitch::Set {
        level,
        duration: None,
    })
}

const fn go(direction: LevelChange) -> Command {
    Command::MultilevelSwitch(MultilevelSwitch::StartLevelChange {
        direction,
        start_level: 0,
        ignore_start_level: false,
        duration: None,
    })
}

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
fn command_class_id_roundtrip() {
    for cc in [
        CommandClass::Basic,
        CommandClass::BinarySwitch,
        CommandClass::MultilevelSwitch,
        CommandClass::BinarySensor,
        CommandClass::MultilevelSensor,
        CommandClass::Meter,
        CommandClass::ColorSwitch,
        CommandClass::ThermostatSetpoint,
        CommandClass::Configuration,
        CommandClass::Notification,
        CommandClass::Battery,
    ] {
        assert_eq!(CommandClass::from_u8(cc.to_u8()), Some(cc));
    }
    assert_eq!(CommandClass::from_u8(0xEE), None);
}

#[test]
fn basic_roundtrips() -> TestResult {
    roundtrip(&Command::Basic(Basic::Set(0)))?;
    roundtrip(&Command::Basic(Basic::Set(99)))?;
    roundtrip(&Command::Basic(Basic::Set(0xFF)))?;
    roundtrip(&Command::Basic(Basic::Get))?;
    roundtrip(&Command::Basic(Basic::Report(Report::now(50))))?;
    Ok(())
}

#[test]
fn basic_set_known_bytes() -> TestResult {
    assert_eq!(
        Command::Basic(Basic::Set(0xFF)).encode(),
        vec![0x20, 0x01, 0xFF]
    );
    assert_eq!(
        Command::decode(&[0x20, 0x03, 0x00])?,
        Command::Basic(Basic::Report(Report::now(0)))
    );
    Ok(())
}

#[test]
fn binary_switch_roundtrips_and_sentinels() -> TestResult {
    roundtrip(&switch(true))?;
    roundtrip(&switch(false))?;
    roundtrip(&Command::BinarySwitch(BinarySwitch::Get))?;
    roundtrip(&Command::BinarySwitch(BinarySwitch::Report(Report::now(
        true,
    ))))?;
    // On is 0xFF, off is 0x00 per spec.
    assert_eq!(switch(true).encode(), vec![0x25, 0x01, 0xFF]);
    assert_eq!(switch(false).encode(), vec![0x25, 0x01, 0x00]);
    // In an order anything but zero is on; in a report only 0xFF is.
    assert_eq!(Command::decode(&[0x25, 0x01, 0x01])?, switch(true));
    let odd = Command::decode(&[0x25, 0x03, 0x01])?;
    assert_eq!(odd.to_value(), None);
    Ok(())
}

#[test]
fn multilevel_switch_roundtrips() -> TestResult {
    roundtrip(&dim(0))?;
    roundtrip(&dim(99))?;
    roundtrip(&dim(0xFF))?;
    roundtrip(&Command::MultilevelSwitch(MultilevelSwitch::Get))?;
    roundtrip(&Command::MultilevelSwitch(MultilevelSwitch::Report(
        Report::now(42),
    )))?;
    roundtrip(&go(LevelChange::Up))?;
    roundtrip(&go(LevelChange::Down))?;
    roundtrip(&Command::MultilevelSwitch(
        MultilevelSwitch::StopLevelChange,
    ))?;
    Ok(())
}

#[test]
fn a_dimmer_that_reports_a_reserved_level_has_said_nothing() -> TestResult {
    // 100 to 253 have no meaning.
    let odd = Command::decode(&[0x26, 0x03, 0x64])?;
    let nothing = Report {
        current: None,
        change: None,
    };
    assert_eq!(
        odd,
        Command::MultilevelSwitch(MultilevelSwitch::Report(nothing))
    );
    assert_eq!(odd.to_value(), None);
    // The report of Basic has nothing else in it, and is none then.
    assert!(matches!(
        Command::decode(&[0x20, 0x03, 0x64]),
        Err(ZwaveError::OutOfRange { .. })
    ));
    Ok(())
}

#[test]
fn start_level_change_direction_bit() {
    // Down sets bit 6 (0x40).
    let down = go(LevelChange::Down).encode();
    assert_eq!(down[2] & 0x40, 0x40);
    let up = go(LevelChange::Up).encode();
    assert_eq!(up[2] & 0x40, 0x00);
}

#[test]
fn binary_sensor_roundtrips() -> TestResult {
    roundtrip(&Command::BinarySensor(BinarySensor::Get(None)))?;
    roundtrip(&Command::BinarySensor(BinarySensor::Report {
        on: true,
        sensor_type: None,
    }))?;
    roundtrip(&Command::BinarySensor(BinarySensor::Report {
        on: false,
        sensor_type: None,
    }))?;
    Ok(())
}

#[test]
fn multilevel_sensor_temperature_report() -> TestResult {
    // sensor type 0x01 (air temp), precision 1, scale 0, size 2, 24.4 °C.
    let bytes = [0x31, 0x05, 0x01, 0x22, 0x00, 0xF4];
    let cmd = Command::decode(&bytes)?;
    match &cmd {
        Command::MultilevelSensor(MultilevelSensor::Report {
            sensor_type,
            reading,
        }) => {
            assert_eq!(*sensor_type, 0x01);
            assert!((reading.value() - 24.4).abs() < 1e-9);
        }
        other => unreachable_variant(&format!("{other:?}")),
    }
    // value model: a temperature in Celsius.
    assert_eq!(
        cmd.to_value(),
        Some(Value::Temperature {
            value: 24.4,
            unit: TemperatureUnit::Celsius
        })
    );
    roundtrip(&cmd)?;
    Ok(())
}

#[test]
fn multilevel_sensor_humidity_value_model() -> TestResult {
    // sensor type 0x05 (humidity), precision 0, size 1, 42 %.
    let cmd = Command::decode(&[0x31, 0x05, 0x05, 0x01, 0x2A])?;
    assert_eq!(cmd.to_value(), Some(Value::Humidity(42.0)));
    Ok(())
}

#[test]
fn multilevel_sensor_get_roundtrips() -> TestResult {
    roundtrip(&Command::MultilevelSensor(MultilevelSensor::Get(None)))?;
    Ok(())
}

#[test]
fn meter_report_roundtrips_and_value() -> TestResult {
    // meter type 1 (electric), consumed, precision 3, scale 0 (kWh), size 4.
    let bytes = [0x32, 0x02, 0x21, 0x64, 0x00, 0x00, 0x27, 0x10];
    let cmd = Command::decode(&bytes)?;
    match &cmd {
        Command::Meter(Meter::Report { reading, before }) => {
            assert_eq!(reading.meter_type, 0x01);
            assert_eq!(reading.rate, Rate::Consumed);
            // 0x2710 = 10000, precision 3 => 10.0 kWh.
            assert!((reading.value.value() - 10.0).abs() < 1e-9);
            assert_eq!(*before, None);
        }
        other => unreachable_variant(&format!("{other:?}")),
    }
    roundtrip(&cmd)?;
    Ok(())
}

#[test]
fn color_switch_roundtrips() -> TestResult {
    let set = Command::ColorSwitch(ColorSwitch::Set {
        components: vec![(2, 200)],
        duration: None,
    });
    roundtrip(&set)?;
    roundtrip(&Command::ColorSwitch(ColorSwitch::Get(2)))?;
    roundtrip(&Command::ColorSwitch(ColorSwitch::Report {
        component: 4,
        current: 0,
        change: None,
    }))?;
    assert_eq!(
        set.to_value(),
        Some(Value::ColorComponent {
            component: 2,
            intensity: 200
        })
    );
    Ok(())
}

#[test]
fn thermostat_setpoint_roundtrips() -> TestResult {
    let bytes = [0x43, 0x03, 0x01, 0x22, 0x00, 0xD2];
    let cmd = Command::decode(&bytes)?;
    match &cmd {
        Command::ThermostatSetpoint(ThermostatSetpoint::Report {
            setpoint_type,
            value,
        }) => {
            assert_eq!(*setpoint_type, 0x01);
            // 0x00D2 = 210, precision 1 => 21.0 °C.
            assert!((value.value() - 21.0).abs() < 1e-9);
        }
        other => unreachable_variant(&format!("{other:?}")),
    }
    roundtrip(&cmd)?;
    roundtrip(&Command::ThermostatSetpoint(ThermostatSetpoint::Get(1)))?;
    Ok(())
}

#[test]
fn configuration_roundtrips_all_sizes() -> TestResult {
    for (parameter, value) in [
        (3, Setting::One(-5)),
        (7, Setting::Two(1000)),
        (9, Setting::Four(-100_000)),
    ] {
        roundtrip(&Command::Configuration(Configuration::Set {
            parameter,
            value: Some(value),
        }))?;
    }
    roundtrip(&Command::Configuration(Configuration::Set {
        parameter: 3,
        value: None,
    }))?;
    roundtrip(&Command::Configuration(Configuration::Get(3)))?;
    roundtrip(&Command::Configuration(Configuration::Report {
        parameter: 3,
        value: Setting::Two(-1),
    }))?;
    Ok(())
}

#[test]
fn configuration_signed_byte_decode() -> TestResult {
    // parameter 3, size 1, value 0xFB = -5.
    let cmd = Command::decode(&[0x70, 0x06, 0x03, 0x01, 0xFB])?;
    assert_eq!(
        cmd,
        Command::Configuration(Configuration::Report {
            parameter: 3,
            value: Setting::One(-5)
        })
    );
    assert_eq!(
        cmd.to_value(),
        Some(Value::ConfigParam {
            parameter: 3,
            value: -5
        })
    );
    Ok(())
}

fn happened(notification_type: u8, event: u8) -> Command {
    Command::Notification(Notification::Report {
        alarm_type: 0,
        alarm_level: 0,
        event: Some(Event {
            notification_type,
            status: 0xFF,
            event,
            parameters: Vec::new(),
            sequence: None,
        }),
    })
}

#[test]
fn notification_report_roundtrips() -> TestResult {
    // smoke alarm (type 0x01), event "smoke detected" 0x02.
    let cmd = happened(0x01, 0x02);
    roundtrip(&cmd)?;
    assert_eq!(
        cmd.to_value(),
        Some(Value::Notification {
            notification_type: 0x01,
            event: 0x02
        })
    );
    Ok(())
}

#[test]
fn notification_report_decode_known_bytes() -> TestResult {
    let cmd = Command::decode(&[0x71, 0x05, 0x00, 0x00, 0x00, 0xFF, 0x07, 0x08, 0x00])?;
    assert_eq!(cmd, happened(0x07, 0x08));
    Ok(())
}

#[test]
fn battery_roundtrips_and_low_sentinel() -> TestResult {
    roundtrip(&Command::Battery(Battery::Get))?;
    roundtrip(&Command::Battery(Battery::Report {
        level: 100,
        condition: None,
    }))?;
    roundtrip(&Command::Battery(Battery::Report {
        level: 0,
        condition: None,
    }))?;
    roundtrip(&Command::Battery(Battery::Report {
        level: 0xFF,
        condition: None,
    }))?;
    // 0xFF maps to the BatteryLow value, not a percentage.
    assert_eq!(
        Command::Battery(Battery::Report {
            level: 0xFF,
            condition: None
        })
        .to_value(),
        Some(Value::BatteryLow)
    );
    assert_eq!(
        Command::Battery(Battery::Report {
            level: 80,
            condition: None
        })
        .to_value(),
        Some(Value::BatteryPercent(80))
    );
    Ok(())
}

#[test]
fn battery_rejects_impossible_percentage() {
    // 101..=254 are neither a valid percentage nor the low sentinel.
    assert!(matches!(
        Command::decode(&[0x80, 0x03, 0x65]),
        Err(ZwaveError::OutOfRange { .. })
    ));
}

#[test]
fn truncated_payloads_are_rejected_not_panicked() {
    // Empty.
    assert!(matches!(
        Command::decode(&[]),
        Err(ZwaveError::Truncated { .. })
    ));
    // CC byte only.
    assert!(matches!(
        Command::decode(&[0x20]),
        Err(ZwaveError::Truncated { .. })
    ));
    // Basic Set with no value byte.
    assert!(matches!(
        Command::decode(&[0x20, 0x01]),
        Err(ZwaveError::Truncated { .. })
    ));
    // Sensor report claiming size 4 with no value bytes.
    assert!(matches!(
        Command::decode(&[0x31, 0x05, 0x01, 0x0C]),
        Err(ZwaveError::Truncated { .. })
    ));
    // Color set missing the value byte.
    assert!(matches!(
        Command::decode(&[0x33, 0x05, 0x01, 0x02]),
        Err(ZwaveError::Truncated { .. })
    ));
}

#[test]
fn unknown_command_class_and_command() {
    assert!(matches!(
        Command::decode(&[0xEE, 0x01, 0x00]),
        Err(ZwaveError::UnknownCommand { .. })
    ));
    // Basic CC with an unmodelled command id 0x09.
    assert!(matches!(
        Command::decode(&[0x20, 0x09, 0x00]),
        Err(ZwaveError::UnknownCommand { .. })
    ));
}

#[test]
fn an_error_says_what_was_wrong() {
    for class in [
        0x20, 0x25, 0x26, 0x30, 0x31, 0x32, 0x33, 0x40, 0x43, 0x70, 0x71, 0x80, 0xEE,
    ] {
        let unknown = ZwaveError::UnknownCommand {
            command_class: class,
            command: 0x3F,
        };
        assert_eq!(Command::decode(&[class, 0x3F, 0, 0]), Err(unknown));
    }
    assert_eq!(
        Command::decode(&[0x20]),
        Err(ZwaveError::Truncated { need: 2, got: 1 })
    );
    let none = ZwaveError::OutOfRange {
        field: "setpoint_types",
        value: 0,
    };
    assert_eq!(Command::decode(&[0x43, 0x05, 0x00]), Err(none));
}

#[test]
fn get_commands_have_no_value() {
    assert_eq!(Command::Basic(Basic::Get).to_value(), None);
    assert_eq!(Command::Battery(Battery::Get).to_value(), None);
    assert_eq!(
        Command::MultilevelSensor(MultilevelSensor::Get(None)).to_value(),
        None
    );
}

// Test-only helper so the assertion failure path is explicit without a bare
// panic! call sprinkled through the suite. The condition is genuinely
// data-dependent (it is only ever called from the unexpected-variant arm).
fn unreachable_variant(what: &str) {
    assert!(what.is_empty(), "unexpected command variant: {what}");
}

#[test]
fn a_battery_that_is_not_there_has_no_level() -> TestResult {
    let gone = Command::decode(&[0x80, 0x03, 0x32, 0x00, 0x01])?;
    assert_eq!(gone.to_value(), None);
    let there = Command::decode(&[0x80, 0x03, 0x32, 0x00, 0x00])?;
    assert_eq!(there.to_value(), Some(Value::BatteryPercent(50)));
    Ok(())
}

/// The kind of a sensor or a meter does not say alone what a number is.
#[test]
fn a_number_is_what_its_unit_says() -> TestResult {
    use crate::value::Quantity::{Energy, Generic, Luminance, Power};
    let number = |scale| FixedPoint::of(10.0, scale);
    for (sensor_type, scale, quantity) in [
        (0x03, 1, Luminance),
        (0x03, 0, Generic),
        (0x04, 0, Power),
        (0x04, 1, Generic),
        (0x05, 1, Generic),
        (0x01, 2, Generic),
    ] {
        let reading = number(scale)?;
        let report = MultilevelSensor::Report {
            sensor_type,
            reading,
        };
        let value = Command::MultilevelSensor(report).to_value();
        let expected = Value::Measurement {
            value: 10.0,
            quantity,
        };
        assert_eq!(value, Some(expected), "{sensor_type} in {scale}");
    }
    for (meter_type, scale, quantity) in [
        (1, 0, Energy),
        (1, 2, Power),
        (1, 1, Generic),
        (1, 4, Generic),
        (2, 0, Generic),
        (3, 2, Generic),
    ] {
        let reading = MeterReading {
            meter_type,
            rate: Rate::Consumed,
            scale,
            value: number(0)?,
        };
        let report = Meter::Report {
            reading,
            before: None,
        };
        let value = Command::Meter(report).to_value();
        let expected = Value::Measurement {
            value: 10.0,
            quantity,
        };
        assert_eq!(value, Some(expected), "{meter_type} in {scale}");
    }
    let warm = Command::decode(&[0x31, 0x05, 0x01, 0x09, 0x44])?;
    let unit = TemperatureUnit::Fahrenheit;
    assert_eq!(
        warm.to_value(),
        Some(Value::Temperature { value: 68.0, unit })
    );
    Ok(())
}

#[test]
fn on_is_all_of_it() {
    assert_eq!(dim(SWITCH_ON).to_value(), Some(Value::Level(99)));
    assert_eq!(dim(0xFE).to_value(), None);
    assert_eq!(dim(100).to_value(), None);
    assert_eq!(dim(0).to_value(), Some(Value::Level(0)));
    assert_eq!(dim(99).to_value(), Some(Value::Level(99)));
}

#[test]
fn what_a_device_does_not_know_is_no_value() -> TestResult {
    for frame in [
        &[0x20, 0x03, 0xFE][..],
        &[0x25, 0x03, 0xFE],
        &[0x26, 0x03, 0xFE],
        // An old alarm: only its maker knows what it means.
        &[0x71, 0x05, 0x10, 0x01],
        // Two colours are no single value.
        &[0x33, 0x05, 0x02, 0x02, 0x10, 0x03, 0x20],
    ] {
        assert_eq!(Command::decode(frame)?.to_value(), None, "{frame:02x?}");
    }
    Ok(())
}

/// Lists longer than a frame can say are cut, and the frame stays right.
#[test]
fn what_is_too_long_is_cut() -> TestResult {
    let components = vec![(2, 1); 40];
    let set = Command::ColorSwitch(ColorSwitch::Set {
        components,
        duration: None,
    });
    let Command::ColorSwitch(ColorSwitch::Set { components, .. }) = Command::decode(&set.encode())?
    else {
        return Err("no colours".into());
    };
    assert_eq!(components.len(), 31);
    let mode = Mode {
        mode: ThermostatMode::ManufacturerSpecific,
        manufacturer_data: vec![1; 9],
    };
    let set = Command::ThermostatMode(ThermostatModes::Set(mode));
    assert_eq!(
        set.encode(),
        [[0x40, 0x01, 0xFF].as_slice(), &[1; 7]].concat()
    );
    Ok(())
}

#[test]
fn what_is_empty_is_written_so_that_it_can_be_read() -> TestResult {
    let nothing = Notification::SupportedReport {
        has_alarm_types: true,
        types: Vec::new(),
    };
    let nothing = Command::Notification(nothing);
    assert_eq!(nothing.encode(), [0x71, 0x08, 0x81, 0x00]);
    roundtrip(&nothing)?;
    // A meter with a number from before, but no time since then.
    let value = FixedPoint::of(1.0, 0)?;
    let report = Command::Meter(Meter::Report {
        reading: MeterReading {
            meter_type: 1,
            rate: Rate::Consumed,
            scale: 0,
            value,
        },
        before: Some(Before {
            seconds: Some(0),
            value: Some(value),
        }),
    });
    assert_eq!(report.encode(), [0x32, 0x02, 0x21, 0x01, 1, 0, 0]);
    Ok(())
}

/// No device can end the program with what it sends.
#[test]
fn any_octets_are_a_command_or_an_error() {
    // The same octets every time.
    let mut last = 0x2545_F491_u32;
    let mut octet = || {
        last ^= last << 13;
        last ^= last >> 17;
        last ^= last << 5;
        last.to_be_bytes()[1]
    };
    let classes = [
        0x20, 0x25, 0x26, 0x30, 0x31, 0x32, 0x33, 0x40, 0x43, 0x70, 0x71, 0x80,
    ];
    let mut read = 0;
    for class in classes {
        for command in 0..=0x10 {
            for length in (0..12).chain([40]) {
                for _ in 0..40 {
                    let mut frame = vec![class, command];
                    frame.extend((0..length).map(|_| octet()));
                    let Ok(command) = Command::decode(&frame) else {
                        continue;
                    };
                    read += 1;
                    let written = command.encode();
                    let again = Command::decode(&written).map(|again| again.encode());
                    assert_eq!(again, Ok(written), "{frame:02x?}");
                }
            }
        }
    }
    assert!(read > 10_000, "{read}");
}
