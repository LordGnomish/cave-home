// SPDX-License-Identifier: Apache-2.0
//! What the pages say, in English, German and Turkish.
//!
//! [`crate::label::Phrase`] has the short words of a tile that several kinds of
//! device share. Here is the rest: what only a lock or a sensor says, headings,
//! how the first device gets in, the sign-in, what to do when something does
//! not work. docs/ui-language.md is the source for both; its
//! table "Words on the pages of the Portal" has every text of [`ALL`], and a
//! test compares the two.
//!
//! A text about trouble names what a person notices and what to try next, in
//! words of the home (docs/ui-language.md, "Error-message style").

use crate::label::Lang;

/// One text in every language of the Portal. A language that is missing does
/// not compile.
///
/// `{}` in a text is the place for a value, a file name for example.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Words {
    pub(crate) en: &'static str,
    pub(crate) de: &'static str,
    pub(crate) tr: &'static str,
}

impl Words {
    /// The text in one language.
    #[must_use]
    pub const fn text(self, lang: Lang) -> &'static str {
        match lang {
            Lang::En => self.en,
            Lang::De => self.de,
            Lang::Tr => self.tr,
        }
    }
}

// ---- the home ---------------------------------------------------------------

/// The name of a home that nobody has named.
pub const OUR_HOME: Words = Words {
    en: "Our home",
    de: "Unser Zuhause",
    tr: "Evimiz",
};

/// What the links to the rooms are, for a screen reader.
pub const ROOMS: Words = Words {
    en: "Rooms",
    de: "Räume",
    tr: "Odalar",
};

/// In place of a name that is empty.
pub const DEVICE_WITHOUT_NAME: Words = Words {
    en: "Device without a name",
    de: "Gerät ohne Namen",
    tr: "Adsız cihaz",
};

/// In place of a room name that is empty.
pub const ROOM_WITHOUT_NAME: Words = Words {
    en: "Room without a name",
    de: "Raum ohne Namen",
    tr: "Adsız oda",
};

/// A door or a blind on its way.
pub const OPENING: Words = Words {
    en: "Opening",
    de: "Öffnet sich",
    tr: "Açılıyor",
};

/// The other way.
pub const CLOSING: Words = Words {
    en: "Closing",
    de: "Schließt sich",
    tr: "Kapanıyor",
};

/// A lock on its way.
pub const LOCKING: Words = Words {
    en: "Locking",
    de: "Wird verriegelt",
    tr: "Kilitleniyor",
};

/// The other way.
pub const UNLOCKING: Words = Words {
    en: "Unlocking",
    de: "Wird entriegelt",
    tr: "Kilidi açılıyor",
};

/// A lock that is stuck.
pub const JAMMED: Words = Words {
    en: "Jammed",
    de: "Klemmt",
    tr: "Sıkıştı",
};

/// A sensor for smoke, water, motion and the like has noticed some.
pub const DETECTED: Words = Words {
    en: "Detected",
    de: "Erkannt",
    tr: "Algılandı",
};

/// It has not.
pub const NOTHING_DETECTED: Words = Words {
    en: "Nothing detected",
    de: "Nichts erkannt",
    tr: "Algılanmadı",
};

/// A battery that has to be changed soon.
pub const NEARLY_EMPTY: Words = Words {
    en: "Nearly empty",
    de: "Fast leer",
    tr: "Bitmek üzere",
};

/// A battery that has not.
pub const GOOD: Words = Words {
    en: "Good",
    de: "Gut",
    tr: "İyi",
};

/// A sensor for danger has noticed some.
pub const NOT_SAFE: Words = Words {
    en: "Not safe",
    de: "Nicht sicher",
    tr: "Güvenli değil",
};

/// It has not.
pub const SAFE: Words = Words {
    en: "Safe",
    de: "Sicher",
    tr: "Güvenli",
};

/// A sensor for whether somebody is there.
pub const AT_HOME: Words = Words {
    en: "At home",
    de: "Zuhause",
    tr: "Evde",
};

/// Nobody is.
pub const AWAY: Words = Words {
    en: "Away",
    de: "Unterwegs",
    tr: "Dışarıda",
};

/// What to try when a device on mains power does not answer.
pub const CHECK_POWER: Words = Words {
    en: "Check that it has power.",
    de: "Prüfe, ob es Strom hat.",
    tr: "Elektriği var mı, kontrol et.",
};

/// What to try when a device that usually has a battery does not answer.
pub const CHECK_BATTERY: Words = Words {
    en: "Its battery may be empty. Try a new one.",
    de: "Vielleicht ist die Batterie leer. Versuche es mit einer neuen.",
    tr: "Pili bitmiş olabilir. Yenisini dene.",
};

// ---- the first device -------------------------------------------------------

/// The heading above the three steps.
pub const FIRST_DEVICE: Words = Words {
    en: "How to add your first device",
    de: "So fügst du dein erstes Gerät hinzu",
    tr: "İlk cihazını böyle eklersin",
};

/// The first step.
pub const STEP_WIFI: Words = Words {
    en: "Connect the device, a lamp for example, to your Wi-Fi. Its instructions say how.",
    de: "Verbinde das Gerät, zum Beispiel eine Lampe, mit deinem WLAN. Wie das geht, steht in \
         seiner Anleitung.",
    tr: "Cihazı, örneğin bir lambayı, Wi-Fi ağına bağla. Nasıl yapılacağı kılavuzunda yazar.",
};

/// The second step. The address, the name and the password follow it.
pub const STEP_ENTER: Words = Words {
    en: "Open the settings of the device and enter this:",
    de: "Öffne die Einstellungen des Geräts und trage das hier ein:",
    tr: "Cihazın ayarlarını aç ve şunları gir:",
};

/// The third step.
pub const STEP_APPEARS: Words = Words {
    en: "The device then appears on this page.",
    de: "Danach erscheint das Gerät auf dieser Seite.",
    tr: "Cihaz bundan sonra bu sayfada görünür.",
};

/// Where the device finds the home.
pub const ADDRESS: Words = Words {
    en: "Address",
    de: "Adresse",
    tr: "Adres",
};

/// The name a device signs in with, and the people of the home.
pub const NAME: Words = Words {
    en: "Name",
    de: "Name",
    tr: "Ad",
};

/// The password of a device, and of the people.
pub const PASSWORD: Words = Words {
    en: "Password",
    de: "Passwort",
    tr: "Şifre",
};

/// Where the password of the devices is. `{}` is the name of the file.
pub const PASSWORD_FILE: Words = Words {
    en: "It is in the file {} on your hub.",
    de: "Es steht in der Datei {} auf deinem Hub.",
    tr: "Hub'ındaki {} dosyasında yazıyor.",
};

// ---- the connection to the home ---------------------------------------------

/// The page does not hear from the home any more.
pub const LOST: Words = Words {
    en: "The connection to your home is lost. What you see may be out of date. Check your Wi-Fi.",
    de: "Die Verbindung zu deinem Zuhause ist unterbrochen. Was du siehst, ist vielleicht nicht \
         mehr aktuell. Prüfe dein WLAN.",
    tr: "Evinle bağlantı koptu. Gördüklerin güncel olmayabilir. Wi-Fi bağlantını kontrol et.",
};

/// The page hears from the home again.
pub const BACK: Words = Words {
    en: "Connected to your home again.",
    de: "Wieder mit deinem Zuhause verbunden.",
    tr: "Evinle yeniden bağlantı kuruldu.",
};

/// A button or a sign-in did nothing, and the home did not say why.
pub const FAILED: Words = Words {
    en: "That did not work. Wait a moment and try again.",
    de: "Das hat nicht geklappt. Warte einen Moment und versuche es noch einmal.",
    tr: "Olmadı. Biraz bekle ve yeniden dene.",
};

/// Shown while the page does not follow what happens at home.
pub const STANDS_STILL: Words = Words {
    en: "This page shows how things were when it was opened. Load it again to see what has \
         changed.",
    de: "Diese Seite zeigt, wie es beim Öffnen war. Lade sie neu, um Änderungen zu sehen.",
    tr: "Bu sayfa, açıldığı andaki durumu gösterir. Değişiklikleri görmek için sayfayı yenile.",
};

// ---- signing in -------------------------------------------------------------

/// The heading of the page and its button.
pub const SIGN_IN: Words = Words {
    en: "Sign in",
    de: "Anmelden",
    tr: "Giriş yap",
};

/// The name is not spoken of: it is the same for everybody and in its field
/// from the start.
pub const WRONG_ENTRY: Words = Words {
    en: "The password is not right. Check it and try again.",
    de: "Das Passwort stimmt nicht. Prüfe es und versuche es noch einmal.",
    tr: "Şifre doğru değil. Kontrol et ve yeniden dene.",
};

/// Behind [`WRONG_ENTRY`], when the next try has to wait.
pub const SLOW_ENTRY: Words = Words {
    en: "The next try can take a few seconds.",
    de: "Der nächste Versuch kann ein paar Sekunden dauern.",
    tr: "Bir sonraki deneme birkaç saniye sürebilir.",
};

/// Too many others are signing in at the same moment.
pub const LATER_ENTRY: Words = Words {
    en: "Others are signing in right now. Wait a moment and try again.",
    de: "Gerade melden sich andere an. Warte einen Moment und versuche es noch einmal.",
    tr: "Şu anda başkaları giriş yapıyor. Biraz bekle ve yeniden dene.",
};

/// The browser has not sent back the cookie it got with the page. If it is told
/// to keep none, another one is what helps whoever does not know that.
pub const NO_COOKIE_ENTRY: Words = Words {
    en: "That did not work. Try again. If it happens again, open this page in another app, or \
         on another phone or computer.",
    de: "Das hat nicht geklappt. Versuche es noch einmal. Wenn es wieder passiert, öffne diese \
         Seite mit einer anderen App oder auf einem anderen Handy oder Computer.",
    tr: "Olmadı. Yeniden dene. Yine olursa bu sayfayı başka bir uygulamayla ya da başka bir \
         telefonda veya bilgisayarda aç.",
};

// ---- when something went wrong ----------------------------------------------

/// The way out of every page about a problem.
pub const BACK_HOME: Words = Words {
    en: "Back to your home",
    de: "Zurück zu deinem Zuhause",
    tr: "Ana sayfaya dön",
};

/// There is no page at this address.
pub const NO_PAGE: Words = Words {
    en: "This page does not exist",
    de: "Diese Seite gibt es nicht",
    tr: "Böyle bir sayfa yok",
};

/// What to do then.
pub const NO_PAGE_NEXT: Words = Words {
    en: "Go back to your home and start from there.",
    de: "Geh zurück zu deinem Zuhause und fang dort an.",
    tr: "Ana sayfaya dön ve oradan devam et.",
};

/// The button that was pressed belongs to a page that is no longer valid.
pub const OLD_PAGE: Words = Words {
    en: "This page was open for too long",
    de: "Diese Seite war zu lange offen",
    tr: "Bu sayfa çok uzun süre açık kaldı",
};

/// What to do then.
pub const OLD_PAGE_NEXT: Words = Words {
    en: "Nothing was changed. Go back to your home and press the button again.",
    de: "Es wurde nichts geändert. Geh zurück zu deinem Zuhause und drücke den Knopf noch \
         einmal.",
    tr: "Hiçbir şey değişmedi. Ana sayfaya dön ve düğmeye yeniden bas.",
};

/// The device a button belongs to does not exist any more.
pub const NO_DEVICE: Words = Words {
    en: "This device is no longer in your home",
    de: "Dieses Gerät ist nicht mehr in deinem Zuhause",
    tr: "Bu cihaz artık evinde değil",
};

/// What to do then.
pub const NO_DEVICE_NEXT: Words = Words {
    en: "Go back to your home. If you still use the device, add it again.",
    de: "Geh zurück zu deinem Zuhause. Wenn du das Gerät noch benutzt, füge es neu hinzu.",
    tr: "Ana sayfaya dön. Cihazı hâlâ kullanıyorsan onu yeniden ekle.",
};

/// The device a button belongs to did not answer.
pub const SILENT_DEVICE: Words = Words {
    en: "The device is not responding",
    de: "Das Gerät antwortet nicht",
    tr: "Cihaz yanıt vermiyor",
};

/// What to do then.
pub const SILENT_DEVICE_NEXT: Words = Words {
    en: "Check that it has power and try again.",
    de: "Prüfe, ob es Strom hat, und versuche es noch einmal.",
    tr: "Elektriği var mı, kontrol et ve yeniden dene.",
};

/// Something else went wrong in the hub.
pub const HUB_PROBLEM: Words = Words {
    en: "Your hub had a problem",
    de: "Dein Hub hatte ein Problem",
    tr: "Hub'ında bir sorun oldu",
};

/// What to do then.
pub const HUB_PROBLEM_NEXT: Words = Words {
    en: "Wait a moment and try again. If it happens again, restart your hub.",
    de: "Warte einen Moment und versuche es noch einmal. Wenn es wieder passiert, starte deinen \
         Hub neu.",
    tr: "Biraz bekle ve yeniden dene. Yine olursa hub'ını yeniden başlat.",
};

/// Every text, in the order of the table in docs/ui-language.md.
pub const ALL: &[Words] = &[
    OUR_HOME,
    ROOMS,
    DEVICE_WITHOUT_NAME,
    ROOM_WITHOUT_NAME,
    OPENING,
    CLOSING,
    LOCKING,
    UNLOCKING,
    JAMMED,
    DETECTED,
    NOTHING_DETECTED,
    NEARLY_EMPTY,
    GOOD,
    NOT_SAFE,
    SAFE,
    AT_HOME,
    AWAY,
    CHECK_POWER,
    CHECK_BATTERY,
    FIRST_DEVICE,
    STEP_WIFI,
    STEP_ENTER,
    STEP_APPEARS,
    ADDRESS,
    NAME,
    PASSWORD,
    PASSWORD_FILE,
    LOST,
    BACK,
    FAILED,
    STANDS_STILL,
    SIGN_IN,
    WRONG_ENTRY,
    SLOW_ENTRY,
    LATER_ENTRY,
    NO_COOKIE_ENTRY,
    BACK_HOME,
    NO_PAGE,
    NO_PAGE_NEXT,
    OLD_PAGE,
    OLD_PAGE_NEXT,
    NO_DEVICE,
    NO_DEVICE_NEXT,
    SILENT_DEVICE,
    SILENT_DEVICE_NEXT,
    HUB_PROBLEM,
    HUB_PROBLEM_NEXT,
];

#[cfg(test)]
mod tests {
    use super::ALL;
    use crate::label::{BANNED_JARGON, Lang};

    #[test]
    fn no_text_has_a_word_of_the_technology() {
        for text in ALL {
            for lang in Lang::ALL {
                for banned in BANNED_JARGON {
                    let says = text.text(lang);
                    assert!(!says.contains(banned), "{banned:?} in {says:?}");
                }
            }
        }
    }
}
