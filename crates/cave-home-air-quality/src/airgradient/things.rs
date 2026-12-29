// SPDX-License-Identifier: Apache-2.0
//! What a monitor measures, as sensors of the home. Port of
//! `homeassistant/components/airgradient/sensor.py` (2026.12.3), and the word for the
//! air next to it.

use super::message::Measures;
use crate::category::AirCategory;
use crate::classify::classify;
use crate::reading::Pollutant;
use cave_home_energy::{Kind, Lang, Name, Thing, number};
use cave_home_hub::Attributes;
use serde_json::json;

const DUST: &str = "μg/m³";

/// The words for the air, from the best to the worst.
const WORDS: &[&str] = &[
    "good",
    "fair",
    "sensitive",
    "poor",
    "very_poor",
    "hazardous",
];

/// Something to show, and how it is.
pub struct Shown {
    pub thing: Thing,
    pub state: Option<String>,
    pub more: Attributes,
}

const fn measured(class: &'static str, unit: &'static str) -> Kind {
    Kind::Measured { class, unit }
}

/// Everything that `measures` can say.
pub fn things(measures: &Measures, language: Lang) -> Vec<Shown> {
    let shown = |id: &str, kind: Kind, name: Name, state: Option<String>| Shown {
        thing: Thing {
            unique_id: format!("{}-{id}", measures.serial),
            kind,
            name: name.text(language).to_owned(),
        },
        state,
        more: Attributes::new(),
    };
    let mut all: Vec<Shown> = [
        ("pm01", measured("pm1", DUST), PM1, measures.pm01),
        ("pm02", measured("pm25", DUST), PM25, measures.pm02),
        ("pm10", measured("pm10", DUST), PM10, measures.pm10),
        ("pm003", measured("", "particles/dL"), PM03, measures.pm003),
        (
            "temperature",
            Kind::Temperature,
            TEMPERATURE,
            measures.temperature,
        ),
        (
            "humidity",
            measured("humidity", "%"),
            HUMIDITY,
            measures.humidity,
        ),
        (
            "co2",
            measured("carbon_dioxide", "ppm"),
            CARBON_DIOXIDE,
            measures.co2,
        ),
        ("tvoc", measured("", ""), VOC, measures.tvoc),
        ("nitrogen_index", measured("", ""), NOX, measures.nox),
        (
            "battery_percentage",
            Kind::Charge,
            BATTERY,
            measures.battery,
        ),
    ]
    .into_iter()
    .map(|(id, kind, name, value)| shown(id, kind, name, value.and_then(number)))
    .collect();
    let air = air(measures.co2);
    let mut word = shown(
        "air",
        Kind::Word(WORDS),
        AIR,
        air.map(word).map(str::to_owned),
    );
    if let Some(air) = air {
        let advice = advice(air, language);
        word.more.insert("advice".to_owned(), json!(advice));
    }
    all.push(word);
    all
}

/// How fresh the air is, by its carbon dioxide alone: an open window helps against
/// that, and not against dust.
fn air(co2: Option<f64>) -> Option<AirCategory> {
    // Outside there are more than 400: with none the sensor has not measured yet.
    let co2 = co2.filter(|co2| *co2 > 0.0)?;
    classify(Pollutant::CarbonDioxide, co2)
}

/// What to do about it. Good air is fresh here, and nobody says that it is clean: there
/// can be smoke in it.
const fn advice(air: AirCategory, language: Lang) -> &'static str {
    match air {
        AirCategory::Good => FRESH.text(language),
        AirCategory::Fair => FRESH_ENOUGH.text(language),
        _ => air.advice(language),
    }
}

const fn word(air: AirCategory) -> &'static str {
    match air {
        AirCategory::Good => "good",
        AirCategory::Fair => "fair",
        AirCategory::Sensitive => "sensitive",
        AirCategory::Poor => "poor",
        AirCategory::VeryPoor => "very_poor",
        AirCategory::Hazardous => "hazardous",
    }
}

const FRESH: Name = Name::new("The air is fresh.", "Die Luft ist frisch.", "Hava taze.");
const FRESH_ENOUGH: Name = Name::new(
    "The air is still fresh enough.",
    "Die Luft ist noch frisch genug.",
    "Hava hâlâ yeterince taze.",
);
const AIR: Name = Name::new("Air", "Luft", "Hava");
const PM1: Name = Name::new("PM1", "Feinstaub PM1", "İnce toz PM1");
const PM25: Name = Name::new("PM2.5", "Feinstaub PM2.5", "İnce toz PM2.5");
const PM10: Name = Name::new("PM10", "Feinstaub PM10", "İnce toz PM10");
const PM03: Name = Name::new("PM0.3", "Feinstaub PM0.3", "İnce toz PM0.3");
const TEMPERATURE: Name = Name::new("Temperature", "Temperatur", "Sıcaklık");
const HUMIDITY: Name = Name::new("Humidity", "Luftfeuchte", "Nem");
const CARBON_DIOXIDE: Name = Name::new("Carbon dioxide", "Kohlendioxid", "Karbondioksit");
const VOC: Name = Name::new("VOC index", "VOC-Index", "VOC indeksi");
const NOX: Name = Name::new("NOx index", "NOx-Index", "NOx indeksi");
const BATTERY: Name = Name::new("Battery percentage", "Batterieladestand", "Batarya yüzdesi");

#[cfg(test)]
mod tests {
    use super::{WORDS, advice, air, word};
    use crate::category::AirCategory;
    use cave_home_energy::Lang;

    #[test]
    fn the_words_begin_where_the_page_says() {
        let from = [1.0, 800.0, 1000.0, 1400.0, 2000.0, 5000.0];
        for (index, co2) in from.into_iter().enumerate() {
            let expected = WORDS.get(index).copied();
            assert_eq!(air(Some(co2)).map(word), expected, "{co2}");
            let before = index.checked_sub(1).and_then(|index| WORDS.get(index));
            assert_eq!(air(Some(co2 - 1.0)).map(word), before.copied(), "{co2}");
        }
        assert_eq!(air(None), None);
    }

    /// The carbon dioxide is low in a room full of smoke as well.
    #[test]
    fn nobody_says_that_the_air_is_clean() {
        let says = |air| [Lang::En, Lang::De, Lang::Tr].map(|language| advice(air, language));
        let fresh = ["The air is fresh.", "Die Luft ist frisch.", "Hava taze."];
        assert_eq!(says(AirCategory::Good), fresh);
        let enough = [
            "The air is still fresh enough.",
            "Die Luft ist noch frisch genug.",
            "Hava hâlâ yeterince taze.",
        ];
        assert_eq!(says(AirCategory::Fair), enough);
    }
}
