// SPDX-License-Identifier: Apache-2.0
//! The same frames through this crate and through node-zwave-js 15.34.1 (MIT).
//!
//! `original/frames.txt` has the frames, `original/record.mjs` plays them
//! through the original, and `original/recorded.jsonl` is what it has said: the
//! name and the fields of the command, and how it would send that command
//! itself. Here both have to say the same.

use cave_home_zwave::FixedPoint;
use cave_home_zwave::command_class::{
    Basic, Battery, BinarySensor, BinarySwitch, Change, Charging, ColorSwitch, Command,
    Configuration, Duration, LevelChange, Meter, MeterReading, Mode, MultilevelSensor,
    MultilevelSwitch, Notification, Replace, Report, State, ThermostatModes, ThermostatSetpoint,
};
use serde_json::{Map, Value, json};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const RECORDED: &str = include_str!("original/recorded.jsonl");

/// Where this crate says something else, and why.
const DIFFERENT: [(&str, &str); 4] = [
    ("40030e", "a mode without a meaning is no mode"),
    ("40031e", "a mode without a meaning is no mode"),
    ("31050103000001", "a number has one, two or four octets"),
    ("70060103000001", "a number has one, two or four octets"),
];

/// Where this crate writes something else: the frame, ours, that of the
/// original, and why.
const WRITTEN: [(&str, &str, &str, &str); 2] = [
    (
        "2503ff00ff",
        "2503ff00fe",
        "2503ff0000",
        "a time without a meaning is an unknown one, and not no time",
    ),
    (
        "7105090205ff06050103",
        "7105090200ff06050103",
        "7105000000ff06050103",
        "what is read is written, the old number of an alarm as well",
    ),
];

struct Line {
    frame: String,
    /// The name, the fields and the frame of the original, unless it refuses.
    said: Option<(String, Value, String)>,
}

fn recorded() -> Result<Vec<Line>, Box<dyn std::error::Error>> {
    let text = |line: &Value, key: &str| line[key].as_str().map(str::to_owned);
    RECORDED
        .lines()
        .map(|line| {
            let line: Value = serde_json::from_str(line)?;
            let said = match (text(&line, "name"), text(&line, "again")) {
                (Some(name), Some(again)) => Some((name, line["fields"].clone(), again)),
                _ => None,
            };
            let frame = text(&line, "frame").ok_or("a line without a frame")?;
            Ok(Line { frame, said })
        })
        .collect()
}

fn octets(hex: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let pairs = (0..hex.len()).step_by(2);
    pairs
        .map(|at| Ok(u8::from_str_radix(&hex[at..at + 2], 16)?))
        .collect()
}

fn hex(octets: &[u8]) -> String {
    let digits = octets.iter().flat_map(|octet| [octet >> 4, octet & 0x0F]);
    digits
        .filter_map(|digit| char::from_digit(u32::from(digit), 16))
        .collect()
}

#[test]
fn both_read_the_same() -> TestResult {
    let lines = recorded()?;
    for Line { frame, said } in &lines {
        let ours = Command::decode(&octets(frame)?);
        if DIFFERENT.iter().any(|(other, _)| other == frame) {
            assert!(said.is_some() && ours.is_err(), "{frame}: {ours:?}");
            continue;
        }
        let ours = ours.ok().map(|command| in_its_words(&command));
        let theirs = said
            .as_ref()
            .map(|(name, fields, _)| (name.clone(), plain(fields.clone())));
        assert_eq!(ours, theirs, "{frame}");
    }
    // Every command of the twelve classes has been played.
    let mut names: Vec<&String> = lines
        .iter()
        .filter_map(|line| line.said.as_ref().map(|said| &said.0))
        .collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), 61, "{names:?}");
    Ok(())
}

/// A frame that is read is written again as it was, or as the original writes it.
/// What the original adds behind it are octets of a newer version that say that
/// nothing is known.
#[test]
fn both_write_the_same() -> TestResult {
    for Line { frame, said } in recorded()? {
        let (Ok(command), Some((.., again))) = (Command::decode(&octets(&frame)?), said) else {
            continue;
        };
        let ours = command.encode();
        assert_eq!(
            Command::decode(&ours).map(|command| command.encode()),
            Ok(ours.clone()),
            "{frame}"
        );
        let ours = hex(&ours);
        if let Some((_, other, theirs, _)) = WRITTEN.iter().find(|(read, ..)| *read == frame) {
            assert_eq!((ours.as_str(), again.as_str()), (*other, *theirs));
            continue;
        }
        assert!(
            frame.starts_with(&ours) || again.starts_with(&ours),
            "{frame} is {command:?}, written {ours}, by the original {again}"
        );
    }
    Ok(())
}

/// The numbers the home sends have the form the original gives them.
#[test]
fn both_choose_the_same_form_for_a_number() -> TestResult {
    let shortest = |number: FixedPoint| FixedPoint::of(number.value(), number.scale());
    let mut count = 0;
    for Line { frame, said } in recorded()? {
        let (Ok(command), Some((.., again))) = (Command::decode(&octets(&frame)?), said) else {
            continue;
        };
        let command = match command {
            Command::ThermostatSetpoint(ThermostatSetpoint::Set {
                setpoint_type,
                value,
            }) => Command::ThermostatSetpoint(ThermostatSetpoint::Set {
                setpoint_type,
                value: shortest(value)?,
            }),
            Command::MultilevelSensor(MultilevelSensor::Report {
                sensor_type,
                reading,
            }) => Command::MultilevelSensor(MultilevelSensor::Report {
                sensor_type,
                reading: shortest(reading)?,
            }),
            _ => continue,
        };
        count += 1;
        assert_eq!(hex(&command.encode()), again, "{frame}");
    }
    assert!(count > 10, "{count}");
    Ok(())
}

/// JavaScript has one kind of number: 21 and 21.0 are the same.
fn plain(value: Value) -> Value {
    match value {
        Value::Number(number) => number.as_f64().map_or(Value::Null, |number| json!(number)),
        Value::Array(values) => values.into_iter().map(plain).collect(),
        Value::Object(fields) => fields
            .into_iter()
            .map(|(name, value)| (name, plain(value)))
            .collect::<Map<_, _>>()
            .into(),
        other => other,
    }
}

/// Fields that are there; `None` is one the original does not have either.
fn fields<const N: usize>(fields: [(&str, Option<Value>); N]) -> Value {
    fields
        .into_iter()
        .filter_map(|(name, value)| Some((name.to_owned(), plain(value?))))
        .collect::<Map<_, _>>()
        .into()
}

fn duration(duration: Duration) -> Value {
    match duration {
        Duration::Seconds(value) => json!({ "value": value, "unit": "seconds" }),
        Duration::Minutes(value) => json!({ "value": value, "unit": "minutes" }),
        Duration::Default => json!("default"),
        Duration::Unknown => json!("unknown"),
    }
}

/// `null` is what the original calls unknown.
fn state<T: Copy + Into<Value>>(state: State<T>) -> Value {
    state.known().map_or(Value::Null, Into::into)
}

fn report<T: Copy + Into<Value>>(report: &Report<T>) -> Value {
    let change = report.change.as_ref();
    fields([
        ("currentValue", report.current.map(state)),
        (
            "targetValue",
            change.and_then(|Change { target, .. }| target.map(state)),
        ),
        (
            "duration",
            change.and_then(|change| change.duration).map(duration),
        ),
    ])
}

const fn direction(direction: LevelChange) -> &'static str {
    match direction {
        LevelChange::Up => "up",
        LevelChange::Down => "down",
    }
}

/// The name and the fields the original has for a command.
fn in_its_words(command: &Command) -> (String, Value) {
    let (name, fields) = match command {
        Command::Basic(command) => basic(command),
        Command::BinarySwitch(command) => binary_switch(command),
        Command::MultilevelSwitch(command) => multilevel_switch(command),
        Command::BinarySensor(command) => binary_sensor(command),
        Command::MultilevelSensor(command) => multilevel_sensor(command),
        Command::Meter(command) => meter(command),
        Command::ColorSwitch(command) => color_switch(command),
        Command::ThermostatMode(command) => thermostat_mode(command),
        Command::ThermostatSetpoint(command) => thermostat_setpoint(command),
        Command::Configuration(command) => configuration(command),
        Command::Notification(command) => notification(command),
        Command::Battery(command) => battery(command),
        other => ("", json!(format!("{other:?}"))),
    };
    (name.to_owned(), fields)
}

fn basic(command: &Basic) -> (&'static str, Value) {
    match command {
        Basic::Set(level) => ("BasicCCSet", fields([("targetValue", Some(json!(level)))])),
        Basic::Get => ("BasicCCGet", fields([])),
        Basic::Report(said) => ("BasicCCReport", report(said)),
    }
}

fn binary_switch(command: &BinarySwitch) -> (&'static str, Value) {
    match command {
        BinarySwitch::Set { on, duration: time } => (
            "BinarySwitchCCSet",
            fields([
                ("targetValue", Some(json!(on))),
                ("duration", time.map(duration)),
            ]),
        ),
        BinarySwitch::Get => ("BinarySwitchCCGet", fields([])),
        BinarySwitch::Report(said) => ("BinarySwitchCCReport", report(said)),
    }
}

fn multilevel_switch(command: &MultilevelSwitch) -> (&'static str, Value) {
    match command {
        MultilevelSwitch::Set {
            level,
            duration: time,
        } => (
            "MultilevelSwitchCCSet",
            fields([
                ("targetValue", Some(json!(level))),
                // The original reads the time of this order like one in a
                // report, where 0xFF is nothing. It sends the same.
                (
                    "duration",
                    time.filter(|time| *time != Duration::Default).map(duration),
                ),
            ]),
        ),
        MultilevelSwitch::Get => ("MultilevelSwitchCCGet", fields([])),
        MultilevelSwitch::Report(said) => ("MultilevelSwitchCCReport", report(said)),
        MultilevelSwitch::StartLevelChange {
            direction: way,
            start_level,
            ignore_start_level,
            duration: time,
        } => (
            "MultilevelSwitchCCStartLevelChange",
            fields([
                ("startLevel", Some(json!(start_level))),
                ("ignoreStartLevel", Some(json!(ignore_start_level))),
                ("direction", Some(json!(direction(*way)))),
                ("duration", time.map(duration)),
            ]),
        ),
        MultilevelSwitch::StopLevelChange => ("MultilevelSwitchCCStopLevelChange", fields([])),
        MultilevelSwitch::SupportedGet => ("MultilevelSwitchCCSupportedGet", fields([])),
        MultilevelSwitch::SupportedReport(kind) => (
            "MultilevelSwitchCCSupportedReport",
            fields([("switchType", Some(json!(kind)))]),
        ),
    }
}

fn binary_sensor(command: &BinarySensor) -> (&'static str, Value) {
    match command {
        BinarySensor::SupportedGet => ("BinarySensorCCSupportedGet", fields([])),
        BinarySensor::Get(kind) => (
            "BinarySensorCCGet",
            fields([("sensorType", kind.map(Value::from))]),
        ),
        BinarySensor::Report { on, sensor_type } => (
            "BinarySensorCCReport",
            fields([
                ("type", Some(json!(sensor_type.unwrap_or(0xFF)))),
                ("value", Some(json!(on))),
            ]),
        ),
        BinarySensor::SupportedReport(kinds) => (
            "BinarySensorCCSupportedReport",
            fields([("supportedSensorTypes", Some(json!(kinds)))]),
        ),
    }
}

fn multilevel_sensor(command: &MultilevelSensor) -> (&'static str, Value) {
    match command {
        MultilevelSensor::SupportedGet => ("MultilevelSensorCCGetSupportedSensor", fields([])),
        MultilevelSensor::SupportedReport(kinds) => (
            "MultilevelSensorCCSupportedSensorReport",
            fields([("supportedSensorTypes", Some(json!(kinds)))]),
        ),
        MultilevelSensor::ScaleGet(kind) => (
            "MultilevelSensorCCGetSupportedScale",
            fields([("sensorType", Some(json!(kind)))]),
        ),
        MultilevelSensor::ScaleReport {
            sensor_type,
            scales,
        } => (
            "MultilevelSensorCCSupportedScaleReport",
            fields([
                ("sensorType", Some(json!(sensor_type))),
                ("supportedScales", Some(json!(scales))),
            ]),
        ),
        MultilevelSensor::Get(which) => (
            "MultilevelSensorCCGet",
            fields([
                ("sensorType", which.map(|(kind, _)| json!(kind))),
                ("scale", which.map(|(_, scale)| json!(scale))),
            ]),
        ),
        MultilevelSensor::Report {
            sensor_type,
            reading,
        } => (
            "MultilevelSensorCCReport",
            fields([
                ("type", Some(json!(sensor_type))),
                ("scale", Some(json!(reading.scale()))),
                ("value", Some(json!(reading.value()))),
            ]),
        ),
    }
}

fn meter(command: &Meter) -> (&'static str, Value) {
    match command {
        Meter::Get(what) => (
            "MeterCCGet",
            fields([
                ("rateType", what.map(|(rate, _)| json!(rate as u8))),
                ("scale", what.map(|(_, scale)| json!(scale))),
            ]),
        ),
        Meter::Report { reading, before } => {
            let MeterReading {
                meter_type,
                rate,
                scale,
                value,
            } = reading;
            let since = before
                .as_ref()
                .map_or(Some(0), |before| before.seconds)
                .map_or(Value::Null, Value::from);
            let previous = before.as_ref().and_then(|before| before.value);
            (
                "MeterCCReport",
                fields([
                    ("type", Some(json!(meter_type))),
                    ("scale", Some(json!(scale))),
                    ("value", Some(json!(value.value()))),
                    ("previousValue", previous.map(|value| json!(value.value()))),
                    ("rateType", Some(json!(*rate as u8))),
                    ("deltaTime", Some(since)),
                ]),
            )
        }
        Meter::SupportedGet => ("MeterCCSupportedGet", fields([])),
        Meter::SupportedReport {
            meter_type,
            can_reset,
            scales,
            rates,
        } => {
            let rates: Vec<u8> = rates.iter().map(|rate| *rate as u8).collect();
            (
                "MeterCCSupportedReport",
                fields([
                    ("type", Some(json!(meter_type))),
                    ("supportsReset", Some(json!(can_reset))),
                    ("supportedScales", Some(json!(scales))),
                    ("supportedRateTypes", Some(json!(rates))),
                ]),
            )
        }
        Meter::Reset(None) => ("MeterCCReset", fields([])),
        Meter::Reset(Some(reading)) => (
            "MeterCCReset",
            fields([
                ("type", Some(json!(reading.meter_type))),
                ("scale", Some(json!(reading.scale))),
                ("rateType", Some(json!(reading.rate as u8))),
                ("targetValue", Some(json!(reading.value.value()))),
            ]),
        ),
    }
}

fn color_switch(command: &ColorSwitch) -> (&'static str, Value) {
    const NAMES: [&str; 5] = ["warmWhite", "coldWhite", "red", "green", "blue"];
    match command {
        ColorSwitch::SupportedGet => ("ColorSwitchCCSupportedGet", fields([])),
        ColorSwitch::SupportedReport(components) => (
            "ColorSwitchCCSupportedReport",
            fields([("supportedColorComponents", Some(json!(components)))]),
        ),
        ColorSwitch::Get(component) => (
            "ColorSwitchCCGet",
            fields([("_colorComponent", Some(json!(component)))]),
        ),
        ColorSwitch::Report {
            component,
            current,
            change,
        } => (
            "ColorSwitchCCReport",
            fields([
                ("colorComponent", Some(json!(component))),
                ("currentValue", Some(json!(current))),
                ("targetValue", change.map(|(target, _)| json!(target))),
                ("duration", change.and_then(|(_, time)| time).map(duration)),
            ]),
        ),
        ColorSwitch::Set {
            components,
            duration: time,
        } => {
            let table: Map<String, Value> = components
                .iter()
                .map(|(component, strength)| {
                    let name = NAMES.get(usize::from(*component)).unwrap_or(&"another");
                    ((*name).to_owned(), json!(strength))
                })
                .collect();
            (
                "ColorSwitchCCSet",
                fields([
                    ("colorTable", Some(table.into())),
                    ("duration", time.map(duration)),
                ]),
            )
        }
        ColorSwitch::StartLevelChange {
            direction: way,
            component,
            start_level,
            ignore_start_level,
            duration: time,
        } => (
            "ColorSwitchCCStartLevelChange",
            fields([
                ("startLevel", Some(json!(start_level))),
                ("ignoreStartLevel", Some(json!(ignore_start_level))),
                ("direction", Some(json!(direction(*way)))),
                ("colorComponent", Some(json!(component))),
                ("duration", time.map(duration)),
            ]),
        ),
        ColorSwitch::StopLevelChange(component) => (
            "ColorSwitchCCStopLevelChange",
            fields([("colorComponent", Some(json!(component)))]),
        ),
    }
}

fn thermostat_mode(command: &ThermostatModes) -> (&'static str, Value) {
    let mode = |mode: &Mode| {
        let number = mode.mode.to_u8();
        let data = (number == 0x1F).then(|| json!(mode.manufacturer_data));
        fields([("mode", Some(json!(number))), ("manufacturerData", data)])
    };
    match command {
        ThermostatModes::Set(new) => ("ThermostatModeCCSet", mode(new)),
        ThermostatModes::Get => ("ThermostatModeCCGet", fields([])),
        ThermostatModes::Report(now) => ("ThermostatModeCCReport", mode(now)),
        ThermostatModes::SupportedGet => ("ThermostatModeCCSupportedGet", fields([])),
        ThermostatModes::SupportedReport(modes) => (
            "ThermostatModeCCSupportedReport",
            fields([("supportedModes", Some(json!(modes)))]),
        ),
    }
}

fn thermostat_setpoint(command: &ThermostatSetpoint) -> (&'static str, Value) {
    let temperature = |name, kind: u8, value: f64, scale: u8| {
        fields([
            (name, Some(json!(kind))),
            ("value", Some(json!(value))),
            ("scale", Some(json!(scale))),
        ])
    };
    match command {
        ThermostatSetpoint::Set {
            setpoint_type,
            value,
        } => (
            "ThermostatSetpointCCSet",
            temperature("setpointType", *setpoint_type, value.value(), value.scale()),
        ),
        ThermostatSetpoint::Get(kind) => (
            "ThermostatSetpointCCGet",
            fields([("setpointType", Some(json!(kind)))]),
        ),
        ThermostatSetpoint::Report {
            setpoint_type,
            value,
        } => (
            "ThermostatSetpointCCReport",
            temperature("type", *setpoint_type, value.value(), value.scale()),
        ),
        ThermostatSetpoint::ReportNone => {
            ("ThermostatSetpointCCReport", temperature("type", 0, 0.0, 0))
        }
        ThermostatSetpoint::SupportedGet => ("ThermostatSetpointCCSupportedGet", fields([])),
        ThermostatSetpoint::SupportedReport(kinds) => (
            "ThermostatSetpointCCSupportedReport",
            fields([("supportedSetpointTypes", Some(json!(kinds)))]),
        ),
        ThermostatSetpoint::CapabilitiesGet(kind) => (
            "ThermostatSetpointCCCapabilitiesGet",
            fields([("setpointType", Some(json!(kind)))]),
        ),
        ThermostatSetpoint::CapabilitiesReport {
            setpoint_type,
            least,
            most,
        } => (
            "ThermostatSetpointCCCapabilitiesReport",
            fields([
                ("type", Some(json!(setpoint_type))),
                ("minValue", Some(json!(least.value()))),
                ("minValueScale", Some(json!(least.scale()))),
                ("maxValue", Some(json!(most.value()))),
                ("maxValueScale", Some(json!(most.scale()))),
            ]),
        ),
    }
}

fn configuration(command: &Configuration) -> (&'static str, Value) {
    let size = |value: cave_home_zwave::command_class::Setting| {
        use cave_home_zwave::command_class::Setting::{Four, One, Two};
        match value {
            One(_) => 1,
            Two(_) => 2,
            Four(_) => 4,
        }
    };
    match command {
        Configuration::Set { parameter, value } => (
            "ConfigurationCCSet",
            fields([
                ("resetToDefault", Some(json!(value.is_none()))),
                ("parameter", Some(json!(parameter))),
                ("valueSize", value.map(|value| json!(size(value)))),
                ("value", value.map(|value| json!(value.value()))),
            ]),
        ),
        Configuration::Get(parameter) => (
            "ConfigurationCCGet",
            fields([("parameter", Some(json!(parameter)))]),
        ),
        Configuration::Report { parameter, value } => (
            "ConfigurationCCReport",
            fields([
                ("parameter", Some(json!(parameter))),
                ("valueSize", Some(json!(size(*value)))),
                ("value", Some(json!(value.value()))),
            ]),
        ),
    }
}

fn notification(command: &Notification) -> (&'static str, Value) {
    match command {
        Notification::EventSupportedGet(kind) => (
            "NotificationCCEventSupportedGet",
            fields([("notificationType", Some(json!(kind)))]),
        ),
        Notification::EventSupportedReport {
            notification_type,
            events,
        } => (
            "NotificationCCEventSupportedReport",
            fields([
                ("notificationType", Some(json!(notification_type))),
                ("supportedEvents", Some(json!(events))),
            ]),
        ),
        Notification::Get {
            alarm_type,
            notification_type,
            event,
        } => (
            "NotificationCCGet",
            fields([
                // The original keeps this one only from the oldest devices.
                (
                    "alarmType",
                    notification_type.is_none().then(|| json!(alarm_type)),
                ),
                ("notificationType", notification_type.map(Value::from)),
                ("notificationEvent", event.map(Value::from)),
            ]),
        ),
        Notification::Report {
            alarm_type,
            alarm_level,
            event,
        } => {
            let event = event.as_ref();
            let parameters = event
                .map(|event| &event.parameters)
                .filter(|parameters| !parameters.is_empty());
            (
                "NotificationCCReport",
                fields([
                    ("alarmType", Some(json!(alarm_type))),
                    ("alarmLevel", Some(json!(alarm_level))),
                    (
                        "notificationType",
                        event.map(|event| json!(event.notification_type)),
                    ),
                    ("notificationStatus", event.map(|event| json!(event.status))),
                    ("notificationEvent", event.map(|event| json!(event.event))),
                    ("eventParameters", parameters.map(|octets| json!(octets))),
                    (
                        "sequenceNumber",
                        event.and_then(|event| event.sequence).map(Value::from),
                    ),
                ]),
            )
        }
        Notification::Set {
            notification_type,
            on,
        } => (
            "NotificationCCSet",
            fields([
                ("notificationType", Some(json!(notification_type))),
                ("notificationStatus", Some(json!(on))),
            ]),
        ),
        Notification::SupportedGet => ("NotificationCCSupportedGet", fields([])),
        Notification::SupportedReport {
            has_alarm_types,
            types,
        } => (
            "NotificationCCSupportedReport",
            fields([
                ("supportsV1Alarm", Some(json!(has_alarm_types))),
                ("supportedNotificationTypes", Some(json!(types))),
            ]),
        ),
    }
}

fn battery(command: &Battery) -> (&'static str, Value) {
    match command {
        Battery::Get => ("BatteryCCGet", fields([])),
        Battery::Report { level, condition } => {
            let charging = condition.map(|condition| match condition.charging() {
                Charging::Discharging => 0,
                Charging::Charging => 1,
                Charging::Maintaining => 2,
                Charging::Reserved => 3,
            });
            let replace = condition.map(|condition| match condition.replace() {
                Replace::No => 0,
                Replace::Soon => 1,
                Replace::Now => 2,
            });
            let is = |what: fn(cave_home_zwave::command_class::Condition) -> bool| {
                condition.map(|condition| json!(what(condition)))
            };
            (
                "BatteryCCReport",
                fields([
                    ("level", Some(json!(level))),
                    ("chargingStatus", charging.map(Value::from)),
                    (
                        "rechargeable",
                        is(cave_home_zwave::command_class::Condition::rechargeable),
                    ),
                    (
                        "backup",
                        is(cave_home_zwave::command_class::Condition::backup),
                    ),
                    (
                        "overheating",
                        is(cave_home_zwave::command_class::Condition::overheating),
                    ),
                    (
                        "lowFluid",
                        is(cave_home_zwave::command_class::Condition::low_fluid),
                    ),
                    ("rechargeOrReplace", replace.map(Value::from)),
                    (
                        "disconnected",
                        is(cave_home_zwave::command_class::Condition::disconnected),
                    ),
                    (
                        "lowTemperatureStatus",
                        is(cave_home_zwave::command_class::Condition::low_temperature),
                    ),
                ]),
            )
        }
        Battery::HealthGet => ("BatteryCCHealthGet", fields([])),
        Battery::HealthReport {
            capacity,
            temperature,
        } => (
            "BatteryCCHealthReport",
            fields([
                ("maximumCapacity", capacity.map(Value::from)),
                (
                    "temperature",
                    temperature.map(|temperature| json!(temperature.value())),
                ),
                (
                    "temperatureScale",
                    temperature.map(|temperature| json!(temperature.scale())),
                ),
            ]),
        ),
    }
}
