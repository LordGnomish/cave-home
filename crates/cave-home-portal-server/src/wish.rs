// SPDX-License-Identifier: Apache-2.0
//! What happens when somebody sets something on the page of a device: how
//! bright, which colour, how far open.
//!
//! It is a call of a service of the home, as for a button ([`crate::action`]),
//! and the device is asked only for what its page offers at this moment
//! ([`Wish::read`]).
//!
//! The code of a lock goes from the form into that call and nowhere else.

use crate::action;
use crate::refusal::Refusal;
use crate::view;
use cave_home_hub::Home;
use cave_home_portal::area::Domain;
use cave_home_portal::control::{Part, Wish};
use cave_home_portal::page::Problem;
use serde_json::{Value, json};

/// Do what `word` and `value` say with the device `id`, for a lock with this
/// `code`. All of them come from a form.
///
/// # Errors
/// Those of [`action::carry_out`], and [`Problem::WrongCode`].
pub async fn carry_out(
    home: &Home,
    id: &str,
    word: &str,
    value: &str,
    code: &str,
) -> Result<(), Refusal> {
    let state = home.states().get(id).ok_or(Problem::NoDevice)?;
    let (device, reported) = view::tile(&state).ok_or(Problem::NoDevice)?;
    let Some(wish) = Wish::read(device.domain, &reported, word, value) else {
        if device.domain == Domain::Cover && !action::is_silent(&device, &reported) {
            // A cover says itself which buttons it has.
            return Err(Problem::OldPage.into());
        }
        // Everything else has the button of its tile on the page as well.
        return action::carry_out(home, id, word).await;
    };
    if wish.is_done(&reported) {
        return Ok(());
    }
    let (service, mut data) = call(&wish);
    data["entity_id"] = json!(device.id);
    if let Wish::WithCode(_) = wish {
        data["code"] = json!(code);
        let asked = action::call(home, &state.domain, service, data, &device.id);
        return asked
            .await
            .map_err(|refusal| refusal.of_a_code(&device.id, code));
    }
    action::call(home, &state.domain, service, data, &device.id).await
}

/// The service that does it and what it is told, by the names Home Assistant
/// has for them.
fn call(wish: &Wish) -> (&'static str, Value) {
    let on = "turn_on";
    match wish {
        Wish::Brightness(percent) => (on, json!({ "brightness_pct": percent })),
        Wish::Kelvin(kelvin) => (on, json!({ "color_temp_kelvin": kelvin })),
        // As bright as it is.
        Wish::WhiteLamp => (on, json!({ "white": true })),
        Wish::Colour(colour) => (on, json!({ "rgb_color": colour.parts() })),
        Wish::Effect(effect) => (on, json!({ "effect": effect })),
        Wish::Open(Part::Cover) => ("open_cover", json!({})),
        Wish::Stop(Part::Cover) => ("stop_cover", json!({})),
        Wish::Close(Part::Cover) => ("close_cover", json!({})),
        Wish::Position(Part::Cover, percent) => {
            ("set_cover_position", json!({ "position": percent }))
        }
        Wish::Open(Part::Slats) => ("open_cover_tilt", json!({})),
        Wish::Stop(Part::Slats) => ("stop_cover_tilt", json!({})),
        Wish::Close(Part::Slats) => ("close_cover_tilt", json!({})),
        Wish::Position(Part::Slats, percent) => (
            "set_cover_tilt_position",
            json!({ "tilt_position": percent }),
        ),
        Wish::WithCode(kind) => (action::service(*kind), json!({})),
    }
}

#[cfg(test)]
mod tests {
    use super::carry_out;
    use crate::testing::{Hub, TestResult};
    use crate::view;
    use cave_home_hub::{BoxFuture, Command, Control, ControlError, NewEntity, State};
    use cave_home_portal::control::Wish;
    use cave_home_portal::page::Problem;
    use parking_lot::Mutex;
    use serde_json::{Value, json};
    use std::sync::Arc;

    /// A device that takes everything and notes how often it was asked.
    #[derive(Default)]
    struct Patient(Mutex<u32>);

    impl Control for Patient {
        fn command(&self, _command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
            *self.0.lock() += 1;
            Box::pin(std::future::ready(Ok(())))
        }
    }

    /// The code of every lock here.
    const CODE: &str = "2580";

    /// Everything a page can ask for.
    const WISHES: [(&str, &str); 14] = [
        ("brightness", "40"),
        ("white", "40"),
        ("colour", "#00ff00"),
        ("effect", "Fire"),
        ("open", ""),
        ("stop", ""),
        ("close", ""),
        ("position", "40"),
        ("open_slats", ""),
        ("stop_slats", ""),
        ("close_slats", ""),
        ("slats", "40"),
        ("lock", ""),
        ("unlock", ""),
    ];

    /// The page and the home read by themselves what a device can do. They have
    /// to come to the same: a button that the home refuses would be there for
    /// nothing.
    #[tokio::test]
    async fn the_home_takes_whatever_the_page_offers() -> TestResult {
        let hub = Hub::new()?;
        let device = Arc::new(Patient::default());
        let add = |domain: &str| {
            let entity = NewEntity {
                platform: "test".to_owned(),
                unique_id: "one".to_owned(),
                domain: domain.to_owned(),
                name: "Ding".to_owned(),
                device: None,
            };
            hub.home.add_entity(entity, Some(device.clone()))
        };
        let modes = [
            json!([]),
            json!(["onoff"]),
            json!(["brightness"]),
            json!(["white"]),
            json!(["color_temp"]),
            json!(["hs"]),
            json!(["xy"]),
            json!(["rgb"]),
            json!(["rgbw"]),
            json!(["rgbww"]),
            json!(["color_temp", "xy"]),
            json!(["hs", "white"]),
        ];
        let lights = modes.iter().flat_map(|modes| {
            let attributes = [0, 4].map(|features| {
                json!({
                    "supported_color_modes": modes,
                    "supported_features": features,
                    "effect_list": ["Fire"],
                    "brightness": 102,
                })
            });
            attributes.into_iter().map(|one| ("light", "on", one))
        });
        let covers = (0..=255).flat_map(|features| {
            let half = json!({ "supported_features": features, "current_position": 40 });
            let bare = json!({ "supported_features": features });
            [half, bare].map(|one| ("cover", "open", one))
        });
        let silent = [
            json!({}),
            json!({ "current_position": 40, "current_tilt_position": 40 }),
        ];
        let silent = silent.map(|one| ("cover", "open", one));
        let locks = [r"^\d{4}$", "^[0-9]+$", ".*"]
            .into_iter()
            .flat_map(|format| {
                let state = ["locked", "unlocked", "jammed", "open", "unlocking"];
                state.map(|state| ("lock", state, json!({ "code_format": format })))
            });
        let everything = lights.chain(covers).chain(silent).chain(locks);
        let mut asked = 0;
        for (domain, state, attributes) in everything {
            let id = add(domain)?;
            let said: Value = attributes.clone();
            hub.home
                .report(&id, state, serde_json::from_value(attributes)?)?;
            for (word, value) in WISHES {
                let state: State = hub.home.states().get(&id).ok_or("it is gone")?;
                let (entity, reported) = view::tile(&state).ok_or("no tile")?;
                let wish = Wish::read(entity.domain, &reported, word, value);
                let before = *device.0.lock();
                let done = carry_out(&hub.home, &id, word, value, CODE).await;
                let times = *device.0.lock() - before;
                let what = format!("{word} of a {domain} with {said}");
                match wish {
                    Some(wish) if wish.is_done(&reported) => {
                        assert_eq!((done, times), (Ok(()), 0), "{what}");
                    }
                    Some(_) => {
                        assert_eq!((done, times), (Ok(()), 1), "{what}");
                        asked += 1;
                    }
                    // It is locked already.
                    None if done.is_ok() && domain == "lock" => assert_eq!(times, 0, "{what}"),
                    None => {
                        let old_page = Err(Problem::OldPage.into());
                        assert_eq!((done, times), (old_page, 0), "{what}");
                    }
                }
            }
        }
        assert!(asked > 1900, "{asked}");
        Ok(())
    }
}
