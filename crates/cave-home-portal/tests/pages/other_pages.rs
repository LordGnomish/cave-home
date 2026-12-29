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

/// What a screen reader says as soon as the page is there.
fn message(page: &Element) -> Option<&Element> {
    page.everything()
        .into_iter()
        .find(|element| element.get("role") == Some("alert"))
}

#[test]
fn the_sign_in_asks_for_a_name_and_a_password() -> TestResult {
    for lang in Lang::ALL {
        let theme = Theme::default_in(lang);
        let page = html::document(&pages(&theme, lang).sign_in(Entry::First { name: "home" }))?;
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
        // The name is the same for everybody, so nobody has to know it.
        for (name, label, kind, remembered_as, value) in [
            (
                serving::field::NAME,
                words::NAME,
                "text",
                "username",
                Some("home"),
            ),
            (
                serving::field::PASSWORD,
                words::PASSWORD,
                "password",
                "current-password",
                None,
            ),
        ] {
            let field = field(form, name)?;
            assert_eq!(field.get("type"), Some(kind));
            assert_eq!(field.get("value"), value);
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
        assert!(message(&page).is_none());
    }
    Ok(())
}

/// Whoever does not know the password any more finds out what to do, and does not
/// have to try first.
#[test]
fn whoever_has_forgotten_the_password_reads_what_to_do() -> TestResult {
    for lang in Lang::ALL {
        let theme = Theme::default_in(lang);
        for entry in [Entry::First { name: "home" }, Entry::Wrong { name: "home" }] {
            let page = html::document(&pages(&theme, lang).sign_in(entry))?;
            let help = page.only("details")?;
            assert_eq!(help.get("open"), None);
            assert_eq!(help.only("summary")?.words(), words::FORGOTTEN.text(lang));
            let says = help.all("p").into_iter().map(Element::words);
            let says: Vec<String> = says.collect();
            let [others, hub] = [words::FORGOTTEN_OTHERS, words::FORGOTTEN_HUB];
            let hub = hub.text(lang).replace("{}", serving::SIGN_IN_FILE);
            assert_eq!(says, [others.text(lang), &hub]);
            // It is below the form, where it is in nobody's way.
            let main = page.only("main")?.words();
            let place = |text: &str| main.find(text).ok_or("not there");
            assert!(place(words::FORGOTTEN.text(lang))? > place(words::PASSWORD.text(lang))?);
        }
    }
    Ok(())
}

/// The name is the same for everybody and makes no difference, so it is the
/// password that somebody has to look at.
#[test]
fn a_wrong_entry_says_what_to_do_and_keeps_the_name() -> TestResult {
    for lang in Lang::ALL {
        let theme = Theme::default_in(lang);
        let page = html::document(&pages(&theme, lang).sign_in(Entry::Wrong { name: "Ayşe" }))?;
        let message = message(&page).ok_or("no message")?;
        assert_eq!(message.words(), words::WRONG_ENTRY.text(lang));
        let spoken_of = |word: words::Words| {
            let word = word.text(lang).to_lowercase();
            message.words().to_lowercase().contains(&word)
        };
        assert!(spoken_of(words::PASSWORD) && !spoken_of(words::NAME));
        let id = message.get("id").ok_or("a message without an id")?;
        let password = field(&page, serving::field::PASSWORD)?;
        assert_eq!(password.get("aria-describedby"), Some(id));
        assert_eq!(password.get("aria-invalid"), Some("true"));
        assert_eq!(password.get("value"), None);
        let name = field(&page, serving::field::NAME)?;
        assert_eq!(name.get("aria-describedby"), None);
        assert_eq!(name.get("aria-invalid"), None);
        assert_eq!(name.get("value"), Some("Ayşe"));
    }
    Ok(())
}

/// The browser shows nothing but that it waits for an answer then. So the page
/// says it before.
#[test]
fn a_wrong_entry_after_some_others_says_that_the_next_one_can_take_longer() -> TestResult {
    for lang in Lang::ALL {
        let theme = Theme::default_in(lang);
        let entry = Entry::WrongAgain { name: "home" };
        let page = html::document(&pages(&theme, lang).sign_in(entry))?;
        let message = message(&page).ok_or("no message")?;
        let [wrong, slow] = [words::WRONG_ENTRY, words::SLOW_ENTRY].map(|says| says.text(lang));
        assert_eq!(message.words(), format!("{wrong} {slow}"));
        let password = field(&page, serving::field::PASSWORD)?;
        assert_eq!(password.get("aria-describedby"), message.get("id"));
        assert_eq!(password.get("aria-invalid"), Some("true"));
    }
    Ok(())
}

/// Nobody has looked at the password. A browser that keeps nothing never gets
/// any further, and only its owner can change that.
#[test]
fn an_entry_that_did_not_arrive_as_it_should_says_what_to_try() -> TestResult {
    for lang in Lang::ALL {
        let theme = Theme::default_in(lang);
        for (entry, says) in [
            (Entry::Failed { name: "home" }, words::FAILED),
            (Entry::NoCookie { name: "home" }, words::NO_COOKIE_ENTRY),
            (Entry::OutForNow { name: "home" }, words::OUT_FOR_NOW),
        ] {
            let page = html::document(&pages(&theme, lang).sign_in(entry))?;
            let message = message(&page).ok_or("no message")?;
            assert_eq!(message.words(), says.text(lang));
            let password = field(&page, serving::field::PASSWORD)?;
            assert_eq!(password.get("aria-invalid"), None);
        }
    }
    Ok(())
}

/// The entry was not looked at, so no field says that something is wrong with
/// it.
#[test]
fn an_entry_that_comes_with_too_many_others_says_when_to_try_again() -> TestResult {
    for lang in Lang::ALL {
        let theme = Theme::default_in(lang);
        let page = html::document(&pages(&theme, lang).sign_in(Entry::Later { name: "Ayşe" }))?;
        let message = message(&page).ok_or("no message")?;
        assert_eq!(message.words(), words::LATER_ENTRY.text(lang));
        for (name, value) in [
            (serving::field::NAME, Some("Ayşe")),
            (serving::field::PASSWORD, None),
        ] {
            let field = field(&page, name)?;
            assert_eq!(field.get("value"), value);
            assert_eq!(field.get("aria-invalid"), None);
        }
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
    let expected = [
        404, 403, 404, 503, 503, 422, 422, 422, 422, 429, 429, 409, 404, 409, 422, 500,
    ];
    assert_eq!(numbers, expected);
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
