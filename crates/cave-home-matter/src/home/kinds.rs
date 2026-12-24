// SPDX-License-Identifier: Apache-2.0
//! Which entities a device has, in the words of Home Assistant
//! (`components/matter/*.py`, `DISCOVERY_SCHEMAS`).
//!
//! An endpoint says of which kind it is and which attributes it has. The list
//! is gone through from the beginning, and an attribute that has become an
//! entity does not become another one, except where it says so. The numbers of
//! the kinds are those of the Matter device library, the others those of the
//! application clusters.

use super::closures::{CLOSURE, HAS_POSITION};
use super::picture::{BASIC, BRIDGED, FEATURES, Picture};
use super::tell::Way;
use super::words::{self, Part};
use crate::tlv::Value;

pub const ON_OFF_LIGHT: u32 = 0x0100;
const LIGHTS: &[u32] = &[
    0x010C,
    0x0101,
    0x010B,
    0x0110,
    0x010D,
    ON_OFF_LIGHT,
    0x0104,
    0x0105,
];
pub const PLUG: u32 = 0x010A;
const FAN: u32 = 0x2B;
const SPEAKER: u32 = 0x22;
/// Appliances that do something else and can be switched on and off.
const APPLIANCES: &[u32] = &[
    0x2D, 0x28, 0x23, 0x77, 0x78, 0x75, 0x7A, 0x7C, 0x73, 0x7B, 0x0303, 0x0304, 0x70, 0x74, 0x72,
];
const THERMOSTAT: u32 = 0x0301;
const ROOM_AIR_CONDITIONER: u32 = 0x72;
const GENERIC_SWITCH: u32 = 0x0F;
const CONTACT: u32 = 0x15;
const LEAK: u32 = 0x43;
const FREEZE: u32 = 0x41;
const RAIN: u32 = 0x44;

/// How the value of a sensor becomes the state of an entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measure {
    /// Divided by this, with a point.
    Over(i32),
    /// In thousandths of what is shown, with at most as many digits behind the
    /// point as that gives: 3 or 6.
    Thousandths(usize),
    /// The same for the first number in a structure.
    FirstThousandths(usize),
    /// Half of it, without what is behind the point.
    Half,
    /// The brightness of a place, which devices say as a logarithm.
    Lux,
    /// As it is.
    Plain,
    /// As it is, and without a point.
    Whole,
}

/// When a sensor for something that is so or not is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    True,
    False,
    /// The first bit is set.
    FirstBit,
    /// It is not zero.
    NotZero,
    /// The door of a lock is not closed.
    DoorOpen,
}

/// What an entity shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shows {
    Light,
    Switch,
    Cover,
    Closure,
    Lock,
    Climate,
    Button,
    Binary(When),
    Sensor {
        measure: Measure,
        unit: &'static str,
        /// Whether it only ever grows.
        is_total: bool,
    },
}

/// One line of the list: what an endpoint has to have to have this entity.
#[derive(Debug, Clone, Copy)]
pub struct Kind {
    /// What Home Assistant calls it in the unique id.
    pub key: &'static str,
    pub domain: &'static str,
    /// The attribute it is about: the cluster and the number.
    pub about: (u32, u32),
    /// Others that have to be there.
    also: &'static [(u32, u32)],
    only: &'static [u32],
    never: &'static [u32],
    /// A feature its cluster has to have.
    feature: u32,
    /// Whether the attributes can become another entity as well.
    is_shared: bool,
    /// Whether it is there also when nothing is known about its value.
    pub is_there_empty: bool,
    pub class: Option<&'static str>,
    pub shows: Shows,
    /// Its name behind that of the device, and whether it has that name also
    /// when it is the only one of its kind.
    pub part: Part,
    pub is_always_named: bool,
}

const BASE: Kind = Kind {
    key: "",
    domain: "",
    about: (0, 0),
    also: &[],
    only: &[],
    never: &[],
    feature: 0,
    is_shared: false,
    is_there_empty: false,
    class: None,
    shows: Shows::Lock,
    part: words::LIGHT,
    is_always_named: true,
};

const fn binary(
    key: &'static str,
    about: (u32, u32),
    class: &'static str,
    when: When,
    part: Part,
) -> Kind {
    Kind {
        key,
        domain: "binary_sensor",
        about,
        class: Some(class),
        shows: Shows::Binary(when),
        part,
        ..BASE
    }
}

const fn sensor(
    key: &'static str,
    about: (u32, u32),
    (class, unit): (&'static str, &'static str),
    measure: Measure,
    part: Part,
) -> Kind {
    Kind {
        key,
        domain: "sensor",
        about,
        class: Some(class),
        shows: Shows::Sensor {
            measure,
            unit,
            is_total: false,
        },
        part,
        ..BASE
    }
}

const fn electric(kind: Kind) -> Kind {
    Kind {
        is_there_empty: true,
        ..kind
    }
}

const fn energy(key: &'static str, attribute: u32, part: Part) -> Kind {
    Kind {
        shows: Shows::Sensor {
            measure: Measure::FirstThousandths(6),
            unit: "kWh",
            is_total: true,
        },
        is_there_empty: true,
        ..sensor(
            key,
            (0x91, attribute),
            ("energy", "kWh"),
            Measure::FirstThousandths(6),
            part,
        )
    }
}

const fn switch(key: &'static str) -> Kind {
    Kind {
        key,
        domain: "switch",
        about: (0x06, 0),
        class: Some("outlet"),
        shows: Shows::Switch,
        part: words::SWITCH,
        is_always_named: false,
        ..BASE
    }
}

const fn light(key: &'static str) -> Kind {
    Kind {
        key,
        domain: "light",
        about: (0x06, 0),
        shows: Shows::Light,
        part: words::LIGHT,
        is_always_named: false,
        ..BASE
    }
}

const MICROGRAMS: &str = "μg/m³";

/// The list, in the order of Home Assistant: by domain, and as there inside
/// each.
pub const KINDS: &[Kind] = &[
    binary(
        "OccupancySensor",
        (0x406, 0),
        "occupancy",
        When::FirstBit,
        words::OCCUPANCY,
    ),
    binary(
        "ThermostatOccupancySensor",
        (0x201, 2),
        "occupancy",
        When::FirstBit,
        words::OCCUPANCY,
    ),
    binary(
        "BatteryChargeLevel",
        (0x2F, 14),
        "battery",
        When::NotZero,
        words::BATTERY,
    ),
    Kind {
        only: &[CONTACT],
        is_always_named: false,
        ..binary("ContactSensor", (0x45, 0), "door", When::False, words::DOOR)
    },
    Kind {
        only: &[LEAK],
        ..binary(
            "WaterLeakDetector",
            (0x45, 0),
            "moisture",
            When::True,
            words::LEAK,
        )
    },
    Kind {
        only: &[FREEZE],
        ..binary(
            "WaterFreezeDetector",
            (0x45, 0),
            "cold",
            When::True,
            words::FREEZE,
        )
    },
    Kind {
        only: &[RAIN],
        ..binary("RainSensor", (0x45, 0), "moisture", When::True, words::RAIN)
    },
    Kind {
        feature: 0x20,
        ..binary(
            "LockDoorStateSensor",
            (0x101, 3),
            "door",
            When::DoorOpen,
            words::DOOR,
        )
    },
    binary(
        "SmokeCoAlarmSmokeStateSensor",
        (0x5C, 1),
        "smoke",
        When::NotZero,
        words::SMOKE,
    ),
    binary(
        "SmokeCoAlarmCOStateSensor",
        (0x5C, 2),
        "carbon_monoxide",
        When::NotZero,
        words::CARBON_MONOXIDE,
    ),
    Kind {
        key: "MatterThermostat",
        domain: "climate",
        about: (0x201, 0),
        only: &[THERMOSTAT, ROOM_AIR_CONDITIONER],
        is_shared: true,
        is_there_empty: true,
        shows: Shows::Climate,
        part: words::THERMOSTAT,
        is_always_named: false,
        ..BASE
    },
    Kind {
        key: "MatterCover",
        domain: "cover",
        about: (0x102, 10),
        also: &[(0x102, 0)],
        shows: Shows::Cover,
        part: words::COVER,
        is_always_named: false,
        ..BASE
    },
    Kind {
        key: "MatterClosure",
        domain: "cover",
        about: (CLOSURE, 3),
        feature: HAS_POSITION,
        is_there_empty: true,
        shows: Shows::Closure,
        part: words::COVER,
        is_always_named: false,
        ..BASE
    },
    Kind {
        key: "GenericSwitch",
        domain: "event",
        about: (0x3B, 1),
        also: &[(0x3B, FEATURES)],
        only: &[GENERIC_SWITCH],
        is_shared: true,
        class: Some("button"),
        shows: Shows::Button,
        part: words::BUTTON,
        ..BASE
    },
    Kind {
        only: LIGHTS,
        ..light("MatterLight")
    },
    // Lamps that do not say that they are one.
    Kind {
        also: &[(0x300, 0), (0x300, 1)],
        ..light("MatterHSColorLightFallback")
    },
    Kind {
        also: &[(0x300, 3), (0x300, 4)],
        ..light("MatterXYColorLightFallback")
    },
    Kind {
        also: &[(0x08, 0), (0x300, 7)],
        ..light("MatterColorTemperatureLightFallback")
    },
    Kind {
        key: "MatterLock",
        domain: "lock",
        about: (0x101, 0),
        shows: Shows::Lock,
        part: words::LOCK,
        is_always_named: false,
        ..BASE
    },
    sensor(
        "TemperatureSensor",
        (0x402, 0),
        ("temperature", "°C"),
        Measure::Over(100),
        words::TEMPERATURE,
    ),
    sensor(
        "PressureSensor",
        (0x403, 0),
        ("pressure", "kPa"),
        Measure::Over(10),
        words::PRESSURE,
    ),
    Kind {
        class: None,
        is_there_empty: true,
        ..sensor(
            "FlowSensor",
            (0x404, 0),
            ("", "m³/h"),
            Measure::Over(10),
            words::FLOW,
        )
    },
    sensor(
        "HumiditySensor",
        (0x405, 0),
        ("humidity", "%"),
        Measure::Over(100),
        words::HUMIDITY,
    ),
    sensor(
        "SoilMoistureSensor",
        (0x430, 1),
        ("moisture", "%"),
        Measure::Whole,
        words::SOIL_MOISTURE,
    ),
    sensor(
        "LightSensor",
        (0x400, 0),
        ("illuminance", "lx"),
        Measure::Lux,
        words::ILLUMINANCE,
    ),
    sensor(
        "PowerSource",
        (0x2F, 12),
        ("battery", "%"),
        Measure::Half,
        words::BATTERY,
    ),
    sensor(
        "PowerSourceBatVoltage",
        (0x2F, 11),
        ("voltage", "V"),
        Measure::Thousandths(3),
        words::BATTERY_VOLTAGE,
    ),
    sensor(
        "CarbonDioxideSensor",
        (0x40D, 0),
        ("carbon_dioxide", "ppm"),
        Measure::Plain,
        words::CARBON_DIOXIDE,
    ),
    sensor(
        "PM1Sensor",
        (0x42C, 0),
        ("pm1", MICROGRAMS),
        Measure::Plain,
        words::PM1,
    ),
    sensor(
        "PM25Sensor",
        (0x42A, 0),
        ("pm25", MICROGRAMS),
        Measure::Plain,
        words::PM25,
    ),
    sensor(
        "PM10Sensor",
        (0x42D, 0),
        ("pm10", MICROGRAMS),
        Measure::Plain,
        words::PM10,
    ),
    sensor(
        "CarbonMonoxideSensor",
        (0x40C, 0),
        ("carbon_monoxide", "ppm"),
        Measure::Plain,
        words::CARBON_MONOXIDE,
    ),
    sensor(
        "ElectricalPowerMeasurementWatt",
        (0x90, 8),
        ("power", "W"),
        Measure::Thousandths(3),
        words::POWER,
    ),
    electric(sensor(
        "ElectricalPowerMeasurementVoltage",
        (0x90, 4),
        ("voltage", "V"),
        Measure::Thousandths(3),
        words::VOLTAGE,
    )),
    electric(sensor(
        "ElectricalPowerMeasurementActiveCurrent",
        (0x90, 5),
        ("current", "A"),
        Measure::Thousandths(3),
        words::CURRENT,
    )),
    electric(sensor(
        "ElectricalPowerMeasurementFrequency",
        (0x90, 14),
        ("frequency", "Hz"),
        Measure::Thousandths(3),
        words::FREQUENCY,
    )),
    electric(sensor(
        "ElectricalPowerMeasurementPowerFactor",
        (0x90, 17),
        ("power_factor", "%"),
        Measure::Over(100),
        words::POWER_FACTOR,
    )),
    energy(
        "ElectricalEnergyMeasurementCumulativeEnergyImported",
        1,
        words::ENERGY,
    ),
    energy(
        "ElectricalEnergyMeasurementCumulativeEnergyExported",
        2,
        words::ENERGY_EXPORTED,
    ),
    Kind {
        only: &[THERMOSTAT],
        is_shared: true,
        ..sensor(
            "ThermostatLocalTemperature",
            (0x201, 0),
            ("temperature", "°C"),
            Measure::Over(100),
            words::TEMPERATURE,
        )
    },
    Kind {
        only: &[PLUG],
        ..switch("MatterPlug")
    },
    Kind {
        only: APPLIANCES,
        class: Some("switch"),
        part: words::POWER_SWITCH,
        is_always_named: true,
        ..switch("MatterPowerToggle")
    },
    Kind {
        never: &[FAN, SPEAKER],
        ..switch("MatterSwitch")
    },
];

/// The maker of the Hue motion sensors, which are for movement and not for
/// people who sit still.
const HUE: u16 = 4107;
/// A sensor for the air of IKEA that can switch off its light.
const AIR_WITH_DISPLAY: (u16, u16) = (4476, 12289);

impl Kind {
    /// Whether `endpoint` has this entity.
    fn fits(&self, picture: &Picture, endpoint: u16, kinds: &[u32]) -> bool {
        let has = |(cluster, attribute): &(u32, u32)| {
            picture.get(endpoint, *cluster, *attribute).is_some()
        };
        let features = picture.number(endpoint, self.about.0, FEATURES);
        let is_one_of = |list: &[u32]| kinds.iter().any(|kind| list.contains(kind));
        has(&self.about)
            && self.also.iter().all(has)
            && (self.only.is_empty() || is_one_of(self.only))
            && !is_one_of(self.never)
            && features.unwrap_or(0_u32) & self.feature == self.feature
    }

    /// Whether the device has said nothing yet about the value.
    pub fn is_empty(&self, picture: &Picture, endpoint: u16) -> bool {
        let (cluster, attribute) = self.about;
        !self.is_there_empty
            && matches!(
                picture.get(endpoint, cluster, attribute),
                None | Some(Value::Null)
            )
    }

    pub const fn way(&self) -> Option<Way> {
        match self.shows {
            Shows::Light => Some(Way::Light),
            Shows::Switch => Some(Way::Switch),
            Shows::Cover => Some(Way::Cover),
            Shows::Closure => Some(Way::Closure),
            Shows::Lock => Some(Way::Lock),
            Shows::Climate => Some(Way::Climate),
            Shows::Button | Shows::Binary(_) | Shows::Sensor { .. } => None,
        }
    }
}

/// The entities of `endpoint`.
pub fn entities(picture: &Picture, endpoint: u16) -> Vec<Kind> {
    let kinds = picture.kinds(endpoint);
    let mut taken = Vec::new();
    let mut found = Vec::new();
    for kind in KINDS {
        let mut attributes = std::iter::once(kind.about).chain(kind.also.iter().copied());
        if attributes.any(|one| taken.contains(&one)) || !kind.fits(picture, endpoint, &kinds) {
            continue;
        }
        if !kind.is_shared {
            taken.push(kind.about);
            taken.extend(kind.also);
        }
        found.push(adjusted(*kind, picture, endpoint));
    }
    found
}

fn adjusted(kind: Kind, picture: &Picture, endpoint: u16) -> Kind {
    let maker = picture.number(0, BASIC, 2);
    let is_hue = maker == Some(HUE) || picture.number(endpoint, BRIDGED, 2) == Some(HUE);
    let name = picture
        .line(endpoint, BRIDGED, 3)
        .or_else(|| picture.line(0, BASIC, 3));
    if kind.key == "OccupancySensor" && is_hue && name.as_deref() == Some("Hue motion sensor") {
        return Kind {
            key: "HueMotionSensor",
            class: Some("motion"),
            part: words::MOTION,
            ..kind
        };
    }
    if kind.key == "MatterSwitch"
        && maker.zip(picture.number(0, BASIC, 4)) == Some(AIR_WITH_DISPLAY)
    {
        return Kind {
            class: None,
            part: words::DISPLAY,
            is_always_named: true,
            ..kind
        };
    }
    if let ("CarbonMonoxideSensor", Shows::Sensor { measure, unit, .. }) = (kind.key, kind.shows) {
        // It says in which unit it counts. Of the others Home Assistant takes
        // only one.
        let unit = match picture.number(endpoint, kind.about.0, 8) {
            Some(1) => "ppb",
            Some(3) => "mg/m³",
            Some(4) => MICROGRAMS,
            _ => unit,
        };
        let shows = Shows::Sensor {
            measure,
            unit,
            is_total: false,
        };
        return Kind { shows, ..kind };
    }
    if kind.shows == Shows::Cover {
        let has = |attribute| picture.get(endpoint, 0x102, attribute).is_some();
        let key = match (has(14), has(15)) {
            (false, false) => "MatterCover",
            (true, false) => "MatterCoverPositionAwareLift",
            (false, true) => "MatterCoverPositionAwareTilt",
            (true, true) => "MatterCoverPositionAwareLiftAndTilt",
        };
        // As there, where the attributes are listed in this order.
        return Kind { key, ..kind };
    }
    kind
}
