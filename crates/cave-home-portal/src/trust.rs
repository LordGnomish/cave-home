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
    /// The same as Windows has it.
    pub thumbprint: &'a str,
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

/// A thing to do on a phone or a computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// `{}` is what the file is called.
    Do(Words),
    /// Look whether it is the right file, by the fingerprint.
    Compare(Words),
    /// The same with the thumbprint. That is another number, and the only one that
    /// Windows shows
    /// (<https://learn.microsoft.com/en-us/windows-server/networking/technologies/nps/nps-manage-certificates>).
    CompareThumbprint(Words),
}

impl Step {
    /// What it says.
    #[must_use]
    pub const fn words(self) -> Words {
        match self {
            Self::Do(words) | Self::Compare(words) | Self::CompareThumbprint(words) => words,
        }
    }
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

    /// What to do there.
    #[must_use]
    pub const fn steps(self) -> &'static [Step] {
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
            for system in System::ALL {
                let is_open = [("open", "")];
                let is_the_one = view.system == Some(system);
                main.element("details", if is_the_one { &is_open } else { &[] }, |part| {
                    part.text_in("summary", &[], says(system.name()));
                    part.element("ol", &[], |list| {
                        for step in system.steps() {
                            let words = says(step.words()).replace("{}", view.title);
                            let number = match step {
                                Step::Do(_) => None,
                                Step::Compare(_) => Some(view.fingerprint),
                                Step::CompareThumbprint(_) => Some(view.thumbprint),
                            };
                            list.element("li", &[], |item| {
                                item.text(&words);
                                if let Some(number) = number {
                                    item.element("p", &[], |line| {
                                        line.text_in("code", &[], number);
                                    });
                                }
                            });
                        }
                    });
                });
            }
            main.text_in("p", &[("class", "next")], says(THEN));
            main.text_in("a", &[("href", view.address)], view.address);
        })
    }

    /// The same page while there is no file that a phone could go by.
    #[must_use]
    pub fn no_trust(&self) -> String {
        let says = |words: Words| words.text(self.lang);
        let title = format!("{} – {}", says(TITLE), self.theme.brand);
        self.card(&title, |main| {
            main.text_in("h1", &[], says(TITLE));
            main.text_in("p", &[("class", "next")], says(NO_FILE));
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
        "On the way to you somebody could have put another file in its place. So compare the letters and digits as it is written below. Your hub shows them too, with: sudo cave-home certificate",
        "Unterwegs könnte jemand die Datei ausgetauscht haben. Vergleiche deshalb die Buchstaben und Ziffern, wie es unten steht. Auch dein Hub zeigt sie, mit: sudo cave-home certificate",
        "Yolda birisi dosyanın yerine başkasını koymuş olabilir. Bu yüzden harfleri ve rakamları aşağıda yazdığı gibi karşılaştır. Hub'ın da onları şununla gösterir: sudo cave-home certificate";
    /// In place of all of it, while the hub cannot use what it has made.
    NO_FILE =
        "There is no file for your phone right now, because your hub is missing a part of it. The log of your hub says what to do: sudo journalctl -u cave-home",
        "Im Moment gibt es keine Datei für dein Handy, weil deinem Hub ein Teil davon fehlt. Das Protokoll deines Hubs sagt, was zu tun ist: sudo journalctl -u cave-home",
        "Şu anda telefonun için dosya yok, çünkü hub'ında onun bir parçası eksik. Ne yapacağını hub'ının günlüğü söyler: sudo journalctl -u cave-home";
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
        "Every phone, tablet and computer trusts your home already under its name in the internet. The rest here is only for devices, and for whoever opens the address of your home instead.",
        "Unter seinem Namen im Internet vertraut jedes Handy, Tablet und jeder Computer deinem Zuhause schon. Das Übrige hier ist nur für Geräte und für alle, die stattdessen die Adresse deines Zuhauses öffnen.",
        "Her telefon, tablet ve bilgisayar evine internetteki adıyla zaten güveniyor. Buradaki diğer her şey yalnızca cihazlar ve onun yerine evinin adresini açanlar için.";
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

const IOS_STEPS: [Step; 5] = [
    Step::Do(Words {
        en: "Open this page in Safari, load the file and allow it.",
        de: "Öffne diese Seite in Safari, lade die Datei und erlaube es.",
        tr: "Bu sayfayı Safari'de aç, dosyayı indir ve izin ver.",
    }),
    Step::Do(Words {
        en: "Open “Settings” and tap “Profile Downloaded”.",
        de: "Öffne „Einstellungen“ und tippe auf „Profil geladen“.",
        tr: "“Ayarlar”ı aç ve “Profil İndirildi”ye dokun.",
    }),
    Step::Compare(Words {
        en: "Tap “More Details” and then the name of the file. At “SHA-256” there must be this:",
        de: "Tippe auf „Mehr Details“ und dann auf den Namen der Datei. Bei „SHA-256“ muss das hier stehen:",
        tr: "“Daha Fazla Ayrıntı”ya ve sonra dosyanın adına dokun. “SHA-256” yanında şu yazmalı:",
    }),
    Step::Do(Words {
        en: "Is it the same? Then go back and tap “Install”.",
        de: "Ist es dasselbe? Dann geh zurück und tippe auf „Installieren“.",
        tr: "Aynı mı? O zaman geri dön ve “Yükle”ye dokun.",
    }),
    Step::Do(Words {
        en: "Then open “General”, “About”, “Certificate Trust Settings” in the settings, and switch on “{}”. Without this step nothing changes.",
        de: "Öffne dann in den Einstellungen „Allgemein“, „Info“, „Zertifikatsvertrauenseinstellungen“ und schalte „{}“ ein. Ohne diesen Schritt ändert sich nichts.",
        tr: "Sonra ayarlarda “Genel”, “Hakkında”, “Sertifika Güven Ayarları”nı aç ve “{}” seçeneğini etkinleştir. Bu adım olmadan hiçbir şey değişmez.",
    }),
];

const ANDROID_STEPS: [Step; 5] = [
    Step::Do(Words {
        en: "Load the file. Your phone needs a screen lock for the next step.",
        de: "Lade die Datei. Für den nächsten Schritt braucht dein Handy eine Displaysperre.",
        tr: "Dosyayı indir. Sonraki adım için telefonunda ekran kilidi olmalı.",
    }),
    Step::Do(Words {
        en: "Open the settings and look for “CA certificate”. On many phones it is below “Security & privacy”, “Encryption & credentials”, “Install a certificate”.",
        de: "Öffne die Einstellungen und suche nach „CA-Zertifikat“. Auf vielen Handys steht es unter „Sicherheit & Datenschutz“, „Verschlüsselung & Anmeldedaten“, „Ein Zertifikat installieren“.",
        tr: "Ayarları aç ve “CA sertifikası”nı ara. Birçok telefonda “Güvenlik ve gizlilik”, “Şifreleme ve kimlik bilgileri”, “Sertifika yükle” altındadır.",
    }),
    Step::Do(Words {
        en: "Your phone warns you. That is right: only ever install the file of your own home. Go on and choose it.",
        de: "Dein Handy warnt dich. Das ist richtig: Installiere immer nur die Datei deines eigenen Zuhauses. Mach weiter und wähle sie aus.",
        tr: "Telefonun seni uyarır. Bu doğru: yalnızca kendi evinin dosyasını yükle. Devam et ve dosyayı seç.",
    }),
    Step::Do(Words {
        en: "In the settings look for “Trusted credentials”, open “User” and tap “{}”. Your phone shows its letters and digits only now.",
        de: "Suche in den Einstellungen nach „Vertrauenswürdige Anmeldedaten“, öffne „Nutzer“ und tippe auf „{}“. Erst jetzt zeigt dein Handy die Buchstaben und Ziffern.",
        tr: "Ayarlarda “Güvenilir kimlik bilgileri”ni ara, “Kullanıcı”yı aç ve “{}” öğesine dokun. Telefonun harfleri ve rakamları ancak şimdi gösterir.",
    }),
    Step::Compare(Words {
        en: "At “SHA-256” there must be this. If not, remove the file there at once.",
        de: "Bei „SHA-256“ muss das hier stehen. Wenn nicht, entferne die Datei dort sofort.",
        tr: "“SHA-256” yanında şu yazmalı. Yazmıyorsa dosyayı hemen oradan kaldır.",
    }),
];

const WINDOWS_STEPS: [Step; 4] = [
    Step::Do(Words {
        en: "Load the file and open it.",
        de: "Lade die Datei und öffne sie.",
        tr: "Dosyayı indir ve aç.",
    }),
    Step::CompareThumbprint(Words {
        en: "Open “Details” and click on “Thumbprint” at the end of the list. There must be this:",
        de: "Öffne „Details“ und klicke am Ende der Liste auf „Fingerabdruck“. Dort muss das hier stehen:",
        tr: "“Ayrıntılar”ı aç ve listenin sonundaki “Parmak izi”ne tıkla. Orada şu yazmalı:",
    }),
    Step::Do(Words {
        en: "Is it the same? Then open “General” and choose “Install Certificate”.",
        de: "Ist es dasselbe? Dann öffne „Allgemein“ und wähle „Zertifikat installieren“.",
        tr: "Aynı mı? O zaman “Genel”i aç ve “Sertifika Yükle”yi seç.",
    }),
    Step::Do(Words {
        en: "Choose “Current User”, and as the store “Trusted Root Certification Authorities”.",
        de: "Wähle „Aktueller Benutzer“ und als Speicher „Vertrauenswürdige Stammzertifizierungsstellen“.",
        tr: "“Geçerli Kullanıcı”yı, depo olarak da “Güvenilen Kök Sertifika Yetkilileri”ni seç.",
    }),
];

const MAC_STEPS: [Step; 4] = [
    Step::Do(Words {
        en: "Load the file and open it: it is then in “Keychain Access”.",
        de: "Lade die Datei und öffne sie: Sie ist dann in der „Schlüsselbundverwaltung“.",
        tr: "Dosyayı indir ve aç: artık “Anahtar Zinciri Erişimi”ndedir.",
    }),
    Step::Do(Words {
        en: "Double-click “{}” there and open “Details”.",
        de: "Klicke dort doppelt auf „{}“ und öffne „Details“.",
        tr: "Orada “{}” öğesine çift tıkla ve “Ayrıntılar”ı aç.",
    }),
    Step::Compare(Words {
        en: "At the end, at “SHA-256”, there must be this:",
        de: "Am Ende, bei „SHA-256“, muss das hier stehen:",
        tr: "En sonda, “SHA-256” yanında şu yazmalı:",
    }),
    Step::Do(Words {
        en: "Is it the same? Then open “Trust” above it and choose “Always Trust”.",
        de: "Ist es dasselbe? Dann öffne darüber „Vertrauen“ und wähle „Immer vertrauen“.",
        tr: "Aynı mı? O zaman üstteki “Güven”i aç ve “Her Zaman Güven”i seç.",
    }),
];

const FIREFOX_STEPS: [Step; 3] = [
    Step::Do(Words {
        en: "Load the file. If Firefox asks whether to trust it, click on “View”. If not, open the settings of Firefox, look for “View Certificates”, and import the file below “Authorities”.",
        de: "Lade die Datei. Wenn Firefox fragt, ob du ihr vertraust, klicke auf „Ansicht“. Wenn nicht, öffne die Einstellungen von Firefox, suche nach „Zertifikate anzeigen“ und importiere die Datei unter „Zertifizierungsstellen“.",
        tr: "Dosyayı indir. Firefox ona güvenip güvenmediğini sorarsa “Göster”e tıkla. Sormazsa Firefox'un ayarlarını aç, “Sertifikaları göster”i ara ve dosyayı “Makamlar” altında içe aktar.",
    }),
    Step::Compare(Words {
        en: "At “SHA-256” there must be this:",
        de: "Bei „SHA-256“ muss das hier stehen:",
        tr: "“SHA-256” yanında şunlar yazmalı:",
    }),
    Step::Do(Words {
        en: "Is it the same? Then allow the file for websites.",
        de: "Ist es dasselbe? Dann erlaube die Datei für Websites.",
        tr: "Aynı mı? O zaman dosyaya web siteleri için izin ver.",
    }),
];

/// Every text of this module, for the tests.
#[must_use]
pub fn all() -> Vec<Words> {
    let mut all = vec![
        TITLE,
        WHY,
        LOAD,
        COMPARE,
        NO_FILE,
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
        all.extend(system.steps().iter().map(|step| step.words()));
    }
    all
}
