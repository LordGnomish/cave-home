// SPDX-License-Identifier: Apache-2.0
//! How things are with the robots that a person has written down.

use super::http::{Address, Fault};
use crate::label::Lang;
use parking_lot::Mutex;
use std::collections::BTreeMap;

/// How things are with a robot at an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// It has not answered yet since the start.
    Connecting,
    Connected,
    /// It does not answer. It is tried again and again.
    Away,
    /// It answers, and not with what the home has to know.
    Unclear,
    /// It wants a password, and the home has none for it.
    NeedsPassword,
    WrongPassword,
    /// Something else is at its address.
    SomethingElse,
}

impl Status {
    pub(super) const fn of(fault: &Fault) -> Self {
        match fault {
            Fault::NoAnswer(_) => Self::Away,
            Fault::Refused(..) | Fault::Odd(_) => Self::Unclear,
            Fault::NeedsPassword => Self::NeedsPassword,
            Fault::WrongPassword => Self::WrongPassword,
            Fault::SomethingElse(_) => Self::SomethingElse,
        }
    }

    /// What is the matter and what to do about it, `None` if there is nothing
    /// to do.
    #[must_use]
    pub const fn message(self, lang: Lang) -> Option<&'static str> {
        let [english, german, turkish] = match self {
            Self::Connecting | Self::Connected => return None,
            Self::Away => [
                "Your robot vacuum does not answer. Check that it is switched on and has Wi-Fi. If \
                 your home network has given it a new address, write that one down.",
                "Dein Saugroboter antwortet nicht. Prüfe, ob er eingeschaltet ist und WLAN hat. Hat \
                 er im Heimnetz eine neue Adresse bekommen, trage diese ein.",
                "Robot süpürgen yanıt vermiyor. Açık mı, Wi-Fi'a bağlı mı, kontrol et. Ev ağında \
                 adresi değiştiyse yenisini yaz.",
            ],
            Self::Unclear => [
                "Your robot vacuum answers, but your home does not understand it. Switch it off and \
                 on again. If that does not help, install the current version of Valetudo on it.",
                "Dein Saugroboter antwortet, aber dein Zuhause versteht ihn nicht. Schalte ihn aus \
                 und wieder ein. Hilft das nicht, installiere die aktuelle Version von Valetudo \
                 auf ihm.",
                "Robot süpürgen yanıt veriyor ama evin onu anlamıyor. Onu kapatıp yeniden aç. İşe \
                 yaramazsa Valetudo'nun güncel sürümünü yükle.",
            ],
            Self::NeedsPassword => [
                "Your robot vacuum asks for a name and a password. Write down the ones you have \
                 set on its page.",
                "Dein Saugroboter fragt nach Name und Passwort. Trage die ein, die du auf seiner \
                 Seite festgelegt hast.",
                "Robot süpürgen ad ve şifre istiyor. Sayfasında belirlediklerini yaz.",
            ],
            Self::WrongPassword => [
                "Your robot vacuum does not take this name and password. Check them and try again.",
                "Dein Saugroboter nimmt diesen Namen und dieses Passwort nicht an. Prüfe beides und \
                 versuche es noch einmal.",
                "Robot süpürgen bu adı ve şifreyi kabul etmiyor. İkisini de kontrol et ve yeniden \
                 dene.",
            ],
            Self::SomethingElse => [
                "There is no robot vacuum at this address that your home can talk to. Check the \
                 address.",
                "Unter dieser Adresse ist kein Saugroboter, mit dem dein Zuhause sprechen kann. \
                 Prüfe die Adresse.",
                "Bu adreste evinin konuşabileceği bir robot süpürge yok. Adresi kontrol et.",
            ],
        };
        Some(match lang {
            Lang::En => english,
            Lang::De => german,
            Lang::Tr => turkish,
        })
    }
}

/// The status of each address, in the order in which they were written down.
pub struct Statuses(Mutex<BTreeMap<String, Status>>);

impl Statuses {
    pub fn new<'a>(addresses: impl Iterator<Item = &'a Address>) -> Self {
        let statuses = addresses.map(|address| (address.to_string(), Status::Connecting));
        Self(Mutex::new(statuses.collect()))
    }

    pub fn list(&self) -> Vec<(String, Status)> {
        self.0.lock().clone().into_iter().collect()
    }

    /// Note `status`, and have the log say it if it is news.
    pub fn say(&self, address: &Address, status: Status) {
        let address = address.to_string();
        let before = self.0.lock().insert(address.clone(), status);
        if before == Some(status) {
            return;
        }
        match status.message(Lang::En) {
            Some(message) => {
                tracing::warn!(target: "cave_home_vacuum", "{address}: {message}");
            }
            None if before != Some(Status::Connecting) => {
                tracing::warn!(target: "cave_home_vacuum", "{address}: your robot vacuum answers again");
            }
            None => {}
        }
    }
}
