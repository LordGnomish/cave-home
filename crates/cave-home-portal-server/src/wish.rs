// SPDX-License-Identifier: Apache-2.0
//! What happens when somebody sets something on the page of a device: how
//! bright, which colour, how far open, how loud.
//!
//! It is a call of a service of the home, as for a button ([`crate::action`]),
//! and the device is asked only for what its page offers at this moment
//! ([`Wish::read`]).
//!
//! The code of a lock goes from the form into that call and nowhere else.

use crate::action;
use crate::codes::Codes;
use crate::refusal::Refusal;
use crate::view;
use cave_home_hub::Home;
use cave_home_portal::area::Domain;
use cave_home_portal::control::{A_LITTLE, Choice, Part, Wish};
use cave_home_portal::page::Problem;
use cave_home_portal::viewmodel::{self, ActionKind};
use cave_home_portal::warmth::Warm;
use serde_json::{Value, json};

/// What a form on the page of a device says.
pub struct Asked<'a> {
    /// What is to be done.
    pub word: &'a str,
    /// How bright, how far, how warm.
    pub value: &'a str,
    /// Where the other one of two temperatures is by the page.
    pub other: &'a str,
    /// What somebody has typed for a lock.
    pub code: &'a str,
    /// Whether somebody has answered the question. A code is an answer as well:
    /// nobody types one by mistake.
    pub is_sure: bool,
}

/// Do with the device `id` what somebody has asked for. `codes` are those that
/// the locks and alarms have had.
///
/// # Errors
/// Those of [`action::carry_out`], [`Problem::WrongCode`],
/// [`Problem::TooManyCodes`] and [`Problem::TooManyCodesForTheAlarm`].
pub async fn carry_out(
    home: &Home,
    codes: &Codes,
    id: &str,
    asked: &Asked<'_>,
) -> Result<(), Refusal> {
    let &Asked {
        word,
        value,
        other,
        code,
        is_sure,
    } = asked;
    let state = home.states().get(id).ok_or(Problem::NoDevice)?;
    let (device, reported) = view::tile(home, &state).ok_or(Problem::NoDevice)?;
    let Some(wish) = Wish::read_with(device.domain, &reported, word, value, other) else {
        if device.domain == Domain::Cover && !action::is_silent(&device, &reported) {
            // A cover says itself which buttons it has.
            return Err(Problem::OldPage.into());
        }
        // Everything else has the button of its tile on the page as well.
        return action::carry_out(home, id, word, is_sure).await;
    };
    if wish.is_done(&reported) {
        return Ok(());
    }
    let opens = matches!(wish, Wish::Open(Part::Cover) | Wish::ALittle);
    if opens && viewmodel::asks_first(device.domain, &reported, ActionKind::Open) && !is_sure {
        return Err(Problem::AskFirst.into());
    }
    let (service, mut data) = call(&wish);
    data["entity_id"] = json!(device.id);
    // A lock is asked for a code only if it wants one.
    let needs_a_code = match wish {
        Wish::WithCode(_) => true,
        Wish::Alarm(_, needs_a_code) => needs_a_code,
        _ => return action::call(home, &state.domain, service, data, &device.id).await,
    };
    if !code.is_empty() {
        if !codes.may_be_typed(home, &state) {
            return Err(Refusal::no_more_codes(&device.id));
        }
        data["code"] = json!(code);
    } else if needs_a_code {
        // Nobody has typed anything, whatever the device says to that.
        return Err(Problem::WrongCode.into());
    }
    let asked = action::call(home, &state.domain, service, data, &device.id);
    asked.await.map_err(|refusal| {
        let refusal = refusal.of_a_code(&device.id, code);
        if refusal.problem == Problem::WrongCode && codes.has_had_enough(&device.id) {
            // "Try again" would lead to nothing now.
            return Refusal::no_more_codes(&device.id);
        }
        refusal
    })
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
        Wish::ALittle => ("set_cover_position", json!({ "position": A_LITTLE })),
        Wish::Open(Part::Slats) => ("open_cover_tilt", json!({})),
        Wish::Stop(Part::Slats) => ("stop_cover_tilt", json!({})),
        Wish::Close(Part::Slats) => ("close_cover_tilt", json!({})),
        Wish::Position(Part::Slats, percent) => (
            "set_cover_tilt_position",
            json!({ "tilt_position": percent }),
        ),
        Wish::Warmth(Warm::To(to)) => ("set_temperature", json!({ "temperature": to.celsius() })),
        Wish::Warmth(Warm::Between(low, high)) => (
            "set_temperature",
            json!({ "target_temp_low": low.celsius(), "target_temp_high": high.celsius() }),
        ),
        Wish::Choice(Choice::Mode, mode) => ("set_hvac_mode", json!({ "hvac_mode": mode })),
        Wish::Choice(Choice::Programme, one) => ("set_preset_mode", json!({ "preset_mode": one })),
        Wish::Choice(Choice::FanSpeed, one) => ("set_fan_mode", json!({ "fan_mode": one })),
        Wish::Choice(Choice::Source, one) => ("select_source", json!({ "source": one })),
        Wish::Speed(percent) => ("set_percentage", json!({ "percentage": percent })),
        Wish::Volume(percent) => {
            let level = f64::from(*percent) / 100.0;
            ("volume_set", json!({ "volume_level": level }))
        }
        Wish::Louder => ("volume_up", json!({})),
        Wish::Quieter => ("volume_down", json!({})),
        Wish::Mute(is_silent) => ("volume_mute", json!({ "is_volume_muted": is_silent })),
        Wish::WithCode(kind) | Wish::Player(kind) | Wish::Alarm(kind, _) => {
            (action::service(*kind), json!({}))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Asked, carry_out};
    use crate::codes::Codes;
    use crate::limits::TIME_FOR_A_MOTOR;
    use crate::testing::{Hub, TestResult};
    use crate::view;
    use cave_home_hub::{BoxFuture, Command, Control, ControlError, NewEntity, State};
    use cave_home_portal::control::Wish;
    use cave_home_portal::label::Lang;
    use cave_home_portal::page::Problem;
    use cave_home_portal::viewmodel;
    use parking_lot::Mutex;
    use serde_json::{Value, json};
    use std::sync::Arc;
    use tokio::time::Instant;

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
    const WISHES: [(&str, &str); 43] = [
        ("brightness", "40"),
        ("white", "40"),
        ("colour", "#00ff00"),
        ("effect", "Fire"),
        ("open", ""),
        ("a_little", ""),
        ("stop", ""),
        ("close", ""),
        ("position", "40"),
        ("open_slats", ""),
        ("stop_slats", ""),
        ("close_slats", ""),
        ("slats", "40"),
        ("lock", ""),
        ("unlock", ""),
        ("temperature", "21.5"),
        ("low", "18"),
        ("high", "25"),
        ("mode", "heat"),
        ("mode", "off"),
        ("programme", "eco"),
        ("fan_speed", "auto"),
        ("fan_speed", "Fast"),
        ("speed", "40"),
        ("speed", "50"),
        ("programme", "sleep"),
        ("previous", ""),
        ("play", ""),
        ("pause", ""),
        ("next", ""),
        ("volume", "0"),
        ("volume", "40"),
        ("quieter", ""),
        ("louder", ""),
        ("mute", ""),
        ("unmute", ""),
        ("source", "TV"),
        ("disarm", ""),
        ("arm_away", ""),
        ("arm_home", ""),
        ("arm_night", ""),
        ("arm_vacation", ""),
        ("arm_custom", ""),
    ];

    /// What a device may say: its kind, its state and its attributes.
    type Said = (&'static str, &'static str, Value);

    fn lights() -> Vec<Said> {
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
            attributes.map(|one| ("light", "on", one))
        });
        lights.collect()
    }

    /// Every one that says what it can do, and two that do not.
    fn covers() -> Vec<Said> {
        let covers = (0..=255).flat_map(|features| {
            let half = json!({
                "supported_features": features,
                "current_position": 40,
                "device_class": "blind",
            });
            let bare = json!({ "supported_features": features });
            [half, bare]
        });
        let silent = [
            json!({}),
            json!({ "current_position": 40, "current_tilt_position": 40 }),
        ];
        let covers = covers.chain(silent);
        let covers = covers.map(|one| ("cover", "open", one));
        let garages = (0..=255).map(|features| {
            let garage = json!({ "device_class": "garage", "supported_features": features });
            ("cover", "closed", garage)
        });
        covers.chain(garages).collect()
    }

    /// Those that want a code.
    fn locks() -> Vec<Said> {
        let formats = [r"^\d{4}$", "^[0-9]+$", ".*"].into_iter();
        let locks = formats.flat_map(|format| {
            let states = ["locked", "unlocked", "jammed", "open", "unlocking"];
            states.map(|state| ("lock", state, json!({ "code_format": format })))
        });
        locks.collect()
    }

    /// With each of their features, with a code and without one.
    fn alarms() -> Vec<Said> {
        let alarms = (0..=63).flat_map(|features| {
            let states = ["disarmed", "armed_away", "arming", "pending", "unknown"];
            states.into_iter().flat_map(move |state| {
                [json!("number"), json!(null)].map(|format| {
                    let says = json!({
                        "supported_features": features,
                        "code_arm_required": format.is_string(),
                        "code_format": format,
                    });
                    ("alarm_control_panel", state, says)
                })
            })
        });
        alarms.collect()
    }

    fn thermostats() -> Vec<Said> {
        let thermostats = (0..=63).flat_map(|features| {
            let bare = json!({ "supported_features": features });
            let all = json!({
                "supported_features": features,
                "hvac_modes": ["heat", "off", "sing"],
                "preset_modes": ["eco", "Mine"],
                "fan_modes": ["auto", "Fast"],
                "min_temp": 16,
                "max_temp": 28,
                "target_temp_step": 0.5,
                "target_temp_low": 17,
                "target_temp_high": 26,
            });
            let mut one = all.clone();
            one["temperature"] = json!(20);
            [bare, all, one].map(|one| ("climate", "heat", one))
        });
        thermostats.collect()
    }

    /// With a few speeds, with many, and with none.
    fn fans() -> Vec<Said> {
        let fans = (0..=63).flat_map(|features| {
            [json!(50), json!(1), json!(null)].map(|step| {
                let says = json!({
                    "supported_features": features,
                    "percentage": 50,
                    "percentage_step": step,
                    "preset_modes": ["auto", "sleep"],
                });
                ("fan", "on", says)
            })
        });
        fans.collect()
    }

    /// With each of the features alone, with all but each, and with all of them.
    fn players() -> Vec<Said> {
        let every = [1, 4, 8, 16, 32, 128, 256, 1024, 2048, 4096, 16384];
        let all: u32 = every.iter().sum();
        let without = every.map(|feature| all - feature);
        let features = every.into_iter().chain(without).chain([0, all]);
        let players = features.flat_map(|features| {
            let states = ["playing", "paused", "idle", "on", "buffering", "off"];
            states.map(|state| {
                [false, true].map(|is_a_guess| {
                    let says = json!({
                        "supported_features": features,
                        "assumed_state": is_a_guess,
                        "is_volume_muted": is_a_guess,
                        "volume_level": 0.4,
                        "source_list": ["TV", "Radio"],
                    });
                    ("media_player", state, says)
                })
            })
        });
        players.flatten().collect()
    }

    /// After wrong codes the alarm of the house looks at the next one later and later,
    /// up to ten seconds, and four of them can wait.
    #[tokio::test(start_paused = true)]
    async fn an_alarm_may_take_its_time() -> TestResult {
        let hub = Hub::new()?;
        let id = hub.add_silent("alarm_control_panel", "house", "armed_away")?;
        let asked = Asked {
            word: "disarm",
            value: "",
            other: "",
            code: "",
            is_sure: false,
        };
        let begun = Instant::now();
        let done = carry_out(&hub.home, &Codes::default(), &id, &asked).await;
        assert_eq!(begun.elapsed(), TIME_FOR_A_MOTOR);
        let problem = done.map_err(|refusal| refusal.problem);
        assert_eq!(problem, Err(Problem::SilentDevice));
        Ok(())
    }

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
        let covers = covers().into_iter().chain(locks());
        let everything = lights().into_iter().chain(covers);
        let everything = everything.chain(thermostats());
        let everything = everything.chain(fans()).chain(players());
        let everything = everything.chain(alarms());
        let takes_it_twice = ["alarm_control_panel", "lock", "media_player"];
        let mut asked = 0;
        for (domain, state, attributes) in everything {
            let id = add(domain)?;
            let said: Value = attributes.clone();
            hub.home
                .report(&id, state, serde_json::from_value(attributes)?)?;
            for (word, value) in WISHES {
                let state: State = hub.home.states().get(&id).ok_or("it is gone")?;
                let (entity, reported) = view::tile(&hub.home, &state).ok_or("no tile")?;
                let wish = Wish::read(entity.domain, &reported, word, value);
                let before = *device.0.lock();
                let asked_for = Asked {
                    word,
                    value,
                    other: "",
                    code: CODE,
                    is_sure: true,
                };
                // Nobody has typed one before.
                let codes = Codes::default();
                let done = carry_out(&hub.home, &codes, &id, &asked_for).await;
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
                    // It is as wanted already, or this is the button of its tile.
                    None if done.is_ok() && takes_it_twice.contains(&domain) => {
                        let tile = viewmodel::tile(&entity, &reported, Lang::En);
                        let mut actions = tile.actions.iter();
                        let has_one = actions.any(|action| action.kind.word() == word);
                        assert_eq!(times, u32::from(has_one), "{what}");
                    }
                    None => {
                        let old_page = Err(Problem::OldPage.into());
                        assert_eq!((done, times), (old_page, 0), "{what}");
                    }
                }
            }
        }
        assert!(asked > 3200, "{asked}");
        Ok(())
    }
}
