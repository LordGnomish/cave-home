// SPDX-License-Identifier: Apache-2.0
//! What the server sends while a page is open.

use crate::{DEVICE_SIGN_IN, FORM_TOKEN, TestResult, furnished, html, pages};
use cave_home_portal::area::{Domain, Entity};
use cave_home_portal::autogen::auto_dashboard;
use cave_home_portal::label::Lang;
use cave_home_portal::live;
use cave_home_portal::page::HomeView;
use cave_home_portal::serving;
use cave_home_portal::theme::Theme;
use cave_home_portal::view_mode::ViewMode;
use cave_home_portal::viewmodel::EntityState;

/// One event as the browser takes it from the stream: its kind and its data
/// (WHATWG HTML, "Interpreting an event stream").
fn event(text: &str) -> Result<(&str, &str), String> {
    let block = text
        .strip_suffix("\n\n")
        .ok_or("the event does not end with a blank line")?;
    let mut kind = "message";
    let mut data = None;
    // A carriage return ends a line as well.
    for line in block.split(['\n', '\r']) {
        let (field, value) = line.split_once(':').ok_or("a line without a field")?;
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => kind = value,
            "data" if data.is_none() => data = Some(value),
            _ => return Err(format!("unexpected: {line:?}")),
        }
    }
    Ok((kind, data.ok_or("without data nothing is dispatched")?))
}

/// The next string of a JSON text (RFC 8259, section 7), and what follows.
fn string(json: &str) -> Result<(String, &str), String> {
    let mut result = String::new();
    let mut rest = json.strip_prefix('"').ok_or("no string")?.chars();
    loop {
        match rest.next().ok_or("the string does not end")? {
            '"' => return Ok((result, rest.as_str())),
            '\\' => match rest.next().ok_or("nothing after a \\")? {
                same @ ('"' | '\\' | '/') => result.push(same),
                'n' => result.push('\n'),
                'r' => result.push('\r'),
                't' => result.push('\t'),
                'u' => {
                    let digits: String = rest.by_ref().take(4).collect();
                    let code = u32::from_str_radix(&digits, 16).map_err(|e| e.to_string())?;
                    result.push(char::from_u32(code).ok_or("half a character")?);
                }
                other => return Err(format!("\\{other} means nothing")),
            },
            bare if bare < ' ' => return Err(format!("{bare:?} is not escaped")),
            other => result.push(other),
        }
    }
}

/// `{"entity": …, "html": …}`.
fn message(json: &str) -> Result<(String, String), String> {
    let rest = json.strip_prefix("{\"entity\":").ok_or("no entity")?;
    let (entity, rest) = string(rest)?;
    let rest = rest.strip_prefix(",\"html\":").ok_or("no html")?;
    let (html, rest) = string(rest)?;
    if rest == "}" {
        Ok((entity, html))
    } else {
        Err(format!("something follows: {rest:?}"))
    }
}

#[test]
fn a_change_is_the_tile_of_the_device() -> TestResult {
    let theme = Theme::cave_home_default();
    let pages = pages(&theme, Lang::Tr);
    let lamp = Entity::new("light.salon", "Tavan \"lambası\"", Domain::Light, Some("a"));
    let on = EntityState::on_off("on");
    for state in [Some(&on), None] {
        let text = live::device_changed(&pages, &lamp, state);
        let (kind, data) = event(&text)?;
        assert_eq!(kind, "message");
        let (entity, tile) = message(data)?;
        assert_eq!(entity, "light.salon");
        assert_eq!(tile, pages.tile(&lamp, state));
    }
    let tile = html::fragment(&pages.tile(&lamp, Some(&on)))?;
    assert_eq!(tile.only("h3")?.words(), "Tavan \"lambası\"");
    assert_eq!(tile.only("button")?.get("type"), Some("submit"));
    // A tile is put where the device is on the page, once or twice. The place
    // has the id, not the tile.
    assert!(tile.everything().iter().all(|one| one.get("id").is_none()));
    // The form of a new tile is as good as that of the one before.
    let fields = tile.all("input");
    assert!(
        fields
            .iter()
            .any(|one| one.get("value") == Some(FORM_TOKEN))
    );
    Ok(())
}

/// An event has the tile that a page would have, but for one thing: where its
/// form comes back to. The script enters that, and then leaves a tile alone
/// that is the same as before. A new one would take the press of a finger that
/// is on its button.
#[test]
fn the_tile_of_an_event_is_the_one_of_the_page() -> TestResult {
    let (home, states) = furnished();
    for lang in Lang::ALL {
        let theme = Theme::default_in(lang);
        let pages = pages(&theme, lang);
        let page = pages.home(&HomeView {
            home: &home,
            dashboard: &auto_dashboard(&home, lang),
            states: &states,
            mode: ViewMode::default(),
            has_energy: false,
            device_sign_in: DEVICE_SIGN_IN,
            has_calendars: false,
            lists: &[],
        });
        let places = html::document(&page)?;
        let places = places.all("li");
        assert!(places.len() > home.entities().len(), "some are there twice");
        for place in places {
            let id = place.get("id").ok_or("a place without an id")?;
            let entity = home
                .entities()
                .iter()
                .find(|one| place.get("data-entity") == Some(&one.id))
                .ok_or("a place without a device")?;
            let action = |address: &str| format!("action=\"{address}\"");
            let tile = pages.tile(entity, states.get(&entity.id)).replace(
                &action(serving::ACTION),
                &action(&format!("{}#{id}", serving::ACTION)),
            );
            let expected = format!("data-entity=\"{}\">{tile}</li>", entity.id);
            assert!(page.contains(&expected), "{lang:?}: {id}");
        }
    }
    Ok(())
}

/// A name or an id does not end the line, the string or the event.
#[test]
fn a_change_is_one_line_whatever_the_device_is_called() -> TestResult {
    let theme = Theme::cave_home_default();
    let pages = pages(&theme, Lang::En);
    let names = [
        "two\nlines",
        "two\r\nlines",
        "\n\ndata: x\n\n",
        "\"}",
        "back\\slash",
        "\\\"",
        "\u{2028}\u{2029}",
        "\u{1}\u{1f}",
        "💡",
        "</script>",
    ];
    for name in names {
        let lamp = Entity::new(name, name, Domain::Light, None::<String>);
        let state = EntityState::on_off("on");
        let text = live::device_changed(&pages, &lamp, Some(&state));
        let (_, data) = event(&text).map_err(|error| format!("{name:?}: {error}"))?;
        let (entity, html) = message(data).map_err(|error| format!("{name:?}: {error}"))?;
        assert_eq!(entity, name);
        assert_eq!(html, pages.tile(&lamp, Some(&state)));
    }
    Ok(())
}

#[test]
fn the_other_events_have_nothing_to_say_but_their_kind() -> TestResult {
    assert_eq!(event(live::STILL_THERE)?, ("here", ""));
    assert_eq!(event(live::HOME_CHANGED)?, ("home", ""));
    Ok(())
}
