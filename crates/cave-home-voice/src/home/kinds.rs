// SPDX-License-Identifier: Apache-2.0
//! The kinds of things that a family has a word for, and what is one.

use super::Thing;
use super::tokens::{stems, turkish};
use crate::label::Lang;
use std::collections::BTreeMap;
use std::sync::LazyLock;

/// A kind of things, as a family sees it: a lock is on a door, and "the door"
/// can be the lock, the contact or the drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Light,
    Blind,
    Curtain,
    Awning,
    Window,
    Door,
    Garage,
    Gate,
    Lock,
    Heating,
    Fan,
    Plug,
}

/// Whether a thing is of a kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Is {
    Yes,
    /// It moves as a blind does and has not said what it is.
    Unsaid,
    No,
}

impl Kind {
    /// Whether `thing` is one of these, by its domain and the class it has said.
    pub fn is(self, thing: &Thing) -> Is {
        let class = thing.text("device_class");
        let cover = |classes: &[&str]| {
            thing.domain == "cover" && class.is_some_and(|class| classes.contains(&class))
        };
        let contact = |classes: &[&str]| {
            thing.domain == "binary_sensor" && class.is_some_and(|class| classes.contains(&class))
        };
        let is = match self {
            Self::Light => thing.domain == "light",
            Self::Blind => {
                if thing.domain == "cover" && class.is_none() {
                    return Is::Unsaid;
                }
                cover(&["blind", "curtain", "shade", "shutter"])
            }
            Self::Curtain => cover(&["curtain"]),
            Self::Awning => cover(&["awning"]),
            Self::Window => cover(&["window"]) || contact(&["window"]),
            Self::Door => thing.domain == "lock" || cover(&["door"]) || contact(&["door"]),
            Self::Garage => cover(&["garage"]) || contact(&["garage_door"]),
            Self::Gate => cover(&["gate"]),
            Self::Lock => thing.domain == "lock",
            Self::Heating => thing.domain == "climate",
            Self::Fan => thing.domain == "fan",
            Self::Plug => thing.domain == "switch" && class.is_none_or(|class| class == "outlet"),
        };
        if is { Is::Yes } else { Is::No }
    }
}

/// Whether somebody has said "lamp" or "lamps".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Count {
    One,
    Many,
}

/// The words for one of a kind, and for several.
type Words = (Kind, &'static [&'static str], &'static [&'static str]);

const ENGLISH: &[Words] = &[
    (
        Kind::Light,
        &["light", "lamp"],
        &["lights", "lamps", "lighting"],
    ),
    (
        Kind::Blind,
        &["blind", "shade", "shutter", "roller blind"],
        &["blinds", "shades", "shutters", "roller blinds"],
    ),
    (Kind::Curtain, &["curtain"], &["curtains", "drapes"]),
    (Kind::Awning, &["awning"], &["awnings"]),
    (Kind::Window, &["window"], &["windows"]),
    (Kind::Door, &["door"], &["doors"]),
    (Kind::Garage, &["garage", "garage door"], &["garage doors"]),
    (Kind::Gate, &["gate"], &["gates"]),
    (Kind::Lock, &["lock"], &["locks"]),
    (
        Kind::Heating,
        &[
            "heating",
            "heater",
            "thermostat",
            "radiator",
            "air conditioning",
        ],
        &["heaters", "thermostats", "radiators"],
    ),
    (Kind::Fan, &["fan"], &["fans"]),
    (
        Kind::Plug,
        &["plug", "socket", "outlet"],
        &["plugs", "sockets", "outlets"],
    ),
];

const GERMAN: &[Words] = &[
    (
        Kind::Light,
        &["licht", "lampe", "leuchte", "beleuchtung"],
        &["lichter", "lichtern", "lampen", "leuchten"],
    ),
    // One word for one and for several is one: "der Rollladen".
    (
        Kind::Blind,
        &["rollladen", "rolladen", "rollo", "jalousie"],
        &["rollläden", "rolläden", "rollos", "jalousien"],
    ),
    (
        Kind::Curtain,
        &["vorhang", "gardine"],
        &["vorhänge", "vorhängen", "gardinen"],
    ),
    (Kind::Awning, &["markise"], &["markisen"]),
    (Kind::Window, &["fenster"], &["fenstern"]),
    (Kind::Door, &["tür"], &["türen"]),
    (
        Kind::Garage,
        &["garage", "garagentor"],
        &["garagentore", "garagentoren"],
    ),
    (Kind::Gate, &["tor"], &["tore", "toren"]),
    (
        Kind::Lock,
        &["schloss", "türschloss"],
        &["schlösser", "schlössern", "türschlösser"],
    ),
    (
        Kind::Heating,
        &["heizung", "thermostat", "heizkörper", "klimaanlage"],
        &["heizungen", "thermostate"],
    ),
    (Kind::Fan, &["ventilator", "lüfter"], &["ventilatoren"]),
    (Kind::Plug, &["steckdose"], &["steckdosen"]),
];

const TURKISH: &[Words] = &[
    (Kind::Light, &["ışık", "lamba"], &["ışıklar", "lambalar"]),
    (
        Kind::Blind,
        &["panjur", "stor", "jaluzi"],
        &["panjurlar", "storlar", "jaluziler"],
    ),
    (Kind::Curtain, &["perde"], &["perdeler"]),
    (Kind::Awning, &["tente"], &["tenteler"]),
    (Kind::Window, &["pencere", "cam"], &["pencereler", "camlar"]),
    (Kind::Door, &["kapı"], &["kapılar"]),
    (
        Kind::Garage,
        &["garaj", "garaj kapısı"],
        &["garaj kapıları"],
    ),
    (Kind::Gate, &["bahçe kapısı"], &["bahçe kapıları"]),
    (Kind::Lock, &["kilit"], &["kilitler"]),
    (
        Kind::Heating,
        &["ısıtma", "kalorifer", "termostat", "klima"],
        &["kaloriferler", "termostatlar", "klimalar"],
    ),
    (Kind::Fan, &["vantilatör"], &["vantilatörler"]),
    (Kind::Plug, &["priz"], &["prizler"]),
];

type Nouns = BTreeMap<String, (Kind, Count)>;

/// Every form of every word above.
fn nouns(lang: Lang) -> &'static Nouns {
    static EN: LazyLock<Nouns> = LazyLock::new(|| read(ENGLISH, |word| vec![word.to_owned()]));
    static DE: LazyLock<Nouns> = LazyLock::new(|| read(GERMAN, |word| vec![word.to_owned()]));
    static TR: LazyLock<Nouns> = LazyLock::new(|| read(TURKISH, turkish_noun));
    match lang {
        Lang::En => &EN,
        Lang::De => &DE,
        Lang::Tr => &TR,
    }
}

fn read(words: &[Words], forms: fn(&str) -> Vec<String>) -> Nouns {
    let mut nouns = Nouns::new();
    for (kind, one, many) in words {
        for (count, words) in [(Count::One, one), (Count::Many, many)] {
            for form in words.iter().copied().flat_map(forms) {
                nouns.entry(form).or_insert((*kind, count));
            }
        }
    }
    nouns
}

/// "ışık", "ışığı" and "mutfak ışığı", which is one of the kitchen, with the
/// endings of the cases.
fn turkish_noun(word: &str) -> Vec<String> {
    let owned = stems(word).into_iter().flat_map(|stem| {
        ["ı", "i", "u", "ü"]
            .map(|vowel| format!("{stem}{vowel}"))
            .into_iter()
    });
    let owned = owned.chain(["sı", "si", "su", "sü"].map(|ending| format!("{word}{ending}")));
    // Which of the vowels it is follows from the word: the others say nothing.
    let forms = turkish(word);
    let owned = owned.filter(|owned| {
        forms.contains(owned)
            || forms.contains(&owned.replacen(&format!("{word}s"), &format!("{word}y"), 1))
    });
    let mut all: Vec<String> = owned.flat_map(|owned| turkish(&owned)).collect();
    all.extend(forms);
    all
}

/// The kind of things that `said` is the word for, and the rest in front of it
/// that a German word can have: "badlampe" is a lamp of "bad".
pub fn kind_in(said: &str, lang: Lang) -> Option<(Kind, Count, Option<String>)> {
    let nouns = nouns(lang);
    if let Some((kind, count)) = nouns.get(said) {
        return Some((*kind, *count, None));
    }
    if lang != Lang::De {
        return None;
    }
    // The longest first: "garagentor" before "tor".
    let mut ends: Vec<_> = nouns
        .iter()
        .filter_map(|(noun, is)| Some((said.strip_suffix(noun.as_str())?, is)))
        .collect();
    ends.sort_by_key(|(room, _)| room.len());
    let (room, (kind, count)) = ends.first()?;
    (!room.is_empty()).then(|| (*kind, *count, Some((*room).trim().to_owned())))
}

/// Whether `said` is `room` as the first part of a German word: "küchen" of
/// "Küche".
pub fn is_first_part(said: &str, room: &str) -> bool {
    let rest = said.strip_prefix(room);
    rest.is_some_and(|rest| matches!(rest, "" | "n" | "s"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turkish_word_is_known_in_its_cases() {
        for (said, kind, count) in [
            ("ışığı", Kind::Light, Count::One),
            ("ışığını", Kind::Light, Count::One),
            ("ışıkları", Kind::Light, Count::Many),
            ("ışıklarını", Kind::Light, Count::Many),
            ("lambasını", Kind::Light, Count::One),
            ("lambaları", Kind::Light, Count::Many),
            ("kapıyı", Kind::Door, Count::One),
            ("kapısının", Kind::Door, Count::One),
            ("kilidini", Kind::Lock, Count::One),
            ("tenteyi", Kind::Awning, Count::One),
            ("perdeleri", Kind::Curtain, Count::Many),
        ] {
            assert_eq!(kind_in(said, Lang::Tr), Some((kind, count, None)), "{said}");
        }
        assert_eq!(kind_in("ışıku", Lang::Tr), None);
    }

    #[test]
    fn a_german_word_has_its_room_in_front() {
        let room = |room: &str| Some(room.to_owned());
        assert_eq!(
            kind_in("küchenlicht", Lang::De),
            Some((Kind::Light, Count::One, room("küchen")))
        );
        assert_eq!(
            kind_in("garagentor", Lang::De),
            Some((Kind::Garage, Count::One, None))
        );
        assert!(is_first_part("küchen", "küche"));
        assert!(!is_first_part("küchenn", "küche"));
        assert_eq!(kind_in("kitchenlight", Lang::En), None);
    }
}
