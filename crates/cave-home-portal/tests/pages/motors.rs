// SPDX-License-Identifier: Apache-2.0
//! What has a motor answers when it is there: a lock when its bolt has moved. The
//! forms for it say so, and the script waits longer and says that it is moving.

use crate::html::{self, Element};
use crate::{States, TestResult, page_of_a_room, page_with_a_question, pages};
use cave_home_portal::area::{Area, Domain, Entity, Home};
use cave_home_portal::label::Lang;
use cave_home_portal::theme::Theme;
use cave_home_portal::viewmodel::EntityState;
use std::iter;

/// Whether the script is told that this form is for something that moves.
fn moves(form: &Element) -> bool {
    form.get("data-moves") == Some("yes")
}

#[test]
fn a_form_for_something_with_a_motor_says_so() -> TestResult {
    let state = |state: &str| {
        EntityState::on_off(state)
            .with_number("position", 40.0)
            .with_number("tilt_position", 40.0)
            .with_number("temperature", 21.0)
            .with_number("supported_features", 1.0)
            .with_list("supported_color_modes", ["color_temp", "xy"])
    };
    let player = EntityState::on_off("unknown").with_number("supported_features", 384.0);
    let cover = EntityState::on_off("unknown")
        .with_number("position", 40.0)
        .with_number("tilt_position", 40.0);
    let theme = Theme::cave_home_default();
    for (domain, state, has_a_motor) in [
        (Domain::Lock, state("unknown"), true),
        (
            Domain::Lock,
            state("jammed").with_string("code_format", "."),
            true,
        ),
        (Domain::Cover, cover.clone(), true),
        (
            Domain::Cover,
            cover.with_string("device_class", "gate"),
            true,
        ),
        (Domain::Light, state("unknown"), false),
        (Domain::Switch, state("unknown"), false),
        (Domain::Climate, state("heat"), false),
        (Domain::MediaPlayer, player, false),
        // There may be a lock in it.
        (Domain::Scene, state("unknown"), true),
    ] {
        let device = Entity::new("a.b", "Ding", domain, None::<String>);
        let pages = pages(&theme, Lang::En);
        let tile = html::fragment(&pages.tile(&device, Some(&state)))?;
        let panel = html::fragment(&pages.panel(&device, Some(&state), None))?;
        // A scene is a form itself.
        let forms = iter::once(&tile).filter(|one| one.name == "form");
        let forms = forms.chain(tile.all("form")).chain(panel.all("form"));
        let forms: Vec<bool> = forms.map(moves).collect();
        assert!(!forms.is_empty(), "{domain:?}");
        assert!(forms.iter().all(|one| *one == has_a_motor), "{domain:?}");
    }
    Ok(())
}

/// All blinds at once take as long as the slowest of them.
#[test]
fn the_buttons_for_all_blinds_say_so_too() -> TestResult {
    let together = |page: &Element| -> Vec<bool> {
        let place = page.all_with_class("together").into_iter();
        place
            .flat_map(|place| place.all("form"))
            .map(moves)
            .collect()
    };
    assert_eq!(together(&page_with_a_question(Lang::En)?), [true, true]);
    let mut home = Home::new();
    home.add_area(Area::new("living", "Zimmer-A", "sofa"));
    let mut states = States::new();
    for (id, domain, state) in [
        ("light.a", Domain::Light, "on"),
        ("light.b", Domain::Light, "on"),
        ("cover.a", Domain::Cover, "open"),
        ("cover.b", Domain::Cover, "open"),
    ] {
        home.add_entity(Entity::new(id, "Ding", domain, Some("living")));
        let state = EntityState::on_off(state).with_string("device_class", "blind");
        states.insert(id.to_owned(), state);
    }
    let page = page_of_a_room(&home, &states, "living", Lang::En)?;
    assert_eq!(together(&page), [false, true], "the lights, and the blinds");
    Ok(())
}
