// SPDX-License-Identifier: Apache-2.0
//! `wled.effect`: an effect, its palette, its speed and its intensity in one
//! message, so that nobody sees the new effect with the old palette.
//!
//! Home Assistant had it until 2024 (`components/wled/services.yaml`, release
//! 2023.12.0), when the palette, the speed and the intensity had become entities
//! of their own. Whom a call is for, the home finds out, as for every service.

use super::Places;
use super::entities::PLATFORM;
use super::orders::{Effect, NotDone, Wish};
use cave_home_hub::feature::light::EFFECT;
use cave_home_hub::service::{EntityService, Field, Fields, ServiceHandle, Whom};
use cave_home_hub::{Home, Refused};
use std::sync::Arc;

/// Have `home` offer it for the lights in `places`, for as long as the handle is
/// there.
///
/// # Errors
/// [`Refused::Stopped`]
pub fn offer(home: &Home, places: &Arc<Places>) -> Result<ServiceHandle, Refused> {
    let lights = Whom::Platform {
        platform: PLATFORM,
        domain: "light",
    };
    let service = EntityService::new(PLATFORM, "effect", lights, read)
        .takes(&["effect", "palette", "speed", "intensity"])
        .needs(&[EFFECT]);
    let places = places.clone();
    home.add_service(service, move |asked, effect| {
        let way = places.way(&asked.entity.unique_id);
        async move {
            let way = way.ok_or(NotDone::NoAnswer)?;
            way.ask(Wish::Effect(effect)).await?;
            Ok(None)
        }
    })
}

fn read(fields: Fields<'_>) -> Result<Effect, String> {
    let text = |name| fields.get(name).map(Field::text).transpose();
    let of_255 = |name| {
        let field = fields.get(name);
        let number = field.map(|field| field.whole_in(0..=255)).transpose()?;
        Ok::<_, String>(number.and_then(|number| u8::try_from(number).ok()))
    };
    let effect = Effect {
        name: text("effect")?,
        palette: text("palette")?,
        speed: of_255("speed")?,
        intensity: of_255("intensity")?,
    };
    if effect.name.is_none()
        && effect.palette.is_none()
        && effect.speed.is_none()
        && effect.intensity.is_none()
    {
        return Err("needs an `effect`, a `palette`, a `speed` or an `intensity`".to_owned());
    }
    Ok(effect)
}
