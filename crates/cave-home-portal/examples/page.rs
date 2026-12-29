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
//! | `energy`, `energy-week`, `energy-month` | the energy of the home |
//! | `refused-1` … `refused-9` | the living room after a form that led to nothing |
//! | `sign-in`, `wrong-entry`, `wrong-again`, `later-entry`, `failed-entry`, `no-cookie` | the page for signing in |
//! | `sign-out` | the page for signing out |
//! | `new-devices` | what the hub has found |
//! | `list` | what to buy |
//! | `days` | the next days, with what is in the calendars |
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
use cave_home_portal::moment::Moment;
use cave_home_portal::newcomer::{Needs, NewDevice, Search, Sort};
use cave_home_portal::page::{
    Column, Day, DaysView, DeviceSignIn, Due, Energies, Entry, HomeView, ListEntry, ListLink,
    ListView, NewDevicesView, Pages, Planned, Problem, RoomView, Time, When,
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
        id: "example".to_owned(),
        can_be_added: matches!(sort, Sort::HueBridge | Sort::Lights),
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
        "cover.window" => EntityState::on_off("open")
            .with_number("position", 60.0)
            .with_string("device_class", "blind"),
        "scene.evening" => EntityState::on_off("unknown").with_list("opens", ["Garage"]),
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

/// What a family has on two days.
fn some_days(language: usize) -> Vec<Day> {
    let planned = |from, until, names: [&str; 3], place: [&str; 3]| Planned {
        from,
        until,
        name: names[language].to_owned(),
        place: Some(place[language].to_owned()).filter(|place| !place.is_empty()),
        calendar: None,
        is_certain: true,
    };
    let bins = ["Paper bin", "Papiertonne", "Kâğıt çöpü"];
    let dentist = ["Dentist", "Zahnarzt", "Dişçi"];
    let street = ["12 Main Street", "Hauptstraße 12", "Ana Cadde 12"];
    let visit = ["Grandma is here", "Oma ist da", "Babaannem bizde"];
    let day = |days_ahead, weekday, day, entries| Day {
        days_ahead,
        weekday,
        day,
        month: 12,
        entries,
    };
    vec![
        day(
            0,
            1,
            7,
            vec![
                planned(None, None, bins, [""; 3]),
                planned(Some((9, 0)), Some((9, 30)), dentist, street),
            ],
        ),
        day(4, 5, 11, vec![planned(Some((18, 0)), None, visit, [""; 3])]),
    ]
}

fn some_lists(language: usize) -> Vec<ListLink> {
    let link = |id: &str, names: [&str; 3]| ListLink {
        id: id.to_owned(),
        name: names[language].to_owned(),
    };
    vec![
        link("shopping", ["Shopping", "Einkaufen", "Alışveriş"]),
        link("jobs", ["Things to do", "Zu erledigen", "Yapılacaklar"]),
    ]
}

/// What a family has to buy.
fn some_entries(language: usize) -> Vec<ListEntry> {
    let entry = |id: &str, names: [&str; 3], is_done| ListEntry {
        id: id.to_owned(),
        name: names[language].to_owned(),
        about: None,
        due: None,
        is_done,
    };
    let tomorrow = Moment {
        days_ago: -1,
        year: 2026,
        month: 12,
        day: 8,
        hour: 0,
        minute: 0,
    };
    let about = [
        "For grandma's visit",
        "Für Omas Besuch",
        "Babaannemin ziyareti için",
    ];
    vec![
        entry("1", ["Milk", "Milch", "Süt"], false),
        ListEntry {
            about: Some(about[language].to_owned()),
            due: Some(Due::Day(tomorrow)),
            ..entry("2", ["Cherry cake", "Kirschkuchen", "Vişneli kek"], false)
        },
        entry("3", ["Bread", "Brot", "Ekmek"], true),
    ]
}

/// The page of the first of these lists.
fn what_to_buy(pages: &Pages<'_>, language: usize) -> String {
    pages.list_page(&ListView {
        id: "shopping",
        name: ["Shopping", "Einkaufen", "Alışveriş"][language],
        entries: Some(&some_entries(language)),
        is_all: true,
    })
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
        alarms: &[],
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
            has_energy: true,
            device_sign_in: DEVICE_SIGN_IN,
            has_calendars: what == "home",
            lists: &if what == "home" {
                some_lists(number)
            } else {
                Vec::new()
            },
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
        "energy" => pages.energy(Time::Today, &energies(Time::Today)),
        "energy-week" => pages.energy(Time::Week, &energies(Time::Week)),
        "energy-month" => pages.energy(Time::Month, &energies(Time::Month)),
        "sign-in" => pages.sign_in(Entry::First { name: "family" }),
        "wrong-entry" => pages.sign_in(Entry::Wrong { name: "family" }),
        "wrong-again" => pages.sign_in(Entry::WrongAgain { name: "family" }),
        "later-entry" => pages.sign_in(Entry::Later { name: "family" }),
        "failed-entry" => pages.sign_in(Entry::Failed { name: "family" }),
        "no-cookie" => pages.sign_in(Entry::NoCookie { name: "family" }),
        "sign-out" => pages.sign_out(),
        "new-devices" => pages.new_devices(&NewDevicesView {
            search: &some_new_devices(),
            was_added: false,
            device_sign_in: DEVICE_SIGN_IN,
        }),
        "list" => what_to_buy(&pages, number),
        "days" => pages.days(&DaysView {
            days: &some_days(number),
            silent: &[],
            is_all: true,
        }),
        other => pages.problem(problem(other.strip_prefix("problem-")?)?),
    })
}

/// A sunny time until the evening of a Wednesday, the 23rd.
fn energies(time: Time) -> Energies {
    let hours = |hour: u8| {
        let sun = (6.0 - (f64::from(hour) - 13.0).abs()).max(0.0) * 0.3;
        let battery = if hour > 18 { 0.6 } else { 0.0 };
        let grid = if hour < 7 { 0.35 } else { 0.05 };
        (sun, battery, grid)
    };
    let days = |day: u8| {
        let day = f64::from(day % 5);
        (4.0 + day, 5.5 - day, 0.7f64.mul_add(day, 1.5))
    };
    let (many, now) = match time {
        Time::Today => (24, 21),
        Time::Week => (7, 3),
        Time::Month => (31, 23),
    };
    let columns = (0..many).map(|at: u8| {
        let (sun, battery, grid) = match time {
            _ if at >= now => (0.0, 0.0, 0.0),
            Time::Today => hours(at),
            _ => days(at),
        };
        let when = match time {
            Time::Today => When::Hour(at),
            Time::Week => When::Day {
                day: 21 + at,
                weekday: at,
            },
            Time::Month => When::Day {
                day: 1 + at,
                weekday: (at + 1) % 7,
            },
        };
        Column {
            when,
            sun,
            battery,
            grid,
        }
    });
    let columns: Vec<Column> = columns.collect();
    let sum = |of: fn(&Column) -> f64| columns.iter().map(of).sum::<f64>();
    let used = sum(|column| column.sun + column.battery + column.grid);
    let from_grid = sum(|column| column.grid);
    Energies {
        used: Some(used),
        own: Some(1.0 - from_grid / used),
        cars: Some(0.2 * used),
        sun: Some(1.6 * used),
        from_grid: Some(from_grid),
        to_grid: Some(0.4 * used),
        from_battery: Some(sum(|column| column.battery)),
        to_battery: Some(1.1 * sum(|column| column.battery)),
        since: None,
        silent: Vec::new(),
        missing: Vec::new(),
        columns,
    }
}
