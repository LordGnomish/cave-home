// SPDX-License-Identifier: Apache-2.0
//! How a phone comes to trust a home: the page about it, and the same steps for the
//! command `cave-home certificate`.
//!
//! A home without a name in the internet signs for itself, and a phone believes that
//! once a person has installed a file (docs/adr/ADR-037). The menus of the systems
//! have their own words for it. They stand here in quotes, as a person reads them
//! there; every other word is one of the home. docs/ui-language.md has all of them.

use crate::page::Pages;
use crate::serving::TRUST_FILE;
use crate::words::Words;

/// What the page shows of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrustView<'a> {
    /// What the file is called in the list of a phone.
    pub title: &'a str,
    /// By which a person knows that it is the right one.
    pub fingerprint: &'a str,
    /// The address of the encrypted page.
    pub address: &'a str,
    /// The system of the reader, as far as the browser says.
    pub system: Option<System>,
}

/// What a phone or a computer runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    /// An iPhone or an iPad.
    Ios,
    Android,
    Windows,
    Mac,
    /// Firefox, on any computer: it has a list of its own.
    Firefox,
}

impl System {
    /// All of them, in the order of the page.
    pub const ALL: [Self; 5] = [
        Self::Ios,
        Self::Android,
        Self::Windows,
        Self::Mac,
        Self::Firefox,
    ];

    /// The one in the header `User-Agent` of a browser. An iPad may say that it is a
    /// Mac.
    #[must_use]
    pub fn of(user_agent: &str) -> Option<Self> {
        let has = |word| user_agent.contains(word);
        if has("iPhone") || has("iPad") {
            Some(Self::Ios)
        } else if has("Android") {
            Some(Self::Android)
        } else if has("Firefox/") {
            Some(Self::Firefox)
        } else if has("Windows") {
            Some(Self::Windows)
        } else if has("Macintosh") {
            Some(Self::Mac)
        } else {
            None
        }
    }

    /// What people call it.
    #[must_use]
    pub const fn name(self) -> Words {
        match self {
            Self::Ios => IOS,
            Self::Android => ANDROID,
            Self::Windows => WINDOWS,
            Self::Mac => MAC,
            Self::Firefox => FIREFOX,
        }
    }

    /// What to do there, after the file has been loaded. `{}` is what the file is
    /// called.
    #[must_use]
    pub const fn steps(self) -> &'static [Words] {
        match self {
            Self::Ios => &IOS_STEPS,
            Self::Android => &ANDROID_STEPS,
            Self::Windows => &WINDOWS_STEPS,
            Self::Mac => &MAC_STEPS,
            Self::Firefox => &FIREFOX_STEPS,
        }
    }
}

impl Pages<'_> {
    /// The page about the encrypted connection.
    #[must_use]
    pub fn trust(&self, view: TrustView<'_>) -> String {
        let says = |words: Words| words.text(self.lang);
        let title = format!("{} – {}", says(TITLE), self.theme.brand);
        self.card(&title, |main| {
            main.text_in("h1", &[], says(TITLE));
            main.text_in("p", &[("class", "next")], says(WHY));
            let file = [("class", "main"), ("href", TRUST_FILE)];
            main.text_in("a", &file, says(LOAD));
            main.text_in("p", &[("class", "next")], says(COMPARE));
            main.element("p", &[], |line| line.text_in("code", &[], view.fingerprint));
            for system in System::ALL {
                let is_open = [("open", "")];
                let is_the_one = view.system == Some(system);
                main.element("details", if is_the_one { &is_open } else { &[] }, |part| {
                    part.text_in("summary", &[], says(system.name()));
                    part.element("ol", &[], |list| {
                        for step in system.steps() {
                            list.text_in("li", &[], &says(*step).replace("{}", view.title));
                        }
                    });
                });
            }
            main.text_in("p", &[("class", "next")], says(THEN));
            main.text_in("a", &[("href", view.address)], view.address);
        })
    }

    /// The page for somebody who has come under a name that the home does not know.
    /// The home is at `address`.
    #[must_use]
    pub fn unknown_name(&self, address: &str) -> String {
        let says = |words: Words| words.text(self.lang);
        let title = format!("{} – {}", says(UNKNOWN_NAME), self.theme.brand);
        self.card(&title, |main| {
            main.text_in("h1", &[], says(UNKNOWN_NAME));
            main.text_in("p", &[("class", "next")], says(KNOWN_NAME));
            main.text_in("a", &[("class", "main"), ("href", address)], address);
            main.text_in("p", &[("class", "next")], says(NEW_NAME));
        })
    }
}

macro_rules! words {
    ($($(#[$about:meta])* $name:ident = $en:literal, $de:literal, $tr:literal;)*) => {
        $($(#[$about])* pub const $name: Words = Words { en: $en, de: $de, tr: $tr };)*
    };
}

words! {
    /// The heading.
    TITLE =
        "Protect the connection to your home",
        "Die Verbindung zu deinem Zuhause schützen",
        "Evinle bağlantını koru";
    WHY =
        "Then nobody else in your network can read along, your password for example. Do this once on each phone, tablet and computer.",
        "Dann kann niemand sonst in deinem Netzwerk mitlesen, zum Beispiel dein Passwort. Mach das einmal auf jedem Handy, Tablet und Computer.",
        "Böylece ağındaki başka kimse, örneğin şifreni, okuyamaz. Bunu her telefonda, tablette ve bilgisayarda bir kez yap.";
    /// The button for the file.
    LOAD =
        "Load the file",
        "Datei laden",
        "Dosyayı indir";
    COMPARE =
        "It is the right file if your phone or computer shows these letters and digits for it. Your hub shows them too, with: sudo cave-home certificate",
        "Es ist die richtige Datei, wenn dein Handy oder Computer diese Buchstaben und Ziffern dafür zeigt. Auch dein Hub zeigt sie, mit: sudo cave-home certificate",
        "Telefonun ya da bilgisayarın dosya için bu harfleri ve rakamları gösteriyorsa doğru dosyadır. Hub'ın da onları şununla gösterir: sudo cave-home certificate";
    /// The same where the hub is.
    COMPARE_AT_THE_HUB =
        "The page and your phone have to show the same letters and digits:",
        "Die Seite und dein Handy müssen dieselben Buchstaben und Ziffern zeigen:",
        "Sayfa ve telefonun aynı harfleri ve rakamları göstermeli:";
    /// In front of the address of this page, for the command.
    OPEN =
        "Open this page on the phone, tablet or computer:",
        "Öffne diese Seite auf dem Handy, Tablet oder Computer:",
        "Telefonda, tablette ya da bilgisayarda bu sayfayı aç:";
    /// For the command. `{}` is the name of a file.
    FOR_DEVICES =
        "For devices that want the certificate of the authority: {}",
        "Für Geräte, die das Zertifikat der Zertifizierungsstelle wollen: {}",
        "Sertifika yetkilisinin sertifikasını isteyen cihazlar için: {}";
    /// For the command, in a home with a certificate from the internet.
    KNOWN_ALREADY =
        "Every phone, tablet and computer trusts your home already. There is nothing to do.",
        "Jedes Handy, Tablet und jeder Computer vertraut deinem Zuhause schon. Es gibt nichts zu tun.",
        "Her telefon, tablet ve bilgisayar evine zaten güveniyor. Yapacak bir şey yok.";
    /// In front of the address of the encrypted page.
    THEN =
        "Then open your home here, and sign in once more:",
        "Öffne dein Zuhause danach hier und melde dich noch einmal an:",
        "Sonra evini buradan aç ve bir kez daha giriş yap:";
    IOS =
        "On an iPhone or iPad",
        "Auf einem iPhone oder iPad",
        "iPhone'da ya da iPad'de";
    ANDROID =
        "On an Android phone or tablet",
        "Auf einem Handy oder Tablet mit Android",
        "Android telefonda ya da tablette";
    WINDOWS =
        "On a computer with Windows",
        "Auf einem Computer mit Windows",
        "Windows bilgisayarda";
    MAC =
        "On a Mac",
        "Auf einem Mac",
        "Mac'te";
    FIREFOX =
        "In Firefox on a computer",
        "In Firefox auf einem Computer",
        "Bilgisayardaki Firefox'ta";
    /// Somebody has come under a name that the home does not know.
    UNKNOWN_NAME =
        "Your home does not know this name",
        "Dein Zuhause kennt diesen Namen nicht",
        "Evin bu adı tanımıyor";
    KNOWN_NAME =
        "Open it at this address:",
        "Öffne es unter dieser Adresse:",
        "Onu bu adresten aç:";
    NEW_NAME =
        "If the name belongs to your home, write it into its settings, after external_url.",
        "Wenn der Name zu deinem Zuhause gehört, trage ihn in seinen Einstellungen hinter external_url ein.",
        "Bu ad evine aitse onu evinin ayarlarında external_url'den sonra yaz.";
}

const IOS_STEPS: [Words; 3] = [
    Words {
        en: "Open this page in Safari, load the file and allow it.",
        de: "Öffne diese Seite in Safari, lade die Datei und erlaube es.",
        tr: "Bu sayfayı Safari'de aç, dosyayı indir ve izin ver.",
    },
    Words {
        en: "Open “Settings”, tap “Profile Downloaded” and then “Install”.",
        de: "Öffne „Einstellungen“, tippe auf „Profil geladen“ und dann auf „Installieren“.",
        tr: "“Ayarlar”ı aç, “Profil İndirildi”ye ve sonra “Yükle”ye dokun.",
    },
    Words {
        en: "Then open “General”, “About”, “Certificate Trust Settings” there, and switch on “{}”. Without this step nothing changes.",
        de: "Öffne dort dann „Allgemein“, „Info“, „Zertifikatsvertrauenseinstellungen“ und schalte „{}“ ein. Ohne diesen Schritt ändert sich nichts.",
        tr: "Sonra orada “Genel”, “Hakkında”, “Sertifika Güven Ayarları”nı aç ve “{}” seçeneğini etkinleştir. Bu adım olmadan hiçbir şey değişmez.",
    },
];

const ANDROID_STEPS: [Words; 3] = [
    Words {
        en: "Load the file. Your phone needs a screen lock for the next step.",
        de: "Lade die Datei. Für den nächsten Schritt braucht dein Handy eine Displaysperre.",
        tr: "Dosyayı indir. Sonraki adım için telefonunda ekran kilidi olmalı.",
    },
    Words {
        en: "Open the settings and look for “CA certificate”. On many phones it is below “Security & privacy”, “Encryption & credentials”, “Install a certificate”.",
        de: "Öffne die Einstellungen und suche nach „CA-Zertifikat“. Auf vielen Handys steht es unter „Sicherheit & Datenschutz“, „Verschlüsselung & Anmeldedaten“, „Ein Zertifikat installieren“.",
        tr: "Ayarları aç ve “CA sertifikası”nı ara. Birçok telefonda “Güvenlik ve gizlilik”, “Şifreleme ve kimlik bilgileri”, “Sertifika yükle” altındadır.",
    },
    Words {
        en: "Your phone warns you. That is right: only ever install the file of your own home. Go on and choose it.",
        de: "Dein Handy warnt dich. Das ist richtig: Installiere immer nur die Datei deines eigenen Zuhauses. Mach weiter und wähle sie aus.",
        tr: "Telefonun seni uyarır. Bu doğru: yalnızca kendi evinin dosyasını yükle. Devam et ve dosyayı seç.",
    },
];

const WINDOWS_STEPS: [Words; 2] = [
    Words {
        en: "Load the file, open it and choose “Install Certificate”.",
        de: "Lade die Datei, öffne sie und wähle „Zertifikat installieren“.",
        tr: "Dosyayı indir, aç ve “Sertifika Yükle”yi seç.",
    },
    Words {
        en: "Choose “Current User”, and as the store “Trusted Root Certification Authorities”.",
        de: "Wähle „Aktueller Benutzer“ und als Speicher „Vertrauenswürdige Stammzertifizierungsstellen“.",
        tr: "“Geçerli Kullanıcı”yı, depo olarak da “Güvenilen Kök Sertifika Yetkilileri”ni seç.",
    },
];

const MAC_STEPS: [Words; 2] = [
    Words {
        en: "Load the file and open it: it is then in “Keychain Access”.",
        de: "Lade die Datei und öffne sie: Sie ist dann in der „Schlüsselbundverwaltung“.",
        tr: "Dosyayı indir ve aç: artık “Anahtar Zinciri Erişimi”ndedir.",
    },
    Words {
        en: "Double-click “{}” there, open “Trust” and choose “Always Trust”.",
        de: "Klicke dort doppelt auf „{}“, öffne „Vertrauen“ und wähle „Immer vertrauen“.",
        tr: "Orada “{}” öğesine çift tıkla, “Güven”i aç ve “Her Zaman Güven”i seç.",
    },
];

const FIREFOX_STEPS: [Words; 2] = [
    Words {
        en: "Load the file. Open the settings of Firefox and look for “View Certificates”.",
        de: "Lade die Datei. Öffne die Einstellungen von Firefox und suche nach „Zertifikate anzeigen“.",
        tr: "Dosyayı indir. Firefox'un ayarlarını aç ve “Sertifikaları göster”i ara.",
    },
    Words {
        en: "Import the file below “Authorities”, and allow it for websites.",
        de: "Importiere die Datei unter „Zertifizierungsstellen“ und erlaube sie für Websites.",
        tr: "Dosyayı “Makamlar” altında içe aktar ve web siteleri için izin ver.",
    },
];

/// Every text of this module, for the tests.
#[must_use]
pub fn all() -> Vec<Words> {
    let mut all = vec![
        TITLE,
        WHY,
        LOAD,
        COMPARE,
        COMPARE_AT_THE_HUB,
        THEN,
        OPEN,
        FOR_DEVICES,
        KNOWN_ALREADY,
        UNKNOWN_NAME,
        KNOWN_NAME,
        NEW_NAME,
    ];
    for system in System::ALL {
        all.push(system.name());
        all.extend(system.steps());
    }
    all
}
