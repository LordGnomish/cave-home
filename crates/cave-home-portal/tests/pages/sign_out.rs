// SPDX-License-Identifier: Apache-2.0
//! Signing out.

use crate::{FORM_TOKEN, States, TestResult, furnished, html, page_of, pages};
use cave_home_portal::area::Home;
use cave_home_portal::label::Lang;
use cave_home_portal::serving::{self, SignOut, field};
use cave_home_portal::theme::Theme;
use cave_home_portal::words;

#[test]
fn somebody_can_sign_out_here_or_everywhere() -> TestResult {
    for lang in Lang::ALL {
        let theme = Theme::default_in(lang);
        let page = html::document(&pages(&theme, lang).sign_out())?;
        assert_eq!(page.only("h1")?.words(), words::SIGN_OUT.text(lang));
        let forms = page.all("form");
        let expected = [
            (SignOut::Here, words::SIGN_OUT_HERE),
            (SignOut::Everywhere, words::SIGN_OUT_EVERYWHERE),
        ];
        assert_eq!(forms.len(), expected.len());
        for (form, (what, caption)) in forms.into_iter().zip(expected) {
            assert_eq!(form.get("method"), Some("post"));
            assert_eq!(form.get("action"), Some(serving::SIGN_OUT));
            let sent: Vec<_> = form
                .all("input")
                .iter()
                .map(|one| (one.get("name"), one.get("value")))
                .collect();
            assert_eq!(
                sent,
                [
                    (Some(field::ACTION), Some(what.word())),
                    (Some(field::TOKEN), Some(FORM_TOKEN))
                ]
            );
            assert_eq!(form.only("button")?.words(), caption.text(lang));
            assert_eq!(SignOut::from_word(what.word()), Some(what));
        }
        // Signing out does not keep somebody out who knows the password.
        let says = words::SIGN_OUT_NOTE.text(lang);
        assert!(page.only("main")?.words().contains(says), "{says:?}");
        // Whoever came here by mistake goes back.
        let back = page.only("a")?;
        assert_eq!(back.get("href"), Some(serving::HOME));
        assert_eq!(back.words(), words::BACK_HOME.text(lang));
    }
    assert_eq!(SignOut::from_word(""), None);
    Ok(())
}

#[test]
fn the_way_to_sign_out_is_at_the_end_of_the_home() -> TestResult {
    let (home, states) = furnished();
    for (home, states) in [(&home, &states), (&Home::new(), &States::new())] {
        let page = page_of(home, states, Lang::Tr)?;
        let link = page.only("footer")?.only("a")?;
        assert_eq!(link.get("href"), Some(serving::SIGN_OUT));
        assert_eq!(link.words(), words::SIGN_OUT.text(Lang::Tr));
    }
    Ok(())
}
