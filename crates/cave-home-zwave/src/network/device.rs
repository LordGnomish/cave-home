// SPDX-License-Identifier: Apache-2.0
//! What the home knows of a device since it has joined, and which key it gets.

use serde::{Deserialize, Serialize};

use crate::label::Lang;
use crate::security::Class;

/// Classes that say something about how a device can be protected.
pub(super) const SECURITY_0: u8 = 0x98;
pub(super) const SECURITY_2: u8 = 0x9F;

/// What a device is, as it says when it joins.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Kind {
    pub basic: u8,
    pub generic: u8,
    pub specific: u8,
}

/// Why a device is in the network and is not used.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Trouble {
    /// The number is not that on its label.
    WrongNumber,
    /// It is a lock, and nobody has entered its number.
    NoNumber,
    /// It is a lock, and offers less than the home asks of one.
    Weak,
    /// The home and the device could not agree on a key.
    NoKey,
}

/// A device of the network.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Device {
    /// Its number in the network.
    pub node: u8,
    pub kind: Kind,
    /// The classes that it knows, as it has said to everybody …
    pub classes: Vec<u8>,
    /// … and with its key. `None` if it has none, or has not answered.
    pub sealed: Option<Vec<u8>>,
    /// The best key that it has.
    pub key: Option<Class>,
    pub trouble: Option<Trouble>,
}

impl Device {
    /// Whether it knows a class.
    #[must_use]
    pub fn knows(&self, class: u8) -> bool {
        let sealed = self.sealed.iter().flatten();
        self.classes.iter().chain(sealed).any(|its| *its == class)
    }

    /// Whether it opens a house: a lock, a garage door or a gate. It says so by
    /// its kind, "Entry Control", or by what it can.
    #[must_use]
    pub fn opens_a_house(&self) -> bool {
        const ENTRY_CONTROL: u8 = 0x40;
        /// Door Lock, Barrier Operator and Lock.
        const ENTRIES: [u8; 3] = [0x62, 0x66, 0x76];
        self.kind.generic == ENTRY_CONTROL || ENTRIES.iter().any(|class| self.knows(*class))
    }

    /// Whether what it says about a class counts only with its key. What comes
    /// without can be from anybody. With Security 0 a device says some things
    /// openly, and lists the others.
    pub(super) fn needs_key_for(&self, class: u8) -> bool {
        match (self.key, &self.sealed) {
            (None, _) => false,
            (Some(Class::Legacy), Some(sealed)) => sealed.contains(&class),
            (Some(_), _) => true,
        }
    }

    /// What keeps the home from using it, now that it has the keys it gets.
    pub(super) fn judge(&self) -> Option<Trouble> {
        let knows_two = self.knows(SECURITY_2);
        if knows_two && self.key.is_none_or(|key| key == Class::Legacy) {
            Some(Trouble::NoKey)
        } else if self.opens_a_house()
            // The second is the best there is for one that knows no better.
            && !matches!(self.key, Some(Class::AccessControl | Class::Legacy))
        {
            Some(Trouble::Weak)
        } else {
            None
        }
    }

    /// What a person is told about how safely it speaks, or why the home does
    /// not use it.
    #[must_use]
    pub const fn say(&self, lang: Lang) -> &'static str {
        if let Some(trouble) = self.trouble {
            return trouble.say(lang);
        }
        match (self.key, lang) {
            (Some(Class::AccessControl | Class::Authenticated), Lang::En) => {
                "It is added. Only your home can speak to it."
            }
            (Some(Class::AccessControl | Class::Authenticated), Lang::De) => {
                "Es ist hinzugefügt. Nur dein Zuhause kann mit ihm sprechen."
            }
            (Some(Class::AccessControl | Class::Authenticated), Lang::Tr) => {
                "Eklendi. Onunla yalnızca senin evin konuşabilir."
            }
            (Some(Class::Unauthenticated), Lang::En) => {
                "It is added. Nobody else can listen. Whether it is really the device in your hand \
                 was not checked, because the number on its label was not entered."
            }
            (Some(Class::Unauthenticated), Lang::De) => {
                "Es ist hinzugefügt. Niemand sonst kann mithören. Ob es wirklich das Gerät in \
                 deiner Hand ist, wurde nicht geprüft, weil die Nummer vom Etikett nicht \
                 eingegeben wurde."
            }
            (Some(Class::Unauthenticated), Lang::Tr) => {
                "Eklendi. Başka kimse dinleyemez. Etiketindeki numara girilmediği için, gerçekten \
                 elindeki cihaz olup olmadığı kontrol edilmedi."
            }
            (Some(Class::Legacy), Lang::En) => {
                "It is added. It is an older model and protects itself less well than newer ones."
            }
            (Some(Class::Legacy), Lang::De) => {
                "Es ist hinzugefügt. Es ist ein älteres Modell und schützt sich weniger gut als \
                 neuere."
            }
            (Some(Class::Legacy), Lang::Tr) => {
                "Eklendi. Eski bir model ve yenileri kadar iyi korunmuyor."
            }
            (None, Lang::En) => {
                "It is added. It speaks openly: somebody close by with the right equipment can \
                 listen to it and switch it."
            }
            (None, Lang::De) => {
                "Es ist hinzugefügt. Es spricht offen: Wer nahe genug ist und die passende Technik \
                 hat, kann mithören und es schalten."
            }
            (None, Lang::Tr) => {
                "Eklendi. Açık konuşuyor: yakında olan ve uygun donanımı bulunan biri onu \
                 dinleyebilir ve açıp kapatabilir."
            }
        }
    }
}

impl Trouble {
    /// What a person is told.
    #[must_use]
    pub const fn say(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::WrongNumber, Lang::En) => {
                "This is not the number on its label, so your home does not use it. Remove it, and \
                 add it again with the number from the label."
            }
            (Self::WrongNumber, Lang::De) => {
                "Das ist nicht die Nummer auf seinem Etikett, deshalb benutzt dein Zuhause es \
                 nicht. Entferne es und füge es mit der Nummer vom Etikett noch einmal hinzu."
            }
            (Self::WrongNumber, Lang::Tr) => {
                "Bu, etiketindeki numara değil; bu yüzden evin onu kullanmıyor. Cihazı kaldır ve \
                 etiketteki numarayla yeniden ekle."
            }
            (Self::NoNumber, Lang::En) => {
                "A lock is only used with the number on its label. Remove it, and add it again \
                 with that number."
            }
            (Self::NoNumber, Lang::De) => {
                "Ein Schloss wird nur mit der Nummer auf seinem Etikett benutzt. Entferne es und \
                 füge es mit dieser Nummer noch einmal hinzu."
            }
            (Self::NoNumber, Lang::Tr) => {
                "Bir kilit yalnızca etiketindeki numarayla kullanılır. Cihazı kaldır ve bu \
                 numarayla yeniden ekle."
            }
            (Self::Weak, Lang::En) => {
                "It opens a door and does not protect itself well enough for that, so your home \
                 does not use it. Remove it."
            }
            (Self::Weak, Lang::De) => {
                "Es öffnet eine Tür und schützt sich dafür nicht gut genug, deshalb benutzt dein \
                 Zuhause es nicht. Entferne es."
            }
            (Self::Weak, Lang::Tr) => {
                "Bir kapı açıyor ama bunun için yeterince iyi korunmuyor; bu yüzden evin onu \
                 kullanmıyor. Cihazı kaldır."
            }
            (Self::NoKey, Lang::En) => {
                "Your home and the device could not agree on how to speak safely, so it is not \
                 used. Remove it, bring it closer, and add it again."
            }
            (Self::NoKey, Lang::De) => {
                "Dein Zuhause und das Gerät konnten sich nicht einigen, wie sie sicher sprechen, \
                 deshalb wird es nicht benutzt. Entferne es, bring es näher heran und füge es noch \
                 einmal hinzu."
            }
            (Self::NoKey, Lang::Tr) => {
                "Evin ile cihaz güvenli konuşma konusunda anlaşamadı; bu yüzden kullanılmıyor. \
                 Cihazı kaldır, yaklaştır ve yeniden ekle."
            }
        }
    }
}

/// Which of the keys that a device asks for it gets. Security 0 is none of
/// them: a device that knows something better does not need it.
pub(super) fn grant(
    wanted: &[Class],
    opens_a_house: bool,
    has_number: bool,
) -> Result<Vec<Class>, Trouble> {
    let mut granted: Vec<Class> = wanted
        .iter()
        .copied()
        .filter(|class| *class != Class::Legacy)
        .collect();
    if opens_a_house && !granted.contains(&Class::AccessControl) {
        return Err(Trouble::Weak);
    }
    let needs_number = granted.iter().any(|class| class.needs_number());
    if needs_number && !has_number {
        if opens_a_house {
            return Err(Trouble::NoNumber);
        }
        granted.retain(|class| !class.needs_number());
        if granted.is_empty() {
            return Err(Trouble::NoNumber);
        }
    }
    if granted.is_empty() {
        Err(Trouble::NoKey)
    } else {
        Ok(granted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LANGS: [Lang; 3] = [Lang::En, Lang::De, Lang::Tr];

    fn device(generic: u8, classes: &[u8], key: Option<Class>) -> Device {
        Device {
            node: 5,
            kind: Kind {
                basic: 4,
                generic,
                specific: 1,
            },
            classes: classes.to_vec(),
            sealed: None,
            key,
            trouble: None,
        }
    }

    #[test]
    fn a_device_gets_what_it_asks_for_and_no_more() {
        use Class::{AccessControl, Authenticated, Legacy, Unauthenticated};
        for (wanted, opens, has_number, expected) in [
            (&Class::ALL[..], true, true, Ok(&Class::ALL[..3])),
            (&Class::ALL, false, true, Ok(&Class::ALL[..3])),
            (&Class::ALL, true, false, Err(Trouble::NoNumber)),
            // It works without, and nobody has looked which device it is.
            (&Class::ALL, false, false, Ok(&[Unauthenticated])),
            (&[Authenticated], false, false, Err(Trouble::NoNumber)),
            (&[Unauthenticated], false, false, Ok(&[Unauthenticated])),
            (&[AccessControl], true, true, Ok(&[AccessControl])),
            (&[Authenticated, Legacy], true, true, Err(Trouble::Weak)),
            (&[Unauthenticated], true, true, Err(Trouble::Weak)),
            (&[Legacy], true, true, Err(Trouble::Weak)),
            (&[Legacy], false, true, Err(Trouble::NoKey)),
            (&[], false, true, Err(Trouble::NoKey)),
        ] {
            let granted = grant(wanted, opens, has_number);
            let expected = expected.map(<[Class]>::to_vec);
            assert_eq!(granted, expected, "{wanted:?} {opens} {has_number}");
        }
    }

    #[test]
    fn a_lock_is_used_with_the_best_key_or_the_only_one_it_knows() {
        let (one, two) = (&[SECURITY_0][..], &[SECURITY_0, SECURITY_2][..]);
        let (lock, lamp) = (0x40, 0x10);
        for (generic, classes, key, expected) in [
            (lock, two, Some(Class::AccessControl), None),
            (lock, two, Some(Class::Authenticated), Some(Trouble::Weak)),
            (lock, two, Some(Class::Unauthenticated), Some(Trouble::Weak)),
            (lock, two, Some(Class::Legacy), Some(Trouble::NoKey)),
            (lock, two, None, Some(Trouble::NoKey)),
            (lock, one, Some(Class::Legacy), None),
            (lock, one, None, Some(Trouble::Weak)),
            (lock, &[], None, Some(Trouble::Weak)),
            (lamp, two, Some(Class::Unauthenticated), None),
            (lamp, two, Some(Class::Legacy), Some(Trouble::NoKey)),
            (lamp, two, None, Some(Trouble::NoKey)),
            (lamp, one, None, None),
            (lamp, &[], None, None),
        ] {
            let device = device(generic, classes, key);
            assert_eq!(device.judge(), expected, "{device:?}");
        }
    }

    #[test]
    fn what_anybody_can_have_said_does_not_count() {
        let mut lock = device(0x40, &[0x72], Some(Class::Legacy));
        assert!(
            lock.needs_key_for(0x72),
            "it has not said yet what it says openly"
        );
        lock.sealed = Some(vec![0x62, 0x80]);
        assert!(lock.needs_key_for(0x62) && !lock.needs_key_for(0x72));
        lock.key = Some(Class::Unauthenticated);
        assert!(lock.needs_key_for(0x72));
        lock.key = None;
        assert!(!lock.needs_key_for(0x62));
    }

    /// A lock may say only with its key that it is one.
    #[test]
    fn what_opens_a_house_is_known_by_its_kind_or_by_what_it_can() {
        assert!(device(0x40, &[], None).opens_a_house());
        assert!(!device(0x10, &[0x25], None).opens_a_house());
        for class in [0x62, 0x66, 0x76] {
            assert!(device(0x10, &[class], None).opens_a_house());
            let mut device = device(0x10, &[0x25], None);
            device.sealed = Some(vec![0x20, class]);
            assert!(device.opens_a_house() && device.knows(0x25));
        }
    }

    #[test]
    fn a_person_is_told_in_plain_words_what_it_means() {
        let mut all = Vec::new();
        for lang in LANGS {
            for key in [
                None,
                Some(Class::Legacy),
                Some(Class::Unauthenticated),
                Some(Class::AccessControl),
            ] {
                all.push(device(0x10, &[], key).say(lang));
            }
            for trouble in [
                Trouble::WrongNumber,
                Trouble::NoNumber,
                Trouble::Weak,
                Trouble::NoKey,
            ] {
                let mut device = device(0x40, &[], Some(Class::AccessControl));
                device.trouble = Some(trouble);
                assert_eq!(device.say(lang), trouble.say(lang));
                all.push(trouble.say(lang));
            }
        }
        for text in &all {
            let text = text.to_lowercase();
            for word in [
                "s2",
                "s0",
                "dsk",
                "pin",
                "z-wave",
                "node",
                "security",
                "schlüssel",
                "anahtar",
                " key",
                "encrypt",
                "  ",
            ] {
                assert!(!text.contains(word), "{word}: {text}");
            }
        }
        let count = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), count, "each says something of its own");
    }
}
