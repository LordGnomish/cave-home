// SPDX-License-Identifier: Apache-2.0
//! What a person reads about the bridge, in the languages of the home
//! (ADR-007, `docs/ui-language.md`).

/// A language of the home.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    #[default]
    English,
    German,
    Turkish,
}

impl Language {
    pub const ALL: [Self; 3] = [Self::English, Self::German, Self::Turkish];

    /// The one of the three texts that is in this language.
    pub(super) const fn of(self, [english, german, turkish]: [&'static str; 3]) -> &'static str {
        match self {
            Self::English => english,
            Self::German => german,
            Self::Turkish => turkish,
        }
    }
}

/// What a sensor or a button of a device is called behind the name of the
/// device: "Hall sensor Motion".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Motion,
    Temperature,
    LightLevel,
    Battery,
    Opening,
    Tamper,
    Doorbell,
    /// One of several, by its number.
    Button(u64),
    Dial,
    /// The switch that turns a sensor on and off.
    MotionEnabled,
    LightEnabled,
    /// The switch for a place in which lamps notice who moves, by the name it
    /// has in the Hue app.
    MotionAware,
    /// Before the name of a place to watch films.
    Entertainment,
    /// The scene of a room, to choose from.
    Scene,
}

impl Part {
    /// The name of this part of `device`.
    pub fn name(self, device: &str, language: Language) -> String {
        let part = language.of(match self {
            Self::Motion => ["Motion", "Bewegung", "Hareket"],
            Self::Temperature => ["Temperature", "Temperatur", "Sıcaklık"],
            Self::LightLevel => ["Light level", "Helligkeit", "Işık düzeyi"],
            Self::Battery => ["Battery", "Batterie", "Pil"],
            Self::Opening => ["Opening", "Öffnung", "Açılma"],
            Self::Tamper => ["Tamper", "Manipulation", "Kurcalama"],
            Self::Doorbell => ["Doorbell", "Türklingel", "Kapı zili"],
            Self::Button(_) => ["Button", "Taste", "Düğme"],
            Self::Dial => ["Dial", "Drehregler", "Döner düğme"],
            Self::MotionEnabled => [
                "Motion sensor enabled",
                "Bewegungssensor aktiviert",
                "Hareket sensörü etkin",
            ],
            Self::LightEnabled => [
                "Light sensor enabled",
                "Lichtsensor aktiviert",
                "Işık sensörü etkin",
            ],
            Self::MotionAware => ["MotionAware"; 3],
            Self::Entertainment => [
                "Entertainment area",
                "Entertainment-Bereich",
                "Eğlence alanı",
            ],
            Self::Scene => ["Scene", "Szene", "Sahne"],
        });
        let name = format!("{device} {part}");
        match self {
            Self::Button(number) => format!("{name} {number}"),
            _ => name,
        }
    }
}

/// The name of the switch for the automation `name` of the Hue app.
pub fn automation_name(name: &str, language: Language) -> String {
    let what = language.of(["Automation", "Automatisierung", "Otomasyon"]);
    format!("{what}: {name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_is_called_by_its_device_and_in_the_language_of_the_home() {
        for (part, language, name) in [
            (Part::Motion, Language::English, "Flur Motion"),
            (Part::Motion, Language::German, "Flur Bewegung"),
            (Part::Temperature, Language::Turkish, "Flur Sıcaklık"),
            (Part::Button(3), Language::German, "Flur Taste 3"),
        ] {
            assert_eq!(part.name("Flur", language), name);
        }
    }
}
