// SPDX-License-Identifier: Apache-2.0
//! What a household reads about its garden, in the languages of the home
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
    /// The one of the three texts that is in this language.
    pub(super) const fn of(self, [english, german, turkish]: Words) -> &'static str {
        match self {
            Self::English => english,
            Self::German => german,
            Self::Turkish => turkish,
        }
    }

    /// The same with `name` in its place.
    pub(super) fn with(self, words: Words, name: &str) -> String {
        self.of(words).replacen("{}", name, 1)
    }
}

/// One text in English, German and Turkish.
pub type Words = [&'static str; 3];

/// A controller that has no name.
pub const GARDEN: Words = ["Garden", "Garten", "Bahçe"];
pub const STATION: Words = ["Station {}", "Station {}", "İstasyon {}"];
pub const DURATION: Words = ["{} duration", "{} Dauer", "{} süresi"];
pub const PROGRAM: Words = ["Program {}", "Programm {}", "Program {}"];
pub const START_PROGRAM: Words = [
    "Start program {}",
    "Programm {} starten",
    "Program {} başlat",
];

// What stands behind the name of the garden.
pub const WATERING: Words = ["Watering", "Bewässerung", "Sulama"];
pub const STOP: Words = ["Stop everything", "Alles stoppen", "Hepsini durdur"];
pub const RAIN_DELAY: Words = ["Rain delay", "Regenpause", "Yağmur molası"];
pub const PAUSED: Words = ["Paused", "Angehalten", "Duraklatıldı"];
pub const RUNNING: Words = ["Running program", "Laufendes Programm", "Çalışan program"];
pub const LAST: Words = ["Last watering", "Letzte Bewässerung", "Son sulama"];
pub const LEVEL: Words = ["Watering level", "Wassermenge", "Su miktarı"];
pub const FLOW: Words = ["Water flow", "Wasserdurchfluss", "Su akışı"];
pub const USED: Words = [
    "Water used today",
    "Wasserverbrauch heute",
    "Bugünkü su tüketimi",
];
pub const RAIN: Words = ["Rain", "Regen", "Yağmur"];
pub const SOIL: Words = ["Soil", "Boden", "Toprak"];
pub const SWITCH: Words = ["Switch", "Schalter", "Anahtar"];

/// Why a garden is not in the home.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// The controller does not answer.
    Silent,
    /// What answers there is no controller.
    Strange,
    /// It has a password that the hub does not know.
    NoPassword,
    /// The password the hub knows is not right.
    WrongPassword,
    /// It is in the home by another address already.
    Twice,
    /// Its software is too old for the hub.
    TooOld,
}

impl Trouble {
    /// What is the matter and what to do about it, for the household.
    #[must_use]
    pub const fn message(self, language: Language) -> &'static str {
        language.of(match self {
            Self::Silent => [
                "it does not answer. Check that it has power, and that this is still its address.",
                "Sie antwortet nicht. Prüfe, ob sie Strom hat und ob ihre Adresse noch stimmt.",
                "Yanıt vermiyor. Elektriği var mı, adresi hâlâ bu mu, kontrol et.",
            ],
            Self::Strange => [
                "what answers there is not an OpenSprinkler. Check the address.",
                "Was dort antwortet, ist kein OpenSprinkler. Prüfe die Adresse.",
                "Orada yanıt veren bir OpenSprinkler değil. Adresi kontrol et.",
            ],
            Self::NoPassword => [
                "it has a password. Tell your home what it is.",
                "Sie hat ein Passwort. Sag es deinem Zuhause.",
                "Bir şifresi var. Şifreyi evine söyle.",
            ],
            Self::WrongPassword => [
                "its password is another one. Tell your home the right one.",
                "Ihr Passwort ist ein anderes. Sag deinem Zuhause das richtige.",
                "Şifresi başka. Evine doğru şifreyi söyle.",
            ],
            Self::Twice => [
                "it is in your home by another address already. Remove one of the two.",
                "Sie ist schon mit einer anderen Adresse in deinem Zuhause. Entferne eine der \
                 beiden.",
                "Evinde zaten başka bir adresle var. İkisinden birini kaldır.",
            ],
            Self::TooOld => [
                "its software is too old. Your home needs version 2.1.9 or a newer one.",
                "Ihre Software ist zu alt. Dein Zuhause braucht Version 2.1.9 oder eine neuere.",
                "Yazılımı çok eski. Evin için 2.1.9 ya da daha yeni bir sürüm gerekli.",
            ],
        })
    }
}
