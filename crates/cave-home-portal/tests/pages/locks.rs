// SPDX-License-Identifier: Apache-2.0
//! A lock that wants a code: its page has a field for one, and its tile no
//! button that could never do anything.

use crate::html::{self, Element};
use crate::serving::style_sheet;
use crate::{FORM_TOKEN, TestResult, pages};
use cave_home_portal::area::{Domain, Entity};
use cave_home_portal::control::Wish;
use cave_home_portal::label::{Lang, Phrase};
use cave_home_portal::theme::Theme;
use cave_home_portal::viewmodel::{ActionKind, EntityState};
use std::collections::{BTreeSet, HashMap};

/// Four digits, the way Home Assistant writes it.
const DIGITS: &str = r"^\d{4}$";

fn door() -> Entity {
    Entity::new("lock.door", "Ding", Domain::Lock, None::<String>)
}

/// A lock that wants a code of this `format`.
fn lock(state: &str, format: &str) -> EntityState {
    EntityState::on_off(state).with_string("code_format", format)
}

/// The part of the page that is about the lock.
fn panel(state: &EntityState, lang: Lang) -> Result<Element, String> {
    let theme = Theme::default_in(lang);
    html::fragment(&pages(&theme, lang).panel(&door(), Some(state), None))
}

/// The field for the code in `form`.
fn field(form: &Element) -> Result<&Element, String> {
    let mut fields = form.all("input").into_iter();
    let field = fields.find(|one| one.get("name") == Some("code"));
    field.ok_or_else(|| "no field for a code".to_owned())
}

/// What `form` sends besides the code.
fn sent(form: &Element) -> HashMap<&str, &str> {
    let fields = form.all("input").into_iter();
    fields
        .filter_map(|one| Some((one.get("name")?, one.get("value")?)))
        .collect()
}

/// The button would only lead to "that did not work": a tile has no room for a
/// field. The tile leads to the page that has one.
#[test]
fn the_tile_of_a_lock_that_wants_a_code_has_no_button() -> TestResult {
    let theme = Theme::cave_home_default();
    for (state, buttons) in [("locked", 1), ("unlocked", 1), ("jammed", 2)] {
        let tile = |state: &EntityState| {
            html::fragment(&pages(&theme, Lang::En).tile(&door(), Some(state)))
        };
        let plain = tile(&EntityState::on_off(state))?;
        assert_eq!(plain.all("form").len(), buttons, "{state}");
        let tile = tile(&lock(state, DIGITS))?;
        assert_eq!(tile.all("form"), [] as [&Element; 0], "{state}");
        assert_eq!(tile.only("a")?.get("href"), Some("/device/lock.door"));
    }
    Ok(())
}

#[test]
fn the_page_of_a_lock_asks_for_its_code() -> TestResult {
    let (locks, unlocks) = (
        ("lock", Phrase::ActionLock),
        ("unlock", Phrase::ActionUnlock),
    );
    for (state, offers) in [
        ("locked", &[unlocks][..]),
        ("unlocked", &[locks]),
        ("jammed", &[locks, unlocks]),
        // On its way it can be asked for nothing.
        ("locking", &[]),
        ("unlocking", &[]),
    ] {
        for (lang, code) in [(Lang::En, "Code"), (Lang::De, "Code"), (Lang::Tr, "Kod")] {
            let panel = panel(&lock(state, DIGITS), lang)?;
            let forms = panel.all("form");
            assert_eq!(forms.len(), offers.len(), "{state}");
            let mut ids = BTreeSet::new();
            for (form, (word, caption)) in forms.into_iter().zip(offers) {
                assert_eq!(form.get("method"), Some("post"));
                assert_eq!(form.get("action"), Some("/device/lock.door#here"));
                let expected = [
                    ("entity", "lock.door"),
                    ("action", word),
                    ("token", FORM_TOKEN),
                ];
                assert_eq!(sent(form), HashMap::from(expected));
                let field = field(form)?;
                assert_eq!(field.get("required"), Some(""));
                let id = field.get("id").ok_or("the field has no id")?;
                assert!(ids.insert(id), "{id} is there twice");
                let label = form.only("label")?;
                assert_eq!(label.get("for"), Some(id));
                assert_eq!(label.words(), code);
                let button = form.only("button")?;
                assert_eq!(button.get("type"), Some("submit"));
                assert_eq!(button.words(), caption.text(lang));
            }
        }
    }
    let silent = EntityState::unavailable().with_string("code_format", DIGITS);
    assert_eq!(panel(&silent, Lang::En)?.all("form"), [] as [&Element; 0]);
    Ok(())
}

/// Some locks want the code for opening alone, and take a call without one: to
/// lock is one press then, on the tile as well.
#[test]
fn a_lock_that_locks_without_a_code_has_the_button_for_it() -> TestResult {
    let theme = Theme::cave_home_default();
    let words = |place: &Element| -> Vec<String> {
        let forms = place.all("form").into_iter();
        let words = forms.filter_map(|form| sent(form).get("action").map(|&word| word.to_owned()));
        words.collect()
    };
    for (state, on_the_tile, on_its_page) in [
        ("locked", &[][..], &["unlock"][..]),
        ("unlocked", &["lock"], &["lock"]),
        ("jammed", &["lock"], &["lock", "unlock"]),
        ("locking", &[], &[]),
    ] {
        let state = lock(state, r"^(?:\d{4})?$").with_string("code_may_be_empty", "yes");
        let tile = html::fragment(&pages(&theme, Lang::En).tile(&door(), Some(&state)))?;
        assert_eq!(words(&tile), on_the_tile, "{state:?}");
        let panel = panel(&state, Lang::En)?;
        assert_eq!(words(&panel), on_its_page, "{state:?}");
        for form in panel.all("form") {
            let wants_a_code = sent(form).get("action") == Some(&"unlock");
            assert_eq!(field(form).is_ok(), wants_a_code, "{state:?}");
        }
    }
    let read = |word| {
        let state = lock("jammed", r"^(?:\d{4})?$").with_string("code_may_be_empty", "yes");
        Wish::read(Domain::Lock, &state, word, "")
    };
    assert_eq!(read("unlock"), Some(Wish::WithCode(ActionKind::Unlock)));
    // This is the button of the tile.
    assert_eq!(read("lock"), None);
    Ok(())
}

/// Firefox asks whether it should keep what somebody has written into a field
/// for a password, and has one password for the home then: the code of the
/// door. No browser keeps what is in this field, none puts its words into it,
/// and none changes what somebody writes and cannot see.
#[test]
fn a_browser_does_not_keep_the_code() -> TestResult {
    let panel = panel(&lock("locked", DIGITS), Lang::En)?;
    let field = field(panel.only("form")?)?;
    for (attribute, value) in [
        ("type", Some("text")),
        ("autocomplete", Some("off")),
        ("autocapitalize", Some("none")),
        ("autocorrect", Some("off")),
        ("spellcheck", Some("false")),
        ("value", None),
        ("placeholder", None),
    ] {
        assert_eq!(field.get(attribute), value, "{attribute}");
    }
    // Whoever stands behind them does not read it.
    let sheet = style_sheet()?;
    assert!(sheet.contains("\n.code input {\n  -webkit-text-security: disc;\n}"));
    let form = panel.only("form")?;
    assert!(form.has_class("code") && form.has_class("control"));
    Ok(())
}

/// What its page offers and nothing else. The code itself is not in it.
#[test]
fn a_form_of_a_lock_says_that_it_wants_a_code() {
    let read = |state: &EntityState, word| Wish::read(Domain::Lock, state, word, "");
    let with_code = |kind| Some(Wish::WithCode(kind));
    let locked = lock("locked", DIGITS);
    assert_eq!(read(&locked, "unlock"), with_code(ActionKind::Unlock));
    assert_eq!(read(&locked, "lock"), None);
    assert_eq!(read(&locked, "open"), None);
    let jammed = lock("jammed", DIGITS);
    assert_eq!(read(&jammed, "lock"), with_code(ActionKind::Lock));
    assert_eq!(read(&jammed, "unlock"), with_code(ActionKind::Unlock));
    assert_eq!(read(&lock("locking", DIGITS), "lock"), None);
    // This one has the button of its tile.
    assert_eq!(read(&EntityState::on_off("locked"), "unlock"), None);
}

/// The number keys of a phone have no letters, so they are only for a code
/// that has none for sure.
#[test]
fn a_phone_shows_number_keys_for_a_code_of_digits() -> TestResult {
    for (format, are_digits) in [
        (DIGITS, true),
        (r"^\d{4,8}$", true),
        ("^[0-9]+$", true),
        (r"^(\d{4}|\d{6})$", true),
        (r"^(?:\d{2}){2,3}$", true),
        ("^08[0-9]*$", true),
        (r"\d{4}$", true),
        // This is only how it begins.
        (r"^\d{4}", false),
        (r"^\d{4}[A-D]$", false),
        (r"^\D{4}$", false),
        (r"^\w+$", false),
        ("^[^0-9]+$", false),
        ("^[0-9a-f]{4}$", false),
        ("^.{4}$", false),
        (r"^\d{4}\s$", false),
        ("number", false),
    ] {
        let panel = panel(&lock("locked", format), Lang::En)?;
        let keys = field(panel.only("form")?)?.get("inputmode");
        assert_eq!(keys, are_digits.then_some("numeric"), "{format}");
    }
    Ok(())
}
