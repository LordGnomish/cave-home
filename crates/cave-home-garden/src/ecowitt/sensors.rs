// SPDX-License-Identifier: Apache-2.0
// Portions of aioecowitt (Apache-2.0): copyright 2021 root@garbled.net, 2022 pvizeli@syshack.ch
//! Every field of a message that is something in the home: `SENSOR_MAP` in
//! `aioecowitt/sensor.py` for a home with metric units, and what the component
//! `ecowitt` of Home Assistant makes of each kind (`sensor.py`, `binary_sensor.py`).
//! The names in English are those that they have there.
//!
//! What a gateway says about itself (`runtime`, `heap`, `interval`, `dateutc`) is
//! nothing in either home, and neither are the raw values of the sensors in the soil
//! (`soilad1`), which Home Assistant leaves switched off.

use crate::Lang;
use cave_home_hub::Attributes;
use serde_json::json;

/// What a field tells, and in which unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    /// °F, shown in °C.
    Temperature,
    Humidity,
    /// Of the soil.
    Moisture,
    /// inHg, shown in hPa.
    Pressure,
    /// How much more water the air could take: inHg, shown in hPa.
    Dryness,
    /// Inches that have fallen in a time that begins anew, shown in mm.
    RainCounted,
    /// The same for the last hour or day, which goes up and down.
    Rain,
    /// Inches an hour, shown in mm/h.
    RainRate,
    /// mph, shown in km/h.
    Speed,
    Direction,
    Radiation,
    Light,
    Uv,
    /// One of the sizes of dust, as the class of a sensor is called.
    Dust(&'static str),
    Co2,
    Conductivity,
    Share,
    Kilometres,
    Millimetres,
    Strikes,
    Count,
    Moment,
    Volts,
    /// A battery in five bars.
    Bars,
    /// Whether a battery is low.
    Low,
    /// Whether there is water where none should be.
    Wet,
    /// Whether it rains.
    Raining,
}

impl What {
    pub const fn domain(self) -> &'static str {
        match self {
            Self::Low | Self::Wet | Self::Raining => "binary_sensor",
            _ => "sensor",
        }
    }

    /// The attributes that every state of it has.
    pub fn attributes(self) -> Attributes {
        const MEASURED: &str = "measurement";
        const COUNTED: &str = "total_increasing";
        let (class, unit, counts) = match self {
            Self::Temperature => ("temperature", "°C", MEASURED),
            Self::Humidity => ("humidity", "%", MEASURED),
            Self::Moisture => ("moisture", "%", MEASURED),
            Self::Pressure | Self::Dryness => ("pressure", "hPa", MEASURED),
            Self::RainCounted => ("precipitation", "mm", COUNTED),
            Self::Rain => ("precipitation", "mm", ""),
            Self::RainRate => ("precipitation_intensity", "mm/h", MEASURED),
            Self::Speed => ("wind_speed", "km/h", MEASURED),
            Self::Direction => ("wind_direction", "°", "measurement_angle"),
            Self::Radiation => ("irradiance", "W/m²", MEASURED),
            Self::Light => ("illuminance", "lx", MEASURED),
            Self::Uv => ("", "UV index", MEASURED),
            Self::Dust(size) => (size, "\u{3bc}g/m³", MEASURED),
            Self::Co2 => ("carbon_dioxide", "ppm", MEASURED),
            Self::Conductivity => ("conductivity", "\u{3bc}S/cm", MEASURED),
            Self::Share => ("", "%", MEASURED),
            Self::Kilometres => ("distance", "km", MEASURED),
            Self::Millimetres => ("distance", "mm", MEASURED),
            Self::Strikes => ("", "strikes", COUNTED),
            Self::Count => ("", "", COUNTED),
            Self::Moment => ("timestamp", "", ""),
            Self::Volts => ("voltage", "V", MEASURED),
            Self::Bars => ("battery", "%", MEASURED),
            Self::Low => ("battery", "", ""),
            Self::Wet | Self::Raining => ("moisture", "", ""),
        };
        let texts = [
            ("device_class", class),
            ("unit_of_measurement", unit),
            ("state_class", counts),
        ];
        let texts = texts.into_iter().filter(|(_, text)| !text.is_empty());
        let texts = texts.map(|(name, text)| (name.to_owned(), json!(text)));
        // Not in Home Assistant. By its class it would be a leak.
        let danger = (self == Self::Raining).then(|| ("danger".to_owned(), json!(false)));
        texts.chain(danger).collect()
    }
}

/// A name in the three languages of the home. `#` stands for the number of a sensor of
/// which there can be several.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Name([&'static str; 3]);

impl Name {
    pub const fn new(names: [&'static str; 3]) -> Self {
        Self(names)
    }

    pub fn text(self, language: Lang, channel: u8) -> String {
        let [english, german, turkish] = self.0;
        let text = match language {
            Lang::En => english,
            Lang::De => german,
            Lang::Tr => turkish,
        };
        with_number(text, channel)
    }
}

/// A field, or several that differ in their number.
#[derive(Debug, Clone, Copy)]
pub struct Sensor {
    /// The field of a message.
    field: &'static str,
    /// The end of the unique id.
    key: &'static str,
    /// How many there are, from 1 on. With 0 it has no number.
    channels: u8,
    pub what: What,
    pub name: Name,
}

impl Sensor {
    pub fn key(&self, channel: u8) -> String {
        with_number(self.key, channel)
    }

    /// Which one of its kind `field` is, from 1 on, and 0 if there is only one. `None`
    /// if it is something else.
    fn channel(&self, field: &str) -> Option<u8> {
        let Some((before, behind)) = self.field.split_once('#') else {
            return (self.field == field).then_some(0);
        };
        let number = field.strip_prefix(before)?.strip_suffix(behind)?;
        let is_one = !number.starts_with(['0', '+']);
        let number = number.parse().ok().filter(|_| is_one)?;
        (number <= self.channels).then_some(number)
    }
}

/// The sensor that `field` is about, with its number.
pub fn of(field: &str) -> Option<(&'static Sensor, u8)> {
    let mut found = ALL
        .iter()
        .filter_map(|one| Some((one, one.channel(field)?)));
    found.next()
}

fn with_number(text: &str, channel: u8) -> String {
    text.replace('#', &channel.to_string())
}

const fn sensor(
    [field, key]: [&'static str; 2],
    channels: u8,
    what: What,
    names: [&'static str; 3],
) -> Sensor {
    Sensor {
        field,
        key,
        channels,
        what,
        name: Name::new(names),
    }
}

const ALL: &[Sensor] = &[
    sensor(
        ["baromabsin", "baromabshpa"],
        0,
        What::Pressure,
        [
            "Absolute Pressure",
            "Luftdruck vor Ort",
            "Yerel hava basıncı",
        ],
    ),
    sensor(
        ["baromrelin", "baromrelhpa"],
        0,
        What::Pressure,
        [
            "Relative Pressure",
            "Luftdruck auf Meereshöhe",
            "Deniz seviyesinde hava basıncı",
        ],
    ),
    sensor(
        ["vpd", "vpd"],
        0,
        What::Dryness,
        [
            "Vapour Pressure Deficit",
            "Dampfdruckdefizit",
            "Buhar basıncı açığı",
        ],
    ),
    sensor(
        ["rainratein", "rainratemm"],
        0,
        What::RainRate,
        ["Rain Rate", "Regen pro Stunde", "Yağış şiddeti"],
    ),
    sensor(
        ["eventrainin", "eventrainmm"],
        0,
        What::RainCounted,
        ["Event Rain", "Dieser Regen", "Bu yağmur"],
    ),
    sensor(
        ["hourlyrainin", "hourlyrainmm"],
        0,
        What::Rain,
        [
            "Hourly Rain",
            "Regen in dieser Stunde",
            "Bu saatteki yağmur",
        ],
    ),
    sensor(
        ["totalrainin", "totalrainmm"],
        0,
        What::RainCounted,
        ["Total Rain", "Regen insgesamt", "Toplam yağmur"],
    ),
    sensor(
        ["dailyrainin", "dailyrainmm"],
        0,
        What::RainCounted,
        ["Daily Rain", "Regen heute", "Bugünkü yağmur"],
    ),
    sensor(
        ["weeklyrainin", "weeklyrainmm"],
        0,
        What::RainCounted,
        ["Weekly Rain", "Regen diese Woche", "Bu haftaki yağmur"],
    ),
    sensor(
        ["monthlyrainin", "monthlyrainmm"],
        0,
        What::RainCounted,
        ["Monthly Rain", "Regen diesen Monat", "Bu ayki yağmur"],
    ),
    sensor(
        ["yearlyrainin", "yearlyrainmm"],
        0,
        What::RainCounted,
        ["Yearly Rain", "Regen dieses Jahr", "Bu yılki yağmur"],
    ),
    sensor(
        ["last24hrainin", "last24hrainmm"],
        0,
        What::Rain,
        ["24h Rain", "Regen in 24 Stunden", "24 saatteki yağmur"],
    ),
    sensor(
        ["rrain_piezo", "rrain_piezomm"],
        0,
        What::RainRate,
        [
            "Rain Rate Piezo",
            "Regen pro Stunde Piezo",
            "Yağış şiddeti piezo",
        ],
    ),
    sensor(
        ["erain_piezo", "erain_piezomm"],
        0,
        What::RainCounted,
        ["Event Rain Piezo", "Dieser Regen Piezo", "Bu yağmur piezo"],
    ),
    sensor(
        ["hrain_piezo", "hrain_piezomm"],
        0,
        What::Rain,
        [
            "Hourly Rain Piezo",
            "Regen in dieser Stunde Piezo",
            "Bu saatteki yağmur piezo",
        ],
    ),
    sensor(
        ["drain_piezo", "drain_piezomm"],
        0,
        What::RainCounted,
        [
            "Daily Rain Piezo",
            "Regen heute Piezo",
            "Bugünkü yağmur piezo",
        ],
    ),
    sensor(
        ["wrain_piezo", "wrain_piezomm"],
        0,
        What::RainCounted,
        [
            "Weekly Rain Piezo",
            "Regen diese Woche Piezo",
            "Bu haftaki yağmur piezo",
        ],
    ),
    sensor(
        ["mrain_piezo", "mrain_piezomm"],
        0,
        What::RainCounted,
        [
            "Monthly Rain Piezo",
            "Regen diesen Monat Piezo",
            "Bu ayki yağmur piezo",
        ],
    ),
    sensor(
        ["yrain_piezo", "yrain_piezomm"],
        0,
        What::RainCounted,
        [
            "Yearly Rain Piezo",
            "Regen dieses Jahr Piezo",
            "Bu yılki yağmur piezo",
        ],
    ),
    sensor(
        ["last24hrain_piezo", "last24hrain_piezomm"],
        0,
        What::Rain,
        [
            "24h Rain Piezo",
            "Regen in 24 Stunden Piezo",
            "24 saatteki yağmur piezo",
        ],
    ),
    sensor(
        ["srain_piezo", "srain_piezo"],
        0,
        What::Raining,
        [
            "Rain State Piezo",
            "Es regnet Piezo",
            "Yağmur yağıyor piezo",
        ],
    ),
    sensor(
        ["humidity", "humidity"],
        0,
        What::Humidity,
        ["Humidity", "Luftfeuchte", "Nem"],
    ),
    sensor(
        ["humidityin", "humidityin"],
        0,
        What::Humidity,
        ["Indoor Humidity", "Luftfeuchte innen", "İç nem"],
    ),
    sensor(
        ["humidity#", "humidity#"],
        8,
        What::Humidity,
        ["Humidity #", "Luftfeuchte #", "Nem #"],
    ),
    sensor(
        ["winddir", "winddir"],
        0,
        What::Direction,
        ["Wind Direction", "Windrichtung", "Rüzgâr yönü"],
    ),
    sensor(
        ["winddir_avg10m", "winddir_avg10m"],
        0,
        What::Direction,
        [
            "Wind Direction 10m Avg",
            "Windrichtung in 10 Minuten",
            "10 dakikalık rüzgâr yönü",
        ],
    ),
    sensor(
        ["windspeedmph", "windspeedkmh"],
        0,
        What::Speed,
        ["Wind Speed", "Wind", "Rüzgâr hızı"],
    ),
    sensor(
        ["windspdmph_avg10m", "windspdkmh_avg10m"],
        0,
        What::Speed,
        [
            "Wind Speed 10m Avg",
            "Wind in 10 Minuten",
            "10 dakikalık rüzgâr hızı",
        ],
    ),
    sensor(
        ["windgustmph", "windgustkmh"],
        0,
        What::Speed,
        ["Wind Gust", "Windböe", "Rüzgâr hamlesi"],
    ),
    sensor(
        ["maxdailygust", "maxdailygustkmh"],
        0,
        What::Speed,
        [
            "Max Daily Gust",
            "Stärkste Windböe heute",
            "Bugünün en güçlü hamlesi",
        ],
    ),
    sensor(
        ["tempf", "tempc"],
        0,
        What::Temperature,
        ["Outdoor Temperature", "Temperatur außen", "Dış sıcaklık"],
    ),
    sensor(
        ["tempinf", "tempinc"],
        0,
        What::Temperature,
        ["Indoor Temperature", "Temperatur innen", "İç sıcaklık"],
    ),
    sensor(
        ["temp#f", "temp#c"],
        8,
        What::Temperature,
        ["Temperature #", "Temperatur #", "Sıcaklık #"],
    ),
    sensor(
        ["bgt", "bgtc"],
        0,
        What::Temperature,
        [
            "Black Globe Temperature",
            "Globustemperatur",
            "Siyah küre sıcaklığı",
        ],
    ),
    sensor(
        ["wbgt", "wbgtc"],
        0,
        What::Temperature,
        [
            "Wet Bulb Globe Temperature",
            "Hitzebelastung (WBGT)",
            "Isı yükü (WBGT)",
        ],
    ),
    sensor(
        ["tf_co2", "tf_co2c"],
        0,
        What::Temperature,
        ["WH45 Temperature", "WH45 Temperatur", "WH45 sıcaklık"],
    ),
    sensor(
        ["tf_ch#", "tf_ch#c"],
        8,
        What::Temperature,
        [
            "Soil Temperature #",
            "Bodentemperatur #",
            "Toprak sıcaklığı #",
        ],
    ),
    sensor(
        ["soil_ec_temp#", "soil_ec_temp#c"],
        16,
        What::Temperature,
        [
            "Soil Temperature #",
            "Bodentemperatur #",
            "Toprak sıcaklığı #",
        ],
    ),
    sensor(
        ["solarradiation", "solarradiation"],
        0,
        What::Radiation,
        ["Solar Radiation", "Sonnenstrahlung", "Güneş ışınımı"],
    ),
    sensor(
        ["uv", "uv"],
        0,
        What::Uv,
        ["UV Index", "UV-Index", "UV indeksi"],
    ),
    sensor(
        ["soilmoisture#", "soilmoisture#"],
        16,
        What::Moisture,
        ["Soil Moisture #", "Bodenfeuchte #", "Toprak nemi #"],
    ),
    sensor(
        ["soil_ec_hum#", "soil_ec_hum#"],
        16,
        What::Moisture,
        ["Soil Moisture #", "Bodenfeuchte #", "Toprak nemi #"],
    ),
    sensor(
        ["soil_ec#", "soil_ec#"],
        16,
        What::Conductivity,
        [
            "Soil Electrical Conductivity #",
            "Leitfähigkeit des Bodens #",
            "Toprak iletkenliği #",
        ],
    ),
    sensor(
        ["pm25_ch#", "pm25_ch#"],
        4,
        What::Dust("pm25"),
        ["PM2.5 #", "Feinstaub PM2.5 #", "İnce toz PM2.5 #"],
    ),
    sensor(
        ["pm25_avg_24h_ch#", "pm25_avg_24h_ch#"],
        4,
        What::Dust("pm25"),
        [
            "PM2.5 24h Average #",
            "Feinstaub PM2.5 in 24 Stunden #",
            "24 saatlik ince toz PM2.5 #",
        ],
    ),
    sensor(
        ["pm1_co2", "pm1_co2"],
        0,
        What::Dust("pm1"),
        ["WH46 PM1 CO2", "WH46 Feinstaub PM1", "WH46 ince toz PM1"],
    ),
    sensor(
        ["pm1_24h_co2", "pm1_24h_co2"],
        0,
        What::Dust("pm1"),
        [
            "WH46 PM1 CO2 24h average",
            "WH46 Feinstaub PM1 in 24 Stunden",
            "WH46 24 saatlik ince toz PM1",
        ],
    ),
    sensor(
        ["pm4_co2", "pm4_co2"],
        0,
        What::Dust("pm4"),
        ["WH46 PM4 CO2", "WH46 Feinstaub PM4", "WH46 ince toz PM4"],
    ),
    sensor(
        ["pm4_24h_co2", "pm4_24h_co2"],
        0,
        What::Dust("pm4"),
        [
            "WH46 PM4 CO2 24h average",
            "WH46 Feinstaub PM4 in 24 Stunden",
            "WH46 24 saatlik ince toz PM4",
        ],
    ),
    sensor(
        ["pm25_co2", "pm25_co2"],
        0,
        What::Dust("pm25"),
        [
            "WH45 PM2.5 CO2",
            "WH45 Feinstaub PM2.5",
            "WH45 ince toz PM2.5",
        ],
    ),
    sensor(
        ["pm25_24h_co2", "pm25_24h_co2"],
        0,
        What::Dust("pm25"),
        [
            "WH45 PM2.5 CO2 24h average",
            "WH45 Feinstaub PM2.5 in 24 Stunden",
            "WH45 24 saatlik ince toz PM2.5",
        ],
    ),
    sensor(
        ["pm10_co2", "pm10_co2"],
        0,
        What::Dust("pm10"),
        ["WH45 PM10 CO2", "WH45 Feinstaub PM10", "WH45 ince toz PM10"],
    ),
    sensor(
        ["pm10_24h_co2", "pm10_24h_co2"],
        0,
        What::Dust("pm10"),
        [
            "WH45 PM10 CO2 24h average",
            "WH45 Feinstaub PM10 in 24 Stunden",
            "WH45 24 saatlik ince toz PM10",
        ],
    ),
    sensor(
        ["humi_co2", "humi_co2"],
        0,
        What::Humidity,
        ["WH45 Humidity", "WH45 Luftfeuchte", "WH45 nem"],
    ),
    sensor(
        ["co2", "co2"],
        0,
        What::Co2,
        ["WH45 CO2", "WH45 CO2", "WH45 CO2"],
    ),
    sensor(
        ["co2_24h", "co2_24h"],
        0,
        What::Co2,
        [
            "WH45 CO2 24h average",
            "WH45 CO2 in 24 Stunden",
            "WH45 24 saatlik CO2",
        ],
    ),
    sensor(
        ["co2_batt", "co2_batt"],
        0,
        What::Bars,
        ["WH45 Battery", "WH45 Batterie", "WH45 pil"],
    ),
    sensor(
        ["co2in", "co2in"],
        0,
        What::Co2,
        ["Console CO2", "CO2 am Display", "Ekrandaki CO2"],
    ),
    sensor(
        ["co2in_24h", "co2in_24h"],
        0,
        What::Co2,
        [
            "Console CO2 24h average",
            "CO2 am Display in 24 Stunden",
            "Ekrandaki 24 saatlik CO2",
        ],
    ),
    sensor(
        ["lightning_time", "lightning_time"],
        0,
        What::Moment,
        ["Last Lightning strike", "Letzter Blitz", "Son yıldırım"],
    ),
    sensor(
        ["lightning_num", "lightning_num"],
        0,
        What::Strikes,
        ["Lightning strikes", "Blitze", "Yıldırımlar"],
    ),
    sensor(
        ["lightning", "lightning"],
        0,
        What::Kilometres,
        [
            "Lightning strike distance",
            "Entfernung des Blitzes",
            "Yıldırımın uzaklığı",
        ],
    ),
    sensor(
        ["leak_ch#", "leak_ch#"],
        4,
        What::Wet,
        ["Leak Detection #", "Wasser am Boden #", "Su kaçağı #"],
    ),
    sensor(
        ["leafwetness_ch#", "leafwetness_ch#"],
        8,
        What::Share,
        ["Leaf Wetness #", "Blattnässe #", "Yaprak ıslaklığı #"],
    ),
    sensor(
        ["depth_ch#", "depth_ch#"],
        4,
        What::Millimetres,
        ["Current Depth #", "Tiefe #", "Derinlik #"],
    ),
    sensor(
        ["thi_ch#", "thi_ch#"],
        4,
        What::Millimetres,
        [
            "Total Historical Depth Index #",
            "Höhe der Montage #",
            "Montaj yüksekliği #",
        ],
    ),
    sensor(
        ["air_ch#", "air_ch#"],
        4,
        What::Millimetres,
        ["Air Gap #", "Abstand #", "Hava boşluğu #"],
    ),
    sensor(
        ["ldsheat_ch#", "ldsheat_ch#"],
        4,
        What::Count,
        [
            "Heater-on Counter #",
            "Heizung eingeschaltet #",
            "Isıtıcı sayacı #",
        ],
    ),
    sensor(
        ["console_batt", "console_batt"],
        0,
        What::Volts,
        ["Console Battery", "Batterie am Display", "Ekran pili"],
    ),
    sensor(
        ["wh25batt", "wh25batt"],
        0,
        What::Low,
        ["WH25 Battery", "WH25 Batterie", "WH25 pil"],
    ),
    sensor(
        ["wh26batt", "wh26batt"],
        0,
        What::Low,
        ["WH26 Battery", "WH26 Batterie", "WH26 pil"],
    ),
    sensor(
        ["wh40batt", "wh40batt"],
        0,
        What::Volts,
        ["WH40 Battery", "WH40 Batterie", "WH40 pil"],
    ),
    sensor(
        ["wh57batt", "wh57batt"],
        0,
        What::Bars,
        ["WH57 Battery", "WH57 Batterie", "WH57 pil"],
    ),
    sensor(
        ["wh65batt", "wh65batt"],
        0,
        What::Low,
        ["WH65 Battery", "WH65 Batterie", "WH65 pil"],
    ),
    sensor(
        ["wh68batt", "wh68batt"],
        0,
        What::Volts,
        ["WH68 Battery", "WH68 Batterie", "WH68 pil"],
    ),
    sensor(
        ["wh80batt", "wh80batt"],
        0,
        What::Volts,
        ["WH80 Battery", "WH80 Batterie", "WH80 pil"],
    ),
    sensor(
        ["wh85batt", "wh85batt"],
        0,
        What::Volts,
        ["WH85 Battery", "WH85 Batterie", "WH85 pil"],
    ),
    sensor(
        ["wh90batt", "wh90batt"],
        0,
        What::Volts,
        ["WH90 Battery", "WH90 Batterie", "WH90 pil"],
    ),
    sensor(
        ["bgtbatt", "bgtbatt"],
        0,
        What::Volts,
        ["WN38 Battery", "WN38 Batterie", "WN38 pil"],
    ),
    sensor(
        ["wn20batt", "wn20batt"],
        0,
        What::Volts,
        ["WN20 Battery", "WN20 Batterie", "WN20 pil"],
    ),
    sensor(
        ["ws85cap_volt", "ws85cap_volt"],
        0,
        What::Volts,
        ["WH85 Capacitor", "WH85 Kondensator", "WH85 kondansatör"],
    ),
    sensor(
        ["ws90cap_volt", "ws90cap_volt"],
        0,
        What::Volts,
        ["WH90 Capacitor", "WH90 Kondensator", "WH90 kondansatör"],
    ),
    sensor(
        ["soilbatt#", "soilbatt#"],
        16,
        What::Volts,
        ["Soil Battery #", "Batterie im Boden #", "Toprak pili #"],
    ),
    sensor(
        ["soil_ec_batt#", "soil_ec_batt#"],
        16,
        What::Volts,
        ["Soil Battery #", "Batterie im Boden #", "Toprak pili #"],
    ),
    sensor(
        ["batt#", "batt#"],
        8,
        What::Low,
        ["Battery #", "Batterie #", "Pil #"],
    ),
    sensor(
        ["pm25batt#", "pm25batt#"],
        8,
        What::Bars,
        [
            "PM2.5 # Battery",
            "Feinstaub PM2.5 # Batterie",
            "İnce toz PM2.5 # pil",
        ],
    ),
    sensor(
        ["leakbatt#", "leakbatt#"],
        8,
        What::Bars,
        [
            "Leak Detection # Battery",
            "Wasser am Boden # Batterie",
            "Su kaçağı # pil",
        ],
    ),
    sensor(
        ["tf_batt#", "tf_batt#"],
        8,
        What::Volts,
        [
            "Soil Temperature # Battery",
            "Bodentemperatur # Batterie",
            "Toprak sıcaklığı # pil",
        ],
    ),
    sensor(
        ["leaf_batt#", "leaf_batt#"],
        8,
        What::Volts,
        [
            "Leaf Wetness # Battery",
            "Blattnässe # Batterie",
            "Yaprak ıslaklığı # pil",
        ],
    ),
    sensor(
        ["ldsbatt#", "ldsbatt#"],
        4,
        What::Volts,
        ["LDS # Battery", "LDS # Batterie", "LDS # pil"],
    ),
];

#[cfg(test)]
mod tests {
    use super::{ALL, of};
    use std::collections::HashSet;

    #[test]
    fn every_field_has_its_sensor() {
        for sensor in ALL {
            let first = sensor.channels.min(1);
            for channel in first..=sensor.channels {
                let field = super::with_number(sensor.field, channel);
                let found = of(&field).map(|(found, channel)| (found.key, channel));
                assert_eq!(found, Some((sensor.key, channel)), "{field}");
            }
        }
        let keys: HashSet<_> = ALL.iter().map(|sensor| sensor.key).collect();
        assert_eq!(keys.len(), ALL.len());
    }

    #[test]
    fn a_number_that_nothing_has_is_no_sensor() {
        for field in [
            "",
            "temp",
            "temp0f",
            "temp9f",
            "temp01f",
            "temp+1f",
            "tempxf",
            "temp999f",
            "soil_ec17",
            "humidity ",
            "PASSKEY",
            "soilad1",
            "runtime",
        ] {
            assert!(of(field).is_none(), "{field}");
        }
    }

    /// Nothing is left out in a language, and a number is in all of them or in none.
    #[test]
    fn every_name_is_there_in_three_languages() {
        for sensor in ALL {
            for name in sensor.name.0 {
                assert!(!name.trim().is_empty(), "{}", sensor.key);
                assert_eq!(name.contains('#'), sensor.channels > 0, "{name}");
            }
        }
    }
}
