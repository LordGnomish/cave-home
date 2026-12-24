// SPDX-License-Identifier: Apache-2.0
//! The words of the pages: complete in three languages, and the ones
//! docs/ui-language.md has.

use cave_home_portal::label::Lang;
use cave_home_portal::words;
use std::fs;
use std::path::Path;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn every_text_is_there_in_every_language() {
    for text in words::ALL {
        for lang in Lang::ALL {
            let says = text.text(lang);
            assert!(!says.is_empty(), "{text:?} is missing in {lang:?}");
            assert_eq!(says, says.trim(), "{text:?} in {lang:?}");
            assert!(!says.contains("  "), "{text:?} in {lang:?}");
        }
    }
}

/// A text that is the same in two languages is one that somebody forgot to
/// translate, or one of these.
#[test]
fn no_text_is_a_copy_of_another_language() {
    let the_same_in_english_and_german = [
        "April",
        "August",
        "Code",
        "Name",
        "November",
        "Orange",
        "Pause",
        "Pink",
        "September",
        "Warm",
    ];
    for text in words::ALL {
        let [en, de, tr] = Lang::ALL.map(|lang| text.text(lang));
        assert!(
            en != de || the_same_in_english_and_german.contains(&en),
            "{en:?} is not translated into German"
        );
        assert_ne!(en, tr, "not translated into Turkish");
        assert_ne!(de, tr, "not translated into Turkish");
    }
}

/// The place for a value, `{}`, is in the text of every language or of none.
#[test]
fn the_place_for_a_value_is_in_every_language() {
    let places = |text: &str| text.matches("{}").count();
    for text in words::ALL {
        let [en, de, tr] = Lang::ALL.map(|lang| places(text.text(lang)));
        assert!(en <= 1, "{text:?}");
        assert_eq!((en, en), (de, tr), "{text:?}");
    }
}

/// Whoever reads "hub" on one page finds the same word on the next one.
#[test]
fn the_hub_has_the_same_name_everywhere() {
    for text in words::ALL {
        let is_about_it = |lang| text.text(lang).to_lowercase().contains("hub");
        let [en, de, tr] = Lang::ALL.map(is_about_it);
        assert_eq!((en, en), (de, tr), "{text:?}");
    }
}

/// docs/ui-language.md is the source: whoever changes a word there or here
/// changes it in both.
#[test]
fn the_table_in_the_documentation_has_the_same_words() -> TestResult {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/ui-language.md");
    let documentation = fs::read_to_string(path)?;
    for text in words::ALL {
        let row = format!(
            "| {} | {} | {} |",
            text.text(Lang::Tr),
            text.text(Lang::En),
            text.text(Lang::De)
        );
        assert!(
            documentation.contains(&row),
            "docs/ui-language.md has no row that ends with {row}"
        );
    }
    Ok(())
}
