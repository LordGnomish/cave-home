// SPDX-License-Identifier: Apache-2.0
//! What a person reads when something goes wrong, in the languages of the home
//! (ADR-007, `docs/ui-language.md`).

use crate::kind::Language;
use std::fmt;
use std::io;
use std::path::PathBuf;

/// Why something could not be done.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FinderError {
    /// The file with the devices is there and cannot be read.
    #[error("{}", self.message(Language::English))]
    Unreadable { path: PathBuf, reason: io::Error },
    /// The file with the devices cannot be understood. The next start of the home
    /// makes a new one.
    #[error("{}", self.message(Language::English))]
    Damaged { path: PathBuf },
    /// The device is ignored for now, and after a restart it is not.
    #[error("{}", self.message(Language::English))]
    NotSaved { path: PathBuf, reason: String },
    /// There is no device with this id.
    #[error("{}", self.message(Language::English))]
    NotThere,
    /// The program has not started tokio. A person never sees this one.
    #[error("Finder::start has to be called inside a tokio runtime")]
    NoRuntime,
    /// The finder has ended.
    #[error("{}", self.message(Language::English))]
    Stopped,
}

impl FinderError {
    /// The sentence for a person.
    #[must_use]
    pub fn message(&self, language: Language) -> String {
        match self {
            Self::Unreadable { path, reason } => {
                let path = path.display();
                match language {
                    Language::English => format!(
                        "the list of the devices in your home, `{path}`, cannot be read \
                         ({reason}) — make the file readable for cave-home"
                    ),
                    Language::German => format!(
                        "die Liste der Geräte in deinem Zuhause, `{path}`, kann nicht gelesen \
                         werden ({reason}) — mach die Datei für cave-home lesbar"
                    ),
                    Language::Turkish => format!(
                        "evindeki cihazların listesi, `{path}`, okunamıyor ({reason}) — dosyayı \
                         cave-home'un okuyabileceği hâle getir"
                    ),
                }
            }
            Self::Damaged { path } => {
                let path = path.display();
                match language {
                    Language::English => format!(
                        "the list of the devices in your home, `{path}`, is damaged — start your \
                         hub again, and it makes a new one"
                    ),
                    Language::German => format!(
                        "die Liste der Geräte in deinem Zuhause, `{path}`, ist beschädigt — starte \
                         deinen Hub neu, dann legt er eine neue an"
                    ),
                    Language::Turkish => format!(
                        "evindeki cihazların listesi, `{path}`, bozulmuş — hub'ını yeniden başlat, \
                         yenisini oluşturur"
                    ),
                }
            }
            Self::NotSaved { path, reason } => not_saved(path, reason, language),
            Self::NotThere => language
                .of([
                    "this device is not there any more",
                    "dieses Gerät ist nicht mehr da",
                    "bu cihaz artık yok",
                ])
                .to_owned(),
            Self::NoRuntime | Self::Stopped => language
                .of([
                    "your hub is not looking for devices at the moment — restart your hub",
                    "dein Hub sucht gerade nicht nach Geräten — starte deinen Hub neu",
                    "hub'ın şu anda cihaz aramıyor — hub'ını yeniden başlat",
                ])
                .to_owned(),
        }
    }
}

/// What keeps the finder from finding everything. It goes on all the same, and
/// tries again.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Trouble {
    /// This computer is in no network of the home.
    NoNetwork,
    /// The settings name a network that this computer does not have.
    NoSuchNetwork { network: String },
    /// The system does not say in which networks this computer is.
    NetworksUnknown { reason: String },
    /// It cannot listen in a network, mostly because another program has the
    /// port for itself.
    CannotListen { network: String, reason: String },
    /// What was found is not in the file.
    CannotSave { path: PathBuf, reason: String },
    /// There are more devices than the finder remembers.
    TooMany,
}

impl Trouble {
    /// The sentence for a person.
    #[must_use]
    pub fn message(&self, language: Language) -> String {
        match self {
            Self::NoNetwork => language
                .of([
                    "your hub is not connected to your home network, so it cannot find any \
                     devices — check its cable or its Wi-Fi",
                    "dein Hub ist nicht mit deinem Heimnetz verbunden und kann deshalb keine \
                     Geräte finden — prüfe sein Kabel oder sein WLAN",
                    "hub'ın ev ağına bağlı değil, bu yüzden cihaz bulamıyor — kablosunu ya da \
                     Wi-Fi bağlantısını kontrol et",
                ])
                .to_owned(),
            Self::NoSuchNetwork { network } => match language {
                Language::English => format!(
                    "`finder` in configuration.yaml names the network `{network}`, and your hub \
                     has none of that name — `ip link` shows the names of those it has"
                ),
                Language::German => format!(
                    "`finder` in configuration.yaml nennt das Netzwerk `{network}`, und dein Hub \
                     hat keines mit diesem Namen — `ip link` zeigt die Namen von denen, die er hat"
                ),
                Language::Turkish => format!(
                    "configuration.yaml içindeki `finder`, `{network}` ağını söylüyor, ama \
                     hub'ında bu adda bir ağ yok — `ip link` hub'ındaki ağların adlarını gösterir"
                ),
            },
            Self::NetworksUnknown { reason } => match language {
                Language::English => format!(
                    "your hub cannot see your home network ({reason}), so it does not find any \
                     devices; it keeps trying"
                ),
                Language::German => format!(
                    "dein Hub kann dein Heimnetz nicht sehen ({reason}) und findet deshalb keine \
                     Geräte; er versucht es weiter"
                ),
                Language::Turkish => format!(
                    "hub'ın ev ağını göremiyor ({reason}), bu yüzden cihaz bulamıyor; denemeye \
                     devam ediyor"
                ),
            },
            Self::CannotListen { network, reason } => match language {
                Language::English => format!(
                    "your hub may not notice every new device ({network}: {reason}) — another \
                     program on it may be in the way; your hub keeps trying"
                ),
                Language::German => format!(
                    "dein Hub bemerkt vielleicht nicht jedes neue Gerät ({network}: {reason}) — \
                     vielleicht ist ein anderes Programm darauf im Weg; dein Hub versucht es weiter"
                ),
                Language::Turkish => format!(
                    "hub'ın her yeni cihazı fark etmeyebilir ({network}: {reason}) — üzerindeki \
                     başka bir program buna engel olabilir; hub'ın denemeye devam ediyor"
                ),
            },
            Self::CannotSave { path, reason } => not_saved(path, reason, language),
            Self::TooMany => language
                .of([
                    "there are more devices in your network than your hub can show; some are \
                     missing in the list",
                    "in deinem Netzwerk sind mehr Geräte, als dein Hub zeigen kann; einige fehlen \
                     in der Liste",
                    "ağında hub'ının gösterebileceğinden fazla cihaz var; bazıları listede yok",
                ])
                .to_owned(),
        }
    }
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message(Language::English))
    }
}

fn not_saved(path: &std::path::Path, reason: &str, language: Language) -> String {
    let path = path.display();
    match language {
        Language::English => format!(
            "the list of the devices in your home, `{path}`, cannot be saved ({reason}): after \
             the next start your hub may ask again about devices you did not want"
        ),
        Language::German => format!(
            "die Liste der Geräte in deinem Zuhause, `{path}`, kann nicht gespeichert werden \
             ({reason}): Nach dem nächsten Start fragt dein Hub vielleicht noch einmal nach \
             Geräten, die du nicht wolltest"
        ),
        Language::Turkish => format!(
            "evindeki cihazların listesi, `{path}`, kaydedilemiyor ({reason}): bir sonraki \
             açılıştan sonra hub'ın istemediğin cihazları yeniden sorabilir"
        ),
    }
}

/// The file could not be understood.
pub fn damaged(path: &std::path::Path) -> String {
    format!(
        "the list of the devices in your home, `{}`, is damaged: your hub makes a new one, and \
         may ask again about devices you did not want",
        path.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sentence_is_there_in_three_languages_and_without_technical_words() {
        let path = PathBuf::from("/data/x.json");
        let errors = [
            FinderError::Unreadable {
                path: path.clone(),
                reason: io::Error::other("no"),
            },
            FinderError::NotSaved {
                path: path.clone(),
                reason: "no".to_owned(),
            },
            FinderError::NotThere,
            FinderError::Stopped,
            FinderError::Damaged { path: path.clone() },
        ];
        let troubles = [
            Trouble::NoNetwork,
            Trouble::NoSuchNetwork {
                network: "etho".to_owned(),
            },
            Trouble::NetworksUnknown {
                reason: "no".to_owned(),
            },
            Trouble::CannotListen {
                network: "eth0".to_owned(),
                reason: "no".to_owned(),
            },
            Trouble::CannotSave {
                path,
                reason: "no".to_owned(),
            },
            Trouble::TooMany,
        ];
        let sentences = |language| -> Vec<String> {
            let errors = errors.iter().map(|error| error.message(language));
            let troubles = troubles.iter().map(|trouble| trouble.message(language));
            errors.chain(troubles).collect()
        };
        let all = Language::ALL.map(sentences);
        let [english, german, turkish] = &all;
        for ((one, two), three) in english.iter().zip(german).zip(turkish) {
            assert!(one != two && two != three && one != three, "{one}");
        }
        for sentence in all.iter().flatten() {
            let small = sentence.to_lowercase();
            for word in [
                "mdns",
                "ssdp",
                "multicast",
                "socket",
                "udp",
                "port ",
                "interface",
            ] {
                assert!(!small.contains(word), "{sentence}");
            }
        }
        assert_eq!(FinderError::NotThere.to_string(), english[2]);
    }
}
