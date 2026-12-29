// SPDX-License-Identifier: Apache-2.0
//! The pages of the Portal, looked at from outside, the way the server that
//! sends them uses this crate.
//!
//! The tests are about structure: what is on a page, what belongs to what,
//! what a page must not contain. No test compares a whole page letter by
//! letter.

mod alarms;
mod browsers;
mod days;
mod device;
mod energy;
mod entrances;
mod fan;
mod guard;
mod home;
mod html;
mod list;
mod live;
mod locks;
mod motors;
mod names;
mod new_devices;
mod other_names;
mod other_pages;
mod player;
mod room;
mod serving;
mod sign_out;
mod thermostat;
mod vocabulary;
mod way_back;

use cave_home_portal::area::{Area, Domain, Entity, Home};
use cave_home_portal::autogen::auto_dashboard;
use cave_home_portal::label::Lang;
use cave_home_portal::moment::Moment;
use cave_home_portal::page::{DeviceSignIn, DeviceView, HomeView, Pages, RoomView};
use cave_home_portal::theme::Theme;
use cave_home_portal::view_mode::{Surface, ViewMode};
use cave_home_portal::viewmodel::{EntityState, UNHEARD};
use std::collections::HashMap;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// What the server gives with every page. It must come back with every form.
const FORM_TOKEN: &str = "u2Jx-0fQk";

const DEVICE_SIGN_IN: DeviceSignIn<'static> = DeviceSignIn {
    address: "192.0.2.7",
    name: "home",
    password_file: "device-sign-in.txt",
};

type States = HashMap<String, EntityState>;

/// The page of one device in a room, with another one that belongs to it.
fn page_of_a_device(
    domain: Domain,
    state: Option<EntityState>,
    lang: Lang,
) -> Result<html::Element, String> {
    let device = Entity::new("a.b", "Ding-1", domain, Some("living"));
    let other = Entity::new("sensor.b", "Ding-2", Domain::Sensor, None::<String>);
    let mut states: States = state
        .into_iter()
        .map(|one| (device.id.clone(), one))
        .collect();
    let warm = EntityState::on_off("")
        .with_number("value", 4.2)
        .with_string("unit", "kW");
    states.insert(other.id.clone(), warm);
    let changed = Moment {
        days_ago: 1,
        year: 2026,
        month: 12,
        day: 22,
        hour: 14,
        minute: 20,
    };
    let theme = Theme::default_in(lang);
    html::document(&pages(&theme, lang).device(&DeviceView {
        device: &device,
        changed: Some(changed),
        others: &[other],
        states: &states,
        rooms: &[Area::new("living", "Zimmer-A", "sofa")],
    }))
}

/// The page of the room `id`.
fn page_of_a_room(
    home: &Home,
    states: &States,
    id: &str,
    lang: Lang,
) -> Result<html::Element, String> {
    let theme = Theme::default_in(lang);
    html::document(&pages(&theme, lang).room(&RoomView {
        room: home.area(id).ok_or("no such room")?,
        devices: &home.entities_in(id),
        states,
        is_empty: home.entities_in(id).is_empty(),
    }))
}

/// The page of a room that asks before it closes everything.
fn page_with_a_question(lang: Lang) -> Result<html::Element, String> {
    let mut home = Home::new();
    home.add_area(Area::new("living", "Zimmer-A", "sofa"));
    let mut states = States::new();
    for (id, name, class) in [
        ("cover.a", "Ding-1", "blind"),
        ("cover.b", "Ding-2", "garage"),
        ("cover.c", "Ding-3", "window"),
    ] {
        home.add_entity(Entity::new(id, name, Domain::Cover, Some("living")));
        let state = EntityState::on_off("open").with_string("device_class", class);
        states.insert(id.to_owned(), state);
    }
    page_of_a_room(&home, &states, "living", lang)
}

/// A light and a cover that can do everything, in every state that shows
/// something else, and one device that does not answer.
fn devices_with_a_page() -> Vec<(Domain, Option<EntityState>)> {
    let lamp = |mode: &str| {
        EntityState::on_off("on")
            .with_list("supported_color_modes", ["color_temp", "xy"])
            .with_list("effect_list", ["Ding-3", "Ding-4"])
            .with_number("supported_features", 4.0)
            .with_number("brightness", 102.0)
            .with_number("color_temp_kelvin", 2700.0)
            .with_string("color_mode", mode)
    };
    let blind = |state: &str| {
        EntityState::on_off(state)
            .with_number("position", 40.0)
            .with_number("tilt_position", 70.0)
    };
    // With one temperature or two, and all of its lists.
    let thermostat = |state: &str, temperatures: f64| {
        EntityState::on_off(state)
            .with_number("supported_features", 24.0 + temperatures)
            .with_number("current_temperature", 20.5)
            .with_number("temperature", 21.5)
            .with_number("target_temp_low", 19.0)
            .with_number("target_temp_high", 35.0)
            .with_list("hvac_modes", ["heat", "heat_cool", "off"])
            .with_list("preset_modes", ["none", "Ding-5"])
            .with_list("fan_modes", ["auto", "Ding-6"])
    };
    // With many speeds or a few.
    let fan = |step| {
        EntityState::on_off("on")
            .with_number("supported_features", 57.0)
            .with_number("percentage", 50.0)
            .with_number("percentage_step", step)
            .with_list("preset_modes", ["auto", "Ding-10"])
    };
    // With everything a player can do and the page has a button for.
    let player = |state: &str| {
        EntityState::on_off(state)
            .with_number("supported_features", 23997.0)
            .with_number("volume_level", 0.4)
            .with_string("media_title", "Ding-7")
            .with_list("source_list", ["Ding-8", "Ding-9"])
    };
    let mut plain = lamp("");
    plain.lists.clear();
    vec![
        (Domain::Light, Some(lamp("color_temp"))),
        (
            Domain::Light,
            Some(lamp("xy").with_string("colour", "#0000ff")),
        ),
        (
            Domain::Light,
            Some(plain.with_list("supported_color_modes", ["hs", "white"])),
        ),
        (Domain::Cover, Some(blind("open"))),
        (Domain::Cover, Some(blind("closing"))),
        (
            Domain::Cover,
            Some(EntityState::on_off("open").with_number("supported_features", 112.0)),
        ),
        (
            Domain::Cover,
            Some(EntityState::on_off("closed").with_string("device_class", "garage")),
        ),
        (
            Domain::Cover,
            Some(blind("open").with_string("assumed_state", "yes")),
        ),
        (
            Domain::Light,
            Some(EntityState::on_off("unknown").with_string(UNHEARD, "yes")),
        ),
        (Domain::Sensor, None),
        (Domain::Climate, Some(thermostat("heat", 1.0))),
        (Domain::Climate, Some(thermostat("heat_cool", 2.0))),
        (Domain::Fan, Some(fan(1.0))),
        (Domain::Fan, Some(fan(12.5))),
        (Domain::Fan, Some(fan(50.0))),
        (Domain::MediaPlayer, Some(player("playing"))),
        (Domain::MediaPlayer, Some(player("on"))),
        (Domain::Lock, Some(EntityState::on_off("jammed"))),
        (
            Domain::Lock,
            Some(EntityState::on_off("jammed").with_string("code_format", r"^\d{4}$")),
        ),
        (Domain::Alarm, Some(house_alarm("disarmed"))),
        (Domain::Alarm, Some(house_alarm("unknown"))),
        (Domain::Alarm, Some(house_alarm("pending"))),
    ]
}

/// An alarm with all of its ways and a code of digits, while two things are open.
fn house_alarm(state: &str) -> EntityState {
    alarm_with(state, 63.0, "number", &["Ding-11", "Ding-12"])
}

fn alarm_with(state: &str, features: f64, format: &str, open: &[&str]) -> EntityState {
    EntityState::on_off(state)
        .with_number("supported_features", features)
        .with_string("code_format", format)
        .with_string("code_arm_required", "yes")
        .with_list("open", open.iter().copied())
}

const fn pages(theme: &Theme, lang: Lang) -> Pages<'_> {
    Pages {
        theme,
        lang,
        form_token: FORM_TOKEN,
        alarms: &[],
        refused: None,
    }
}

/// The page of a home as its household sees it.
fn page_of(home: &Home, states: &States, lang: Lang) -> Result<html::Element, String> {
    let theme = Theme::default_in(lang);
    let view = HomeView {
        home,
        dashboard: &auto_dashboard(home, lang),
        states,
        mode: ViewMode::resident(Surface::Portal),
        has_energy: false,
        device_sign_in: DEVICE_SIGN_IN,
        has_calendars: false,
        lists: &[],
    };
    html::document(&pages(&theme, lang).home(&view))
}

/// A home with every kind of device in every state a device can be in. The
/// names belong to no language.
fn furnished() -> (Home, States) {
    let mut home = Home::new();
    let mut states = States::new();
    home.add_area(Area::new("living", "Zimmer-A", "sofa"));
    home.add_area(Area::new("bed", "Zimmer-B", "bed"));
    home.add_area(Area::new("spare", "Zimmer-C", "door"));
    let on = || EntityState::on_off("on");
    let off = || EntityState::on_off("off");
    let devices = [
        ("light.a", "Ding-1", Domain::Light, "living", Some(on())),
        ("light.b", "Ding-2", Domain::Light, "living", Some(off())),
        ("switch.a", "Ding-3", Domain::Switch, "living", Some(on())),
        (
            "lock.a",
            "Ding-4",
            Domain::Lock,
            "living",
            Some(EntityState::on_off("locked")),
        ),
        (
            "lock.b",
            "Ding-5",
            Domain::Lock,
            "living",
            Some(EntityState::on_off("unlocked")),
        ),
        (
            "cover.a",
            "Ding-6",
            Domain::Cover,
            "living",
            Some(
                EntityState::on_off("open")
                    .with_number("position", 40.0)
                    .with_string("device_class", "blind"),
            ),
        ),
        ("scene.a", "Ding-7", Domain::Scene, "living", Some(off())),
        (
            "climate.a",
            "Ding-8",
            Domain::Climate,
            "bed",
            Some(EntityState::on_off("heat").with_number("current_temperature", 21.4)),
        ),
        ("camera.a", "Ding-9", Domain::Camera, "bed", Some(on())),
        (
            "sensor.a",
            "Ding-10",
            Domain::Sensor,
            "bed",
            Some(
                EntityState::on_off("")
                    .with_number("value", 4.2)
                    .with_string("unit", "kW"),
            ),
        ),
        (
            "binary_sensor.a",
            "Ding-11",
            Domain::BinarySensor,
            "bed",
            Some(on()),
        ),
        (
            "media_player.a",
            "Ding-12",
            Domain::MediaPlayer,
            "bed",
            // It has said that it can be switched on and off.
            Some(EntityState::on_off("playing").with_number("supported_features", 384.0)),
        ),
        (
            "light.silent",
            "Ding-13",
            Domain::Light,
            "bed",
            Some(EntityState::unavailable()),
        ),
        ("sensor.new", "Ding-14", Domain::Sensor, "bed", None),
        ("switch.lost", "Ding-15", Domain::Switch, "", Some(off())),
    ];
    for (id, name, domain, room, state) in devices {
        home.add_entity(Entity::new(id, name, domain, Some(room)));
        if let Some(state) = state {
            states.insert(id.to_owned(), state);
        }
    }
    (home, states)
}
