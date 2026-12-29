// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
//! What the units of a number are worth in one another, written by
//! `tools/compare.py` of cave-home-groups from `util/unit_conversion.py` and
//! `components/sensor/const.py` of Home Assistant 2026.12.3 (Apache-2.0).

use super::Family;

/// The kinds of values whose units can be converted.
pub const FAMILIES: &[Family] = &[
    Family {
        classes: &["apparent_power"],
        units: &[
            ("VA", 1.0, false),
            ("kVA", 0.001, false),
            ("mVA", 1_000.0, false),
        ],
    },
    Family {
        classes: &["absolute_humidity", "volatile_organic_compounds"],
        units: &[
            ("g/m³", 1.0, false),
            ("mg/m³", 1_000.0, false),
            ("μg/m³", 1_000_000.0, false),
        ],
    },
    Family {
        classes: &["area"],
        units: &[
            ("ac", 0.000_247_105_381_467_165_4, false),
            ("cm²", 10_000.0, false),
            ("ft²", 10.763_910_416_709_725, false),
            ("ha", 0.000_1, false),
            ("in²", 1_550.003_100_006_200_2, false),
            ("km²", 1.0e-06, false),
            ("mi²", 3.861_021_585_424_459e-07, false),
            ("mm²", 1_000_000.0, false),
            ("m²", 1.0, false),
            ("yd²", 1.195_990_046_301_080_6, false),
        ],
    },
    Family {
        classes: &["atmospheric_pressure", "pressure"],
        units: &[
            ("Pa", 1.0, false),
            ("atm", 9.869_232_667_160_129e-06, false),
            ("bar", 1.0e-05, false),
            ("cbar", 0.001, false),
            ("hPa", 0.01, false),
            ("inHg", 0.000_295_299_833_010_100_95, false),
            ("inH₂O", 0.004_014_630_786_617_7, false),
            ("kPa", 0.001, false),
            ("mPa", 1_000.0, false),
            ("mbar", 0.01, false),
            ("mmHg", 0.007_500_615_758_456_563, false),
            ("psi", 0.000_145_037_743_897_283_12, false),
        ],
    },
    Family {
        classes: &["blood_glucose_concentration"],
        units: &[("mg/dL", 18.016, false), ("mmol/L", 1.0, false)],
    },
    Family {
        classes: &["carbon_monoxide"],
        units: &[
            ("mg/m³", 1_164_409.225_500_478, false),
            ("ppb", 1_000_000_000.0, false),
            ("ppm", 1_000_000.0, false),
            ("μg/m³", 1_164_409_225.500_478, false),
        ],
    },
    Family {
        classes: &["conductivity"],
        units: &[
            ("S/cm", 1.0e-06, false),
            ("mS/cm", 0.001, false),
            ("μS/cm", 1.0, false),
        ],
    },
    Family {
        classes: &["current"],
        units: &[
            ("A", 1.0, false),
            ("mA", 1_000.0, false),
            ("μA", 1_000_000.0, false),
        ],
    },
    Family {
        classes: &["data_rate"],
        units: &[
            ("B/s", 0.125, false),
            ("GB/s", 1.25e-10, false),
            ("Gbit/s", 1.0e-09, false),
            ("GiB/s", 1.164_153_218_269_348_1e-10, false),
            ("KiB/s", 0.000_122_070_312_5, false),
            ("MB/s", 1.25e-07, false),
            ("Mbit/s", 1.0e-06, false),
            ("MiB/s", 1.192_092_895_507_812_5e-07, false),
            ("bit/s", 1.0, false),
            ("kB/s", 0.000_125, false),
            ("kbit/s", 0.001, false),
        ],
    },
    Family {
        classes: &["data_size"],
        units: &[
            ("B", 0.125, false),
            ("EB", 1.25e-19, false),
            ("EiB", 1.084_202_172_485_504_4e-19, false),
            ("GB", 1.25e-10, false),
            ("Gbit", 1.0e-09, false),
            ("GiB", 1.164_153_218_269_348_1e-10, false),
            ("KiB", 0.000_122_070_312_5, false),
            ("MB", 1.25e-07, false),
            ("Mbit", 1.0e-06, false),
            ("MiB", 1.192_092_895_507_812_5e-07, false),
            ("PB", 1.25e-16, false),
            ("PiB", 1.110_223_024_625_156_5e-16, false),
            ("TB", 1.25e-13, false),
            ("TiB", 1.136_868_377_216_160_3e-13, false),
            ("YB", 1.250_000_000_000_000_1e-25, false),
            ("YiB", 1.033_975_765_691_284_6e-25, false),
            ("ZB", 1.25e-22, false),
            ("ZiB", 1.058_791_184_067_875_4e-22, false),
            ("bit", 1.0, false),
            ("kB", 0.000_125, false),
            ("kbit", 0.001, false),
        ],
    },
    Family {
        classes: &["distance", "precipitation"],
        units: &[
            ("cm", 100.0, false),
            ("ft", 3.280_839_895_013_124, false),
            ("in", 39.370_078_740_157_48, false),
            ("km", 0.001, false),
            ("m", 1.0, false),
            ("mi", 0.000_621_371_192_237_334, false),
            ("mm", 1_000.0, false),
            ("nmi", 0.000_539_956_803_455_723_6, false),
            ("yd", 1.093_613_298_337_708, false),
        ],
    },
    Family {
        classes: &["duration"],
        units: &[
            ("d", 1.157_407_407_407_407_3e-05, false),
            ("h", 0.000_277_777_777_777_777_8, false),
            ("min", 0.016_666_666_666_666_666, false),
            ("ms", 1_000.0, false),
            ("s", 1.0, false),
            ("w", 1.653_439_153_439_153_5e-06, false),
            ("μs", 1_000_000.0, false),
        ],
    },
    Family {
        classes: &["energy", "energy_storage"],
        units: &[
            ("GJ", 0.003_6, false),
            ("GWh", 1.0e-06, false),
            ("Gcal", 0.000_860_420_650_095_602_2, false),
            ("J", 3_600_000.0, false),
            ("MJ", 3.6, false),
            ("MWh", 0.001, false),
            ("Mcal", 0.860_420_650_095_602_2, false),
            ("TWh", 1.0e-09, false),
            ("Wh", 1_000.0, false),
            ("cal", 860_420.650_095_602_3, false),
            ("kJ", 3_600.0, false),
            ("kWh", 1.0, false),
            ("kcal", 860.420_650_095_602_2, false),
            ("mWh", 1_000_000.0, false),
            ("thm", 0.034_129_563_407_040_55, false),
        ],
    },
    Family {
        classes: &["energy_distance"],
        units: &[
            ("Wh/km", 10.0, false),
            ("kWh/100km", 1.0, false),
            ("km/kWh", 100.0, true),
            ("mi/kWh", 62.137_119_223_733_41, true),
        ],
    },
    Family {
        classes: &["frequency"],
        units: &[
            ("GHz", 1.0e-09, false),
            ("Hz", 1.0, false),
            ("MHz", 1.0e-06, false),
            ("kHz", 0.001, false),
            ("mHz", 1_000.0, false),
        ],
    },
    Family {
        classes: &["gas", "volume", "volume_storage", "water"],
        units: &[
            ("CCF", 0.353_146_667_214_886, false),
            ("L", 1_000.0, false),
            ("MCF", 0.035_314_666_721_488_6, false),
            ("fl. oz.", 33_814.022_701_843, false),
            ("ft³", 35.314_666_721_488_6, false),
            ("gal", 264.172_052_358_148_45, false),
            ("mL", 1_000_000.0, false),
            ("m³", 1.0, false),
        ],
    },
    Family {
        classes: &["nitrogen_dioxide"],
        units: &[
            ("ppb", 1_000_000_000.0, false),
            ("ppm", 1_000_000.0, false),
            ("μg/m³", 1_912_503_699.527_391_4, false),
        ],
    },
    Family {
        classes: &["nitrogen_monoxide"],
        units: &[
            ("ppb", 1_000_000_000.0, false),
            ("μg/m³", 1_247_389_491.656_190_4, false),
        ],
    },
    Family {
        classes: &["ozone"],
        units: &[
            ("ppb", 1_000_000_000.0, false),
            ("ppm", 1_000_000.0, false),
            ("μg/m³", 1_995_417_451.768_045_2, false),
        ],
    },
    Family {
        classes: &["power"],
        units: &[
            ("BTU/h", 3.412_141_635_133_075_6, false),
            ("GW", 1.0e-09, false),
            ("MW", 1.0e-06, false),
            ("TW", 1.0e-12, false),
            ("W", 1.0, false),
            ("kW", 0.001, false),
            ("mW", 1_000.0, false),
        ],
    },
    Family {
        classes: &["power_factor", "volatile_organic_compounds_parts"],
        units: &[
            ("", 1.0, false),
            ("%", 100.0, false),
            ("ppb", 1_000_000_000.0, false),
            ("ppm", 1_000_000.0, false),
        ],
    },
    Family {
        classes: &["precipitation_intensity", "speed", "wind_speed"],
        units: &[
            ("ft/s", 3.280_839_895_013_124, false),
            ("in/d", 3_401_574.803_149_606_6, false),
            ("in/h", 141_732.283_464_566_92, false),
            ("in/s", 39.370_078_740_157_48, false),
            ("km/h", 3.6, false),
            ("kn", 1.943_844_492_440_604_6, false),
            ("m/min", 60.0, false),
            ("m/s", 1.0, false),
            ("mm/d", 86_400_000.0, false),
            ("mm/h", 3_600_000.0, false),
            ("mm/s", 1_000.0, false),
            ("mph", 2.236_936_292_054_402_5, false),
        ],
    },
    Family {
        classes: &["radon"],
        units: &[
            ("Bq/m³", 1.0, false),
            ("pCi/L", 0.027_027_027_027_027_03, false),
        ],
    },
    Family {
        classes: &["reactive_energy"],
        units: &[("kvarh", 0.001, false), ("varh", 1.0, false)],
    },
    Family {
        classes: &["reactive_power"],
        units: &[
            ("kvar", 0.001, false),
            ("mvar", 1_000.0, false),
            ("var", 1.0, false),
        ],
    },
    Family {
        classes: &["sulphur_dioxide"],
        units: &[
            ("ppb", 1_000_000_000.0, false),
            ("μg/m³", 2_663_300_301.353_574_3, false),
        ],
    },
    Family {
        classes: &["temperature_delta"],
        units: &[("K", 1.0, false), ("°C", 1.0, false), ("°F", 1.8, false)],
    },
    Family {
        classes: &["voltage"],
        units: &[
            ("MV", 1.0e-06, false),
            ("V", 1.0, false),
            ("kV", 0.001, false),
            ("mV", 1_000.0, false),
            ("μV", 1_000_000.0, false),
        ],
    },
    Family {
        classes: &["volume_flow_rate"],
        units: &[
            ("L/h", 1_000.0, false),
            ("L/min", 16.666_666_666_666_668, false),
            ("L/s", 0.277_777_777_777_777_8, false),
            ("ft³/min", 0.588_577_778_691_476_8, false),
            ("gal/d", 6_340.129_256_595_563, false),
            ("gal/h", 264.172_052_358_148_45, false),
            ("gal/min", 4.402_867_539_302_474, false),
            ("mL/s", 277.777_777_777_777_77, false),
            ("m³/h", 1.0, false),
            ("m³/min", 0.016_666_666_666_666_666, false),
            ("m³/s", 0.000_277_777_777_777_777_8, false),
        ],
    },
    Family {
        classes: &["weight"],
        units: &[
            ("g", 1.0, false),
            ("kg", 0.001, false),
            ("lb", 0.002_204_622_621_848_776, false),
            ("mg", 1_000.0, false),
            ("oz", 0.035_273_961_949_580_414, false),
            ("st", 0.000_157_473_044_417_769_7, false),
            ("μg", 1_000_000.0, false),
        ],
    },
];

/// The units of those that cannot be converted.
pub const OTHERS: &[(&str, &[&str])] = &[
    ("aqi", &[""]),
    ("battery", &["%"]),
    ("carbon_dioxide", &["ppm"]),
    ("humidity", &["%"]),
    ("illuminance", &["lx"]),
    ("irradiance", &["BTU/(h⋅ft²)", "W/m²"]),
    ("moisture", &["%"]),
    ("nitrous_oxide", &["μg/m³"]),
    ("ph", &[""]),
    ("pm1", &["μg/m³"]),
    ("pm10", &["μg/m³"]),
    ("pm25", &["μg/m³"]),
    ("pm4", &["μg/m³"]),
    ("signal_strength", &["dB", "dBm"]),
    ("sound_pressure", &["dB", "dBA"]),
    ("wind_direction", &["°"]),
];

/// The kinds that say nothing about a unit.
pub const WITHOUT_UNITS: &[&str] = &["date", "enum", "monetary", "timestamp", "uptime"];
