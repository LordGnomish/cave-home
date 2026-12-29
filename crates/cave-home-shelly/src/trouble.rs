// SPDX-License-Identifier: Apache-2.0
//! What can be the matter with a device, and what to do about it.

use crate::words::{Language, Words};

/// Why a device is not in the home.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// It does not answer.
    Silent,
    /// What answers there is no device of this family.
    Strange,
    /// It has a password that the hub does not know.
    NoPassword,
    /// The password the hub knows is not right.
    WrongPassword,
    /// It lets nobody in for some minutes: somebody has tried wrong passwords.
    Locked,
    /// It is not the device that was meant.
    OtherDevice,
    /// It is in the home by another address already.
    Twice,
    /// Its software is too old for the hub.
    TooOld,
}

impl Trouble {
    /// What is the matter and what to do about it, for the household.
    #[must_use]
    pub const fn message(self, language: Language) -> &'static str {
        let words: Words = match self {
            Self::Silent => [
                "It does not answer. Check that it has power, and that this is still its address.",
                "Es antwortet nicht. Prüfe, ob es Strom hat und ob seine Adresse noch stimmt.",
                "Yanıt vermiyor. Elektriği var mı, adresi hâlâ bu mu, kontrol et.",
            ],
            Self::Strange => [
                "What answers there is not a Shelly device. Check the address.",
                "Was dort antwortet, ist kein Shelly-Gerät. Prüfe die Adresse.",
                "Orada yanıt veren bir Shelly cihazı değil. Adresi kontrol et.",
            ],
            Self::NoPassword => [
                "It has a password. Tell your home what it is.",
                "Es hat ein Passwort. Sag es deinem Zuhause.",
                "Bir şifresi var. Şifreyi evine söyle.",
            ],
            Self::WrongPassword => [
                "Its password is another one. Tell your home the right one.",
                "Sein Passwort ist ein anderes. Sag deinem Zuhause das richtige.",
                "Şifresi başka. Evine doğru şifreyi söyle.",
            ],
            Self::Locked => [
                "It lets nobody in for some minutes, because a wrong password was tried too often. Your home tries again by itself.",
                "Es lässt einige Minuten niemanden herein, weil zu oft ein falsches Passwort versucht wurde. Dein Zuhause versucht es von selbst wieder.",
                "Çok sık yanlış şifre denendiği için birkaç dakika kimseyi içeri almıyor. Evin kendiliğinden yeniden dener.",
            ],
            Self::OtherDevice => [
                "Another device has this address now. Check the address of the one you want.",
                "Diese Adresse hat jetzt ein anderes Gerät. Prüfe die Adresse des richtigen.",
                "Bu adres artık başka bir cihazda. İstediğin cihazın adresini kontrol et.",
            ],
            Self::Twice => [
                "It is in your home by another address already. Remove one of the two.",
                "Es ist schon mit einer anderen Adresse in deinem Zuhause. Entferne eine der beiden.",
                "Evinde zaten başka bir adresle var. İkisinden birini kaldır.",
            ],
            Self::TooOld => [
                "Its software is too old. Update it with the Shelly app.",
                "Seine Software ist zu alt. Aktualisiere sie mit der Shelly-App.",
                "Yazılımı çok eski. Shelly uygulamasıyla güncelle.",
            ],
        };
        language.of(words)
    }
}
