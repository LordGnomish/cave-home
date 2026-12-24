// SPDX-License-Identifier: Apache-2.0
//! Prints a page of the Portal for a small home, to look at it in a browser.
//!
//! ```sh
//! cargo run -p cave-home-portal --example page -- home tr > home.html
//! ```
//!
//! What to print, then the language (`tr`, `en`, `de`), then what is
//! different from the home as it is here, one `id=state` each:
//!
//! | what | prints |
//! |---|---|
//! | `home` | the home |
//! | `start` | the home without a device |
//! | `room` | the living room |
//! | `refused-1` … `refused-9` | the living room after a form that led to nothing |
//! | `sign-in`, `wrong-entry`, `wrong-again`, `later-entry`, `failed-entry`, `no-cookie` | the page for signing in |
//! | `sign-out` | the page for signing out |
//! | `new-devices` | what the hub has found |
//! | `problem-1` … `problem-9` | the pages for when something went wrong |
//! | `event` | what an open page is sent about the devices that are named |
//! | `file` | the file whose address is given instead of a language |
//! | `headers` | the headers a page is sent with; it needs no language |
//!
//! The style sheet, the colours and the script are files of their own, so a
//! page looks like nothing until something serves them at their addresses.

use cave_home_portal::area::{Area, Domain, Entity, Home};
use cave_home_portal::autogen::auto_dashboard;
use cave_home_portal::label::Lang;
use cave_home_portal::live;
use cave_home_portal::newcomer::{Needs, NewDevice, Search, Sort};
use cave_home_portal::page::{
    DeviceSignIn, Entry, HomeView, NewDevicesView, Pages, Problem, RoomView,
};
use cave_home_portal::serving;
use cave_home_portal::theme::Theme;
use cave_home_portal::view_mode::ViewMode;
use cave_home_portal::viewmodel::EntityState;
use std::collections::HashMap;
use std::process::ExitCode;

/// A device in the example: its id, kind and room, and its name in English,
/// German and Turkish. A name is chosen by the household, not by the Portal.
type Device = (&'static str, Domain, &'static str, [&'static str; 3]);

const DEVICE_SIGN_IN: DeviceSignIn<'static> = DeviceSignIn {
    address: "192.0.2.10",
    name: "home",
    password_file: "device-sign-in.txt",
};

/// What the hub of the example has found.
fn some_new_devices() -> Search {
    let its_settings = Needs::ItsSettings("http://192.0.2.31".to_owned());
    let found = [
        (Sort::HueBridge, Some("Hue Bridge - 0A0B0C"), Needs::Button),
        (Sort::Lights, Some("Shelf"), Needs::Nothing),
        (Sort::Device, Some("plug-washer"), its_settings),
        (Sort::Building, None, Needs::SignIn),
        (Sort::RadioStick, Some("ConBee II"), Needs::NewerHub),
    ];
    let found = found.map(|(sort, name, needs)| NewDevice {
        sort,
        name: name.map(str::to_owned),
        needs,
    });
    Search::Found(found.to_vec())
}

/// A room: id, icon, and its name in the three languages.
const ROOMS: [(&str, &str, [&str; 3]); 4] = [
    (
        "living",
        "sofa",
        ["Living room", "Wohnzimmer", "Oturma odası"],
    ),
    ("kitchen", "kitchen", ["Kitchen", "Küche", "Mutfak"]),
    ("bed", "bed", ["Bedroom", "Schlafzimmer", "Yatak odası"]),
    ("hall", "door", ["Hall", "Flur", "Antre"]),
];

const DEVICES: [Device; 14] = [
    (
        "light.ceiling",
        Domain::Light,
        "living",
        ["Ceiling light", "Deckenlampe", "Tavan lambası"],
    ),
    (
        "light.floor",
        Domain::Light,
        "living",
        ["Floor lamp", "Stehlampe", "Ayaklı lamba"],
    ),
    (
        "cover.window",
        Domain::Cover,
        "living",
        [
            "Blind at the window",
            "Rollladen am Fenster",
            "Pencere panjuru",
        ],
    ),
    (
        "media.speaker",
        Domain::MediaPlayer,
        "living",
        ["Speaker", "Lautsprecher", "Hoparlör"],
    ),
    (
        "light.worktop",
        Domain::Light,
        "kitchen",
        [
            "Worktop light",
            "Arbeitsplattenbeleuchtung",
            "Tezgâh aydınlatması",
        ],
    ),
    (
        "switch.coffee",
        Domain::Switch,
        "kitchen",
        ["Coffee machine", "Kaffeemaschine", "Kahve makinesi"],
    ),
    (
        "sensor.power",
        Domain::Sensor,
        "kitchen",
        ["Electricity now", "Strom gerade", "Şu anki elektrik"],
    ),
    (
        "climate.bed",
        Domain::Climate,
        "bed",
        ["Heating", "Heizung", "Kalorifer"],
    ),
    (
        "sensor.humidity",
        Domain::Sensor,
        "bed",
        ["Humidity", "Luftfeuchtigkeit", "Nem"],
    ),
    (
        "light.reading",
        Domain::Light,
        "bed",
        ["Reading light", "Leselampe", "Okuma lambası"],
    ),
    (
        "lock.front",
        Domain::Lock,
        "hall",
        ["Front door", "Haustür", "Dış kapı"],
    ),
    (
        "scene.evening",
        Domain::Scene,
        "living",
        ["Evening", "Abend", "Akşam"],
    ),
    (
        "scene.night",
        Domain::Scene,
        "bed",
        ["Good night", "Gute Nacht", "İyi geceler"],
    ),
    // A plug that nobody has put into a room yet.
    (
        "switch.plug",
        Domain::Switch,
        "",
        ["Plug", "Steckdose", "Priz"],
    ),
];

/// The state of the devices when nothing else is asked for.
fn usual_state(id: &str) -> EntityState {
    match id {
        "light.ceiling" => EntityState::on_off("on"),
        "media.speaker" => EntityState::on_off("playing").with_number("supported_features", 384.0),
        "cover.window" => EntityState::on_off("open").with_number("position", 60.0),
        "sensor.power" => EntityState::on_off("")
            .with_number("value", 0.4)
            .with_string("unit", "kW"),
        "sensor.humidity" => EntityState::on_off("")
            .with_number("value", 48.0)
            .with_string("unit", "%"),
        "climate.bed" => EntityState::on_off("heat").with_number("current_temperature", 19.0),
        "light.reading" => EntityState::unavailable(),
        "lock.front" => EntityState::on_off("locked"),
        _ => EntityState::on_off("off"),
    }
}

/// The home of the example, with the names of one language.
fn furnished(language: usize) -> Home {
    let mut home = Home::new();
    for (id, icon, names) in ROOMS {
        home.add_area(Area::new(id, names[language], icon));
    }
    for (id, domain, room, names) in DEVICES {
        let room = (!room.is_empty()).then_some(room);
        home.add_entity(Entity::new(id, names[language], domain, room));
    }
    home
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let Some(text) = printed(&arguments) else {
        eprintln!("what to print and in which language: see the top of examples/page.rs");
        return ExitCode::FAILURE;
    };
    print!("{text}");
    ExitCode::SUCCESS
}

/// What the arguments ask for, `None` if there is no such thing.
fn printed(arguments: &[String]) -> Option<String> {
    if arguments == ["headers"] {
        let lines = serving::PAGE_HEADERS.iter();
        let lines: Vec<String> = lines
            .map(|(name, value)| format!("{name}: {value}"))
            .collect();
        return Some(lines.join("\n") + "\n");
    }
    let [what, language, reports @ ..] = arguments else {
        return None;
    };
    if what == "file" {
        return serving::file(language).map(|file| file.body.into_owned());
    }
    let (lang, number) = match language.as_str() {
        "en" => (Lang::En, 0),
        "de" => (Lang::De, 1),
        "tr" => (Lang::Tr, 2),
        _ => return None,
    };
    let theme = Theme::default_in(lang);
    let problem = |number: &str| {
        let number: usize = number.parse().ok()?;
        Problem::ALL.get(number.checked_sub(1)?).copied()
    };
    let pages = Pages {
        theme: &theme,
        lang,
        form_token: "example",
        refused: what.strip_prefix("refused-").and_then(problem),
    };
    let home = if what == "start" {
        Home::new()
    } else {
        furnished(number)
    };
    let mut states: HashMap<String, EntityState> = home
        .entities()
        .iter()
        .map(|entity| (entity.id.clone(), usual_state(&entity.id)))
        .collect();
    let mut named = Vec::new();
    for report in reports {
        let (id, state) = report.split_once('=')?;
        states.insert(id.to_owned(), EntityState::on_off(state));
        named.push(id);
    }
    Some(match what.as_str() {
        "home" | "start" => pages.home(&HomeView {
            home: &home,
            dashboard: &auto_dashboard(&home, lang),
            states: &states,
            mode: ViewMode::default(),
            device_sign_in: DEVICE_SIGN_IN,
        }),
        room if room == "room" || pages.refused.is_some() => pages.room(&RoomView {
            room: home.area("living")?,
            devices: &home.entities_in("living"),
            states: &states,
            is_empty: false,
        }),
        "event" => home
            .entities()
            .iter()
            .filter(|entity| named.contains(&entity.id.as_str()))
            .map(|entity| live::device_changed(&pages, entity, states.get(&entity.id)))
            .collect(),
        "sign-in" => pages.sign_in(Entry::First { name: "family" }),
        "wrong-entry" => pages.sign_in(Entry::Wrong { name: "family" }),
        "wrong-again" => pages.sign_in(Entry::WrongAgain { name: "family" }),
        "later-entry" => pages.sign_in(Entry::Later { name: "family" }),
        "failed-entry" => pages.sign_in(Entry::Failed { name: "family" }),
        "no-cookie" => pages.sign_in(Entry::NoCookie { name: "family" }),
        "sign-out" => pages.sign_out(),
        "new-devices" => pages.new_devices(&NewDevicesView {
            search: &some_new_devices(),
            device_sign_in: DEVICE_SIGN_IN,
        }),
        other => pages.problem(problem(other.strip_prefix("problem-")?)?),
    })
}
