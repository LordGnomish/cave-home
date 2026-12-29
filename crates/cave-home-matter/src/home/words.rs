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
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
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

/// Where one of several outlets is, with the words for that in the list of
/// places: left, right, top, bottom and middle, from 0 on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub words: &'static [u32],
    pub name: Part,
}

const fn place(words: &'static [u32], names: [&'static str; 3]) -> Place {
    Place {
        words,
        name: Part(names),
    }
}

pub const PLACES: [Place; 13] = [
    place(&[0], ["Left", "links", "sol"]),
    place(&[1], ["Right", "rechts", "sağ"]),
    place(&[2], ["Top", "oben", "üst"]),
    place(&[3], ["Bottom", "unten", "alt"]),
    place(&[4], ["Middle", "Mitte", "orta"]),
    place(&[0, 2], ["Top left", "oben links", "sol üst"]),
    place(&[2, 4], ["Top middle", "oben Mitte", "orta üst"]),
    place(&[1, 2], ["Top right", "oben rechts", "sağ üst"]),
    place(&[0, 4], ["Middle left", "Mitte links", "sol orta"]),
    place(&[1, 4], ["Middle right", "Mitte rechts", "sağ orta"]),
    place(&[0, 3], ["Bottom left", "unten links", "sol alt"]),
    place(&[3, 4], ["Bottom middle", "unten Mitte", "orta alt"]),
    place(&[1, 3], ["Bottom right", "unten rechts", "sağ alt"]),
];

pub const CHANNEL: Part = Part(["Channel", "Kanal", "Kanal"]);
pub const ROW: Part = Part(["Row", "Reihe", "Sıra"]);
pub const COLUMN: Part = Part(["Column", "Spalte", "Sütun"]);
/// The same behind the row.
pub const THEN_COLUMN: Part = Part(["column", "Spalte", "sütun"]);

pub const LIGHT: Part = Part(["Light", "Licht", "Işık"]);
pub const SWITCH: Part = Part(["Switch", "Schalter", "Anahtar"]);
pub const DISPLAY: Part = Part(["Display", "Anzeige", "Ekran"]);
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
pub const SOIL_MOISTURE: Part = Part(["Moisture", "Bodenfeuchte", "Toprak nemi"]);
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
pub const FREQUENCY: Part = Part(["Frequency", "Frequenz", "Frekans"]);
pub const POWER_FACTOR: Part = Part(["Power factor", "Leistungsfaktor", "Güç faktörü"]);
