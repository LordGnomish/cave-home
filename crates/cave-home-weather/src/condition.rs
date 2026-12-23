// SPDX-License-Identifier: Apache-2.0
//! From the symbols of MET Norway to the conditions of Home Assistant.
//!
//! The symbols are listed at <https://github.com/metno/weathericons>. What
//! stands for them is what `components/met/const.py` of release 2026.5.2 says
//! (`CONDITIONS_MAP`).

/// The condition for `symbol`, `lightrainshowers_day` say. `None` for one that
/// nobody knows.
pub fn condition(symbol: &str) -> Option<&'static str> {
    let (name, time) = symbol.split_once('_').unwrap_or((symbol, "day"));
    // In the polar twilight the sun is not up.
    let is_day = time == "day";
    Some(match name {
        "clearsky" if is_day => "sunny",
        "clearsky" => "clear-night",
        "fair" | "partlycloudy" => "partlycloudy",
        "cloudy" => "cloudy",
        "fog" => "fog",
        // The only one with thunder that is none in Home Assistant.
        "snowandthunder" => "snowy",
        _ => {
            let (kind, has_thunder) = name
                .strip_suffix("andthunder")
                .map_or((name, false), |kind| (kind, true));
            let kind = kind.strip_suffix("showers").unwrap_or(kind);
            // Two of the names have an `s` too many, which MET Norway keeps.
            let (kind, is_heavy) = match kind {
                "lightssleet" => ("sleet", false),
                "lightssnow" => ("snow", false),
                kind => {
                    let heavy = kind.strip_prefix("heavy");
                    let light = kind.strip_prefix("light");
                    (heavy.or(light).unwrap_or(kind), heavy.is_some())
                }
            };
            match kind {
                "rain" | "sleet" | "snow" if has_thunder => "lightning-rainy",
                "rain" if is_heavy => "pouring",
                "rain" => "rainy",
                "sleet" => "snowy-rainy",
                "snow" => "snowy",
                _ => return None,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::condition;

    /// Every symbol there is, by its condition (`CONDITIONS_MAP`).
    #[test]
    fn every_symbol() {
        let always = [
            ("cloudy", "cloudy"),
            ("fog", "fog"),
            ("fair", "partlycloudy"),
            ("partlycloudy", "partlycloudy"),
            ("heavyrain", "pouring"),
            ("heavyrainshowers", "pouring"),
            ("rain", "rainy"),
            ("lightrain", "rainy"),
            ("rainshowers", "rainy"),
            ("lightrainshowers", "rainy"),
            ("snow", "snowy"),
            ("lightsnow", "snowy"),
            ("heavysnow", "snowy"),
            ("snowshowers", "snowy"),
            ("lightsnowshowers", "snowy"),
            ("heavysnowshowers", "snowy"),
            ("snowandthunder", "snowy"),
            ("sleet", "snowy-rainy"),
            ("lightsleet", "snowy-rainy"),
            ("heavysleet", "snowy-rainy"),
            ("sleetshowers", "snowy-rainy"),
            ("lightsleetshowers", "snowy-rainy"),
            ("heavysleetshowers", "snowy-rainy"),
            ("rainandthunder", "lightning-rainy"),
            ("lightrainandthunder", "lightning-rainy"),
            ("heavyrainandthunder", "lightning-rainy"),
            ("rainshowersandthunder", "lightning-rainy"),
            ("lightrainshowersandthunder", "lightning-rainy"),
            ("heavyrainshowersandthunder", "lightning-rainy"),
            ("sleetandthunder", "lightning-rainy"),
            ("lightsleetandthunder", "lightning-rainy"),
            ("heavysleetandthunder", "lightning-rainy"),
            ("sleetshowersandthunder", "lightning-rainy"),
            ("lightssleetshowersandthunder", "lightning-rainy"),
            ("heavysleetshowersandthunder", "lightning-rainy"),
            ("lightsnowandthunder", "lightning-rainy"),
            ("heavysnowandthunder", "lightning-rainy"),
            ("snowshowersandthunder", "lightning-rainy"),
            ("lightssnowshowersandthunder", "lightning-rainy"),
            ("heavysnowshowersandthunder", "lightning-rainy"),
        ];
        for (symbol, expected) in always {
            for time in ["", "_day", "_night", "_polartwilight"] {
                let symbol = format!("{symbol}{time}");
                assert_eq!(condition(&symbol), Some(expected), "{symbol}");
            }
        }
        for (symbol, expected) in [
            ("clearsky", "sunny"),
            ("clearsky_day", "sunny"),
            ("clearsky_night", "clear-night"),
            ("clearsky_polartwilight", "clear-night"),
        ] {
            assert_eq!(condition(symbol), Some(expected), "{symbol}");
        }
        for symbol in [
            "",
            "_day",
            "frogs",
            "heavy",
            "andthunder",
            "heavyfog",
            "showers",
        ] {
            assert_eq!(condition(symbol), None, "{symbol}");
        }
    }
}
