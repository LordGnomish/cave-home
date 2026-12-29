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

/// A lamp, a lock or a door that has not said how it is since the home was
/// started.
pub const UNKNOWN: Words = Words {
    en: "Unknown",
    de: "Unbekannt",
    tr: "Bilinmiyor",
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

// ---- a room, and everything at once -----------------------------------------

/// The heading of what is in a room, for a screen reader.
pub const DEVICES: Words = Words {
    en: "Devices",
    de: "Geräte",
    tr: "Cihazlar",
};

/// On the page of a room without a device.
pub const EMPTY_ROOM: Words = Words {
    en: "There is nothing in this room yet. Open a device and choose the room there.",
    de: "In diesem Raum ist noch nichts. Öffne ein Gerät und wähle dort den Raum.",
    tr: "Bu odada henüz bir şey yok. Bir cihazı aç ve orada bu odayı seç.",
};

/// The same for a room with a robot, say, which has no tile yet.
pub const UNSHOWN_HERE: Words = Words {
    en: "There is something in this room that has no page here yet.",
    de: "In diesem Raum ist etwas, das hier noch keine Seite hat.",
    tr: "Bu odada henüz sayfası olmayan bir şey var.",
};

/// At the end of the home, above the names of the rooms without a tile.
pub const OTHER_ROOMS: Words = Words {
    en: "Other rooms",
    de: "Weitere Räume",
    tr: "Diğer odalar",
};

/// The button on the page of such a room.
pub const REMOVE_ROOM: Words = Words {
    en: "Remove this room",
    de: "Diesen Raum entfernen",
    tr: "Bu odayı kaldır",
};

/// A button for all lights of a room, or of the home.
pub const LIGHTS_OFF: Words = Words {
    en: "All lights off",
    de: "Alle Lichter aus",
    tr: "Tüm ışıkları kapat",
};

/// A button for all blinds of a room, or of the home.
pub const BLINDS_DOWN: Words = Words {
    en: "All blinds down",
    de: "Alle Rollläden runter",
    tr: "Tüm panjurları indir",
};

/// Behind that button, if something would close besides the blinds. The names
/// of the doors follow, and of what has not said what it is.
pub const CLOSE_THESE_TOO: Words = Words {
    en: "Close these too?",
    de: "Das auch schließen?",
    tr: "Bunlar da kapansın mı?",
};

/// The same where nothing has said that it is a blind.
pub const CLOSE_THESE: Words = Words {
    en: "Close these?",
    de: "Das schließen?",
    tr: "Bunlar kapansın mı?",
};

/// The answer that leaves them alone.
pub const ONLY_BLINDS: Words = Words {
    en: "No, only the blinds",
    de: "Nein, nur die Rollläden",
    tr: "Hayır, yalnızca panjurlar",
};

/// The answer that closes them as well.
pub const EVERYTHING_CLOSED: Words = Words {
    en: "Yes, close everything",
    de: "Ja, alles schließen",
    tr: "Evet, hepsini kapat",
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

/// While a lock or a blind has not said that it is there.
pub const MOVING: Words = Words {
    en: "It is moving. That can take half a minute.",
    de: "Es bewegt sich. Das kann eine halbe Minute dauern.",
    tr: "Hareket ediyor. Yarım dakika sürebilir.",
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

// ---- the page of a device --------------------------------------------------

/// What the links at the top of a page are, for a screen reader.
pub const WAY_BACK: Words = Words {
    en: "Back",
    de: "Zurück",
    tr: "Geri",
};

/// Since when something is as it is. `{}` is a time, and a day in front of it if
/// that was not today.
pub const LAST_CHANGE: Words = Words {
    en: "Last change: {}",
    de: "Letzte Änderung: {}",
    tr: "Son değişiklik: {}",
};

/// In front of the time.
pub const YESTERDAY: Words = Words {
    en: "yesterday",
    de: "gestern",
    tr: "dün",
};

pub const TOMORROW: Words = Words {
    en: "tomorrow",
    de: "morgen",
    tr: "yarın",
};

/// The months, in front of the time.
pub const JANUARY: Words = Words {
    en: "January",
    de: "Januar",
    tr: "Ocak",
};

pub const FEBRUARY: Words = Words {
    en: "February",
    de: "Februar",
    tr: "Şubat",
};

pub const MARCH: Words = Words {
    en: "March",
    de: "März",
    tr: "Mart",
};

pub const APRIL: Words = Words {
    en: "April",
    de: "April",
    tr: "Nisan",
};

pub const MAY: Words = Words {
    en: "May",
    de: "Mai",
    tr: "Mayıs",
};

pub const JUNE: Words = Words {
    en: "June",
    de: "Juni",
    tr: "Haziran",
};

pub const JULY: Words = Words {
    en: "July",
    de: "Juli",
    tr: "Temmuz",
};

pub const AUGUST: Words = Words {
    en: "August",
    de: "August",
    tr: "Ağustos",
};

pub const SEPTEMBER: Words = Words {
    en: "September",
    de: "September",
    tr: "Eylül",
};

pub const OCTOBER: Words = Words {
    en: "October",
    de: "Oktober",
    tr: "Ekim",
};

pub const NOVEMBER: Words = Words {
    en: "November",
    de: "November",
    tr: "Kasım",
};

pub const DECEMBER: Words = Words {
    en: "December",
    de: "Dezember",
    tr: "Aralık",
};

/// The months from January on.
pub(crate) const MONTHS: [Words; 12] = [
    JANUARY, FEBRUARY, MARCH, APRIL, MAY, JUNE, JULY, AUGUST, SEPTEMBER, OCTOBER, NOVEMBER,
    DECEMBER,
];

/// A slider.
pub const BRIGHTNESS: Words = Words {
    en: "Brightness",
    de: "Helligkeit",
    tr: "Parlaklık",
};

/// The button at its left end.
pub const DARKER: Words = Words {
    en: "Darker",
    de: "Dunkler",
    tr: "Daha karanlık",
};

/// The button at its right end.
pub const BRIGHTER: Words = Words {
    en: "Brighter",
    de: "Heller",
    tr: "Daha aydınlık",
};

/// A slider from [`WARM`] to [`COLD`].
pub const WHITE_LIGHT: Words = Words {
    en: "White light",
    de: "Weißes Licht",
    tr: "Beyaz ışık",
};

/// Its left end.
pub const WARM: Words = Words {
    en: "Warm",
    de: "Warm",
    tr: "Sıcak",
};

/// Its right end.
pub const COLD: Words = Words {
    en: "Cold",
    de: "Kalt",
    tr: "Soğuk",
};

/// The button at its left end.
pub const WARMER: Words = Words {
    en: "Warmer",
    de: "Wärmer",
    tr: "Daha sıcak",
};

/// The button at its right end.
pub const COLDER: Words = Words {
    en: "Colder",
    de: "Kälter",
    tr: "Daha soğuk",
};

/// What a light shows.
pub const WARM_WHITE: Words = Words {
    en: "Warm white",
    de: "Warmweiß",
    tr: "Sıcak beyaz",
};

/// What a light shows, and one of its colours.
pub const PLAIN_WHITE: Words = Words {
    en: "White",
    de: "Weiß",
    tr: "Beyaz",
};

/// What a light shows.
pub const COLD_WHITE: Words = Words {
    en: "Cold white",
    de: "Kaltweiß",
    tr: "Soğuk beyaz",
};

/// Above the colours.
pub const COLOUR: Words = Words {
    en: "Colour",
    de: "Farbe",
    tr: "Renk",
};

/// The colours, all around the circle.
pub const RED: Words = Words {
    en: "Red",
    de: "Rot",
    tr: "Kırmızı",
};

pub const ORANGE: Words = Words {
    en: "Orange",
    de: "Orange",
    tr: "Turuncu",
};

pub const YELLOW: Words = Words {
    en: "Yellow",
    de: "Gelb",
    tr: "Sarı",
};

pub const GREEN: Words = Words {
    en: "Green",
    de: "Grün",
    tr: "Yeşil",
};

pub const TURQUOISE: Words = Words {
    en: "Turquoise",
    de: "Türkis",
    tr: "Turkuaz",
};

pub const BLUE: Words = Words {
    en: "Blue",
    de: "Blau",
    tr: "Mavi",
};

pub const PURPLE: Words = Words {
    en: "Purple",
    de: "Lila",
    tr: "Mor",
};

pub const PINK: Words = Words {
    en: "Pink",
    de: "Pink",
    tr: "Pembe",
};

/// The field for all other colours.
pub const OTHER_COLOUR: Words = Words {
    en: "Another colour",
    de: "Andere Farbe",
    tr: "Başka bir renk",
};

/// A list of what the light can play. The names in it are those of the light.
pub const EFFECT: Words = Words {
    en: "Effect",
    de: "Effekt",
    tr: "Efekt",
};

/// In the list while the light plays none.
pub const CHOOSE_EFFECT: Words = Words {
    en: "Choose an effect",
    de: "Effekt wählen",
    tr: "Bir efekt seç",
};

/// A slider.
pub const HOW_FAR_OPEN: Words = Words {
    en: "How far open",
    de: "Wie weit offen",
    tr: "Ne kadar açık",
};

/// The button at its left end.
pub const CLOSE_A_LITTLE: Words = Words {
    en: "Close a little",
    de: "Etwas schließen",
    tr: "Biraz kapat",
};

/// The button at its right end.
pub const OPEN_A_LITTLE: Words = Words {
    en: "Open a little",
    de: "Etwas öffnen",
    tr: "Biraz aç",
};

/// A button that stops a blind or a door.
pub const STOP: Words = Words {
    en: "Stop",
    de: "Stopp",
    tr: "Durdur",
};

/// The slats of a blind, for the buttons and the slider that turn them.
pub const SLATS: Words = Words {
    en: "Slats",
    de: "Lamellen",
    tr: "Lameller",
};

/// How warm it is, above the number.
pub const NOW: Words = Words {
    en: "Now",
    de: "Jetzt",
    tr: "Şimdi",
};

/// How warm it is to be, above the number.
pub const WANTED: Words = Words {
    en: "Wanted",
    de: "Gewünscht",
    tr: "İstenen",
};

/// The lower one of two temperatures.
pub const NOT_COLDER: Words = Words {
    en: "Not colder than",
    de: "Nicht kälter als",
    tr: "En az",
};

/// The other one.
pub const NOT_WARMER: Words = Words {
    en: "Not warmer than",
    de: "Nicht wärmer als",
    tr: "En çok",
};

/// What a thermostat does at this moment.
pub const HEATS: Words = Words {
    en: "Heating now",
    de: "Heizt gerade",
    tr: "Şu an ısıtıyor",
};

/// The same.
pub const COOLS: Words = Words {
    en: "Cooling now",
    de: "Kühlt gerade",
    tr: "Şu an soğutuyor",
};

/// The same.
pub const DRIES: Words = Words {
    en: "Drying now",
    de: "Entfeuchtet gerade",
    tr: "Şu an nem alıyor",
};

/// The list of what a thermostat can do.
pub const MODE: Words = Words {
    en: "Mode",
    de: "Betriebsart",
    tr: "Çalışma şekli",
};

/// It decides itself.
pub const AUTOMATIC: Words = Words {
    en: "Automatic",
    de: "Automatisch",
    tr: "Otomatik",
};

/// Whatever is needed.
pub const HEATING_AND_COOLING: Words = Words {
    en: "Heating and cooling",
    de: "Heizen und kühlen",
    tr: "Isıtma ve soğutma",
};

/// One of them.
pub const HEATING: Words = Words {
    en: "Heating",
    de: "Heizen",
    tr: "Isıtma",
};

/// One of them.
pub const COOLING: Words = Words {
    en: "Cooling",
    de: "Kühlen",
    tr: "Soğutma",
};

/// It takes water out of the air.
pub const DRYING: Words = Words {
    en: "Drying",
    de: "Entfeuchten",
    tr: "Nem alma",
};

/// It moves the air and does nothing else.
pub const FAN_ONLY: Words = Words {
    en: "Fan only",
    de: "Nur Lüfter",
    tr: "Yalnızca fan",
};

/// The list of the settings that a device has for a time or an occasion.
pub const PROGRAMME: Words = Words {
    en: "Programme",
    de: "Programm",
    tr: "Program",
};

/// None of them.
pub const NO_PROGRAMME: Words = Words {
    en: "None",
    de: "Keines",
    tr: "Yok",
};

/// One of them.
pub const SAVING_ENERGY: Words = Words {
    en: "Saving energy",
    de: "Energie sparen",
    tr: "Enerji tasarrufu",
};

/// As fast as it can, for a while.
pub const FULL_POWER: Words = Words {
    en: "Full power",
    de: "Volle Leistung",
    tr: "Tam güç",
};

/// One of them.
pub const COMFORT: Words = Words {
    en: "Comfort",
    de: "Komfort",
    tr: "Konfor",
};

/// For the night.
pub const SLEEP: Words = Words {
    en: "Sleep",
    de: "Schlafen",
    tr: "Uyku",
};

/// It goes by whether somebody moves.
pub const BY_MOVEMENT: Words = Words {
    en: "By movement",
    de: "Nach Bewegung",
    tr: "Harekete göre",
};

/// The list of how fast a fan can run.
pub const FAN_SPEED: Words = Words {
    en: "Fan speed",
    de: "Lüfterstufe",
    tr: "Fan hızı",
};

/// Slowly.
pub const LOW: Words = Words {
    en: "Low",
    de: "Niedrig",
    tr: "Düşük",
};

/// In between.
pub const MEDIUM: Words = Words {
    en: "Medium",
    de: "Mittel",
    tr: "Orta",
};

/// Fast.
pub const HIGH: Words = Words {
    en: "High",
    de: "Hoch",
    tr: "Yüksek",
};

/// The buttons at the ends of the slider for the speed of a fan.
pub const SLOWER: Words = Words {
    en: "Slower",
    de: "Langsamer",
    tr: "Daha yavaş",
};

pub const FASTER: Words = Words {
    en: "Faster",
    de: "Schneller",
    tr: "Daha hızlı",
};

/// A player that plays: music, a film, the news.
pub const PLAYING: Words = Words {
    en: "Playing",
    de: "Läuft",
    tr: "Oynatılıyor",
};

/// One that waits where it is.
pub const PAUSED: Words = Words {
    en: "Paused",
    de: "Pause",
    tr: "Duraklatıldı",
};

/// The buttons of a player.
pub const PLAY: Words = Words {
    en: "Play",
    de: "Abspielen",
    tr: "Oynat",
};

pub const PAUSE: Words = Words {
    en: "Pause",
    de: "Pause",
    tr: "Duraklat",
};

/// Its two buttons that are a drawing, for a screen reader.
pub const PREVIOUS: Words = Words {
    en: "Previous track",
    de: "Vorheriger Titel",
    tr: "Önceki parça",
};

pub const NEXT: Words = Words {
    en: "Next track",
    de: "Nächster Titel",
    tr: "Sonraki parça",
};

/// How loud a player is, next to its slider.
pub const VOLUME: Words = Words {
    en: "Volume",
    de: "Lautstärke",
    tr: "Ses düzeyi",
};

/// The buttons at the ends of that.
pub const QUIETER: Words = Words {
    en: "Quieter",
    de: "Leiser",
    tr: "Sesi azalt",
};

pub const LOUDER: Words = Words {
    en: "Louder",
    de: "Lauter",
    tr: "Sesi artır",
};

/// In place of how loud it is, when it is silent.
pub const MUTED: Words = Words {
    en: "Muted",
    de: "Stumm",
    tr: "Sessiz",
};

/// The button for that, and the one for the end of it.
pub const MUTE: Words = Words {
    en: "Mute",
    de: "Ton aus",
    tr: "Sesi kapat",
};

pub const UNMUTE: Words = Words {
    en: "Sound on",
    de: "Ton an",
    tr: "Sesi aç",
};

/// Above the list of where the sound of a player can come from.
pub const SOURCE: Words = Words {
    en: "Source",
    de: "Quelle",
    tr: "Kaynak",
};

/// In a list, as long as the device has not said which one it is.
pub const CHOOSE: Words = Words {
    en: "Please choose",
    de: "Bitte wählen",
    tr: "Lütfen seç",
};

/// Before a garage, a gate or a door opens. The name and the room are in it.
pub const ASK_OPEN: Words = Words {
    en: "Open {}?",
    de: "{} öffnen?",
    tr: "{} açılsın mı?",
};

/// The answer.
pub const YES_OPEN: Words = Words {
    en: "Yes, open",
    de: "Ja, öffnen",
    tr: "Evet, aç",
};

/// The same for a lock.
pub const ASK_UNLOCK: Words = Words {
    en: "Unlock {}?",
    de: "{} entriegeln?",
    tr: "{}: kilit açılsın mı?",
};

/// The answer.
pub const YES_UNLOCK: Words = Words {
    en: "Yes, unlock",
    de: "Ja, entriegeln",
    tr: "Evet, kilidi aç",
};

/// Before a scene that opens one of these. The names of all of them are in it.
pub const ASK_RUN: Words = Words {
    en: "This also opens {}. Run it?",
    de: "Das öffnet auch {}. Starten?",
    tr: "Bu şunları da açar: {}. Başlatılsın mı?",
};

/// The answer.
pub const YES_RUN: Words = Words {
    en: "Yes, run",
    de: "Ja, starten",
    tr: "Evet, başlat",
};

/// The field for the code that a lock wants.
pub const CODE: Words = Words {
    en: "Code",
    de: "Code",
    tr: "Kod",
};

/// The button behind a slider, a colour or a list. Only a page without the
/// script has it.
pub const SET: Words = Words {
    en: "Set",
    de: "Übernehmen",
    tr: "Uygula",
};

/// Above what the same device also measures or does.
pub const SAME_DEVICE: Words = Words {
    en: "Also from this device",
    de: "Vom selben Gerät",
    tr: "Aynı cihazdan",
};

// ---- names and rooms --------------------------------------------------------

/// What opens the form for another name and another room of a device.
pub const NAME_AND_ROOM: Words = Words {
    en: "Name and room",
    de: "Name und Raum",
    tr: "Ad ve oda",
};

/// A field for the room a device is in.
pub const ROOM: Words = Words {
    en: "Room",
    de: "Raum",
    tr: "Oda",
};

/// In place of a room, for a device that is in none.
pub const NO_ROOM: Words = Words {
    en: "No room",
    de: "Kein Raum",
    tr: "Oda yok",
};

/// The field below that, for a room there is not yet.
pub const NEW_ROOM: Words = Words {
    en: "Or a new room",
    de: "Oder ein neuer Raum",
    tr: "Ya da yeni bir oda",
};

/// Whether what belongs to the same device goes to that room too.
pub const TAKE_ALONG: Words = Words {
    en: "Take everything from this device along",
    de: "Alles vom selben Gerät mitnehmen",
    tr: "Aynı cihazdan olan her şey birlikte gelsin",
};

/// The button of a form for names.
pub const SAVE: Words = Words {
    en: "Save",
    de: "Speichern",
    tr: "Kaydet",
};

/// What opens the form for another name of a room.
pub const RENAME_ROOM: Words = Words {
    en: "Rename this room",
    de: "Raum umbenennen",
    tr: "Odanın adını değiştir",
};

// ---- what is not as it should be ----------------------------------------------

/// Above the names of the devices that a page has no tile for.
pub const NOT_SHOWN: Words = Words {
    en: "Also at home, but this page cannot show it yet",
    de: "Auch zuhause, aber diese Seite kann es noch nicht zeigen",
    tr: "Evde bunlar da var, ama bu sayfa henüz gösteremiyor",
};

/// A device has said nothing since the home was started.
pub const NEVER_HEARD: Words = Words {
    en: "Nothing heard from it since your home was started.",
    de: "Seit dem Start deines Zuhauses hat es sich nicht gemeldet.",
    tr: "Evin başladığından beri ondan haber yok.",
};

/// Somebody has pressed a button, and the device has said nothing for a while. Its name is in it.
pub const NO_REACTION: Words = Words {
    en: "{} has not reacted. Try again, or check that it has power.",
    de: "{} hat nicht reagiert. Versuche es noch einmal, oder prüfe, ob es Strom hat.",
    tr: "{} tepki vermedi. Yeniden dene ya da elektriği var mı, kontrol et.",
};

// ---- a danger ---------------------------------------------------------------

/// A sensor has noticed smoke.
pub const SMOKE: Words = Words {
    en: "Smoke!",
    de: "Rauch!",
    tr: "Duman!",
};

/// What to do then.
pub const SMOKE_NEXT: Words = Words {
    en: "Everybody leave the house now, and close the doors behind you. Then call the fire \
         service.",
    de: "Geht jetzt alle aus dem Haus und schließt die Türen hinter euch. Ruft dann die \
         Feuerwehr.",
    tr: "Herkes hemen evden çıksın ve kapıları arkasından kapatsın. Sonra itfaiyeyi arayın.",
};

/// A sensor has noticed gas that burns.
pub const GAS: Words = Words {
    en: "Gas in the air!",
    de: "Gas in der Luft!",
    tr: "Havada gaz var!",
};

/// What to do then. A switch or a plug can make a spark.
pub const GAS_NEXT: Words = Words {
    en: "No flame, and touch no switch and no plug. Open the windows, leave the house, and \
         call for help only from outside.",
    de: "Keine Flamme, und fasst keinen Schalter und keinen Stecker an. Öffnet die Fenster, \
         geht aus dem Haus und ruft erst draußen Hilfe.",
    tr: "Ateş yakmayın, düğmelere ve fişlere dokunmayın. Pencereleri açın, evden çıkın ve \
         yardımı ancak dışarıdan arayın.",
};

/// A sensor has noticed carbon monoxide, which nobody smells.
pub const MONOXIDE: Words = Words {
    en: "Poisonous gas that nobody smells!",
    de: "Giftiges Gas, das niemand riecht!",
    tr: "Kokusu olmayan zehirli gaz!",
};

/// What to do then.
pub const MONOXIDE_NEXT: Words = Words {
    en: "Everybody go out into the fresh air now. Then call the fire service, even if you \
         feel well.",
    de: "Geht jetzt alle an die frische Luft. Ruft dann die Feuerwehr, auch wenn es euch \
         gut geht.",
    tr: "Herkes hemen temiz havaya çıksın. Kendinizi iyi hissetseniz de sonra itfaiyeyi \
         arayın.",
};

/// A sensor has noticed water.
pub const WATER: Words = Words {
    en: "Water where none should be!",
    de: "Wasser, wo keines sein soll!",
    tr: "Olmaması gereken yerde su var!",
};

/// What to do then.
pub const WATER_NEXT: Words = Words {
    en: "Turn off the main water tap. Do not touch anything electric that is wet.",
    de: "Dreht den Haupthahn für das Wasser zu. Fasst nichts Elektrisches an, das nass ist.",
    tr: "Ana su vanasını kapatın. Islanmış elektrikli hiçbir şeye dokunmayın.",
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

/// Below the form, for whoever does not know the password.
pub const FORGOTTEN: Words = Words {
    en: "Forgotten the password?",
    de: "Passwort vergessen?",
    tr: "Şifreyi mi unuttun?",
};

/// Behind it: who else has it.
pub const FORGOTTEN_OTHERS: Words = Words {
    en: "Everybody in your home has the same password, so somebody else may know it.",
    de: "Alle in deinem Zuhause haben dasselbe Passwort, vielleicht weiß es also jemand anders.",
    tr: "Evdeki herkesin şifresi aynıdır, belki bir başkası biliyordur.",
};

/// And where it is written down, with the name of the file.
pub const FORGOTTEN_HUB: Words = Words {
    en: "It is also in the file {} on the computer that runs your home. Whoever has set that up \
         can look there.",
    de: "Es steht auch in der Datei {} auf dem Computer, auf dem dein Zuhause läuft. Wer ihn \
         eingerichtet hat, kann dort nachsehen.",
    tr: "Evini çalıştıran bilgisayardaki {} dosyasında da yazıyor. O bilgisayarı kim kurduysa \
         oraya bakabilir.",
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

/// On the page for signing in, when the hub could not write down that somebody
/// has signed out.
pub const OUT_FOR_NOW: Words = Words {
    en: "You are signed out, but only until your hub starts again: its disk or memory card takes nothing new. Have a look at that, and then sign out once more.",
    de: "Du bist abgemeldet, aber nur bis dein Hub neu startet: Seine Festplatte oder Speicherkarte nimmt nichts Neues an. Sieh dort nach und melde dich dann noch einmal ab.",
    tr: "Çıkış yapıldı, ama yalnızca hub'ın yeniden başlayana kadar: diski ya da hafıza kartı yeni bir şey kaydetmiyor. Ona bir bak, sonra bir kez daha çıkış yap.",
};

// ---- signing out ------------------------------------------------------------

/// The heading of the page for signing out, and the link to it.
pub const SIGN_OUT: Words = Words {
    en: "Sign out",
    de: "Abmelden",
    tr: "Çıkış yap",
};

/// The button for this browser alone.
pub const SIGN_OUT_HERE: Words = Words {
    en: "Sign out here",
    de: "Hier abmelden",
    tr: "Buradan çıkış yap",
};

/// The button for every browser there is.
pub const SIGN_OUT_EVERYWHERE: Words = Words {
    en: "Sign out everywhere",
    de: "Überall abmelden",
    tr: "Her yerden çıkış yap",
};

/// What the second button does, and what it does not.
pub const SIGN_OUT_NOTE: Words = Words {
    en: "Everywhere means every phone, every tablet and every computer. Whoever knows the password can sign in again.",
    de: "Überall heißt: auf jedem Handy, jedem Tablet und jedem Computer. Wer das Passwort kennt, kann sich wieder anmelden.",
    tr: "Her yer: bütün telefonlar, tabletler ve bilgisayarlar. Şifreyi bilen herkes yeniden giriş yapabilir.",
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

/// The same for somebody who is back on that page.
pub const OLD_PAGE_AGAIN: Words = Words {
    en: "Nothing was changed. Try again.",
    de: "Es wurde nichts geändert. Versuche es noch einmal.",
    tr: "Hiçbir şey değişmedi. Yeniden dene.",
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

/// The same for somebody who is on another page.
pub const NO_DEVICE_AGAIN: Words = Words {
    en: "If you still use it, add it again.",
    de: "Wenn du es noch benutzt, füge es neu hinzu.",
    tr: "Hâlâ kullanıyorsan onu yeniden ekle.",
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

/// One of all lights or blinds has not done it. The others have.
pub const NOT_ALL: Words = Words {
    en: "Not everything has responded",
    de: "Nicht alles hat geantwortet",
    tr: "Bazı cihazlar yanıt vermedi",
};

pub const NOT_ALL_NEXT: Words = Words {
    en: "Look what has not changed, and check that it has power.",
    de: "Sieh nach, was sich nicht geändert hat, und prüfe, ob es Strom hat.",
    tr: "Nelerin değişmediğine bak ve elektriği var mı, kontrol et.",
};

/// The device has said so, or the home has no way to ask it.
pub const NOT_POSSIBLE: Words = Words {
    en: "The device cannot do that",
    de: "Das kann das Gerät nicht",
    tr: "Cihaz bunu yapamıyor",
};

/// What to do then.
pub const NOT_POSSIBLE_NEXT: Words = Words {
    en: "Nothing was changed. Look at the device itself, or try something else.",
    de: "Es wurde nichts geändert. Sieh am Gerät selbst nach oder versuche etwas anderes.",
    tr: "Hiçbir şey değişmedi. Cihazın kendisine bak ya da başka bir şey dene.",
};

/// A device was asked, and has not done it.
pub const NOT_DONE: Words = Words {
    en: "The device has not done it",
    de: "Das Gerät hat es nicht getan",
    tr: "Cihaz bunu yapmadı",
};

/// What to do then. A lock may be jammed, or does not take the code.
pub const NOT_DONE_NEXT: Words = Words {
    en: "Have a look at it, and check the code if you have typed one. Then try again.",
    de: "Sieh dort nach, und prüfe den Code, wenn du einen eingegeben hast. Versuche es dann noch einmal.",
    tr: "Ona bir bak, kod yazdıysan onu da kontrol et. Sonra yeniden dene.",
};

/// The lock wants another code.
pub const WRONG_CODE: Words = Words {
    en: "The code is not right",
    de: "Der Code stimmt nicht",
    tr: "Kod doğru değil",
};

/// What to do then.
pub const WRONG_CODE_NEXT: Words = Words {
    en: "Check it and try again.",
    de: "Prüfe ihn und versuche es noch einmal.",
    tr: "Kontrol et ve yeniden dene.",
};

/// The lock has had five codes that did not work.
pub const NO_CODE_NOW: Words = Words {
    en: "The lock takes no code at the moment",
    de: "Das Schloss nimmt gerade keinen Code an",
    tr: "Kilit şu anda kod kabul etmiyor",
};

/// What to do then.
pub const NO_CODE_NOW_NEXT: Words = Words {
    en: "After five that did not work it waits, a minute or longer. Then try again.",
    de: "Nach fünf, die nicht funktioniert haben, wartet es, eine Minute oder länger. Versuche es dann noch einmal.",
    tr: "İşe yaramayan beş koddan sonra bir dakika ya da daha uzun bekler. Sonra yeniden dene.",
};

/// The alarm has had as many.
pub const ALARM_NO_CODE_NOW: Words = Words {
    en: "The alarm takes no code at the moment",
    de: "Der Alarm nimmt gerade keinen Code an",
    tr: "Alarm şu anda kod kabul etmiyor",
};

/// What to do then.
pub const ALARM_NO_CODE_NOW_NEXT: Words = Words {
    en: "After five that did not work it waits, a minute or longer. Then try again.",
    de: "Nach fünf, die nicht funktioniert haben, wartet er, eine Minute oder länger. Versuche es dann noch einmal.",
    tr: "İşe yaramayan beş koddan sonra bir dakika ya da daha uzun bekler. Sonra yeniden dene.",
};

/// A page of before has sent a form that lets people in, without the question.
pub const ASK_FIRST: Words = Words {
    en: "Nothing has opened yet",
    de: "Es wurde noch nichts geöffnet",
    tr: "Henüz bir şey açılmadı",
};

/// What to do then.
pub const ASK_FIRST_NEXT: Words = Words {
    en: "Press the button once more and answer the question.",
    de: "Drücke den Knopf noch einmal und beantworte die Frage.",
    tr: "Düğmeye bir kez daha bas ve soruyu yanıtla.",
};

/// The same for somebody who sees the question.
pub const ANSWER_FIRST: Words = Words {
    en: "Answer the question first.",
    de: "Beantworte zuerst die Frage.",
    tr: "Önce soruyu yanıtla.",
};

/// A room that somebody has removed.
pub const GONE_ROOM: Words = Words {
    en: "This room is no longer in your home",
    de: "Dieser Raum ist nicht mehr in deinem Zuhause",
    tr: "Bu oda artık evinde değil",
};

/// What to do about a device that was to go there.
pub const OTHER_ROOM_NEXT: Words = Words {
    en: "Nothing was changed. Choose another room.",
    de: "Es wurde nichts geändert. Wähle einen anderen Raum.",
    tr: "Hiçbir şey değişmedi. Başka bir oda seç.",
};

/// A room was to get the name of another one.
pub const ROOM_EXISTS: Words = Words {
    en: "There is a room with this name already",
    de: "Einen Raum mit diesem Namen gibt es schon",
    tr: "Bu adda bir oda zaten var",
};

/// A room was to get a name of signs alone.
pub const ROOM_NEEDS_A_NAME: Words = Words {
    en: "A room needs a name with letters or digits",
    de: "Ein Raum braucht einen Namen mit Buchstaben oder Ziffern",
    tr: "Odanın adında harf ya da rakam olmalı",
};

/// What to do about a name that a room cannot have.
pub const OTHER_NAME_NEXT: Words = Words {
    en: "Nothing was changed. Write another name.",
    de: "Es wurde nichts geändert. Schreib einen anderen Namen.",
    tr: "Hiçbir şey değişmedi. Başka bir ad yaz.",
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

// ---- the alarm --------------------------------------------------------------

/// The heading above the alarm.
pub const ALARM: Words = Words {
    en: "The alarm of the house",
    de: "Der Alarm des Hauses",
    tr: "Evin alarmı",
};

/// Nobody watches.
pub const ALARM_OFF: Words = Words {
    en: "Alarm is off",
    de: "Alarm ist aus",
    tr: "Alarm kapalı",
};

/// It is on, and nobody is there.
pub const ALARM_AWAY: Words = Words {
    en: "Alarm is on: nobody is at home",
    de: "Alarm ist an: Niemand ist zuhause",
    tr: "Alarm açık: evde kimse yok",
};

/// It is on, and somebody is there.
pub const ALARM_HOME: Words = Words {
    en: "Alarm is on: somebody is at home",
    de: "Alarm ist an: Jemand ist zuhause",
    tr: "Alarm açık: evde biri var",
};

/// It is on for the night.
pub const ALARM_NIGHT: Words = Words {
    en: "Alarm is on for the night",
    de: "Alarm ist an für die Nacht",
    tr: "Alarm gece için açık",
};

/// It is on for longer.
pub const ALARM_VACATION: Words = Words {
    en: "Alarm is on for the holidays",
    de: "Alarm ist an für den Urlaub",
    tr: "Alarm tatil için açık",
};

/// It is on without a part of it.
pub const ALARM_CUSTOM: Words = Words {
    en: "Alarm is on, without a part of it",
    de: "Alarm ist an, ohne einen Teil davon",
    tr: "Alarm açık, bir bölümü kapalı",
};

/// Somebody leaves.
pub const ALARM_ARMING: Words = Words {
    en: "Alarm goes on: time to leave",
    de: "Alarm geht an: Zeit zu gehen",
    tr: "Alarm açılıyor: çıkma zamanı",
};

/// It has the code, and takes a moment until it is off.
pub const ALARM_DISARMING: Words = Words {
    en: "Alarm is being turned off",
    de: "Alarm wird ausgeschaltet",
    tr: "Alarm kapatılıyor",
};

/// It is about to sound.
pub const ALARM_PENDING: Words = Words {
    en: "Alarm is about to sound: turn it off now",
    de: "Alarm geht gleich los: Schalte ihn jetzt aus",
    tr: "Alarm çalmak üzere: şimdi kapat",
};

/// It sounds.
pub const ALARM_TRIGGERED: Words = Words {
    en: "The alarm sounds. Check the house.",
    de: "Der Alarm geht los. Sieh im Haus nach.",
    tr: "Alarm çalıyor. Evi kontrol et.",
};

/// The button that turns it off.
pub const ALARM_TURN_OFF: Words = Words {
    en: "Turn the alarm off",
    de: "Alarm ausschalten",
    tr: "Alarmı kapat",
};

/// The buttons that turn it on, for when everybody leaves.
pub const ARM_AWAY: Words = Words {
    en: "Turn on: everybody leaves",
    de: "Einschalten: Alle gehen",
    tr: "Aç: herkes çıkıyor",
};

/// … when somebody stays.
pub const ARM_HOME: Words = Words {
    en: "Turn on: somebody stays",
    de: "Einschalten: Jemand bleibt",
    tr: "Aç: evde biri kalıyor",
};

/// … when everybody sleeps.
pub const ARM_NIGHT: Words = Words {
    en: "Turn on: good night",
    de: "Einschalten: Gute Nacht",
    tr: "Aç: iyi geceler",
};

/// … when nobody is there for longer.
pub const ARM_VACATION: Words = Words {
    en: "Turn on: holidays",
    de: "Einschalten: Urlaub",
    tr: "Aç: tatil",
};

/// … without a part of it.
pub const ARM_CUSTOM: Words = Words {
    en: "Turn on: without a part of it",
    de: "Einschalten: Ohne einen Teil davon",
    tr: "Aç: bir bölümü kapalı",
};

/// A window that is open when somebody wants to turn the alarm on.
pub const STILL_OPEN: Words = Words {
    en: "{} is still open.",
    de: "{} ist noch offen.",
    tr: "{} hâlâ açık.",
};

/// What that means.
pub const OPEN_IS_NOT_NOTICED: Words = Words {
    en: "Close it first: the alarm does not notice what is open already.",
    de: "Schließ das zuerst: Der Alarm bemerkt nicht, was schon offen ist.",
    tr: "Önce kapat: alarm, zaten açık olanı fark etmez.",
};

/// The key that takes the last digit back, for a screen reader.
pub const TAKE_BACK: Words = Words {
    en: "Delete the last digit",
    de: "Letzte Ziffer löschen",
    tr: "Son rakamı sil",
};

// ---- the energy of the home -------------------------------------------------

/// The page about the energy of the home, and the link to it.
pub const ENERGY: Words = Words {
    en: "Energy",
    de: "Energie",
    tr: "Enerji",
};

/// The day until now.
pub const TODAY: Words = Words {
    en: "Today",
    de: "Heute",
    tr: "Bugün",
};

/// The week since Monday.
pub const THIS_WEEK: Words = Words {
    en: "This week",
    de: "Diese Woche",
    tr: "Bu hafta",
};

/// The month since the first.
pub const THIS_MONTH: Words = Words {
    en: "This month",
    de: "Dieser Monat",
    tr: "Bu ay",
};

/// What the three links are, for a screen reader.
pub const TIMES: Words = Words {
    en: "Choose the time",
    de: "Zeitraum wählen",
    tr: "Zaman seç",
};

/// What everything in the home has taken together.
pub const HAS_USED: Words = Words {
    en: "Used at home",
    de: "Zuhause verbraucht",
    tr: "Evde kullanılan",
};

/// How much of that did not come from the grid. `{}` is a share.
pub const OF_YOUR_OWN: Words = Words {
    en: "{} of it was your own",
    de: "{} davon war dein eigener Strom",
    tr: "Bunun {} kadarı kendi elektriğindi",
};

/// What the panels on the roof have made.
pub const SUN_MADE: Words = Words {
    en: "Made by the sun",
    de: "Von der Sonne",
    tr: "Güneşten üretilen",
};

/// What came from the grid.
pub const FROM_GRID: Words = Words {
    en: "Taken from the grid",
    de: "Aus dem Netz geholt",
    tr: "Şebekeden alınan",
};

/// What went to the grid.
pub const TO_GRID: Words = Words {
    en: "Given to the grid",
    de: "Ins Netz gegeben",
    tr: "Şebekeye verilen",
};

/// What the battery gave.
pub const FROM_BATTERY: Words = Words {
    en: "Taken from the battery",
    de: "Aus der Batterie geholt",
    tr: "Pilden alınan",
};

/// What went into the battery.
pub const TO_BATTERY: Words = Words {
    en: "Stored in the battery",
    de: "In die Batterie geladen",
    tr: "Pile yüklenen",
};

/// What cars have taken. It is a part of what the home has taken.
pub const INTO_CAR: Words = Words {
    en: "Of that, for the car",
    de: "Davon für das Auto",
    tr: "Bunun arabaya yükleneni",
};

/// What cars have taken, where nobody knows what the home has taken.
pub const FOR_CAR: Words = Words {
    en: "Into the car",
    de: "In das Auto",
    tr: "Arabaya yüklenen",
};

/// Above the picture with an hour or a day in each column.
pub const WHERE_FROM: Words = Words {
    en: "Where it came from",
    de: "Woher er kam",
    tr: "Nereden geldi",
};

/// A part of a column: straight from the roof.
pub const SUN: Words = Words {
    en: "Sun",
    de: "Sonne",
    tr: "Güneş",
};

/// A part of a column.
pub const BATTERY: Words = Words {
    en: "Battery",
    de: "Batterie",
    tr: "Pil",
};

/// A part of a column.
pub const GRID: Words = Words {
    en: "Grid",
    de: "Netz",
    tr: "Şebeke",
};

/// In the list of what is not known.
pub const CAR: Words = Words {
    en: "Car",
    de: "Auto",
    tr: "Araba",
};

/// Opens the numbers behind the picture.
pub const ALL_NUMBERS: Words = Words {
    en: "All numbers",
    de: "Alle Zahlen",
    tr: "Tüm sayılar",
};

/// Above the hours or the days in the table.
pub const TIME: Words = Words {
    en: "When",
    de: "Wann",
    tr: "Ne zaman",
};

/// Above the sums in the table.
pub const TOGETHER: Words = Words {
    en: "Together",
    de: "Zusammen",
    tr: "Toplam",
};

/// The home has not known its meters from the beginning of the time. `{}` is an hour
/// or a day.
pub const COUNTED_SINCE: Words = Words {
    en: "Counted since: {}",
    de: "Gezählt seit: {}",
    tr: "Sayım başlangıcı: {}",
};

/// A part of the home that nobody knows about. `{}` is a list of parts.
pub const NOT_KNOWN: Words = Words {
    en: "Not known: {}",
    de: "Nicht bekannt: {}",
    tr: "Bilinmiyor: {}",
};

/// After the name of a part of the home. `{}` is an hour or a day.
pub const HEARD_LAST: Words = Words {
    en: "nothing heard since {}",
    de: "nichts mehr gehört seit {}",
    tr: "son haber {}",
};

/// What follows from that.
pub const NO_USE: Words = Words {
    en: "Without that, nobody can say how much your home has used.",
    de: "Ohne das kann niemand sagen, wie viel dein Zuhause verbraucht hat.",
    tr: "Bu bilinmeden evinin ne kadar kullandığı söylenemez.",
};

/// Nothing at all is known about the time.
pub const NOTHING_YET: Words = Words {
    en: "Nothing is known about this time yet. Look again in an hour.",
    de: "Über diese Zeit ist noch nichts bekannt. Sieh in einer Stunde noch einmal nach.",
    tr: "Bu zaman hakkında henüz bir şey bilinmiyor. Bir saat sonra yeniden bak.",
};

/// The days of the week, in their order.
pub(crate) const DAYS: [Words; 7] = [
    MONDAY, TUESDAY, WEDNESDAY, THURSDAY, FRIDAY, SATURDAY, SUNDAY,
];

pub const MONDAY: Words = Words {
    en: "Mon",
    de: "Mo",
    tr: "Pzt",
};

pub const TUESDAY: Words = Words {
    en: "Tue",
    de: "Di",
    tr: "Sal",
};

pub const WEDNESDAY: Words = Words {
    en: "Wed",
    de: "Mi",
    tr: "Çar",
};

pub const THURSDAY: Words = Words {
    en: "Thu",
    de: "Do",
    tr: "Per",
};

pub const FRIDAY: Words = Words {
    en: "Fri",
    de: "Fr",
    tr: "Cum",
};

pub const SATURDAY: Words = Words {
    en: "Sat",
    de: "Sa",
    tr: "Cmt",
};

pub const SUNDAY: Words = Words {
    en: "Sun",
    de: "So",
    tr: "Paz",
};

// ---- what the hub has found ---------------------------------------------------

/// The heading of what the hub has found, and the link to it.
pub const NEW_DEVICES: Words = Words {
    en: "New devices",
    de: "Neue Geräte",
    tr: "Yeni cihazlar",
};

pub const HUE_BRIDGE: Words = Words {
    en: "Hue bridge",
    de: "Hue Bridge",
    tr: "Hue köprüsü",
};

pub const LIGHTS: Words = Words {
    en: "LED strip",
    de: "LED-Streifen",
    tr: "LED şerit",
};

/// A device that does not say which of these it is.
pub const SMALL_DEVICE: Words = Words {
    en: "Lamp, socket or other device",
    de: "Lampe, Steckdose oder anderes Gerät",
    tr: "Lamba, priz ya da başka bir cihaz",
};

/// What is built into the walls.
pub const BUILDING: Words = Words {
    en: "Light switches and blinds of the house",
    de: "Lichtschalter und Rollläden des Hauses",
    tr: "Evin ışık anahtarları ve panjurları",
};

pub const INVERTER: Words = Words {
    en: "Solar inverter",
    de: "Wechselrichter der Solaranlage",
    tr: "Güneş paneli invertörü",
};

pub const ROBOT_VACUUM: Words = Words {
    en: "Robot vacuum",
    de: "Saugroboter",
    tr: "Robot süpürge",
};

pub const DOORBELL: Words = Words {
    en: "Doorbell",
    de: "Türklingel",
    tr: "Kapı zili",
};

pub const CAMERA: Words = Words {
    en: "Camera",
    de: "Kamera",
    tr: "Güvenlik kamerası",
};

pub const NETWORK_DEVICE: Words = Words {
    en: "Device for your Wi-Fi",
    de: "Gerät für dein WLAN",
    tr: "Wi-Fi cihazı",
};

pub const RADIO_STICK: Words = Words {
    en: "USB stick for lamps and sensors",
    de: "USB-Stick für Lampen und Sensoren",
    tr: "Lambalar ve sensörler için USB çubuğu",
};

/// The name that a device has given itself.
pub const CALLS_ITSELF: Words = Words {
    en: "It calls itself “{}”.",
    de: "Es nennt sich „{}“.",
    tr: "Kendi adı: “{}”.",
};

pub const NEEDS_THE_BUTTON: Words = Words {
    en: "To add it, somebody has to press the button on it.",
    de: "Zum Hinzufügen muss jemand den Knopf darauf drücken.",
    tr: "Eklemek için birinin üzerindeki düğmeye basması gerekir.",
};

pub const NEEDS_THE_CODE: Words = Words {
    en: "To add it, you need the code on its label or in its instructions.",
    de: "Zum Hinzufügen brauchst du den Code auf seinem Etikett oder in seiner Anleitung.",
    tr: "Eklemek için etiketindeki ya da kılavuzundaki kod gerekir.",
};

pub const NEEDS_ITS_PASSWORD: Words = Words {
    en: "To add it, you need the name and the password for its own app.",
    de: "Zum Hinzufügen brauchst du den Namen und das Passwort für seine eigene App.",
    tr: "Eklemek için kendi uygulamasındaki kullanıcı adı ve şifre gerekir.",
};

pub const NEEDS_ITS_KEY: Words = Words {
    en: "To add it, you need its key. Whoever set it up has that.",
    de: "Zum Hinzufügen brauchst du seinen Schlüssel. Den hat, wer es eingerichtet hat.",
    tr: "Eklemek için cihazın anahtarı gerekir. O, cihazı kuran kişidedir.",
};

pub const NEEDS_A_NEWER_HUB: Words = Words {
    en: "Your hub cannot take this in yet.",
    de: "Das kann dein Hub noch nicht aufnehmen.",
    tr: "Hub'ın bunu henüz ekleyemiyor.",
};

/// The link to the settings of a device.
pub const ITS_SETTINGS: Words = Words {
    en: "Open its settings",
    de: "Einstellungen öffnen",
    tr: "Ayarlarını aç",
};

pub const WHO_ADDS_THEM: Words = Words {
    en: "Not everything here can be added on this page yet. Whoever looks after your hub can add the rest: the command “sudo cave-home found” on the hub says how.",
    de: "Nicht alles hier lässt sich schon auf dieser Seite hinzufügen. Den Rest kann hinzufügen, wer sich um deinen Hub kümmert: Der Befehl „sudo cave-home found“ auf dem Hub sagt, wie.",
    tr: "Buradaki her şey henüz bu sayfadan eklenemiyor. Kalanını hub'ınla ilgilenen kişi ekleyebilir: hub'daki “sudo cave-home found” komutu nasıl yapılacağını söyler.",
};

pub const ADD: Words = Words {
    en: "Add",
    de: "Hinzufügen",
    tr: "Ekle",
};

pub const PRESS_AND_ADD: Words = Words {
    en: "Press the big button on it. Then press “Add” within half a minute.",
    de: "Drücke den großen Knopf darauf. Drücke dann innerhalb einer halben Minute „Hinzufügen“.",
    tr: "Üzerindeki büyük düğmeye bas. Sonra yarım dakika içinde “Ekle”ye bas.",
};

pub const ADDED: Words = Words {
    en: "It is being added. It appears on the page of your home within a minute.",
    de: "Es wird hinzugefügt. In einer Minute erscheint es auf der Seite deines Zuhauses.",
    tr: "Ekleniyor. Bir dakika içinde evinin sayfasında görünür.",
};

pub const NOT_PRESSED: Words = Words {
    en: "The button on the device has not been pressed",
    de: "Der Knopf am Gerät wurde nicht gedrückt",
    tr: "Cihazın üzerindeki düğmeye basılmadı",
};

pub const NOT_PRESSED_NEXT: Words = Words {
    en: "Press it, and then press “Add” within half a minute.",
    de: "Drücke ihn und dann innerhalb einer halben Minute „Hinzufügen“.",
    tr: "Ona bas ve sonra yarım dakika içinde “Ekle”ye bas.",
};

pub const NOTHING_NEW: Words = Words {
    en: "There is nothing new at home.",
    de: "Es ist nichts Neues im Zuhause.",
    tr: "Evde yeni bir şey yok.",
};

pub const STILL_LOOKING: Words = Words {
    en: "Your hub is still looking. Open this page again in a minute.",
    de: "Dein Hub sucht noch. Öffne diese Seite in einer Minute noch einmal.",
    tr: "Hub'ın hâlâ arıyor. Bir dakika sonra bu sayfayı yeniden aç.",
};

pub const DOES_NOT_LOOK: Words = Words {
    en: "Your hub does not look for new devices. Its settings say so.",
    de: "Dein Hub sucht nicht nach neuen Geräten. So steht es in seinen Einstellungen.",
    tr: "Hub'ın yeni cihaz aramıyor. Ayarlarında öyle yazıyor.",
};

// ---- the next days ----------------------------------------------------------

/// The page with what is in the calendars, and the link to it.
pub const NEXT_DAYS: Words = Words {
    en: "The next days",
    de: "Die nächsten Tage",
    tr: "Önümüzdeki günler",
};

/// In place of the name of a calendar that has none.
pub const CALENDAR: Words = Words {
    en: "Calendar",
    de: "Kalender",
    tr: "Takvim",
};

/// In front of the date of today.
pub const ON_THIS_DAY: Words = Words {
    en: "Today",
    de: "Heute",
    tr: "Bugün",
};

/// The same for tomorrow.
pub const ON_THE_NEXT_DAY: Words = Words {
    en: "Tomorrow",
    de: "Morgen",
    tr: "Yarın",
};

pub(crate) const WHOLE_MONDAY: Words = Words {
    en: "Monday",
    de: "Montag",
    tr: "Pazartesi",
};

pub(crate) const WHOLE_TUESDAY: Words = Words {
    en: "Tuesday",
    de: "Dienstag",
    tr: "Salı",
};

pub(crate) const WHOLE_WEDNESDAY: Words = Words {
    en: "Wednesday",
    de: "Mittwoch",
    tr: "Çarşamba",
};

pub(crate) const WHOLE_THURSDAY: Words = Words {
    en: "Thursday",
    de: "Donnerstag",
    tr: "Perşembe",
};

pub(crate) const WHOLE_FRIDAY: Words = Words {
    en: "Friday",
    de: "Freitag",
    tr: "Cuma",
};

pub(crate) const WHOLE_SATURDAY: Words = Words {
    en: "Saturday",
    de: "Samstag",
    tr: "Cumartesi",
};

pub(crate) const WHOLE_SUNDAY: Words = Words {
    en: "Sunday",
    de: "Sonntag",
    tr: "Pazar",
};

/// An entry that has no time.
pub const ALL_DAY: Words = Words {
    en: "all day",
    de: "ganztägig",
    tr: "bütün gün",
};

/// When something begins that goes on over midnight.
pub const FROM: Words = Words {
    en: "from {}",
    de: "ab {}",
    tr: "başlangıç {}",
};

/// When it ends, on its last day.
pub const UNTIL: Words = Words {
    en: "until {}",
    de: "bis {}",
    tr: "bitiş {}",
};

/// In place of the name of an entry that has none.
pub const NO_TITLE: Words = Words {
    en: "No title",
    de: "Ohne Titel",
    tr: "Başlıksız",
};

/// Whoever has written it down is not sure yet.
pub const NOT_CERTAIN: Words = Words {
    en: "not certain yet",
    de: "noch nicht sicher",
    tr: "henüz kesin değil",
};

/// There is no entry.
pub const NOTHING_PLANNED: Words = Words {
    en: "Nothing is planned for the next two weeks.",
    de: "In den nächsten zwei Wochen ist nichts geplant.",
    tr: "Önümüzdeki iki hafta için bir plan yok.",
};

/// A calendar that cannot be read at the moment.
pub const SILENT_CALENDAR: Words = Words {
    en: "{} cannot be reached right now. Its entries are missing here.",
    de: "{} ist gerade nicht erreichbar. Die Einträge daraus fehlen hier.",
    tr: "{} şu anda açılamıyor. İçindekiler burada eksik.",
};

/// More than fits on the page.
pub const MORE_PLANNED: Words = Words {
    en: "There is more in your calendars than fits on this page.",
    de: "In deinen Kalendern steht mehr, als auf diese Seite passt.",
    tr: "Takvimlerinde bu sayfaya sığandan fazlası var.",
};

/// The names of the days, from Monday on.
pub(crate) const WEEKDAYS: [Words; 7] = [
    WHOLE_MONDAY,
    WHOLE_TUESDAY,
    WHOLE_WEDNESDAY,
    WHOLE_THURSDAY,
    WHOLE_FRIDAY,
    WHOLE_SATURDAY,
    WHOLE_SUNDAY,
];

// ---- the lists ---------------------------------------------------------------

/// What the links to the next days and to the lists are, for a screen reader.
pub const PLANS: Words = Words {
    en: "Calendars and lists",
    de: "Kalender und Listen",
    tr: "Takvimler ve listeler",
};

/// In place of the name of a list that has none.
pub const LIST: Words = Words {
    en: "List",
    de: "Liste",
    tr: "Yapılacaklar",
};

/// The field for one more entry of a list.
pub const NEW_ENTRY: Words = Words {
    en: "What is missing?",
    de: "Was fehlt noch?",
    tr: "Ne eksik?",
};

/// The button of an entry that is left, for a screen reader.
pub const TICK_OFF: Words = Words {
    en: "Tick off {}",
    de: "{} abhaken",
    tr: "Yapıldı: {}",
};

/// The same for one that is done.
pub const PUT_BACK: Words = Words {
    en: "Put {} back on the list",
    de: "{} wieder auf die Liste setzen",
    tr: "Listeye geri koy: {}",
};

/// The button that takes an entry out of the list, for a screen reader.
pub const REMOVE_ENTRY: Words = Words {
    en: "Remove {}",
    de: "{} entfernen",
    tr: "Sil: {}",
};

/// Until when something is to be done.
pub const BY: Words = Words {
    en: "by {}",
    de: "bis {}",
    tr: "en geç {}",
};

/// That day is today.
pub const THIS_DAY: Words = Words {
    en: "today",
    de: "heute",
    tr: "bugün",
};

/// What is ticked off.
pub const DONE: Words = Words {
    en: "Done",
    de: "Erledigt",
    tr: "Tamamlananlar",
};

/// The button that takes all of that out of the list.
pub const REMOVE_DONE: Words = Words {
    en: "Remove everything that is done",
    de: "Alles Erledigte entfernen",
    tr: "Tamamlananları sil",
};

/// Nothing is left.
pub const NOTHING_ON_THE_LIST: Words = Words {
    en: "There is nothing left on this list.",
    de: "Auf dieser Liste ist nichts mehr offen.",
    tr: "Bu listede bekleyen bir şey yok.",
};

/// The home cannot read the file of the list.
pub const SILENT_LIST: Words = Words {
    en: "This list cannot be opened right now. Nothing in it is lost. Whoever looks after your hub finds the reason in its log.",
    de: "Diese Liste lässt sich gerade nicht öffnen. Es ist nichts daraus verloren. Wer sich um deinen Hub kümmert, findet den Grund in seinem Protokoll.",
    tr: "Bu liste şu anda açılamıyor. İçindekiler kaybolmadı. Hub'ınla ilgilenen kişi nedenini günlüğünde bulur.",
};

/// More than fits on the page.
pub const MORE_ON_THE_LIST: Words = Words {
    en: "There is more on this list than fits on this page.",
    de: "Auf dieser Liste steht mehr, als auf diese Seite passt.",
    tr: "Bu listede bu sayfaya sığandan fazlası var.",
};

/// Every text, in the order of the table in docs/ui-language.md.
pub const ALL: &[Words] = &[
    OUR_HOME,
    ROOMS,
    DEVICE_WITHOUT_NAME,
    ROOM_WITHOUT_NAME,
    UNKNOWN,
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
    DEVICES,
    EMPTY_ROOM,
    UNSHOWN_HERE,
    OTHER_ROOMS,
    REMOVE_ROOM,
    LIGHTS_OFF,
    BLINDS_DOWN,
    CLOSE_THESE_TOO,
    CLOSE_THESE,
    ONLY_BLINDS,
    EVERYTHING_CLOSED,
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
    MOVING,
    FAILED,
    STANDS_STILL,
    WAY_BACK,
    LAST_CHANGE,
    YESTERDAY,
    TOMORROW,
    JANUARY,
    FEBRUARY,
    MARCH,
    APRIL,
    MAY,
    JUNE,
    JULY,
    AUGUST,
    SEPTEMBER,
    OCTOBER,
    NOVEMBER,
    DECEMBER,
    BRIGHTNESS,
    DARKER,
    BRIGHTER,
    WHITE_LIGHT,
    WARM,
    COLD,
    WARMER,
    COLDER,
    WARM_WHITE,
    PLAIN_WHITE,
    COLD_WHITE,
    COLOUR,
    RED,
    ORANGE,
    YELLOW,
    GREEN,
    TURQUOISE,
    BLUE,
    PURPLE,
    PINK,
    OTHER_COLOUR,
    EFFECT,
    CHOOSE_EFFECT,
    HOW_FAR_OPEN,
    CLOSE_A_LITTLE,
    OPEN_A_LITTLE,
    STOP,
    SLATS,
    NOW,
    WANTED,
    NOT_COLDER,
    NOT_WARMER,
    HEATS,
    COOLS,
    DRIES,
    MODE,
    AUTOMATIC,
    HEATING_AND_COOLING,
    HEATING,
    COOLING,
    DRYING,
    FAN_ONLY,
    PROGRAMME,
    NO_PROGRAMME,
    SAVING_ENERGY,
    FULL_POWER,
    COMFORT,
    SLEEP,
    BY_MOVEMENT,
    FAN_SPEED,
    LOW,
    MEDIUM,
    HIGH,
    SLOWER,
    FASTER,
    PLAYING,
    PAUSED,
    PLAY,
    PAUSE,
    PREVIOUS,
    NEXT,
    VOLUME,
    QUIETER,
    LOUDER,
    MUTED,
    MUTE,
    UNMUTE,
    SOURCE,
    CHOOSE,
    ASK_OPEN,
    YES_OPEN,
    ASK_UNLOCK,
    YES_UNLOCK,
    ASK_RUN,
    YES_RUN,
    CODE,
    SET,
    SAME_DEVICE,
    NAME_AND_ROOM,
    ROOM,
    NO_ROOM,
    NEW_ROOM,
    TAKE_ALONG,
    SAVE,
    RENAME_ROOM,
    NOT_SHOWN,
    NEVER_HEARD,
    NO_REACTION,
    SMOKE,
    SMOKE_NEXT,
    GAS,
    GAS_NEXT,
    MONOXIDE,
    MONOXIDE_NEXT,
    WATER,
    WATER_NEXT,
    SIGN_IN,
    WRONG_ENTRY,
    SLOW_ENTRY,
    FORGOTTEN,
    FORGOTTEN_OTHERS,
    FORGOTTEN_HUB,
    LATER_ENTRY,
    NO_COOKIE_ENTRY,
    OUT_FOR_NOW,
    SIGN_OUT,
    SIGN_OUT_HERE,
    SIGN_OUT_EVERYWHERE,
    SIGN_OUT_NOTE,
    NEW_DEVICES,
    HUE_BRIDGE,
    LIGHTS,
    SMALL_DEVICE,
    BUILDING,
    INVERTER,
    ROBOT_VACUUM,
    DOORBELL,
    CAMERA,
    NETWORK_DEVICE,
    RADIO_STICK,
    CALLS_ITSELF,
    NEEDS_THE_BUTTON,
    NEEDS_THE_CODE,
    NEEDS_ITS_PASSWORD,
    NEEDS_ITS_KEY,
    NEEDS_A_NEWER_HUB,
    ITS_SETTINGS,
    WHO_ADDS_THEM,
    ADD,
    PRESS_AND_ADD,
    ADDED,
    NOT_PRESSED,
    NOT_PRESSED_NEXT,
    NOTHING_NEW,
    STILL_LOOKING,
    DOES_NOT_LOOK,
    BACK_HOME,
    NO_PAGE,
    NO_PAGE_NEXT,
    OLD_PAGE,
    OLD_PAGE_NEXT,
    OLD_PAGE_AGAIN,
    NO_DEVICE,
    NO_DEVICE_NEXT,
    NO_DEVICE_AGAIN,
    SILENT_DEVICE,
    SILENT_DEVICE_NEXT,
    NOT_ALL,
    NOT_ALL_NEXT,
    NOT_POSSIBLE,
    NOT_POSSIBLE_NEXT,
    NOT_DONE,
    NOT_DONE_NEXT,
    WRONG_CODE,
    WRONG_CODE_NEXT,
    NO_CODE_NOW,
    NO_CODE_NOW_NEXT,
    ALARM_NO_CODE_NOW,
    ALARM_NO_CODE_NOW_NEXT,
    ASK_FIRST,
    ASK_FIRST_NEXT,
    ANSWER_FIRST,
    GONE_ROOM,
    OTHER_ROOM_NEXT,
    ROOM_EXISTS,
    ROOM_NEEDS_A_NAME,
    OTHER_NAME_NEXT,
    HUB_PROBLEM,
    HUB_PROBLEM_NEXT,
    ALARM,
    ALARM_OFF,
    ALARM_AWAY,
    ALARM_HOME,
    ALARM_NIGHT,
    ALARM_VACATION,
    ALARM_CUSTOM,
    ALARM_ARMING,
    ALARM_DISARMING,
    ALARM_PENDING,
    ALARM_TRIGGERED,
    ALARM_TURN_OFF,
    ARM_AWAY,
    ARM_HOME,
    ARM_NIGHT,
    ARM_VACATION,
    ARM_CUSTOM,
    STILL_OPEN,
    OPEN_IS_NOT_NOTICED,
    TAKE_BACK,
    ENERGY,
    TODAY,
    THIS_WEEK,
    THIS_MONTH,
    TIMES,
    HAS_USED,
    OF_YOUR_OWN,
    SUN_MADE,
    FROM_GRID,
    TO_GRID,
    FROM_BATTERY,
    TO_BATTERY,
    INTO_CAR,
    FOR_CAR,
    WHERE_FROM,
    SUN,
    BATTERY,
    GRID,
    CAR,
    ALL_NUMBERS,
    TIME,
    TOGETHER,
    COUNTED_SINCE,
    NOT_KNOWN,
    HEARD_LAST,
    NO_USE,
    NOTHING_YET,
    MONDAY,
    TUESDAY,
    WEDNESDAY,
    THURSDAY,
    FRIDAY,
    SATURDAY,
    SUNDAY,
    NEXT_DAYS,
    CALENDAR,
    ON_THIS_DAY,
    ON_THE_NEXT_DAY,
    WHOLE_MONDAY,
    WHOLE_TUESDAY,
    WHOLE_WEDNESDAY,
    WHOLE_THURSDAY,
    WHOLE_FRIDAY,
    WHOLE_SATURDAY,
    WHOLE_SUNDAY,
    ALL_DAY,
    FROM,
    UNTIL,
    NO_TITLE,
    NOT_CERTAIN,
    NOTHING_PLANNED,
    SILENT_CALENDAR,
    MORE_PLANNED,
    PLANS,
    LIST,
    NEW_ENTRY,
    TICK_OFF,
    PUT_BACK,
    REMOVE_ENTRY,
    BY,
    THIS_DAY,
    DONE,
    REMOVE_DONE,
    NOTHING_ON_THE_LIST,
    SILENT_LIST,
    MORE_ON_THE_LIST,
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
