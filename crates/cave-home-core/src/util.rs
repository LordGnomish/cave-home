// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
//! Small ports of `homeassistant.util` helpers shared across the registries.
//!
//! [`slugify`] mirrors `homeassistant.util.slugify` for the ids of entities
//! and areas: a name in any alphabet in lowercase ASCII, with runs of anything
//! but letters and digits as a single `_`. [`ensure_unique_string`] mirrors
//! `homeassistant.util.ensure_unique_string`, the `_2`/`_3` suffixing the
//! entity and area registries use to avoid collisions.

use deunicode::deunicode_char;
use std::collections::HashSet;
use std::hash::BuildHasher;
use unicode_normalization::UnicodeNormalization;

/// Port of `homeassistant.util.slugify`.
///
/// Folds `value` to a lowercase `[a-z0-9_]` slug. Every character is first
/// written in ASCII, whatever alphabet it is from: `Büro` is `buro`, `Işık`
/// is `isik` and `Кухня` is `kukhnia`. Any run of characters that are no
/// letter and no digit then becomes a single `_`; leading and trailing
/// underscores are trimmed. An input without a letter or a digit slugs to the
/// empty string.
///
/// Home Assistant uses python-slugify 8 and text-unidecode for this. Two rules
/// of the first are here as well: a comma between two digits is left out, so
/// that `4,5` is `45`, and so is a printed apostrophe, while that of a
/// typewriter separates. The table of the second is `deunicode`, which has a
/// few signs more (`₺` is `tl`); in the letters of the living European
/// languages the two are the same. HTML entities are not read.
#[must_use]
pub fn slugify(value: &str) -> String {
    let ascii: String = value.nfkd().map(in_ascii).collect();
    // From the table: `in_ascii` leaves none of the typewriter's.
    let ascii = ascii.replace('\'', "");
    let bytes = ascii.as_bytes();
    let is_digit = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_digit);
    let mut out = String::with_capacity(bytes.len());
    let mut pending_sep = false;
    for (at, byte) in bytes.iter().enumerate() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => {
                if pending_sep && !out.is_empty() {
                    out.push('_');
                }
                pending_sep = false;
                out.push(char::from(byte.to_ascii_lowercase()));
            }
            b',' if at > 0 && is_digit(at - 1) && is_digit(at + 1) => {}
            // a separator run — remember we owe at most one underscore, but
            // only emit it once we know a kept char follows (no trailing `_`).
            _ => pending_sep = true,
        }
    }
    out
}

/// What `c` is written with in ASCII: a letter or several, a digit, a sign, a
/// space for what separates, and nothing for a mark on another character.
fn in_ascii(c: char) -> &'static str {
    match c {
        // The apostrophe of a typewriter, and arrows, ornaments and pictures.
        // The table has names for some of these, Home Assistant has none.
        '\'' | '\u{2190}'..='\u{2bff}' => " ",
        // Most of the pictures. Letters from up here that somebody uses are
        // variants of others, and have been turned into those before.
        '\u{10000}'.. => "",
        _ => deunicode_char(c).unwrap_or_default(),
    }
}

/// Port of `homeassistant.util.ensure_unique_string`.
///
/// Returns `preferred` if it is not already in `existing`; otherwise appends
/// `_2`, `_3`, … until an unused candidate is found.
#[must_use]
pub fn ensure_unique_string<S: BuildHasher>(
    preferred: &str,
    existing: &HashSet<String, S>,
) -> String {
    if !existing.contains(preferred) {
        return preferred.to_owned();
    }
    let mut tries = 2u32;
    loop {
        let candidate = format!("{preferred}_{tries}");
        if !existing.contains(&candidate) {
            return candidate;
        }
        tries += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_lowercases_and_collapses_separators() {
        assert_eq!(slugify("Kitchen Light"), "kitchen_light");
        assert_eq!(slugify("Front  Door!!"), "front_door");
        assert_eq!(slugify("  Living-Room  "), "living_room");
        assert_eq!(slugify("Temp #2"), "temp_2");
        // already a slug → unchanged
        assert_eq!(slugify("binary_sensor"), "binary_sensor");
        // all separators → empty
        assert_eq!(slugify("---"), "");
    }

    /// What Home Assistant makes of these names: python-slugify 8.0.4 with
    /// text-unidecode 1.3, asked on 2026-12-23. A home that moves here keeps
    /// the ids its automations go by.
    #[test]
    fn slugify_writes_letters_of_every_alphabet_in_ascii() {
        for (name, slug) in [
            ("Büro 1", "buro_1"),
            ("Eßzimmer", "esszimmer"),
            ("Çalışma odası", "calisma_odasi"),
            ("İkinci kat ILIK", "ikinci_kat_ilik"),
            ("Køkken Ærø", "kokken_aero"),
            ("Łazienka", "lazienka"),
            ("Κουζίνα", "kouzina"),
            ("Кухня", "kukhnia"),
            ("مطبخ", "mtbkh"),
            ("廊下", "lang_xia"),
            // a mark that stands behind its letter, as in names of files
            ("Bu\u{308}ro", "buro"),
        ] {
            assert_eq!(slugify(name), slug, "{name}");
        }
    }

    #[test]
    fn slugify_reads_signs_as_home_assistant_does() {
        for (name, slug) in [
            ("Wohn&Essen", "wohn_essen"),
            ("Kiler – alt kat", "kiler_alt_kat"),
            ("Kazan 60 °C", "kazan_60_degc"),
            ("Balkon 4,5 m²", "balkon_45_m2"),
            ("Dolap 1, 2", "dolap_1_2"),
            ("Tür ②", "tur_2"),
            // the apostrophe of a typewriter separates, the printed one does not
            ("Deniz'in ışığı", "deniz_in_isigi"),
            ("Deniz’in ışığı", "denizin_isigi"),
            ("Boy 1’,5", "boy_15"),
        ] {
            assert_eq!(slugify(name), slug, "{name}");
        }
    }

    #[test]
    fn slugify_leaves_pictures_out() {
        for (name, slug) in [
            ("💡 Lamba", "lamba"),
            ("☀️ Balkon", "balkon"),
            ("⚡Priz ♨ Kombi", "priz_kombi"),
            ("❤️", ""),
            ("💡", ""),
        ] {
            assert_eq!(slugify(name), slug, "{name}");
        }
    }

    #[test]
    fn slugify_gives_an_id_or_nothing_for_every_character() {
        for c in (0..=0x2_ffff).filter_map(char::from_u32) {
            for name in [c.to_string(), format!("a{c}{c}b")] {
                let slug = slugify(&name);
                let is_id = slug.split('_').all(|part| {
                    !part.is_empty()
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                });
                assert!(slug.is_empty() || is_id, "{name:?} is {slug:?}");
                assert_eq!(slugify(&slug), slug, "{name:?}");
            }
        }
    }

    #[test]
    fn ensure_unique_string_suffixes_on_collision() {
        let mut existing = HashSet::new();
        assert_eq!(
            ensure_unique_string("light_kitchen", &existing),
            "light_kitchen"
        );
        existing.insert("light_kitchen".to_owned());
        assert_eq!(
            ensure_unique_string("light_kitchen", &existing),
            "light_kitchen_2"
        );
        existing.insert("light_kitchen_2".to_owned());
        assert_eq!(
            ensure_unique_string("light_kitchen", &existing),
            "light_kitchen_3"
        );
    }
}
