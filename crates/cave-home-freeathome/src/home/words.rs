// SPDX-License-Identifier: Apache-2.0
//! What a part of a device is called, in the languages of the home (ADR-007,
//! `docs/ui-language.md`).

use cave_home_free_home::Lang;

/// The one of the three texts that is in `language`: English, German, Turkish.
pub const fn in_language(
    language: Lang,
    [english, german, turkish]: [&'static str; 3],
) -> &'static str {
    match language {
        Lang::En => english,
        Lang::De => german,
        Lang::Tr => turkish,
    }
}

/// What a device measures or tells besides being there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Motion,
    Illuminance,
    BrightLight,
    Window,
    WindowPosition,
    Rain,
    Temperature,
    Frost,
    WindSpeed,
    WindForce,
    StrongWind,
    Smoke,
    CarbonMonoxide,
    WallSwitch,
    Heating,
    Cooling,
    CarbonDioxide,
    MuchCarbonDioxide,
    Voc,
    ManyVoc,
    Humidity,
}

impl Part {
    const fn word(self, language: Lang) -> &'static str {
        in_language(
            language,
            match self {
                Self::Motion => ["Motion", "Bewegung", "Hareket"],
                Self::Illuminance => ["Brightness", "Helligkeit", "Parlaklık"],
                Self::BrightLight => ["Bright light", "Grelles Licht", "Güçlü ışık"],
                Self::Window => ["Window", "Fenster", "Pencere"],
                Self::WindowPosition => ["Window position", "Fensterstellung", "Pencere konumu"],
                Self::Rain => ["Rain", "Regen", "Yağmur"],
                Self::Temperature => ["Temperature", "Temperatur", "Sıcaklık"],
                Self::Frost => ["Frost", "Frost", "Don"],
                Self::WindSpeed => ["Wind speed", "Windgeschwindigkeit", "Rüzgâr hızı"],
                Self::WindForce => ["Wind force", "Windstärke", "Rüzgâr kuvveti"],
                Self::StrongWind => ["Strong wind", "Starker Wind", "Kuvvetli rüzgâr"],
                Self::Smoke => ["Smoke", "Rauch", "Duman"],
                Self::CarbonMonoxide => ["Carbon monoxide", "Kohlenmonoxid", "Karbonmonoksit"],
                Self::WallSwitch => ["Wall switch", "Wandschalter", "Duvar düğmesi"],
                Self::Heating => ["Heating", "Heizung", "Isıtma"],
                Self::Cooling => ["Cooling", "Kühlung", "Soğutma"],
                Self::CarbonDioxide => ["Carbon dioxide", "Kohlendioxid", "Karbondioksit"],
                Self::MuchCarbonDioxide => [
                    "Too much carbon dioxide",
                    "Zu viel Kohlendioxid",
                    "Fazla karbondioksit",
                ],
                Self::Voc => ["Air quality", "Luftqualität", "Hava kalitesi"],
                Self::ManyVoc => ["Bad air", "Schlechte Luft", "Kötü hava"],
                Self::Humidity => ["Humidity", "Luftfeuchtigkeit", "Nem"],
            },
        )
    }

    /// The name of this part of `thing`: "Hall sensor Motion". A thing that is
    /// called after the part already is not called so twice.
    pub fn name(self, thing: &str, language: Lang) -> String {
        let word = self.word(language);
        if thing.to_lowercase().contains(&word.to_lowercase()) {
            thing.to_owned()
        } else {
            format!("{thing} {word}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_is_called_by_its_thing_and_in_the_language_of_the_home() {
        for (part, thing, language, name) in [
            (Part::Motion, "Flur", Lang::En, "Flur Motion"),
            (Part::Motion, "Flur", Lang::De, "Flur Bewegung"),
            (Part::StrongWind, "Bahçe", Lang::Tr, "Bahçe Kuvvetli rüzgâr"),
            (Part::Window, "Küchenfenster", Lang::De, "Küchenfenster"),
            (Part::Rain, "Rain", Lang::En, "Rain"),
        ] {
            assert_eq!(part.name(thing, language), name);
        }
    }
}
