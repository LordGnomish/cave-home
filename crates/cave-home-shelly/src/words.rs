// SPDX-License-Identifier: Apache-2.0
//! What a household reads about its devices, in the languages of the home
//! (ADR-007, `docs/ui-language.md`).

/// A language of the home.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    #[default]
    English,
    German,
    Turkish,
}

impl Language {
    pub const ALL: [Self; 3] = [Self::English, Self::German, Self::Turkish];

    /// The one of the three texts that is in this language.
    pub(crate) const fn of(self, [english, german, turkish]: Words) -> &'static str {
        match self {
            Self::English => english,
            Self::German => german,
            Self::Turkish => turkish,
        }
    }
}

/// One text in English, German and Turkish.
pub type Words = [&'static str; 3];

pub const APPARENT_POWER: Words = ["Apparent power", "Scheinleistung", "Görünür güç"];
pub const BATTERY: Words = ["Battery", "Batterie", "Pil"];
pub const BOOST: Words = ["Boost", "Stoßlüftung", "Yoğun havalandırma"];
pub const BREAKER: Words = ["Circuit breaker", "Sicherung", "Sigorta"];
pub const BRIGHTNESS: Words = ["Brightness level", "Lichtverhältnisse", "Işık durumu"];
pub const BUTTON: Words = ["Button", "Taste", "Düğme"];
pub const CABLE: Words = [
    "Cable unplugged",
    "Kabel nicht eingesteckt",
    "Kablo takılı değil",
];
pub const CALIBRATION: Words = ["Calibration", "Kalibrierung", "Kalibrasyon"];
pub const CHANNEL: Words = ["Channel", "Kanal", "Kanal"];
pub const COVER: Words = ["Blind", "Rollladen", "Panjur"];
pub const CURRENT: Words = ["Current", "Strom", "Akım"];
pub const DOOR: Words = ["Door", "Tür", "Kapı"];
pub const ENERGY: Words = ["Energy", "Energie", "Enerji"];
pub const ENERGY_METER: Words = ["Energy meter", "Energiezähler", "Enerji sayacı"];
pub const ENERGY_RETURNED: Words = [
    "Energy returned",
    "Eingespeiste Energie",
    "Geri verilen enerji",
];
pub const ENUM: Words = ["Choice", "Auswahl", "Seçim"];
pub const EXTERNAL_POWER: Words = ["External power", "Externe Stromversorgung", "Harici güç"];
pub const FAN: Words = ["Fan", "Lüfter", "Fan"];
pub const FIRMWARE: Words = ["Update", "Aktualisierung", "Güncelleme"];
pub const FREQUENCY: Words = ["Pulse frequency", "Impulsfrequenz", "Darbe frekansı"];
pub const FREQUENCY_VALUE: Words = [
    "Pulse frequency value",
    "Impulsfrequenzwert",
    "Darbe frekans değeri",
];
pub const GAS: Words = ["Gas", "Gas", "Gaz"];
pub const GAS_CONCENTRATION: Words = ["Gas concentration", "Gaskonzentration", "Gaz yoğunluğu"];
pub const HUMIDITY: Words = ["Humidity", "Luftfeuchtigkeit", "Nem"];
pub const HUMIDITY_LEVEL: Words = ["Humidity level", "Feuchtestufe", "Nem düzeyi"];
pub const ILLUMINANCE: Words = ["Light level", "Helligkeit", "Işık düzeyi"];
pub const INPUT: Words = ["Input", "Eingang", "Giriş"];
pub const LEAK: Words = ["Water leak", "Wasser", "Su kaçağı"];
pub const LEVEL: Words = ["Level", "Pegel", "Seviye"];
pub const LEVEL_VALUE: Words = ["Level value", "Pegelwert", "Seviye değeri"];
pub const LIGHT: Words = ["Light", "Licht", "Işık"];
pub const MOTION: Words = ["Motion", "Bewegung", "Hareket"];
pub const MUTE: Words = ["Muted", "Stummgeschaltet", "Sessize alındı"];
pub const NEUTRAL_CURRENT: Words = ["Neutral current", "Neutralleiterstrom", "Nötr akım"];
pub const NUMBER: Words = ["Number", "Zahl", "Sayı"];
pub const OBJECTS: Words = [
    "Detected people and things",
    "Erkannte Personen und Dinge",
    "Algılanan kişi ve nesneler",
];
pub const OCCUPANCY: Words = ["Presence", "Anwesenheit", "Varlık"];
pub const OUTPUT: Words = ["Output", "Ausgang", "Çıkış"];
pub const OVERCURRENT: Words = ["Overcurrent", "Überstrom", "Aşırı akım"];
pub const OVERHEATING: Words = ["Overheating", "Überhitzung", "Aşırı ısınma"];
pub const OVERPOWERING: Words = ["Overload", "Überlast", "Aşırı yük"];
pub const OVERVOLTAGE: Words = ["Overvoltage", "Überspannung", "Aşırı gerilim"];
pub const PHASE: Words = ["Phase", "Phase", "Faz"];
pub const POWER: Words = ["Power", "Leistung", "Güç"];
pub const POWER_FACTOR: Words = ["Power factor", "Leistungsfaktor", "Güç faktörü"];
pub const PULSE_COUNTER: Words = ["Pulse counter", "Impulszähler", "Darbe sayacı"];
pub const PULSE_COUNTER_VALUE: Words = [
    "Pulse counter value",
    "Impulszählerwert",
    "Darbe sayacı değeri",
];
pub const REMOTE_BUTTON: Words = [
    "Remote control button",
    "Taste der Fernbedienung",
    "Kumanda düğmesi",
];
pub const REMOTE_DEVICE: Words = [
    "Remote-controlled device",
    "Ferngesteuertes Gerät",
    "Kumandalı cihaz",
];
pub const SAFETY_SWITCH: Words = ["Safety switch", "Sicherheitsschalter", "Emniyet anahtarı"];
pub const SMOKE: Words = ["Smoke", "Rauch", "Duman"];
pub const SWITCH: Words = ["Switch", "Schalter", "Anahtar"];
pub const TEMPERATURE: Words = ["Temperature", "Temperatur", "Sıcaklık"];
pub const TEXT: Words = ["Text", "Text", "Metin"];
pub const THERMOSTAT: Words = ["Thermostat", "Thermostat", "Termostat"];
pub const TILT: Words = ["Tilt", "Neigung", "Eğim"];
pub const VALVE_POSITION: Words = ["Valve position", "Ventilstellung", "Vana konumu"];
pub const VIBRATION: Words = ["Vibration", "Erschütterung", "Titreşim"];
pub const VOLTAGE: Words = ["Voltage", "Spannung", "Gerilim"];
pub const VOLTMETER_VALUE: Words = ["Voltage value", "Spannungswert", "Gerilim değeri"];
pub const WATER_FLOW: Words = ["Water flow", "Wasserdurchfluss", "Su akışı"];
pub const WATER_PRESSURE: Words = ["Water pressure", "Wasserdruck", "Su basıncı"];
pub const WATER_TEMPERATURE: Words = ["Water temperature", "Wassertemperatur", "Su sıcaklığı"];
pub const ZONE: Words = ["Zone", "Bereich", "Bölge"];
pub const COLOR_LIGHT: Words = ["Color light", "Farblicht", "Renkli ışık"];
pub const WHITE_LIGHT: Words = ["White light", "Weißlicht", "Beyaz ışık"];
