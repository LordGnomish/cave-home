//! Small ports of `homeassistant.util` helpers shared across the registries.
//!
//! [`slugify`] mirrors `homeassistant.util.slugify` closely enough for entity
//! / area id generation: lowercase, non-`[a-z0-9]` runs collapse to a single
//! `_`, leading/trailing `_` are stripped. [`ensure_unique_string`] mirrors
//! `homeassistant.util.ensure_unique_string`, the `_2`/`_3` suffixing the
//! entity and area registries use to avoid collisions.

use std::collections::HashSet;
use std::hash::BuildHasher;

/// Port of `homeassistant.util.slugify`.
///
/// Folds `value` to a lowercase `[a-z0-9_]` slug. Any maximal run of
/// characters outside that class becomes a single `_`; leading and trailing
/// underscores are trimmed. An all-separator input slugs to the empty string.
#[must_use]
pub fn slugify(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut pending_sep = false;
    for ch in value.chars() {
        let lowered = ch.to_ascii_lowercase();
        if lowered.is_ascii_lowercase() || lowered.is_ascii_digit() {
            if pending_sep && !out.is_empty() {
                out.push('_');
            }
            pending_sep = false;
            out.push(lowered);
        } else {
            // a separator run — remember we owe at most one underscore, but
            // only emit it once we know a kept char follows (no trailing `_`).
            pending_sep = true;
        }
    }
    out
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
