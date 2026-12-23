// SPDX-License-Identifier: Apache-2.0
//! What a person reads about a device, in the languages of the home (ADR-007,
//! `docs/ui-language.md`).

/// A language of the home.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    #[default]
    English,
    German,
    Turkish,
}

/// What one part of a device is called behind the name of the device: "Hall
/// sensor Temperature". In English as Home Assistant calls it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part(pub [&'static str; 3]);

impl Part {
    pub const fn text(self, language: Language) -> &'static str {
        let Self([english, german, turkish]) = self;
        match language {
            Language::English => english,
            Language::German => german,
            Language::Turkish => turkish,
        }
    }
}

pub const LIGHT: Part = Part(["Light", "Licht", "Işık"]);
pub const SWITCH: Part = Part(["Switch", "Schalter", "Anahtar"]);
pub const POWER_SWITCH: Part = Part(["Power", "Ein/Aus", "Açma kapama"]);
pub const COVER: Part = Part(["Cover", "Abdeckung", "Panjur"]);
pub const LOCK: Part = Part(["Lock", "Schloss", "Kilit"]);
pub const THERMOSTAT: Part = Part(["Thermostat", "Thermostat", "Termostat"]);
pub const BUTTON: Part = Part(["Button", "Taste", "Düğme"]);
pub const MOTION: Part = Part(["Motion", "Bewegung", "Hareket"]);
pub const OCCUPANCY: Part = Part(["Occupancy", "Anwesenheit", "Varlık"]);
pub const DOOR: Part = Part(["Door", "Tür", "Kapı"]);
pub const LEAK: Part = Part(["Water leak", "Wasser ausgetreten", "Su kaçağı"]);
pub const FREEZE: Part = Part(["Water freeze", "Frostgefahr", "Donma tehlikesi"]);
pub const RAIN: Part = Part(["Rain", "Regen", "Yağmur"]);
pub const SMOKE: Part = Part(["Smoke", "Rauch", "Duman"]);
pub const CARBON_MONOXIDE: Part = Part(["Carbon monoxide", "Kohlenmonoxid", "Karbonmonoksit"]);
pub const BATTERY: Part = Part(["Battery", "Batterie", "Pil"]);
pub const BATTERY_VOLTAGE: Part = Part(["Battery voltage", "Batteriespannung", "Pil gerilimi"]);
pub const TEMPERATURE: Part = Part(["Temperature", "Temperatur", "Sıcaklık"]);
pub const HUMIDITY: Part = Part(["Humidity", "Luftfeuchtigkeit", "Nem"]);
pub const PRESSURE: Part = Part(["Pressure", "Luftdruck", "Basınç"]);
pub const FLOW: Part = Part(["Flow", "Durchfluss", "Akış"]);
pub const ILLUMINANCE: Part = Part(["Illuminance", "Helligkeit", "Işık düzeyi"]);
pub const CARBON_DIOXIDE: Part = Part(["Carbon dioxide", "Kohlendioxid", "Karbondioksit"]);
pub const PM1: Part = Part(["PM1", "Feinstaub PM1", "PM1"]);
pub const PM25: Part = Part(["PM2.5", "Feinstaub PM2,5", "PM2,5"]);
pub const PM10: Part = Part(["PM10", "Feinstaub PM10", "PM10"]);
pub const POWER: Part = Part(["Power", "Leistung", "Güç"]);
pub const VOLTAGE: Part = Part(["Voltage", "Spannung", "Gerilim"]);
pub const CURRENT: Part = Part(["Active current", "Stromstärke", "Akım"]);
pub const ENERGY: Part = Part(["Energy", "Energie", "Enerji"]);
pub const ENERGY_EXPORTED: Part =
    Part(["Energy exported", "Eingespeiste Energie", "Verilen enerji"]);
