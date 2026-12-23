// SPDX-License-Identifier: Apache-2.0
//! The pages of the Portal, looked at from outside, the way the server that
//! sends them uses this crate.
//!
//! The tests are about structure: what is on a page, what belongs to what,
//! what a page must not contain. No test compares a whole page letter by
//! letter.

mod browsers;
mod home;
mod html;
mod live;
mod names;
mod other_pages;
mod serving;
mod vocabulary;

use cave_home_portal::area::{Area, Domain, Entity, Home};
use cave_home_portal::autogen::auto_dashboard;
use cave_home_portal::label::Lang;
use cave_home_portal::page::{DeviceSignIn, HomeView, Pages};
use cave_home_portal::theme::Theme;
use cave_home_portal::view_mode::{Surface, ViewMode};
use cave_home_portal::viewmodel::EntityState;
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

const fn pages(theme: &Theme, lang: Lang) -> Pages<'_> {
    Pages {
        theme,
        lang,
        form_token: FORM_TOKEN,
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
        device_sign_in: DEVICE_SIGN_IN,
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
            Some(EntityState::on_off("open").with_number("position", 40.0)),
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
            Some(EntityState::on_off("playing")),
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
