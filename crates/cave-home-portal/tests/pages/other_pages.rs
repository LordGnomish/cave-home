// SPDX-License-Identifier: Apache-2.0
//! The sign-in and the page for when something went wrong.

use crate::html::{self, Element};
use crate::{FORM_TOKEN, TestResult, pages};
use cave_home_portal::label::Lang;
use cave_home_portal::page::{Entry, Problem};
use cave_home_portal::serving;
use cave_home_portal::theme::Theme;
use cave_home_portal::words;

fn field<'a>(page: &'a Element, name: &str) -> Result<&'a Element, String> {
    page.all("input")
        .into_iter()
        .find(|input| input.get("name") == Some(name))
        .ok_or_else(|| format!("no field {name:?}"))
}

#[test]
fn the_sign_in_asks_for_a_name_and_a_password() -> TestResult {
    for lang in Lang::ALL {
        let theme = Theme::default_in(lang);
        let page = html::document(&pages(&theme, lang).sign_in(Entry::First))?;
        assert_eq!(page.get("lang"), Some(lang.tag()));
        assert_eq!(page.only("h1")?.words(), words::SIGN_IN.text(lang));
        assert!(page.only("title")?.words().contains(&theme.brand));
        page.only("main")?;
        let form = page.only("form")?;
        assert_eq!(form.get("method"), Some("post"));
        assert_eq!(form.get("action"), Some(serving::SIGN_IN));
        assert_eq!(
            form.only("button")?.words(),
            words::SIGN_IN.text(lang),
            "the button says what it does"
        );
        assert_eq!(
            field(form, serving::field::TOKEN)?.get("value"),
            Some(FORM_TOKEN)
        );
        for (name, label, kind, remembered_as) in [
            (serving::field::NAME, words::YOUR_NAME, "text", "username"),
            (
                serving::field::PASSWORD,
                words::PASSWORD,
                "password",
                "current-password",
            ),
        ] {
            let field = field(form, name)?;
            assert_eq!(field.get("type"), Some(kind));
            // The password manager of the phone knows what to fill in.
            assert_eq!(field.get("autocomplete"), Some(remembered_as));
            assert_eq!(field.get("aria-describedby"), None);
            let id = field.get("id").ok_or("a field without an id")?;
            let labels = form.all("label");
            let label_of = labels
                .iter()
                .find(|label| label.get("for") == Some(id))
                .ok_or("a field without a label")?;
            assert_eq!(label_of.words(), label.text(lang));
        }
        assert!(!page.words().contains(words::WRONG_ENTRY.text(lang)));
    }
    Ok(())
}

#[test]
fn a_wrong_entry_says_what_to_do_and_keeps_the_name() -> TestResult {
    for lang in Lang::ALL {
        let theme = Theme::default_in(lang);
        let page = html::document(&pages(&theme, lang).sign_in(Entry::Wrong { name: "Ayşe" }))?;
        let message = page
            .everything()
            .into_iter()
            .find(|element| element.get("role") == Some("alert"))
            .ok_or("no message")?;
        assert_eq!(message.words(), words::WRONG_ENTRY.text(lang));
        let id = message.get("id").ok_or("a message without an id")?;
        for name in [serving::field::NAME, serving::field::PASSWORD] {
            let field = field(&page, name)?;
            assert_eq!(field.get("aria-describedby"), Some(id));
            assert_eq!(field.get("aria-invalid"), Some("true"));
        }
        assert_eq!(
            field(&page, serving::field::NAME)?.get("value"),
            Some("Ayşe")
        );
        assert_eq!(field(&page, serving::field::PASSWORD)?.get("value"), None);
    }
    Ok(())
}

/// docs/ui-language.md, "Error-message style": what a person notices, then
/// what to try.
#[test]
fn a_problem_has_a_name_a_next_step_and_a_way_back() -> TestResult {
    for lang in Lang::ALL {
        let theme = Theme::default_in(lang);
        for problem in Problem::ALL {
            let page = html::document(&pages(&theme, lang).problem(problem))?;
            assert_eq!(page.get("lang"), Some(lang.tag()));
            page.only("main")?;
            let what = page.only("h1")?.words();
            let next = page
                .all_with_class("next")
                .first()
                .ok_or("no next step")?
                .words();
            assert!(next.ends_with('.'), "{problem:?}: {next:?}");
            assert_ne!(what, next);
            assert!(page.only("title")?.words().starts_with(&what));
            let back = page.only("a")?;
            assert_eq!(back.get("href"), Some(serving::HOME));
            assert_eq!(back.words(), words::BACK_HOME.text(lang));
        }
    }
    Ok(())
}

/// The script of the page tells a button that worked from one that did not by
/// the number the server answers with.
#[test]
fn a_problem_is_answered_as_one() {
    let numbers = Problem::ALL.map(Problem::status);
    assert_eq!(numbers, [404, 403, 404, 503, 500]);
}

#[test]
fn every_problem_reads_differently() -> TestResult {
    let theme = Theme::cave_home_default();
    let mut seen = Vec::new();
    for problem in Problem::ALL {
        let page = html::document(&pages(&theme, Lang::En).problem(problem))?;
        let words = page.only("main")?.words();
        assert!(!seen.contains(&words), "{problem:?}");
        seen.push(words);
    }
    Ok(())
}
