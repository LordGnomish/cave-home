// SPDX-License-Identifier: Apache-2.0
//! What a person reads about a robot, in the languages of the home (ADR-007,
//! `docs/ui-language.md`).
//!
//! The words for its states and for the common faults are those that this crate
//! has already ([`crate::label`]).

use super::facts::{Part, Trouble};
use crate::error::ErrorCode;
use crate::label::Lang;

/// The one of the three texts that is in `lang`.
const fn of(lang: Lang, [english, german, turkish]: [&'static str; 3]) -> &'static str {
    match lang {
        Lang::En => english,
        Lang::De => german,
        Lang::Tr => turkish,
    }
}

/// What a robot is called that has no name.
pub const fn robot(lang: Lang) -> &'static str {
    of(lang, ["Robot vacuum", "Saugroboter", "Robot süpürge"])
}

/// What one thing of a robot is called behind the name of the robot: "Robbie
/// Battery".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Label {
    Battery,
    Charging,
    OnDock,
    Problem,
    Area,
    Time,
    Fan,
    Water,
    Mode,
    Dock,
    BinFull,
    /// Something that can be put in and taken out, by its word.
    InPlace(String),
    /// Something of the dock that needs a person, by its word.
    DockPart(String),
    Left(Part),
    Renewed(Part),
    Quiet,
    QuietFrom,
    QuietUntil,
    Carpet,
    EmptyDock,
    WashMop,
    StopWashing,
    DryMop,
    StopDrying,
    /// Clean the room with this name.
    CleanRoom(String),
    /// Clean the room that only has a number.
    CleanNumber(String),
}

impl Label {
    pub fn text(&self, lang: Lang) -> String {
        let texts = match self {
            Self::Battery => ["Battery", "Akku", "Pil"],
            Self::Charging => ["Charging", "Lädt", "Şarj oluyor"],
            Self::OnDock => ["On its dock", "In der Station", "İstasyonunda"],
            Self::Problem => ["Problem", "Problem", "Sorun"],
            Self::Area => ["Cleaned area", "Gereinigte Fläche", "Temizlenen alan"],
            Self::Time => ["Cleaning time", "Reinigungsdauer", "Temizlik süresi"],
            Self::Fan => ["Suction", "Saugkraft", "Emiş gücü"],
            Self::Water => ["Water", "Wassermenge", "Su miktarı"],
            Self::Mode => ["Cleaning mode", "Reinigungsart", "Temizlik türü"],
            Self::Dock => ["Dock", "Station", "İstasyon"],
            Self::BinFull => ["Dust bin full", "Staubbehälter voll", "Toz haznesi dolu"],
            Self::InPlace(word) => match word.as_str() {
                "dustbin" => [
                    "Dust bin in place",
                    "Staubbehälter eingesetzt",
                    "Toz haznesi takılı",
                ],
                "watertank" => [
                    "Water tank in place",
                    "Wassertank eingesetzt",
                    "Su haznesi takılı",
                ],
                "mop" => ["Mop in place", "Wischtuch angebracht", "Paspas takılı"],
                word => return plain(word),
            },
            Self::DockPart(word) => match word.as_str() {
                "water_tank_clean" => [
                    "Refill fresh water",
                    "Frischwasser nachfüllen",
                    "Temiz su ekle",
                ],
                "water_tank_dirty" => [
                    "Empty waste water",
                    "Schmutzwasser leeren",
                    "Kirli suyu boşalt",
                ],
                "dustbag" => [
                    "Change dust bag",
                    "Staubbeutel wechseln",
                    "Toz torbasını değiştir",
                ],
                "detergent" => [
                    "Refill cleaning liquid",
                    "Reinigungsmittel nachfüllen",
                    "Temizlik sıvısı ekle",
                ],
                word => return plain(word),
            },
            Self::Left(part) => return left(part, lang),
            Self::Renewed(part) => return renewed(part, lang),
            Self::Quiet => ["Quiet time", "Ruhezeit", "Sessiz saatler"],
            Self::QuietFrom => ["Quiet from", "Ruhezeit ab", "Sessizlik başlangıcı"],
            Self::QuietUntil => ["Quiet until", "Ruhezeit bis", "Sessizlik bitişi"],
            Self::Carpet => [
                "More suction on carpets",
                "Mehr Saugkraft auf Teppich",
                "Halıda daha güçlü emiş",
            ],
            Self::EmptyDock => [
                "Empty the dust bin",
                "Staubbehälter leeren",
                "Toz haznesini boşalt",
            ],
            Self::WashMop => ["Wash the mop", "Wischtuch waschen", "Paspası yıka"],
            Self::StopWashing => ["Stop washing the mop", "Waschen beenden", "Yıkamayı durdur"],
            Self::DryMop => ["Dry the mop", "Wischtuch trocknen", "Paspası kurut"],
            Self::StopDrying => [
                "Stop drying the mop",
                "Trocknen beenden",
                "Kurutmayı durdur",
            ],
            Self::CleanRoom(room) => {
                return match lang {
                    Lang::En => format!("Clean {room}"),
                    Lang::De => format!("{room} reinigen"),
                    Lang::Tr => format!("Temizle: {room}"),
                };
            }
            Self::CleanNumber(number) => {
                return match lang {
                    Lang::En => format!("Clean room {number}"),
                    Lang::De => format!("Raum {number} reinigen"),
                    Lang::Tr => format!("Temizle: oda {number}"),
                };
            }
        };
        of(lang, texts).to_owned()
    }
}

/// A word that nobody has translated, as a name: `side_wheel` as "Side wheel".
fn plain(word: &str) -> String {
    let text = word.replace(['_', '-'], " ");
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// What a part is called.
fn left(part: &Part, lang: Lang) -> String {
    let texts = match (part.kind.as_str(), part.which.as_str()) {
        ("brush", "main") => ["Main brush", "Hauptbürste", "Ana fırça"],
        ("brush", "secondary") => ["Second brush", "Zweite Bürste", "İkinci fırça"],
        ("brush", "side_left") => ["Left side brush", "Linke Seitenbürste", "Sol yan fırça"],
        ("brush", "side_right") => ["Right side brush", "Rechte Seitenbürste", "Sağ yan fırça"],
        ("brush", "all" | "none") => ["Brushes", "Bürsten", "Fırçalar"],
        ("filter", "secondary") => ["Second filter", "Zweiter Filter", "İkinci filtre"],
        ("filter", "dock") => [
            "Filter of the dock",
            "Filter der Station",
            "İstasyon filtresi",
        ],
        ("filter", "all" | "main" | "none") => ["Filter", "Filter", "Filtre"],
        ("mop", "secondary") => ["Second mop", "Zweites Wischtuch", "İkinci paspas"],
        ("mop", "dock") => [
            "Mop washer of the dock",
            "Mopp-Wäsche der Station",
            "İstasyonun paspas yıkayıcısı",
        ],
        ("mop", "all" | "main" | "none") => ["Mop", "Wischtuch", "Paspas"],
        ("detergent", "all" | "main" | "none" | "dock") => {
            ["Cleaning liquid", "Reinigungsmittel", "Temizlik sıvısı"]
        }
        ("bin", "dock") => ["Dust bag", "Staubbeutel", "Toz torbası"],
        ("bin", "all" | "main" | "none") => ["Dust bin", "Staubbehälter", "Toz haznesi"],
        ("cleaning", "sensor") => [
            "Sensors stay clean",
            "Sensoren bleiben sauber",
            "Sensörler temiz kalır",
        ],
        ("cleaning", "wheel") => [
            "Wheels stay clean",
            "Räder bleiben sauber",
            "Tekerlekler temiz kalır",
        ],
        ("cleaning", "dock") => [
            "Dock stays clean",
            "Station bleibt sauber",
            "İstasyon temiz kalır",
        ],
        (kind, "none" | "all") => return plain(kind),
        (kind, which) => return plain(&format!("{kind} {which}")),
    };
    of(lang, texts).to_owned()
}

/// What a person tells the robot when they have seen to a part.
fn renewed(part: &Part, lang: Lang) -> String {
    let texts = match (part.kind.as_str(), part.which.as_str()) {
        ("cleaning", "sensor") => [
            "Sensors were cleaned",
            "Sensoren wurden gereinigt",
            "Sensörler temizlendi",
        ],
        ("cleaning", "wheel") => [
            "Wheels were cleaned",
            "Räder wurden gereinigt",
            "Tekerlekler temizlendi",
        ],
        ("cleaning", "dock") => [
            "Dock was cleaned",
            "Station wurde gereinigt",
            "İstasyon temizlendi",
        ],
        _ => {
            let name = left(part, lang);
            let is_new = of(lang, ["is new", "ist neu", "yenilendi"]);
            return format!("{name}: {is_new}");
        }
    };
    of(lang, texts).to_owned()
}

/// What can be the matter with a robot, in the words of a household: the faults
/// that this crate knows already, and those that a dock and a mop have added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plight {
    Known(ErrorCode),
    BagFull,
    BagMissing,
    WasteWaterFull,
    FreshWaterEmpty,
    DockTray,
    DockWithoutPower,
    DockNotFound,
    Contacts,
    FilterBlocked,
    Restricted,
    Turret,
    SensorsDirty,
    WaterTankMissing,
    MopLost,
    BatteryLow,
    CannotReach,
}

/// Words in what Valetudo says about an error, and what they mean. The first
/// line of which one is in it counts. They are those of
/// `backend/lib/robots/*/`*`ValetudoRobot.js`, in small letters.
const PLIGHTS: [(&[&str], Plight); 27] = [
    (&["dust bag full", "dust duct clogged"], Plight::BagFull),
    (
        &["missing dust bag", "dust bag missing", "cover not closed"],
        Plight::BagMissing,
    ),
    (&["wastewater"], Plight::WasteWaterFull),
    (&["clean water tank"], Plight::FreshWaterEmpty),
    (&["dock tray"], Plight::DockTray),
    (&["station without power"], Plight::DockWithoutPower),
    (&["navigate to the dock"], Plight::DockNotFound),
    (
        &["charging error", "charging contacts", "station dirty"],
        Plight::Contacts,
    ),
    (&["side brush"], Plight::Known(ErrorCode::SideBrushStuck)),
    (
        &["main brush", "hair cutter"],
        Plight::Known(ErrorCode::BrushStuck),
    ),
    (&["wheel"], Plight::Known(ErrorCode::WheelStuck)),
    (&["dustbin full"], Plight::Known(ErrorCode::BinFull)),
    (
        &["dustbin missing"],
        Plight::Known(ErrorCode::DustbinMissing),
    ),
    (&["filter"], Plight::FilterBlocked),
    (
        &["restricted area", "virtual restrictions"],
        Plight::Restricted,
    ),
    (&["lds jammed", "lds bumper"], Plight::Turret),
    (&["cliff"], Plight::Known(ErrorCode::CliffSensor)),
    (&["sensor dirty", "camera dirty"], Plight::SensorsDirty),
    (
        &["stuck", "trapped", "tilted"],
        Plight::Known(ErrorCode::Trapped),
    ),
    (
        &["localization", "map creation", "navigation map"],
        Plight::Known(ErrorCode::Lost),
    ),
    (
        &["water tank empty"],
        Plight::Known(ErrorCode::WaterTankEmpty),
    ),
    (&["water tank missing"], Plight::WaterTankMissing),
    (&["mop pad"], Plight::MopLost),
    (&["low battery"], Plight::BatteryLow),
    (&["reach target"], Plight::CannotReach),
    (&["dust collection"], Plight::BagFull),
    (
        &["dock fortified", "dock cleaning liquid"],
        Plight::DockTray,
    ),
];

impl Plight {
    pub fn of(trouble: &Trouble) -> Self {
        let said = trouble.message.to_lowercase();
        let mut plights = PLIGHTS.iter();
        plights
            .find(|(words, _)| words.iter().any(|word| said.contains(word)))
            .map_or(Self::Known(ErrorCode::Generic), |(_, plight)| *plight)
    }

    /// A word for rules, the same in every language.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Known(code) => match code {
                ErrorCode::BrushStuck => "brush_stuck",
                ErrorCode::WheelStuck => "wheel_stuck",
                ErrorCode::SideBrushStuck => "side_brush_stuck",
                ErrorCode::BinFull => "bin_full",
                ErrorCode::DustbinMissing => "bin_missing",
                ErrorCode::Lost => "lost",
                ErrorCode::Trapped => "stuck",
                ErrorCode::CliffSensor => "at_an_edge",
                ErrorCode::WaterTankEmpty => "water_empty",
                ErrorCode::Generic => "other",
            },
            Self::BagFull => "bag_full",
            Self::BagMissing => "bag_missing",
            Self::WasteWaterFull => "waste_water_full",
            Self::FreshWaterEmpty => "fresh_water_empty",
            Self::DockTray => "dock_needs_care",
            Self::DockWithoutPower => "dock_without_power",
            Self::DockNotFound => "dock_not_found",
            Self::Contacts => "does_not_charge",
            Self::FilterBlocked => "filter_blocked",
            Self::Restricted => "in_a_closed_area",
            Self::Turret => "tower_blocked",
            Self::SensorsDirty => "sensors_dirty",
            Self::WaterTankMissing => "water_tank_missing",
            Self::MopLost => "mop_lost",
            Self::BatteryLow => "battery_low",
            Self::CannotReach => "cannot_get_there",
        }
    }

    /// What is wrong, and what to do about it.
    pub fn sentence(self, lang: Lang) -> String {
        let texts = match self {
            Self::Known(code) => {
                return format!("{} {}", code.explanation(lang), code.advice(lang));
            }
            Self::BagFull => [
                "The dust bag in the dock is full. Please put in a new one.",
                "Der Staubbeutel in der Station ist voll. Bitte einen neuen einsetzen.",
                "İstasyondaki toz torbası dolu. Lütfen yenisini tak.",
            ],
            Self::BagMissing => [
                "The dock is open or has no dust bag. Please put one in and close the dock.",
                "Die Station ist offen oder hat keinen Staubbeutel. Bitte einen einsetzen und die \
                 Station schließen.",
                "İstasyon açık ya da toz torbası yok. Lütfen torbayı tak ve istasyonu kapat.",
            ],
            Self::WasteWaterFull => [
                "The tank for waste water is full or missing. Please empty it and put it back.",
                "Der Schmutzwassertank ist voll oder fehlt. Bitte leeren und wieder einsetzen.",
                "Kirli su haznesi dolu ya da takılı değil. Lütfen boşalt ve yerine tak.",
            ],
            Self::FreshWaterEmpty => [
                "The tank for fresh water is empty or missing. Please fill it and put it back.",
                "Der Frischwassertank ist leer oder fehlt. Bitte füllen und wieder einsetzen.",
                "Temiz su haznesi boş ya da takılı değil. Lütfen doldur ve yerine tak.",
            ],
            Self::DockTray => [
                "The dock needs a look: its tray or its cleaning liquid.",
                "Bitte nach der Station sehen: nach ihrer Wanne oder ihrem Reinigungsmittel.",
                "İstasyona bakman gerekiyor: tepsisine ya da temizlik sıvısına.",
            ],
            Self::DockWithoutPower => [
                "The dock has no power. Please check its plug.",
                "Die Station hat keinen Strom. Bitte den Stecker prüfen.",
                "İstasyonun elektriği yok. Lütfen fişini kontrol et.",
            ],
            Self::DockNotFound => [
                "The vacuum cannot find its dock. Please clear the way, or carry it there.",
                "Der Sauger findet seine Station nicht. Bitte den Weg frei machen oder ihn \
                 hintragen.",
                "Süpürge istasyonunu bulamıyor. Lütfen yolunu aç ya da onu istasyona götür.",
            ],
            Self::Contacts => [
                "The vacuum does not charge. Please wipe the metal contacts on it and on its dock.",
                "Der Sauger lädt nicht. Bitte die Metallkontakte an ihm und an der Station \
                 abwischen.",
                "Süpürge şarj olmuyor. Lütfen süpürgenin ve istasyonun metal uçlarını sil.",
            ],
            Self::FilterBlocked => [
                "The filter is blocked or missing. Please clean it or put in a new one.",
                "Der Filter ist verstopft oder fehlt. Bitte reinigen oder erneuern.",
                "Filtre tıkalı ya da takılı değil. Lütfen temizle ya da yenisini tak.",
            ],
            Self::Restricted => [
                "The vacuum is in an area that it must not enter. Please carry it out of there.",
                "Der Sauger ist in einem gesperrten Bereich. Bitte trage ihn heraus.",
                "Süpürge girmemesi gereken bir alanda. Lütfen onu oradan çıkar.",
            ],
            Self::Turret => [
                "Something blocks the small tower on top of the vacuum. Please free it.",
                "Etwas blockiert den kleinen Turm oben auf dem Sauger. Bitte frei machen.",
                "Süpürgenin üstündeki küçük kuleye bir şey takılmış. Lütfen onu kurtar.",
            ],
            Self::SensorsDirty => [
                "The vacuum cannot see well. Please wipe its sensors with a dry cloth.",
                "Der Sauger sieht nicht gut. Bitte seine Sensoren mit einem trockenen Tuch \
                 abwischen.",
                "Süpürge iyi göremiyor. Lütfen sensörlerini kuru bir bezle sil.",
            ],
            Self::WaterTankMissing => [
                "The water tank is not in place. Please put it back.",
                "Der Wassertank fehlt. Bitte wieder einsetzen.",
                "Su haznesi yerinde değil. Lütfen yerine tak.",
            ],
            Self::MopLost => [
                "The vacuum has lost a mop pad. Please put it back on.",
                "Der Sauger hat ein Wischtuch verloren. Bitte wieder anbringen.",
                "Süpürge paspasını düşürdü. Lütfen yeniden tak.",
            ],
            Self::BatteryLow => [
                "The battery is nearly empty. Please carry the vacuum to its dock.",
                "Der Akku ist fast leer. Bitte trage den Sauger zu seiner Station.",
                "Pil bitmek üzere. Lütfen süpürgeyi istasyonuna götür.",
            ],
            Self::CannotReach => [
                "The vacuum cannot get there. Please check whether a door is closed.",
                "Der Sauger kommt nicht dorthin. Bitte prüfen, ob eine Tür zu ist.",
                "Süpürge oraya ulaşamıyor. Lütfen kapalı bir kapı var mı, kontrol et.",
            ],
        };
        of(lang, texts).to_owned()
    }
}

/// The state of a robot that has no trouble.
pub const fn no_problem(lang: Lang) -> &'static str {
    of(lang, ["No problem", "Kein Problem", "Sorun yok"])
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Lang; 3] = [Lang::En, Lang::De, Lang::Tr];

    fn plight(message: &str) -> &'static str {
        let trouble = Trouble {
            message: message.to_owned(),
            subsystem: String::new(),
        };
        Plight::of(&trouble).word()
    }

    #[test]
    fn errors_become_what_a_person_can_do_something_about() {
        for (message, word) in [
            ("Main brush jammed", "brush_stuck"),
            ("Side brush error. Reboot required", "side_brush_stuck"),
            ("Wheel lost floor contact", "wheel_stuck"),
            ("Robot stuck or trapped", "stuck"),
            ("Stuck inside restricted area", "in_a_closed_area"),
            ("Dustbin full", "bin_full"),
            ("Dustbin missing", "bin_missing"),
            ("Auto-Empty Dock dustbin or dust bag missing", "bag_missing"),
            (
                "Auto-Empty Dock dust bag full or dust duct clogged",
                "bag_full",
            ),
            (
                "Auto-Empty Dock cover open or missing dust bag",
                "bag_missing",
            ),
            (
                "Mop Dock Clean Water Tank empty or not installed",
                "fresh_water_empty",
            ),
            (
                "Mop Dock Wastewater Tank full or not installed",
                "waste_water_full",
            ),
            ("Water tank empty", "water_empty"),
            ("Water tank missing", "water_tank_missing"),
            (
                "Cliff sensor dirty or robot on the verge of falling",
                "at_an_edge",
            ),
            ("Wall sensor dirty", "sensors_dirty"),
            ("LDS jammed", "tower_blocked"),
            ("Charging station without power", "dock_without_power"),
            ("Cannot navigate to the dock", "dock_not_found"),
            ("Cannot reach target", "cannot_get_there"),
            ("Low battery", "battery_low"),
            ("Lost mop pad", "mop_lost"),
            ("Localization error", "lost"),
            ("Internal error 47", "other"),
            ("", "other"),
        ] {
            assert_eq!(plight(message), word, "{message}");
        }
    }

    /// Charter §6.3: nothing of how it works, and nothing that is not said.
    #[test]
    fn every_sentence_is_one_for_a_household() {
        let known = ErrorCode::ALL.map(Plight::Known);
        let others = PLIGHTS.iter().map(|(_, plight)| *plight);
        for plight in known.into_iter().chain(others) {
            let sentences = ALL.map(|lang| plight.sentence(lang));
            for sentence in &sentences {
                assert!(sentence.len() > 20 && sentence.ends_with('.'), "{sentence}");
                assert!(sentence.chars().count() < 200, "{sentence}");
                for word in ["Valetudo", "MQTT", "LDS", "error", "null", "  "] {
                    assert!(!sentence.contains(word), "{sentence}");
                }
            }
            let [english, german, turkish] = &sentences;
            assert!(english != german && german != turkish, "{english}");
        }
    }

    #[test]
    fn parts_have_names_in_every_language_and_unknown_ones_their_own() {
        let name = |word, lang| {
            let part = Part::from_word(word);
            part.map(|part| {
                let (left, renewed) = (Label::Left(part.clone()), Label::Renewed(part));
                [left.text(lang), renewed.text(lang)]
            })
        };
        let expected = |left: &str, renewed: &str| Some([left.to_owned(), renewed.to_owned()]);
        assert_eq!(
            name("brush-main", Lang::En),
            expected("Main brush", "Main brush: is new")
        );
        assert_eq!(
            name("filter", Lang::De),
            expected("Filter", "Filter: ist neu")
        );
        assert_eq!(
            name("cleaning-sensor", Lang::Tr),
            expected("Sensörler temiz kalır", "Sensörler temizlendi")
        );
        assert_eq!(
            name("lamp-top_left", Lang::En),
            expected("Lamp top left", "Lamp top left: is new")
        );
        let odd = Label::DockPart("side_wheel".to_owned());
        assert_eq!(odd.text(Lang::De), "Side wheel");
    }
}
