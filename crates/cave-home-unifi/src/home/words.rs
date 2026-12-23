// SPDX-License-Identifier: Apache-2.0
//! What a person reads about the things of a console, in the languages of the
//! home (ADR-007, `docs/ui-language.md`).

use super::address::MacAddress;

/// A language of the home.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    #[default]
    English,
    German,
    Turkish,
}

/// What something about a device is called behind the name of the device:
/// "Front door Motion". The English names are those of Home Assistant 2026.5.2
/// (`strings.json` of `unifiprotect` and `unifi_access`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Doorbell,
    Motion,
    Person,
    Vehicle,
    Animal,
    RecordingMode,
    Privacy,
    /// Whether a device may use the network. Home Assistant calls the same
    /// switch "Blocked" and has it on while the device is not.
    NetworkAccess,
    /// Somebody was let in or not.
    Access,
    /// Whether the door stands open.
    Opening,
}

impl Part {
    /// The name of this part of `device`.
    pub fn name(self, device: &str, language: Language) -> String {
        let [english, german, turkish] = match self {
            Self::Doorbell => ["Doorbell", "Türklingel", "Kapı zili"],
            Self::Motion => ["Motion", "Bewegung", "Hareket"],
            Self::Person => ["Person detected", "Person erkannt", "Kişi algılandı"],
            Self::Vehicle => ["Vehicle detected", "Fahrzeug erkannt", "Araç algılandı"],
            Self::Animal => ["Animal detected", "Tier erkannt", "Hayvan algılandı"],
            Self::RecordingMode => ["Recording mode", "Aufnahmemodus", "Kayıt modu"],
            Self::Privacy => ["Privacy mode", "Privatmodus", "Gizlilik modu"],
            Self::NetworkAccess => ["Network access", "Netzwerkzugang", "Ağ erişimi"],
            Self::Access => ["Access", "Zutritt", "Giriş"],
            Self::Opening => ["Opening", "Öffnung", "Açılma"],
        };
        let part = match language {
            Language::English => english,
            Language::German => german,
            Language::Turkish => turkish,
        };
        format!("{device} {part}")
    }
}

/// What a device without a name is called: the end of its address tells it
/// from others.
pub fn nameless(address: MacAddress, language: Language) -> String {
    let device = match language {
        Language::English => "Device",
        Language::German => "Gerät",
        Language::Turkish => "Cihaz",
    };
    let address = address.to_string();
    let end = address.len().saturating_sub(5);
    format!("{device} {}", address.get(end..).unwrap_or(&address))
}

/// How many characters of a name are kept.
const LONGEST: usize = 64;

/// `text` as one short line, `None` if nothing is left.
pub fn one_line(text: &str) -> Option<String> {
    let text = text.replace(char::is_control, " ");
    let words: Vec<&str> = text.split_whitespace().collect();
    let line: String = words.join(" ").chars().take(LONGEST).collect();
    let line = line.trim_end();
    (!line.is_empty()).then(|| line.to_owned())
}

#[cfg(test)]
mod tests {
    use super::super::address::NoMacAddress;
    use super::*;

    #[test]
    fn a_part_is_called_by_its_device_and_in_the_language_of_the_home() -> Result<(), NoMacAddress>
    {
        for (part, language, name) in [
            (Part::Doorbell, Language::English, "Gate Doorbell"),
            (Part::Person, Language::German, "Gate Person erkannt"),
            (Part::NetworkAccess, Language::Turkish, "Gate Ağ erişimi"),
        ] {
            assert_eq!(part.name("Gate", language), name);
        }
        let name = nameless("00:00:5e:00:53:01".parse()?, Language::German);
        assert_eq!(name, "Gerät 53:01");
        Ok(())
    }

    #[test]
    fn a_name_is_one_short_line() {
        assert_eq!(one_line(" Front \n\tdoor "), Some("Front door".to_owned()));
        assert_eq!(one_line("\u{7}"), None);
        let long = one_line(&"ü".repeat(500)).unwrap_or_default();
        assert_eq!(long.chars().count(), 64);
    }
}
