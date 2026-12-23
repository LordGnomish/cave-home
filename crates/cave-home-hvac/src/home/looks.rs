// SPDX-License-Identifier: Apache-2.0
//! How each thing a heat pump tells is shown: its kind, its class and unit as
//! Home Assistant has them (`components/vicare/{sensor,binary_sensor,number}.py`,
//! release 2026.5.2), and its name in the words of a household (ADR-007).

use super::point::What;
use crate::Lang;

/// How a point is shown when nothing can be asked for with it.
pub struct Look {
    /// What tells its entity from the others of the device, for ever. It is the
    /// key Home Assistant has for it, if it has one.
    pub key: &'static str,
    /// `sensor` or `binary_sensor`.
    pub domain: &'static str,
    pub class: Option<&'static str>,
    pub unit: Option<&'static str>,
    pub state_class: Option<&'static str>,
    /// All the states it can have, if they are few.
    pub options: &'static [&'static str],
    /// In English, German and Turkish.
    names: [&'static str; 3],
}

impl Look {
    pub const fn name(&self, language: Lang) -> &'static str {
        in_language(self.names, language)
    }
}

pub const fn in_language(names: [&'static str; 3], language: Lang) -> &'static str {
    let [english, german, turkish] = names;
    match language {
        Lang::En => english,
        Lang::De => german,
        Lang::Tr => turkish,
    }
}

const fn sensor(key: &'static str, names: [&'static str; 3]) -> Look {
    Look {
        key,
        domain: "sensor",
        class: None,
        unit: None,
        state_class: None,
        options: &[],
        names,
    }
}

const fn temperature(key: &'static str, names: [&'static str; 3]) -> Look {
    Look {
        class: Some("temperature"),
        unit: Some("°C"),
        state_class: Some("measurement"),
        ..sensor(key, names)
    }
}

const fn energy(key: &'static str, names: [&'static str; 3]) -> Look {
    Look {
        class: Some("energy"),
        unit: Some("kWh"),
        state_class: Some("total_increasing"),
        ..sensor(key, names)
    }
}

const fn power(key: &'static str, names: [&'static str; 3]) -> Look {
    Look {
        class: Some("power"),
        unit: Some("W"),
        state_class: Some("measurement"),
        ..sensor(key, names)
    }
}

const fn ratio(key: &'static str, names: [&'static str; 3]) -> Look {
    Look {
        state_class: Some("measurement"),
        ..sensor(key, names)
    }
}

const fn words(
    key: &'static str,
    options: &'static [&'static str],
    names: [&'static str; 3],
) -> Look {
    Look {
        class: Some("enum"),
        options,
        ..sensor(key, names)
    }
}

const fn yes_or_no(
    key: &'static str,
    class: Option<&'static str>,
    names: [&'static str; 3],
) -> Look {
    Look {
        domain: "binary_sensor",
        class,
        ..sensor(key, names)
    }
}

const RUNNING: Option<&str> = Some("running");
const PROBLEM: Option<&str> = Some("problem");

pub const ACTIVITIES: &[&str] = &["off", "heating", "cooling", "defrosting", "blocked"];
pub const QUIET_LEVELS: &[&str] = &["off", "slightly", "most"];
pub const GRID_WISHES: &[&str] = &["blocked", "normal", "recommended", "forced"];

/// Whatever is not in here is only shown as a part of something else.
const LOOKS: &[(What, Look)] = &[
    (
        What::RoomTemperature,
        temperature(
            "room_temperature",
            ["Room temperature", "Raumtemperatur", "Oda sıcaklığı"],
        ),
    ),
    (
        What::CircuitSupplyTemperature,
        temperature(
            "supply_temperature",
            [
                "Heating water temperature",
                "Heizwassertemperatur",
                "Isıtma suyu sıcaklığı",
            ],
        ),
    ),
    (
        What::ComfortTemperature,
        temperature(
            "comfort_temperature",
            [
                "Comfort temperature",
                "Komforttemperatur",
                "Konfor sıcaklığı",
            ],
        ),
    ),
    (
        What::NormalTemperature,
        temperature(
            "normal_temperature",
            ["Normal temperature", "Normaltemperatur", "Normal sıcaklık"],
        ),
    ),
    (
        What::ReducedTemperature,
        temperature(
            "reduced_temperature",
            ["Night temperature", "Nachttemperatur", "Gece sıcaklığı"],
        ),
    ),
    (
        What::CircuitPump,
        yes_or_no(
            "circulationpump_active",
            RUNNING,
            ["Heating pump", "Heizungspumpe", "Isıtma pompası"],
        ),
    ),
    (
        What::HotWaterTemperature,
        temperature(
            "dhw_storage_temperature",
            [
                "Hot water temperature",
                "Warmwassertemperatur",
                "Sıcak su sıcaklığı",
            ],
        ),
    ),
    (
        What::HotWaterTarget,
        temperature(
            "dhw_temperature",
            [
                "Hot water target temperature",
                "Warmwasser-Solltemperatur",
                "Sıcak su hedef sıcaklığı",
            ],
        ),
    ),
    (
        What::HotWaterCharging,
        yes_or_no(
            "charging_active",
            RUNNING,
            [
                "Hot water being heated",
                "Warmwasser wird erwärmt",
                "Sıcak su ısıtılıyor",
            ],
        ),
    ),
    (
        What::HotWaterOnce,
        yes_or_no(
            "one_time_charge",
            RUNNING,
            ["Hot water once", "Einmal Warmwasser", "Bir kez sıcak su"],
        ),
    ),
    (
        What::OutsideTemperature,
        temperature(
            "outside_temperature",
            ["Outside temperature", "Außentemperatur", "Dış sıcaklık"],
        ),
    ),
    (
        What::SupplyTemperature,
        temperature(
            "boiler_supply_temperature",
            [
                "Supply temperature",
                "Vorlauftemperatur",
                "Gidiş suyu sıcaklığı",
            ],
        ),
    ),
    (
        What::ReturnTemperature,
        temperature(
            "return_temperature",
            [
                "Return temperature",
                "Rücklauftemperatur",
                "Dönüş suyu sıcaklığı",
            ],
        ),
    ),
    (
        What::Activity,
        words(
            "activity",
            ACTIVITIES,
            ["Activity", "Tätigkeit", "Çalışma durumu"],
        ),
    ),
    (
        What::Defrosting,
        yes_or_no("defrosting", None, ["Defrosting", "Enteisung", "Buz çözme"]),
    ),
    (
        What::PowerTaken,
        power(
            "power_consumption_current",
            ["Electricity use", "Stromaufnahme", "Elektrik kullanımı"],
        ),
    ),
    (
        What::HeatGiven,
        power(
            "heat_production_current",
            ["Heat output", "Wärmeabgabe", "Verilen ısı"],
        ),
    ),
    (
        What::ElectricityHeatingToday,
        energy(
            "energy_summary_consumption_heating_currentday",
            [
                "Electricity for heating today",
                "Strom für Heizung heute",
                "Bugün ısıtma için elektrik",
            ],
        ),
    ),
    (
        What::ElectricityHotWaterToday,
        energy(
            "energy_dhw_summary_consumption_heating_currentday",
            [
                "Electricity for hot water today",
                "Strom für Warmwasser heute",
                "Bugün sıcak su için elektrik",
            ],
        ),
    ),
    (
        What::ElectricityHeatingYear,
        energy(
            "energy_summary_consumption_heating_currentyear",
            [
                "Electricity for heating this year",
                "Strom für Heizung dieses Jahr",
                "Bu yıl ısıtma için elektrik",
            ],
        ),
    ),
    (
        What::ElectricityHotWaterYear,
        energy(
            "energy_dhw_summary_consumption_heating_currentyear",
            [
                "Electricity for hot water this year",
                "Strom für Warmwasser dieses Jahr",
                "Bu yıl sıcak su için elektrik",
            ],
        ),
    ),
    (
        What::HeatHeatingToday,
        energy(
            "heat_production_heating_today",
            [
                "Heat for the rooms today",
                "Wärme für die Räume heute",
                "Bugün odalara verilen ısı",
            ],
        ),
    ),
    (
        What::HeatHotWaterToday,
        energy(
            "heat_production_dhw_today",
            [
                "Heat for hot water today",
                "Wärme für Warmwasser heute",
                "Bugün sıcak suya verilen ısı",
            ],
        ),
    ),
    (
        What::HeatHeatingYear,
        energy(
            "heat_production_heating_this_year",
            [
                "Heat for the rooms this year",
                "Wärme für die Räume dieses Jahr",
                "Bu yıl odalara verilen ısı",
            ],
        ),
    ),
    (
        What::HeatHotWaterYear,
        energy(
            "heat_production_dhw_this_year",
            [
                "Heat for hot water this year",
                "Wärme für Warmwasser dieses Jahr",
                "Bu yıl sıcak suya verilen ısı",
            ],
        ),
    ),
    (
        What::Cop,
        ratio(
            "cop_total",
            [
                "Heat from each unit of electricity",
                "Wärme je Einheit Strom",
                "Birim elektrik başına ısı",
            ],
        ),
    ),
    (
        What::CopToday,
        ratio(
            "cop_today",
            [
                "Heat from each unit of electricity today",
                "Wärme je Einheit Strom heute",
                "Bugün birim elektrik başına ısı",
            ],
        ),
    ),
    (
        What::CopYear,
        ratio(
            "spf_total",
            [
                "Heat from each unit of electricity this year",
                "Wärme je Einheit Strom dieses Jahr",
                "Bu yıl birim elektrik başına ısı",
            ],
        ),
    ),
    (
        What::Faults,
        yes_or_no("device_error", PROBLEM, ["Fault", "Störung", "Arıza"]),
    ),
    (
        What::Quiet,
        yes_or_no(
            "quiet",
            None,
            ["Quiet times", "Leise Zeiten", "Sessiz saatler"],
        ),
    ),
    (
        What::QuietLevel,
        words(
            "noise_reduction",
            QUIET_LEVELS,
            ["Quieter now", "Jetzt leiser", "Şu an daha sessiz"],
        ),
    ),
    (
        What::SmartGrid,
        words(
            "smart_grid",
            GRID_WISHES,
            [
                "Wish of the electricity supply",
                "Wunsch der Stromversorgung",
                "Elektrik şebekesinin isteği",
            ],
        ),
    ),
    (
        What::Compressor,
        yes_or_no(
            "compressor_active",
            RUNNING,
            ["Compressor", "Verdichter", "Kompresör"],
        ),
    ),
    (
        What::CompressorStarts,
        Look {
            state_class: Some("total_increasing"),
            ..sensor(
                "compressor_starts",
                [
                    "Compressor starts",
                    "Verdichterstarts",
                    "Kompresör çalıştırma sayısı",
                ],
            )
        },
    ),
    (
        What::CompressorHours,
        Look {
            class: Some("duration"),
            unit: Some("h"),
            state_class: Some("total_increasing"),
            ..sensor(
                "compressor_hours",
                [
                    "Compressor hours",
                    "Verdichterstunden",
                    "Kompresör çalışma saati",
                ],
            )
        },
    ),
    (
        What::CompressorSpeed,
        Look {
            unit: Some("%"),
            state_class: Some("measurement"),
            ..sensor(
                "compressor_modulation",
                ["Compressor speed", "Verdichterleistung", "Kompresör hızı"],
            )
        },
    ),
];

/// How `what` is shown by itself, if it is.
pub fn look(what: What) -> Option<&'static Look> {
    let found = LOOKS.iter().find(|(known, _)| *known == what);
    found.map(|(_, look)| look)
}
