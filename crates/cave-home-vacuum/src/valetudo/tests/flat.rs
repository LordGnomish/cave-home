// SPDX-License-Identifier: Apache-2.0
//! The robot of a family and the flat it cleans, as Valetudo describes them.
//! Nothing of it is taken from a robot that exists.

use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// The id of the robot that most tests have.
pub const ROBBIE: &str = "QuietRedOtter";

/// The rooms of the flat: their number, their name, and where they are, in
/// pixels of 5 cm: left, top, width and height.
pub const ROOMS: [(&str, &str, [u32; 4]); 4] = [
    ("16", "Kitchen", [100, 100, 60, 50]),
    ("17", "Çocuk odası", [162, 100, 70, 50]),
    ("18", "Bath", [100, 152, 40, 40]),
    ("19", "Hall", [142, 152, 90, 40]),
];

/// The answers of a robot, by their paths below `/api/v2/`.
pub type Answers = BTreeMap<String, Value>;

pub fn status(value: &str) -> Value {
    json!({"__class": "StatusStateAttribute", "metaData": {}, "value": value, "flag": "none"})
}

pub fn trouble(message: &str) -> Value {
    json!({
        "__class": "StatusStateAttribute", "metaData": {}, "value": "error", "flag": "none",
        "error": {
            "__class": "ValetudoRobotError", "subsystem": "motors", "message": message,
            "severity": {"kind": "transient", "level": "error"}, "vendorErrorCode": "5",
        },
    })
}

pub fn battery(level: u8, flag: &str) -> Value {
    json!({"__class": "BatteryStateAttribute", "metaData": {}, "level": level, "flag": flag})
}

pub fn preset(kind: &str, value: &str) -> Value {
    json!({
        "__class": "PresetSelectionStateAttribute", "metaData": {}, "type": kind, "value": value,
    })
}

/// The state of a robot that has everything, on its dock.
pub fn attributes() -> Vec<Value> {
    vec![
        status("docked"),
        battery(100, "charged"),
        preset("fan_speed", "medium"),
        preset("water_grade", "low"),
        preset("operation_mode", "vacuum"),
        json!({"__class": "AttachmentStateAttribute", "type": "mop", "attached": true}),
        json!({"__class": "AttachmentStateAttribute", "type": "watertank", "attached": false}),
        json!({"__class": "DockStatusStateAttribute", "value": "idle"}),
        json!({"__class": "DockComponentStateAttribute", "type": "dustbag", "value": "ok"}),
        json!({"__class": "DockComponentStateAttribute", "type": "water_tank_clean", "value": "unknown"}),
    ]
}

/// `list` with `new` in the place of what is of the same kind.
pub fn with(list: &[Value], new: Value) -> Vec<Value> {
    let is_other = |one: &&Value| one["__class"] != new["__class"] || one["type"] != new["type"];
    let mut list: Vec<Value> = list.iter().filter(is_other).cloned().collect();
    list.push(new);
    list
}

/// A layer of a map that fills the rectangle at `[left, top, width, height]`.
pub fn layer(kind: &str, about: &Value, [x, y, width, height]: [u32; 4]) -> Value {
    let rows = (y..y + height).flat_map(|y| [x, y, width]);
    json!({
        "__class": "MapLayer", "type": kind, "metaData": about, "pixels": [],
        "compressedPixels": rows.collect::<Vec<u32>>(),
    })
}

pub fn room(id: &str, name: &str, place: [u32; 4]) -> Value {
    layer(
        "segment",
        &json!({"segmentId": id, "name": name, "active": false}),
        place,
    )
}

/// The map with these `layers`, and the robot on its dock in the hall.
pub fn map_of(layers: &[Value]) -> Value {
    json!({
        "__class": "ValetudoMap", "metaData": {"version": 2, "nonce": "one"},
        "size": {"x": 5120, "y": 5120}, "pixelSize": 5, "layers": layers,
        "entities": [
            {"__class": "PathMapEntity", "type": "path", "points": [800, 850, 600, 850, 600, 600]},
            {"__class": "PointMapEntity", "type": "robot_position", "points": [600, 600],
             "metaData": {"angle": 90}},
            {"__class": "PointMapEntity", "type": "charger_location", "points": [800, 850]},
        ],
    })
}

/// The map of the flat.
pub fn map() -> Value {
    let mut layers: Vec<Value> = ROOMS
        .iter()
        .map(|(id, name, place)| room(id, name, *place))
        .collect();
    layers.push(layer("wall", &json!({}), [100, 150, 132, 2]));
    layers.push(layer("floor", &json!({}), [232, 160, 6, 10]));
    map_of(&layers)
}

/// A house with thirty rooms, six in a row.
pub fn large_map() -> Value {
    let rooms = (0..30).map(|number| {
        let (column, row) = (number % 6, number / 6);
        let place = [100 + column * 102, 100 + row * 82, 100, 80];
        room(
            &(number + 1).to_string(),
            &format!("Room {}", number + 1),
            place,
        )
    });
    map_of(&rooms.collect::<Vec<_>>())
}

/// What `MapSegmentationCapability` says about a map.
pub fn rooms_of(map: &Value) -> Value {
    let layers = map["layers"].as_array().cloned().unwrap_or_default();
    let rooms = layers.iter().filter(|layer| layer["type"] == "segment");
    let rooms = rooms.map(|layer| {
        let about = &layer["metaData"];
        json!({"__class": "ValetudoMapSegment", "id": about["segmentId"], "name": about["name"]})
    });
    Value::Array(rooms.collect())
}

pub fn capability(name: &str) -> String {
    format!("robot/capabilities/{name}")
}

fn consumable(kind: &str, which: &str, value: u32, unit: &str) -> Value {
    json!({
        "__class": "ValetudoConsumable", "type": kind, "subType": which,
        "remaining": {"value": value, "unit": unit},
    })
}

/// How much its parts have left.
pub fn consumables(main_brush: u32) -> Value {
    json!([
        consumable("brush", "main", main_brush, "minutes"),
        consumable("filter", "main", 93, "percent"),
    ])
}

/// Who a robot is: this much every one of them answers.
pub fn someone(id: &str, model: &str) -> Answers {
    let answers = [
        (
            "valetudo",
            json!({"embedded": true, "systemId": id, "welcomeDialogDismissed": true}),
        ),
        (
            "valetudo/version",
            json!({"release": "2026.12.0", "commit": "abc"}),
        ),
        (
            "valetudo/config/customizations",
            json!({"friendlyName": ""}),
        ),
        (
            "valetudo/config/interfaces/mqtt",
            json!({
                "enabled": false, "identity": {"identifier": ""},
                "customizations": {"topicPrefix": "", "provideMapData": true},
            }),
        ),
        (
            "robot",
            json!({
                "manufacturer": "Example", "modelName": model,
                "modelDetails": {"supportedAttachments": [], "supportedDockComponents": []},
                "implementation": "ExampleValetudoRobot",
            }),
        ),
        ("robot/capabilities", json!(["BasicControlCapability"])),
        (
            "robot/state/attributes",
            json!([status("docked"), battery(80, "charging")]),
        ),
        ("robot/state/map", map()),
        ("events", json!([])),
    ];
    answers
        .into_iter()
        .map(|(path, answer)| (path.to_owned(), answer))
        .collect()
}

/// Robbie, who can do everything.
pub fn robbie() -> Answers {
    let mut answers = someone(ROBBIE, "X1");
    let mut say = |path: &str, answer: Value| drop(answers.insert(path.to_owned(), answer));
    say(
        "valetudo/config/customizations",
        json!({"friendlyName": "Robbie"}),
    );
    say(
        "robot",
        json!({
            "manufacturer": "Example", "modelName": "X1", "implementation": "X",
            "modelDetails": {
                "supportedAttachments": ["watertank", "mop"],
                "supportedDockComponents": ["dustbag", "water_tank_clean"],
            },
        }),
    );
    say(
        "robot/capabilities",
        json!([
            "BasicControlCapability",
            "LocateCapability",
            "FanSpeedControlCapability",
            "WaterUsageControlCapability",
            "OperationModeControlCapability",
            "MapSegmentationCapability",
            "ZoneCleaningCapability",
            "GoToLocationCapability",
            "ConsumableMonitoringCapability",
            "CurrentStatisticsCapability",
            "DoNotDisturbCapability",
            "CarpetModeControlCapability",
            "AutoEmptyDockManualTriggerCapability",
            "MopDockCleanManualTriggerCapability",
            "MopDockDryManualTriggerCapability",
            "QuirksCapability",
            "KeyLockCapability",
        ]),
    );
    say("robot/state/attributes", json!(attributes()));
    let of = |name: &str, below: &str| format!("{}{below}", capability(name));
    say(
        &of("FanSpeedControlCapability", "/presets"),
        json!(["low", "medium", "max"]),
    );
    say(
        &of("WaterUsageControlCapability", "/presets"),
        json!(["low", "high"]),
    );
    say(
        &of("OperationModeControlCapability", "/presets"),
        json!(["vacuum", "mop", "vacuum_and_mop"]),
    );
    say(
        &of("MapSegmentationCapability", "/properties"),
        json!({"iterationCount": {"min": 1, "max": 3}, "customOrderSupport": true}),
    );
    say(&of("MapSegmentationCapability", ""), rooms_of(&map()));
    say(
        &of("ConsumableMonitoringCapability", "/properties"),
        json!({"availableConsumables": [
            {"type": "brush", "subType": "main", "unit": "minutes", "maxValue": 18000},
            {"type": "filter", "subType": "main", "unit": "percent", "maxValue": 100},
        ]}),
    );
    say(&of("ConsumableMonitoringCapability", ""), consumables(9000));
    say(
        &of("CurrentStatisticsCapability", "/properties"),
        json!({"availableStatistics": ["time", "area"]}),
    );
    say(
        &of("CurrentStatisticsCapability", ""),
        json!([
            {"__class": "ValetudoDataPoint", "type": "time", "value": 1500},
            {"__class": "ValetudoDataPoint", "type": "area", "value": 184_000},
        ]),
    );
    say(
        &of("DoNotDisturbCapability", ""),
        json!({
            "enabled": true, "start": {"hour": 19, "minute": 0}, "end": {"hour": 5, "minute": 30},
            "metaData": {},
        }),
    );
    say(
        &of("CarpetModeControlCapability", ""),
        json!({"enabled": false}),
    );
    answers
}

/// What Robbie says on a broker, by the topics below his own
/// (`backend/lib/mqtt`), without the map.
pub fn robbie_on_a_broker() -> BTreeMap<String, String> {
    let rooms: Map<String, Value> = ROOMS
        .iter()
        .map(|(id, name, _)| ((*id).to_owned(), json!(name)))
        .collect();
    let none = json!({
        "severity": {"kind": "none", "level": "none"}, "subsystem": "none", "message": "",
    });
    let topics = [
        ("$homie", "4.0.0"),
        ("$implementation", "Valetudo"),
        ("$name", "Robbie"),
        (
            "$nodes",
            "MapData,ValetudoEvents,BasicControlCapability,LocateCapability,\
             FanSpeedControlCapability,MapSegmentationCapability,ZoneCleaningCapability,\
             GoToLocationCapability,ConsumableMonitoringCapability,CurrentStatisticsCapability,\
             CarpetModeControlCapability,AutoEmptyDockManualTriggerCapability,\
             WifiConfigurationCapability,StatusStateAttribute,BatteryStateAttribute,\
             AttachmentStateAttribute,DockStatusStateAttribute,DockComponentStateAttribute",
        ),
        (
            "StatusStateAttribute/$properties",
            "status,flag,error_description,error",
        ),
        ("StatusStateAttribute/status", "docked"),
        ("StatusStateAttribute/flag", "none"),
        ("StatusStateAttribute/error", &none.to_string()),
        ("BatteryStateAttribute/level", "100"),
        ("BatteryStateAttribute/status", "charged"),
        ("AttachmentStateAttribute/$properties", "watertank,mop"),
        ("AttachmentStateAttribute/mop", "true"),
        ("AttachmentStateAttribute/watertank", "false"),
        ("DockStatusStateAttribute/status", "idle"),
        ("DockComponentStateAttribute/$properties", "dustbag"),
        ("DockComponentStateAttribute/dustbag", "ok"),
        ("FanSpeedControlCapability/preset", "medium"),
        ("FanSpeedControlCapability/preset/$format", "low,medium,max"),
        (
            "ConsumableMonitoringCapability/$properties",
            "brush-main,brush-main/reset,filter-main,filter-main/reset",
        ),
        ("ConsumableMonitoringCapability/brush-main", "540000"),
        ("ConsumableMonitoringCapability/filter-main", "93"),
        ("ConsumableMonitoringCapability/filter-main/$unit", "%"),
        ("CurrentStatisticsCapability/$properties", "time,area"),
        ("CurrentStatisticsCapability/time", "1500"),
        ("CurrentStatisticsCapability/area", "184000"),
        ("CarpetModeControlCapability/enabled", "OFF"),
        ("MapData/segments", &json!(rooms).to_string()),
        ("ValetudoEvents/valetudo_events", "{}"),
        ("$state", "ready"),
    ];
    topics
        .into_iter()
        .map(|(topic, payload)| (topic.to_owned(), payload.to_owned()))
        .collect()
}
