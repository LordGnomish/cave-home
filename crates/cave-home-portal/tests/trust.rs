// SPDX-License-Identifier: Apache-2.0
//! The page that says how a phone comes to trust its home.

use cave_home_portal::label::Lang;
use cave_home_portal::page::Pages;
use cave_home_portal::theme::Theme;
use cave_home_portal::trust::{self, System, TrustView};
use std::path::Path;

const VIEW: TrustView<'_> = TrustView {
    title: "cave-home 12AB 34CD",
    fingerprint: "AB:CD:EF",
    thumbprint: "abcdef",
    address: "https://192.0.2.7:8123/",
    system: Some(System::Android),
};

#[test]
fn every_text_is_there_in_three_languages_and_in_the_documentation()
-> Result<(), Box<dyn std::error::Error>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/ui-language.md");
    let documentation = std::fs::read_to_string(path)?;
    for text in trust::all() {
        let [en, de, tr] = Lang::ALL.map(|lang| text.text(lang));
        assert!(en != de && en != tr && de != tr, "{en}");
        let places = |text: &str| text.matches("{}").count();
        assert_eq!([places(en); 2], [places(de), places(tr)], "{en}");
        let row = format!("| {tr} | {en} | {de} |");
        assert!(documentation.contains(&row), "no row that ends with {row}");
    }
    Ok(())
}

#[test]
fn the_page_has_the_file_its_name_and_the_steps_for_every_system() {
    for lang in Lang::ALL {
        let theme = Theme::default_in(lang);
        let pages = Pages {
            theme: &theme,
            lang,
            form_token: "",
            alarms: &[],
            refused: None,
        };
        let page = pages.trust(VIEW);
        assert!(page.contains("href=\"/certificate/cave-home.crt\""));
        assert!(page.contains("href=\"https://192.0.2.7:8123/\""));
        // Each system says where they stand, and Windows has another number.
        assert_eq!(page.matches("<code>AB:CD:EF</code>").count(), 4);
        assert_eq!(page.matches("<code>abcdef</code>").count(), 1);
        assert_eq!(page.matches("cave-home 12AB 34CD").count(), 3);
        assert_eq!(page.matches("<details").count(), System::ALL.len());
        // The steps for the phone of the reader are open.
        let (_, open) = page.split_once("<details open").unwrap_or_default();
        let name = System::Android.name().text(lang);
        assert!(
            open.split("</summary>")
                .next()
                .is_some_and(|first| first.ends_with(name))
        );
        assert!(!page.contains("{}"));

        let nothing = pages.no_trust();
        assert!(nothing.contains("journalctl"));
        assert!(!nothing.contains("cave-home.crt"));

        let unknown = pages.unknown_name("https://192.0.2.7:8123/");
        assert!(unknown.contains("href=\"https://192.0.2.7:8123/\""));
        assert!(unknown.contains(trust::UNKNOWN_NAME.text(lang)));
    }
}

#[test]
fn a_browser_says_what_it_runs_on() {
    for (says, expected) in [
        (
            "Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X)",
            Some(System::Ios),
        ),
        (
            "Mozilla/5.0 (Linux; Android 15) Chrome/142.0",
            Some(System::Android),
        ),
        (
            "Mozilla/5.0 (Android 15; Mobile; rv:140.0) Firefox/140.0",
            Some(System::Android),
        ),
        (
            "Mozilla/5.0 (Windows NT 10.0; Win64) Chrome/142.0",
            Some(System::Windows),
        ),
        (
            "Mozilla/5.0 (Windows NT 10.0) Gecko Firefox/140.0",
            Some(System::Firefox),
        ),
        (
            "Mozilla/5.0 (Macintosh; Intel Mac OS X) Safari/605",
            Some(System::Mac),
        ),
        ("curl/8.5.0", None),
    ] {
        assert_eq!(System::of(says), expected, "{says}");
    }
}
