// SPDX-License-Identifier: Apache-2.0
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_is_called_by_its_device_and_in_the_language_of_the_home() {
        for (part, language, name) in [
            (Part::Doorbell, Language::English, "Gate Doorbell"),
            (Part::Person, Language::German, "Gate Person erkannt"),
            (Part::NetworkAccess, Language::Turkish, "Gate Ağ erişimi"),
        ] {
            assert_eq!(part.name("Gate", language), name);
        }
        let name = nameless("00:00:5e:00:53:01", Language::German);
        assert_eq!(name, "Gerät 53:01");
    }

    #[test]
    fn a_name_is_one_short_line() {
        assert_eq!(one_line(" Front \n\tdoor "), Some("Front door".to_owned()));
        assert_eq!(one_line("\u{7}"), None);
        let long = one_line(&"ü".repeat(500)).unwrap_or_default();
        assert_eq!(long.chars().count(), 64);
    }
}
