// SPDX-License-Identifier: Apache-2.0
//! The invented house: two floors, thirty devices of every kind.

use serde_json::{Map, Value, json};

pub const UUID: &str = "00000000-0000-0000-0000-000000000000";

/// The numbers of a floor and a room.
pub const KITCHEN: (&str, &str) = ("01", "01");
pub const LIVING_ROOM: (&str, &str) = ("01", "02");
pub const HALL: (&str, &str) = ("01", "03");
pub const GARDEN: (&str, &str) = ("01", "04");
pub const BEDROOM: (&str, &str) = ("02", "01");
pub const BATH: (&str, &str) = ("02", "02");
pub const LANDING: (&str, &str) = ("02", "03");

/// The serial of the device with this number.
pub fn serial(number: u32) -> String {
    format!("ABB7F5{number:06}")
}

type Points<'a> = &'a [(u32, &'a str)];

/// A channel: its function, name, place, and its datapoints as pairs of
/// meaning and value.
pub fn channel(
    function: &str,
    name: &str,
    (floor, room): (&str, &str),
    inputs: Points<'_>,
    outputs: Points<'_>,
) -> Value {
    let points = |points: Points<'_>, prefix: &str| {
        let points = points.iter().enumerate().map(|(number, (pairing, value))| {
            let point = json!({ "pairingID": pairing, "value": value });
            (format!("{prefix}{number:04x}"), point)
        });
        points.collect::<Map<_, _>>()
    };
    json!({
        "displayName": name, "functionID": function, "floor": floor, "room": room,
        "inputs": points(inputs, "idp"), "outputs": points(outputs, "odp"), "parameters": {},
    })
}

/// A device with these channels, in the place of the first one.
pub fn device(name: &str, channels: Vec<Value>) -> Value {
    let (floor, room) = (channels[0]["floor"].clone(), channels[0]["room"].clone());
    let channels = channels.into_iter().enumerate();
    let channels: Map<_, _> = channels
        .map(|(number, channel)| (format!("ch{number:04x}"), channel))
        .collect();
    json!({
        "displayName": name, "deviceId": "900A", "floor": floor, "room": room,
        "interface": "TP", "unresponsive": false, "channels": channels,
    })
}

/// A device that is one thing.
fn one(channel: Value) -> Value {
    let name = channel["displayName"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    device(&name, vec![channel])
}

const ON_OFF: Points<'static> = &[(1, "0")];
const DIM: Points<'static> = &[(1, "0"), (16, "0"), (17, "0")];
const MOVE: Points<'static> = &[(32, "0"), (33, "0"), (35, "0")];
const MOVE_AND_TURN: Points<'static> = &[(32, "0"), (33, "0"), (35, "0"), (36, "0")];
const HEAT: Points<'static> = &[(320, ""), (66, ""), (58, "")];

pub fn switch(function: &str, name: &str, place: (&str, &str), on: &str) -> Value {
    channel(function, name, place, ON_OFF, &[(256, on), (257, "0")])
}

pub fn dimmer(function: &str, name: &str, place: (&str, &str), on: &str, part: &str) -> Value {
    channel(function, name, place, DIM, &[(256, on), (272, part)])
}

pub fn blind(function: &str, name: &str, place: (&str, &str), closed: &str) -> Value {
    channel(function, name, place, MOVE, &[(288, "0"), (289, closed)])
}

fn thermostat(function: &str, name: &str, place: (&str, &str), says: Points<'_>) -> Value {
    channel(function, name, place, HEAT, says)
}

fn lamps_and_blinds() -> Vec<Value> {
    vec![
        one(dimmer("0012", "Kitchen ceiling", KITCHEN, "1", "80")),
        device(
            "Unit in the cellar",
            vec![
                switch("0007", "Coffee machine", KITCHEN, "0"),
                switch("0007", "Hall light", HALL, "1"),
                switch("0007", "Garden pump", GARDEN, "0"),
                {
                    // Nothing is connected to the last one.
                    let mut spare = switch("0007", "Ⓐ", KITCHEN, "0");
                    spare["floor"] = Value::Null;
                    spare["room"] = Value::Null;
                    spare
                },
            ],
        ),
        one({
            let outputs = [(256, "1"), (272, "40"), (280, "25")];
            let inputs = [(1, "0"), (17, "0"), (22, "0")];
            let mut lamp = channel("0040", "Reading lamp", LIVING_ROOM, &inputs, &outputs);
            lamp["parameters"] = json!({ "par00f5": "6000", "par00f6": "2000" });
            lamp
        }),
        one({
            let outputs = [(288, "0"), (289, "30"), (290, "100")];
            channel("0009", "Kitchen blind", KITCHEN, MOVE_AND_TURN, &outputs)
        }),
        one(blind("0061", "Bedroom shutter", BEDROOM, "100")),
        one(blind("0063", "Terrace awning", GARDEN, "0")),
        one(blind("0062", "Roof window", LANDING, "0")),
    ]
}

fn heating_and_sensors() -> Vec<Value> {
    vec![
        one(thermostat(
            "0023",
            "Living room heating",
            LIVING_ROOM,
            &[
                (51, "21.5"),
                (54, "33"),
                (304, "20.98"),
                (48, "35"),
                (50, "0"),
                (56, "1"),
            ],
        )),
        one(thermostat(
            "000a",
            "Bedroom heating",
            BEDROOM,
            &[
                (51, "17.5"),
                (54, "68"),
                (304, "18.2"),
                (48, "0"),
                (50, "0"),
                (56, "1"),
            ],
        )),
        one(thermostat(
            "003e",
            "Bath radiator",
            BATH,
            &[
                (51, "23"),
                (54, "33"),
                (304, "22"),
                (56, "0"),
                (331, "0"),
                (333, "0"),
            ],
        )),
        one(channel(
            "0011",
            "Hall sensor",
            HALL,
            &[],
            &[(6, "0"), (1027, "120.5")],
        )),
        one(channel("1090", "Landing sensor", LANDING, &[], &[(6, "0")])),
        one(channel(
            "000f",
            "Kitchen window",
            KITCHEN,
            &[],
            &[(53, "0")],
        )),
        one(channel(
            "0064",
            "Bath window",
            BATH,
            &[],
            &[(53, "1"), (41, "33")],
        )),
        device(
            "Weather station",
            vec![
                channel("0041", "Sun", GARDEN, &[], &[(1026, "0"), (1027, "5400")]),
                channel("0042", "Rain", GARDEN, &[], &[(39, "0"), (1029, "0")]),
                channel("0043", "Outside", GARDEN, &[], &[(38, "0"), (1024, "4.5")]),
                channel(
                    "0044",
                    "Terrace",
                    GARDEN,
                    &[],
                    &[(37, "0"), (1025, "2"), (1028, "3.2")],
                ),
            ],
        ),
    ]
}

fn doors_and_walls() -> Vec<Value> {
    vec![
        one(channel(
            "001a",
            "Front door",
            HALL,
            &[(2, "0")],
            &[(256, "0")],
        )),
        one(channel("001f", "Door bell", HALL, &[], &[(2, "0")])),
        one(channel("0045", "Stairs light", LANDING, &[(2, "0")], &[])),
        device(
            "Switch by the sink",
            vec![
                channel("0000", "Sink left", KITCHEN, &[(256, "0")], &[(1, "0")]),
                channel(
                    "0001",
                    "Sink right",
                    KITCHEN,
                    &[(256, "0")],
                    &[(1, "0"), (16, "0")],
                ),
            ],
        ),
        one(channel(
            "0003",
            "Bed",
            BEDROOM,
            &[],
            &[(32, "0"), (33, "0")],
        )),
        one(channel(
            "0004",
            "Cellar stairs",
            HALL,
            &[(2, "0")],
            &[(2, "0")],
        )),
        one(channel(
            "007d",
            "Landing smoke detector",
            LANDING,
            &[],
            &[(707, "0")],
        )),
        one(channel("007e", "Boiler", KITCHEN, &[], &[(708, "0")])),
        one(channel("4800", "Good night", BEDROOM, &[(4, "0")], &[])),
        one(switch("00f0", "Bath fan", BATH, "0")),
        one(dimmer("1810", "Bedroom ceiling", BEDROOM, "0", "0")),
        one(blind("1821", "Living room shutter", LIVING_ROOM, "0")),
        one(channel("1000", "Landing switch", LANDING, &[], &[(1, "1")])),
        one(dimmer("0012", "Çalışma lambası 💡", LANDING, "0", "0")),
        one(channel("7777", "Something new", HALL, &[], &[(9999, "1")])),
    ]
}

/// Everything the access point knows.
pub fn house() -> Value {
    let devices = [lamps_and_blinds(), heating_and_sensors(), doors_and_walls()].concat();
    let devices: Map<_, _> = (1..).map(serial).zip(devices).collect();
    json!({
        UUID: {
            "sysapName": "Example house",
            "floorplan": { "floors": {
                "01": { "name": "Ground floor", "rooms": {
                    "01": { "name": "Kitchen" }, "02": { "name": "Living room" },
                    "03": { "name": "Hall" }, "04": { "name": "Garden" },
                } },
                "02": { "name": "Upstairs", "rooms": {
                    "01": { "name": "Bedroom" }, "02": { "name": "Bath" },
                    "03": { "name": "Hall" },
                } },
            } },
            "devices": devices,
            "users": {},
        }
    })
}
