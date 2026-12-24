// SPDX-License-Identifier: Apache-2.0
//! What a warning is called in the language of a home.
//!
//! The German weather service writes its warnings in German, and these are shown
//! as they are. Next to them stands in a few plain words what they are about.

/// The language of the names in a home.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    De,
    #[default]
    En,
    Tr,
}

impl Lang {
    /// The one of three names, in German, English and Turkish, for this language.
    const fn of(self, [de, en, tr]: [&str; 3]) -> &str {
        match self {
            Self::De => de,
            Self::En => en,
            Self::Tr => tr,
        }
    }
}

/// `number|German|English|Turkish`, one kind in each line.
const KINDS: &str = include_str!("names.txt");

/// What the warning with this number is about. `is_ahead` is a first word about
/// severe weather to come.
pub fn kind(number: &str, is_ahead: bool, lang: Lang) -> Option<&'static str> {
    let find = |key: &str| {
        let mut lines = KINDS.lines().filter_map(|line| line.split_once('|'));
        let (_, names) = lines.find(|(known, _)| *known == key)?;
        let mut names = names.split('|');
        Some(lang.of([names.next()?, names.next()?, names.next()?]))
    };
    if number.contains(' ') {
        return None;
    }
    let ahead = is_ahead.then(|| find(&format!("ahead {number}"))).flatten();
    ahead.or_else(|| find(number))
}

/// What a level is called: 0 without a warning, 1 to 4 with one.
pub const fn level(level: u8, lang: Lang) -> &'static str {
    lang.of(match level {
        0 => ["keine Warnung", "no warning", "uyarı yok"],
        1 => ["Wetterwarnung", "weather warning", "hava uyarısı"],
        2 => [
            "Warnung vor markantem Wetter",
            "marked weather warning",
            "belirgin hava uyarısı",
        ],
        3 => [
            "Unwetterwarnung",
            "severe weather warning",
            "şiddetli hava uyarısı",
        ],
        _ => [
            "Warnung vor extremem Unwetter",
            "extreme weather warning",
            "çok şiddetli hava uyarısı",
        ],
    })
}

/// What the two sensors are called.
pub const fn sensor(is_ahead: bool, lang: Lang) -> &'static str {
    lang.of(if is_ahead {
        [
            "Vorab-Warnstufe",
            "Advance warning level",
            "Ön uyarı düzeyi",
        ]
    } else {
        [
            "Aktuelle Warnstufe",
            "Current warning level",
            "Geçerli uyarı düzeyi",
        ]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Lang; 3] = [Lang::De, Lang::En, Lang::Tr];

    /// The numbers of the profile, each with a name in every language.
    #[test]
    fn every_kind_has_three_names() {
        let warnings = "11 12 13 14 15 16 22 31 33 34 36 38 40 41 42 44 45 46 48 49 51 52 53 54 \
                        55 56 57 58 59 61 62 63 64 65 66 70 71 72 73 74 75 76 79 82 84 85 86 87 \
                        88 89 90 91 92 93 95 96 246 247 248";
        for lang in ALL {
            for number in warnings.split_whitespace() {
                let name = kind(number, false, lang).unwrap_or_default();
                assert!(!name.trim().is_empty(), "{number} {lang:?}");
            }
        }
        let count = KINDS.lines().filter(|line| line.contains('|')).count();
        assert_eq!(count, warnings.split_whitespace().count() + 6);
        for number in ["", "0", "98", "99", "1", "ahead 40", "# The kinds"] {
            assert_eq!(kind(number, false, Lang::En), None, "{number}");
        }
    }

    /// The same number is about something else in a first word.
    #[test]
    fn a_first_word_has_numbers_of_its_own() {
        for (number, is_ahead, expected) in [
            ("40", false, "schweres Gewitter mit Orkanböen"),
            ("40", true, "schweres Gewitter"),
            ("65", true, "heftiger oder ergiebiger Regen"),
            ("52", true, "Sturmböen"),
        ] {
            assert_eq!(kind(number, is_ahead, Lang::De), Some(expected), "{number}");
        }
    }

    #[test]
    fn levels_and_sensors() {
        for lang in ALL {
            let mut names: Vec<_> = (0..=4).map(|number| level(number, lang)).collect();
            names.extend([sensor(true, lang), sensor(false, lang)]);
            names.sort_unstable();
            names.dedup();
            assert_eq!(names.len(), 7, "{lang:?}");
        }
        assert_eq!(level(3, Lang::De), "Unwetterwarnung");
        assert_eq!(sensor(false, Lang::En), "Current warning level");
    }
}
