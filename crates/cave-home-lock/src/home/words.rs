// SPDX-License-Identifier: Apache-2.0
//! What a person reads: the names of the things a lock has, who was at the
//! door, and why something was not done (ADR-007, `docs/ui-language.md`).

use super::codes::Fault;
use super::story::Way;
use crate::Lang;
use cave_home_hub::ControlError;
use std::fmt::{self, Write as _};
use thiserror::Error;

/// The longest name a device can have here, in characters.
const LONGEST_NAME: usize = 64;

/// `text` as one line without control characters, and not too long. `None` if
/// nothing is left.
pub fn one_line(text: &str) -> Option<String> {
    let words = text.split(|sign: char| sign.is_whitespace() || sign.is_control());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    let line: String = words.join(" ").chars().take(LONGEST_NAME).collect();
    let line = line.trim_end();
    (!line.is_empty()).then(|| line.to_owned())
}

const fn of(language: Lang, [english, german, turkish]: [&'static str; 3]) -> &'static str {
    match language {
        Lang::En => english,
        Lang::De => german,
        Lang::Tr => turkish,
    }
}

/// A thing of a lock that is called like the lock, with a word behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The lock itself, and the door it is on.
    Itself,
    Battery,
    BatteryCharging,
    DoorSensorBattery,
    KeypadBattery,
    Ring,
}

impl Part {
    pub fn name(self, device: &str, language: Lang) -> String {
        let word = match self {
            Self::Itself => return device.to_owned(),
            Self::Battery => ["Battery", "Batterie", "Pil"],
            Self::BatteryCharging => ["Battery charging", "Batterie lädt", "Pil şarjı"],
            Self::DoorSensorBattery => [
                "Door sensor battery",
                "Batterie des Türsensors",
                "Kapı sensörü pili",
            ],
            Self::KeypadBattery => ["Keypad battery", "Batterie des Keypads", "Tuş takımı pili"],
            Self::Ring => ["Doorbell", "Klingel", "Kapı zili"],
        };
        format!("{device} {}", of(language, word))
    }
}

/// Who has moved the bolt: `person`, if the household has given the number of
/// the lock a name, or else how it was done.
pub fn who(way: Way, person: Option<&str>, language: Lang) -> String {
    if let Some(person) = person {
        return person.to_owned();
    }
    let word = match way {
        Way::App => ["Nuki app", "Nuki App", "Nuki uygulaması"],
        Way::AutoUnlock => [
            "Phone that came home",
            "Handy, das nach Hause kam",
            "Eve gelen telefon",
        ],
        Way::Keypad => ["Code at the keypad", "Code am Keypad", "Tuş takımında kod"],
        Way::Fingerprint => [
            "Finger at the keypad",
            "Finger am Keypad",
            "Tuş takımında parmak",
        ],
        Way::KeypadButton => [
            "Button at the keypad",
            "Taste am Keypad",
            "Tuş takımının düğmesi",
        ],
        Way::Fob => ["Remote control", "Fernbedienung", "Uzaktan kumanda"],
        Way::Button => ["Button at the lock", "Taste am Schloss", "Kilidin düğmesi"],
        Way::AutoLock => ["The lock itself", "Das Schloss selbst", "Kilidin kendisi"],
        Way::Schedule => [
            "The lock itself, at a set time",
            "Das Schloss selbst, zur eingestellten Zeit",
            "Kilidin kendisi, ayarlanan saatte",
        ],
        Way::Matter => [
            "Another smart home app",
            "Eine andere Smart-Home-App",
            "Başka bir akıllı ev uygulaması",
        ],
        Way::Home => ["Your home", "Dein Zuhause", "Evin"],
        Way::Program => [
            "Another program in your home",
            "Ein anderes Programm in deinem Zuhause",
            "Evindeki başka bir program",
        ],
    };
    of(language, word).to_owned()
}

/// Why a lock has not done something, or why nobody knows whether it has. The
/// sentences are for whoever has asked for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NotDone {
    #[error("the lock is not connected to your home, so nothing was done")]
    NotConnected,
    /// It is connected, and has not subscribed to the topics for commands.
    #[error(
        "the lock takes no commands from your home — switch on `Allow locking` for MQTT in the \
         Nuki app"
    )]
    NotAllowedInTheApp,
    #[error("the lock has not said whether it has done it — look at the door")]
    NoAnswer,
    #[error(
        "the connection to the lock was lost before it was done — nobody knows whether it was, \
         so look at the door"
    )]
    LostMeanwhile,
    #[error("the lock was busy for too long, so nothing was done — try it again")]
    TooLate,
    #[error("the bridge of the lock does not answer, so nothing was done")]
    NoBridge,
    #[error("the bridge of the lock does not reach the lock, or is busy, so nothing was done")]
    OutOfReach,
    #[error("the bridge of the lock does not accept the access code your home has for it")]
    WrongToken,
    #[error("the lock has not done it — look at the door")]
    Failed,
    #[error("your home does not listen to the lock any more — look at the door")]
    Ended,
    #[error("the lock cannot do that")]
    CannotDoThat,
    #[error("the lock needs the code of your household for that")]
    NeedsCode,
    #[error("this is not the code of your household")]
    WrongCode,
    #[error("the wrong code was given too often — wait {} min and try it again", .0.div_ceil(60))]
    TooManyCodes(u64),
    #[error("your home does not unlock this door — look into the settings of your locks")]
    NotFromHere,
    #[error("{0}")]
    Fault(Fault),
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Blocked => "the lock is jammed — look at the door",
            Self::Motor => "the lock tried and could not do it — look at the door",
            Self::Busy => "the lock is doing something else at the moment — try it again",
            Self::Canceled => "somebody has stopped the lock with its button — look at the door",
            Self::NotCalibrated => "the lock has to be set up again in the Nuki app first",
            Self::PositionUnknown => {
                "the lock does not know whether it is locked — look at the door"
            }
            Self::WeakBatteries => "the batteries of the lock are too weak — change them",
            Self::NeedsUpdate => "the lock needs an update in the Nuki app first",
            Self::NotAllowed => {
                "the lock does not allow your home to do that, or not at this time — look into \
                 the Nuki app"
            }
            Self::Other(code) => {
                return write!(
                    f,
                    "the lock has not done it, and gives {code} as the reason — look at the door"
                );
            }
        })
    }
}

impl From<NotDone> for ControlError {
    fn from(why: NotDone) -> Self {
        match why {
            NotDone::NotConnected
            | NotDone::NoAnswer
            | NotDone::LostMeanwhile
            | NotDone::NoBridge
            | NotDone::OutOfReach
            | NotDone::Ended => Self::Unreachable(why.to_string()),
            NotDone::CannotDoThat | NotDone::NotFromHere => Self::NotSupported,
            NotDone::NeedsCode | NotDone::WrongCode => Self::WrongCode(why.to_string()),
            NotDone::TooManyCodes(_) => Self::NoCodeNow(why.to_string()),
            NotDone::NotAllowedInTheApp
            | NotDone::TooLate
            | NotDone::WrongToken
            | NotDone::Failed
            | NotDone::Fault(_) => Self::NotDone(why.to_string()),
        }
    }
}

/// `bytes` in hexadecimal, small letters.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        // Writing to a text does not fail.
        let _ = write!(text, "{byte:02x}");
        text
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_short_line() {
        assert_eq!(
            one_line(" Front\n door\u{7} "),
            Some("Front door".to_owned())
        );
        assert_eq!(one_line("\n \u{0}"), None);
        let long = one_line(&"ö".repeat(100));
        assert_eq!(long.map(|line| line.chars().count()), Some(LONGEST_NAME));
    }

    #[test]
    fn a_person_with_a_name_is_named() {
        assert_eq!(who(Way::Keypad, Some("Ada"), Lang::De), "Ada");
        assert_eq!(who(Way::Keypad, None, Lang::De), "Code am Keypad");
        assert_eq!(Part::Battery.name("Haustür", Lang::De), "Haustür Batterie");
        assert_eq!(Part::Itself.name("Haustür", Lang::De), "Haustür");
    }

    #[test]
    fn the_wait_after_wrong_codes_is_said_in_whole_minutes() {
        for (seconds, minutes) in [(1, "1 min"), (60, "1 min"), (61, "2 min"), (300, "5 min")] {
            let sentence = NotDone::TooManyCodes(seconds).to_string();
            assert!(sentence.contains(minutes), "{seconds}: {sentence}");
        }
    }

    /// The page says something else for each of these: look at the door, look at
    /// the code, wait, or that it cannot be done from here.
    #[test]
    fn the_home_is_told_what_kind_of_reason_it_is() {
        let error = |why: NotDone| ControlError::from(why);
        for why in [
            NotDone::Failed,
            NotDone::TooLate,
            NotDone::WrongToken,
            NotDone::NotAllowedInTheApp,
            NotDone::Fault(Fault::Blocked),
        ] {
            assert_eq!(error(why), ControlError::NotDone(why.to_string()));
        }
        for why in [NotDone::NeedsCode, NotDone::WrongCode] {
            assert_eq!(error(why), ControlError::WrongCode(why.to_string()));
        }
        let wait = NotDone::TooManyCodes(300);
        assert_eq!(error(wait), ControlError::NoCodeNow(wait.to_string()));
        for why in [NotDone::NotFromHere, NotDone::CannotDoThat] {
            assert_eq!(error(why), ControlError::NotSupported);
        }
        for why in [NotDone::NoAnswer, NotDone::NoBridge, NotDone::Ended] {
            assert_eq!(error(why), ControlError::Unreachable(why.to_string()));
        }
    }

    #[test]
    fn no_sentence_has_a_word_for_experts() {
        let faults = [
            Fault::Blocked,
            Fault::Motor,
            Fault::Busy,
            Fault::Canceled,
            Fault::NotCalibrated,
            Fault::PositionUnknown,
            Fault::WeakBatteries,
            Fault::NeedsUpdate,
            Fault::NotAllowed,
            Fault::Other(35),
        ];
        let others = [
            NotDone::NotConnected,
            NotDone::NoAnswer,
            NotDone::LostMeanwhile,
            NotDone::TooLate,
            NotDone::NoBridge,
            NotDone::OutOfReach,
            NotDone::WrongToken,
            NotDone::Failed,
            NotDone::Ended,
            NotDone::CannotDoThat,
            NotDone::NeedsCode,
            NotDone::WrongCode,
            NotDone::NotFromHere,
        ];
        let faults = faults.into_iter().map(NotDone::Fault);
        for sentence in faults.chain(others).map(|why| why.to_string()) {
            let small = sentence.to_lowercase();
            for word in ["topic", "http", "token", "api", "calibrat", "qos", "broker"] {
                assert!(!small.contains(word), "{sentence}");
            }
        }
    }
}
