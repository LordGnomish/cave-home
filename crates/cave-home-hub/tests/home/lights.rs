// SPDX-License-Identifier: Apache-2.0
//! `light.turn_on`, `turn_off` and `toggle` for lights of every kind.
//!
//! What Home Assistant 2026.5.2 does was not only read in
//! `components/light/__init__.py`: the expected values of the tables are the
//! answers of its functions in Python, asked on 2026-12-23, and 220,000 calls at
//! random were compared with them on that day.

use crate::support::{Scratch, TestError, TestResult, attributes, entity, notes};
use cave_home_hub::command::{Color, Command, Flash, TurnOff, TurnOn};
use cave_home_hub::feature::light::{EFFECT, FLASH, TRANSITION};
use cave_home_hub::{Attributes, HassError, Home};
use serde_json::{Value, json};
use std::num::NonZeroU8;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

/// The entity id of the light in these tests.
const LAMP: &str = "light.lamp";

/// A light that is on with a brightness of 200 and knows `modes`.
fn look(modes: &[&str]) -> Attributes {
    attributes([
        ("supported_color_modes", json!(modes)),
        ("brightness", json!(200)),
    ])
}

/// Add the light to `home`. Returns what it is asked for.
fn lamp(home: &Home) -> Result<UnboundedReceiver<Command>, TestError> {
    let (control, asked) = notes();
    let id = home.add_entity(entity("light", "1", "Lamp"), control)?;
    assert_eq!(id, LAMP);
    Ok(asked)
}

/// Call `light.<service>` with `data` for the light.
async fn call(home: &Home, service: &str, mut data: Value) -> Result<(), HassError> {
    data["entity_id"] = json!(LAMP);
    let services = home.services();
    let answer = services.call("light", service, Some(data), None, false);
    answer.await.map(drop)
}

/// The one thing `asked` has been asked for.
fn one(asked: &mut UnboundedReceiver<Command>) -> Result<Command, TestError> {
    let command = asked.try_recv()?;
    assert!(asked.is_empty(), "there is more");
    Ok(command)
}

const fn on(brightness: u8, color: Option<Color>) -> TurnOn {
    TurnOn {
        brightness: NonZeroU8::new(brightness),
        color,
        effect: None,
        transition: None,
        flash: None,
    }
}

/// What the lights know that are asked for every colour.
const LIGHTS: [&[&str]; 7] = [
    &["color_temp"],
    &["hs"],
    &["xy"],
    &["rgb"],
    &["rgbw"],
    &["rgbww"],
    &["color_temp", "xy"],
];

/// Every way to ask for a colour, and what each of the [`LIGHTS`] is asked for.
fn colors() -> [(&'static str, Value, [Color; 7]); 7] {
    [
        (
            "color_temp_kelvin",
            json!(3000),
            [
                Color::Kelvin(3000),
                Color::Hs(27.825, 56.895),
                Color::Xy(0.496, 0.383),
                Color::Rgb(255, 177, 110),
                Color::Rgbw(255, 118, 0, 193),
                Color::Rgbww(0, 0, 0, 96, 104),
                Color::Kelvin(3000),
            ],
        ),
        (
            "color_name",
            json!("orange"),
            [
                Color::Kelvin(2000),
                Color::Hs(38.824, 100.0),
                Color::Xy(0.562, 0.417),
                Color::Rgb(255, 165, 0),
                Color::Rgbw(255, 165, 0, 0),
                Color::Rgbww(255, 165, 0, 0, 0),
                Color::Xy(0.562, 0.417),
            ],
        ),
        (
            "hs_color",
            json!([200.0, 60.5]),
            [
                Color::Kelvin(6535),
                Color::Hs(200.0, 60.5),
                Color::Xy(0.184, 0.263),
                Color::Rgb(101, 204, 255),
                Color::Rgbw(0, 171, 255, 167),
                Color::Rgbww(0, 162, 255, 123, 123),
                Color::Xy(0.184, 0.263),
            ],
        ),
        (
            "rgb_color",
            json!([255, 136, 0]),
            [
                Color::Kelvin(2000),
                Color::Hs(32.0, 100.0),
                Color::Xy(0.601, 0.384),
                Color::Rgb(255, 136, 0),
                Color::Rgbw(255, 136, 0, 0),
                Color::Rgbww(255, 136, 0, 0, 0),
                Color::Xy(0.601, 0.384),
            ],
        ),
        (
            "rgbw_color",
            json!([0, 60, 200, 90]),
            [
                Color::Kelvin(6372),
                Color::Hs(222.174, 69.0),
                Color::Xy(0.171, 0.154),
                Color::Rgb(62, 103, 200),
                Color::Rgbw(0, 60, 200, 90),
                Color::Rgbww(0, 69, 200, 72, 72),
                Color::Xy(0.171, 0.154),
            ],
        ),
        (
            "rgbww_color",
            json!([120, 0, 40, 10, 80]),
            [
                Color::Kelvin(4368),
                Color::Hs(357.419, 77.5),
                Color::Xy(0.63, 0.3),
                Color::Rgb(120, 27, 31),
                Color::Rgbw(120, 0, 5, 35),
                Color::Rgbww(120, 0, 40, 10, 80),
                Color::Xy(0.63, 0.3),
            ],
        ),
        (
            "xy_color",
            json!([0.2, 0.6]),
            [
                Color::Kelvin(6535),
                Color::Hs(131.314, 68.627),
                Color::Xy(0.2, 0.6),
                Color::Rgb(80, 255, 113),
                Color::Rgbw(0, 255, 48, 117),
                Color::Rgbww(0, 255, 99, 103, 103),
                Color::Xy(0.2, 0.6),
            ],
        ),
    ]
}

#[tokio::test]
async fn a_colour_comes_in_a_way_the_light_knows() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut asked = lamp(&home)?;
    for (name, value, expected) in colors() {
        for (modes, color) in LIGHTS.into_iter().zip(expected) {
            home.report(LAMP, "on", look(modes))?;
            call(&home, "turn_on", json!({ name: value })).await?;
            let expected = Command::TurnOn(on(0, Some(color)));
            assert_eq!(one(&mut asked)?, expected, "{name} {value}, {modes:?}");
        }
        // Lights without any colour go on all the same.
        for modes in [&["brightness"], &["onoff"]] {
            home.report(LAMP, "on", look(modes))?;
            call(&home, "turn_on", json!({ name: value })).await?;
            assert_eq!(one(&mut asked)?, Command::ON, "{name} {value}, {modes:?}");
        }
    }
    Ok(())
}

/// The way that is next to what somebody wants. A light with white lamps can
/// say which whites they are, and they are in what it is asked for.
#[tokio::test]
async fn a_light_that_knows_several_ways_is_asked_in_the_first_that_fits() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut asked = lamp(&home)?;
    let kelvin = ("color_temp_kelvin", json!(3000));
    let hs = ("hs_color", json!([200.0, 60.5]));
    let rgb = ("rgb_color", json!([255, 136, 0]));
    let rgbw = ("rgbw_color", json!([0, 60, 200, 90]));
    let rgbww = ("rgbww_color", json!([120, 0, 40, 10, 80]));
    let xy = ("xy_color", json!([0.2, 0.6]));
    let (all, usual, warmer) = (&["rgb", "rgbw", "rgbww", "xy"], (2000, 6535), (2700, 6000));
    let cases: [(&[&str], _, _, _); 18] = [
        (&["hs", "rgb"], usual, &kelvin, Color::Hs(27.825, 56.895)),
        (&["hs", "rgb"], usual, &hs, Color::Hs(200.0, 60.5)),
        (&["hs", "rgb"], usual, &rgbw, Color::Rgb(62, 103, 200)),
        (&["hs", "rgb"], usual, &xy, Color::Hs(131.314, 68.627)),
        (&["hs", "xy"], usual, &rgb, Color::Hs(32.0, 100.0)),
        (&["hs", "xy"], usual, &xy, Color::Xy(0.2, 0.6)),
        (
            &["hs", "rgbww"],
            usual,
            &kelvin,
            Color::Rgbww(0, 0, 0, 96, 104),
        ),
        (all, usual, &hs, Color::Rgb(101, 204, 255)),
        (all, usual, &rgbw, Color::Rgbw(0, 60, 200, 90)),
        (all, usual, &rgbww, Color::Rgbww(120, 0, 40, 10, 80)),
        (all, usual, &xy, Color::Xy(0.2, 0.6)),
        (&["rgbww"], warmer, &kelvin, Color::Rgbww(0, 0, 0, 36, 164)),
        (&["rgbww"], warmer, &hs, Color::Rgbww(0, 164, 255, 133, 133)),
        (&["rgb"], warmer, &rgbww, Color::Rgb(120, 33, 43)),
        (&["color_temp"], warmer, &rgbww, Color::Kelvin(3878)),
        // It has said nothing that could be.
        (&["rgbww"], (0, 0), &kelvin, Color::Rgbww(0, 0, 0, 96, 104)),
        // No light can show this, and none has to divide by it.
        (
            &["color_temp"],
            usual,
            &("color_temp_kelvin", json!(0)),
            Color::Kelvin(1),
        ),
        (
            &["color_temp"],
            usual,
            &("color_temp_kelvin", json!(5_000_000_000_u64)),
            Color::Kelvin(u32::MAX),
        ),
    ];
    for (modes, (warmest, coldest), (name, value), expected) in cases {
        let mut looks = look(modes);
        looks.extend(attributes([
            ("min_color_temp_kelvin", json!(warmest)),
            ("max_color_temp_kelvin", json!(coldest)),
        ]));
        home.report(LAMP, "on", looks)?;
        call(&home, "turn_on", json!({ *name: value })).await?;
        let expected = Command::TurnOn(on(0, Some(expected)));
        assert_eq!(one(&mut asked)?, expected, "{name} {value}, {modes:?}");
    }
    Ok(())
}

#[tokio::test]
async fn every_light_that_shines_in_a_way_of_its_own_can_be_dimmed() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut asked = lamp(&home)?;
    for (mode, brightness) in [
        ("onoff", 0),
        ("brightness", 90),
        ("color_temp", 90),
        ("hs", 90),
        ("xy", 90),
        ("rgb", 90),
        ("rgbw", 90),
        ("rgbww", 90),
        ("white", 90),
    ] {
        home.report(LAMP, "on", look(&[mode]))?;
        call(&home, "turn_on", json!({ "brightness": 90 })).await?;
        let expected = Command::TurnOn(on(brightness, None));
        assert_eq!(one(&mut asked)?, expected, "{mode}");
    }
    Ok(())
}

/// The cold and the warm lamp together are as bright as the light shall be, or
/// as it is. One that is off and has not said how bright it is is fully bright,
/// and what is warmer or colder than the light can show is one lamp alone.
#[tokio::test]
async fn a_white_from_a_cold_and_a_warm_lamp_has_the_brightness_of_the_light() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut asked = lamp(&home)?;
    let mut range = look(&["rgbww"]);
    range.extend(attributes([
        ("min_color_temp_kelvin", json!(2700)),
        ("max_color_temp_kelvin", json!(6500)),
    ]));
    let kelvin = |kelvin: u32| json!({ "color_temp_kelvin": kelvin });
    let white = |cold, warm| Some(Color::Rgbww(0, 0, 0, cold, warm));
    for (state, range, data, expected) in [
        ("on", range.clone(), kelvin(2700), on(0, white(0, 200))),
        ("on", range.clone(), kelvin(4000), on(0, white(111, 89))),
        ("on", range.clone(), kelvin(1500), on(0, white(0, 200))),
        ("on", range.clone(), kelvin(9000), on(0, white(200, 0))),
        (
            "on",
            range,
            json!({ "color_temp_kelvin": 6500, "brightness": 60 }),
            on(60, white(60, 0)),
        ),
        (
            "off",
            attributes([("supported_color_modes", json!(["rgbww"]))]),
            kelvin(2000),
            on(0, white(0, 255)),
        ),
    ] {
        home.report(LAMP, state, range)?;
        call(&home, "turn_on", data.clone()).await?;
        assert_eq!(one(&mut asked)?, Command::TurnOn(expected), "{data}");
    }
    Ok(())
}

/// A lamp that has whites and no colours shows the white next to a colour, and none
/// that it does not have (`_color_xy_to_temperature_kelvin`,
/// `components/light/helper.py`). What is far from any white can come out the
/// other way round: red is cold there.
#[tokio::test]
async fn a_colour_for_a_lamp_with_whites_alone_is_one_of_its_whites() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut asked = lamp(&home)?;
    let mut range = look(&["color_temp"]);
    range.extend(attributes([
        ("min_color_temp_kelvin", json!(2700)),
        ("max_color_temp_kelvin", json!(6000)),
    ]));
    home.report(LAMP, "on", range)?;
    for (data, kelvin) in [
        (json!({ "xy_color": [0.4, 0.39] }), 3615),
        (json!({ "hs_color": [12, 50.5] }), 2700),
        (json!({ "rgb_color": [255, 0, 0] }), 6000),
        (json!({ "rgb_color": [0, 0, 255] }), 2700),
        // The white next to these two is a division by zero, and the coldest one.
        (json!({ "xy_color": [0.5, 0.1858] }), 6000),
        (json!({ "xy_color": [0.332, 0.1858] }), 6000),
    ] {
        call(&home, "turn_on", data.clone()).await?;
        let expected = Command::TurnOn(on(0, Some(Color::Kelvin(kelvin))));
        assert_eq!(one(&mut asked)?, expected, "{data}");
    }
    Ok(())
}

/// `true` is as bright as it is, and a brightness counts more than the number
/// at `white`.
#[tokio::test]
async fn the_white_lamp_alone() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut asked = lamp(&home)?;
    let white = |brightness| Command::TurnOn(on(brightness, Some(Color::White)));
    for (data, expected) in [
        (json!({ "white": true }), white(200)),
        (json!({ "white": 90 }), white(90)),
        (json!({ "white": 90, "brightness": 30 }), white(30)),
        (json!({ "white": 0 }), Command::OFF),
        (json!({ "white": 90, "brightness": 0 }), Command::OFF),
        (json!({ "white": 0, "brightness": 30 }), white(30)),
    ] {
        home.report(LAMP, "on", look(&["hs", "white"]))?;
        call(&home, "turn_on", data.clone()).await?;
        assert_eq!(one(&mut asked)?, expected, "{data}");
    }
    // Nobody knows how bright it was.
    let modes = ("supported_color_modes", json!(["hs", "white"]));
    home.report(LAMP, "off", attributes([modes]))?;
    call(&home, "turn_on", json!({ "white": true })).await?;
    assert_eq!(one(&mut asked)?, white(0));
    // A light without it goes on, or off when it is to be dark.
    home.report(LAMP, "on", look(&["hs"]))?;
    for (level, expected) in [(json!(90), Command::ON), (json!(0), Command::OFF)] {
        call(&home, "turn_on", json!({ "white": level })).await?;
        assert_eq!(one(&mut asked)?, expected, "{level}");
    }
    let dark = [
        ("supported_color_modes", json!(["hs"])),
        ("brightness", json!(0)),
    ];
    home.report(LAMP, "on", attributes(dark))?;
    call(&home, "turn_on", json!({ "white": true })).await?;
    assert_eq!(one(&mut asked)?, Command::OFF);
    Ok(())
}

#[tokio::test]
async fn brighter_and_darker_begin_where_the_light_is() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut asked = lamp(&home)?;
    let dimmable = |brightness: Value| {
        attributes([
            ("supported_color_modes", json!(["brightness"])),
            ("brightness", brightness),
        ])
    };
    for (state, now, name, step, expected) in [
        ("on", json!(100), "brightness_step", json!(20), 120),
        ("on", json!(100), "brightness_step", json!("-20"), 80),
        ("on", json!(100), "brightness_step", json!(999), 255),
        ("on", json!(100), "brightness_step", json!(-100), 0),
        // 39 percent, and then 49 and 29.
        ("on", json!(100), "brightness_step_pct", json!(10), 125),
        ("on", json!(100), "brightness_step_pct", json!(-10), 74),
        ("on", json!(100), "brightness_step_pct", json!(-39), 0),
        // From the dark.
        ("off", json!(null), "brightness_step", json!(20), 20),
        ("off", json!(100), "brightness_step_pct", json!(50), 128),
        ("off", json!(null), "brightness_step", json!(-20), 0),
    ] {
        home.report(LAMP, state, dimmable(now.clone()))?;
        call(&home, "turn_on", json!({ name: step })).await?;
        let expected = match expected {
            0 => Command::OFF,
            level => Command::TurnOn(on(level, None)),
        };
        let case = format!("{state} with {now}, {name} {step}");
        assert_eq!(one(&mut asked)?, expected, "{case}");
    }
    Ok(())
}

/// What a light has not said it can do is left out, and the rest is done.
#[tokio::test]
async fn effects_flashing_and_the_time_it_takes_are_for_lights_that_can() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut asked = lamp(&home)?;
    let given = json!({ "effect": "Candle", "flash": "long", "transition": 1.5 });
    let time = Some(Duration::from_millis(1500));
    for (features, effect, flash, transition) in [
        (Some(EFFECT), Some("Candle"), None, None),
        (Some(FLASH), None, Some(Flash::Long), None),
        (Some(TRANSITION), None, None, time),
        (
            Some(EFFECT | FLASH | TRANSITION),
            Some("Candle"),
            Some(Flash::Long),
            time,
        ),
        (Some(0), None, None, None),
        (None, None, None, None),
    ] {
        let mut looks = look(&["brightness"]);
        looks.extend(features.map(|features| ("supported_features".to_owned(), json!(features))));
        home.report(LAMP, "off", looks.clone())?;
        call(&home, "turn_on", given.clone()).await?;
        let expected = TurnOn {
            effect: effect.map(str::to_owned),
            flash,
            transition,
            ..TurnOn::default()
        };
        assert_eq!(one(&mut asked)?, Command::TurnOn(expected), "{features:?}");

        // Off takes two of them, from whatever service it comes.
        let off = Command::TurnOff(TurnOff { transition, flash });
        let less = json!({ "flash": "long", "transition": "1.5" });
        call(&home, "turn_off", less).await?;
        assert_eq!(one(&mut asked)?, off, "{features:?}");
        home.report(LAMP, "on", looks)?;
        call(&home, "toggle", given.clone()).await?;
        assert_eq!(one(&mut asked)?, off, "{features:?}");
        let mut dark = given.clone();
        dark["brightness"] = json!(0);
        call(&home, "turn_on", dark).await?;
        assert_eq!(one(&mut asked)?, off, "{features:?}");
    }
    Ok(())
}

#[tokio::test]
async fn a_time_that_is_too_long_or_below_nothing_is_cut() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut asked = lamp(&home)?;
    let can = ("supported_features", json!(TRANSITION | FLASH));
    home.report(LAMP, "on", attributes([can]))?;
    for (given, seconds) in [(json!(6553), 6553), (json!(99999), 6553), (json!(-3), 0)] {
        let data = json!({ "transition": given, "flash": "short" });
        let transition = Some(Duration::from_secs(seconds));
        let flash = Some(Flash::Short);
        call(&home, "turn_off", data.clone()).await?;
        let off = Command::TurnOff(TurnOff { transition, flash });
        assert_eq!(one(&mut asked)?, off, "{data}");
        call(&home, "turn_on", data.clone()).await?;
        let on = Command::TurnOn(TurnOn {
            transition,
            flash,
            ..TurnOn::default()
        });
        assert_eq!(one(&mut asked)?, on, "{data}");
    }
    Ok(())
}

/// A light that says nothing about itself is asked for the brightness, and
/// takes no notice of it if it cannot be dimmed.
#[tokio::test]
async fn a_light_that_does_not_say_what_it_can_is_asked_for_no_colour() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut asked = lamp(&home)?;
    let given = json!({ "brightness": 9, "rgb_color": [1, 2, 3], "effect": "Candle" });
    call(&home, "turn_on", given.clone()).await?;
    assert_eq!(one(&mut asked)?, Command::TurnOn(on(9, None)));
    for odd in [json!(null), json!("hs"), json!(5)] {
        home.report(LAMP, "on", attributes([("supported_color_modes", odd)]))?;
        call(&home, "turn_on", given.clone()).await?;
        assert_eq!(one(&mut asked)?, Command::TurnOn(on(9, None)));
    }
    // It has said that it cannot be dimmed.
    for modes in [json!(["onoff"]), json!([]), json!(["sparkles"])] {
        home.report(LAMP, "on", attributes([("supported_color_modes", modes)]))?;
        call(&home, "turn_on", given.clone()).await?;
        assert_eq!(one(&mut asked)?, Command::ON);
    }
    Ok(())
}

/// A light that is off goes on with whatever the call says.
#[tokio::test]
async fn a_toggle_takes_all_that_turn_on_takes() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut asked = lamp(&home)?;
    let modes = json!(["color_temp", "hs", "rgbww", "white"]);
    let looks = attributes([
        ("supported_color_modes", modes),
        ("supported_features", json!(EFFECT | FLASH | TRANSITION)),
    ]);
    home.report(LAMP, "off", looks)?;
    for data in [
        json!({ "brightness": 3 }),
        json!({ "brightness_pct": 30 }),
        json!({ "brightness_step": 30 }),
        json!({ "brightness_step_pct": 30 }),
        json!({ "color_temp_kelvin": 3000 }),
        json!({ "color_name": "red" }),
        json!({ "hs_color": [1, 2] }),
        json!({ "rgb_color": [1, 2, 3] }),
        json!({ "rgbw_color": [1, 2, 3, 4] }),
        json!({ "rgbww_color": [1, 2, 3, 4, 5] }),
        json!({ "xy_color": [0.3, 0.3] }),
        json!({ "white": 4 }),
        json!({ "effect": "rainbow" }),
        json!({ "flash": "long" }),
        json!({ "transition": 2 }),
    ] {
        call(&home, "turn_on", data.clone()).await?;
        let expected = one(&mut asked)?;
        assert_ne!(expected, Command::ON, "{data}");
        call(&home, "toggle", data.clone()).await?;
        assert_eq!(one(&mut asked)?, expected, "{data}");
    }
    Ok(())
}

#[tokio::test]
async fn a_colour_with_an_unknown_name_is_white() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut asked = lamp(&home)?;
    home.report(LAMP, "on", look(&["rgb"]))?;
    for (name, color) in [
        ("Dark Sea Green", Color::Rgb(143, 188, 143)),
        ("reddish", Color::Rgb(255, 255, 255)),
    ] {
        call(&home, "turn_on", json!({ "color_name": name })).await?;
        assert_eq!(one(&mut asked)?, Command::TurnOn(on(0, Some(color))));
    }
    Ok(())
}

#[tokio::test]
async fn what_is_no_colour_is_refused() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let asked = lamp(&home)?;
    home.report(LAMP, "on", look(&["rgb"]))?;
    for (service, data, why) in [
        (
            "turn_on",
            json!({ "rgb_color": [1, 2] }),
            "a list of 3 numbers",
        ),
        (
            "turn_on",
            json!({ "rgb_color": [1, 2, 3, 4] }),
            "a list of 3 numbers",
        ),
        (
            "turn_on",
            json!({ "rgb_color": "1,2,3" }),
            "a list of 3 numbers",
        ),
        ("turn_on", json!({ "rgb_color": [1, 2, 256] }), "0 to 255"),
        (
            "turn_on",
            json!({ "rgbw_color": [1, 2, 3] }),
            "a list of 4 numbers",
        ),
        (
            "turn_on",
            json!({ "rgbww_color": [1, 2, 3, 4] }),
            "a list of 5 numbers",
        ),
        (
            "turn_on",
            json!({ "rgb_color": [1, 2, "blue"] }),
            "a whole number",
        ),
        ("turn_on", json!({ "hs_color": [361, 5] }), "0 to 360"),
        ("turn_on", json!({ "hs_color": [5, 100.1] }), "0 to 100"),
        ("turn_on", json!({ "xy_color": [0.3, 1.1] }), "0 to 1"),
        ("turn_on", json!({ "xy_color": [1.1, 0.3] }), "0 to 1"),
        ("turn_on", json!({ "color_temp_kelvin": -1 }), "below 0"),
        (
            "turn_on",
            json!({ "color_temp_kelvin": "warm" }),
            "a whole number",
        ),
        ("turn_on", json!({ "color_name": ["red"] }), "a text"),
        ("turn_on", json!({ "white": false }), "a number"),
        (
            "turn_on",
            json!({ "rgb_color": [1, 2, 3], "color_name": "red" }),
            "either `color_name` or `rgb_color`",
        ),
        (
            "turn_on",
            json!({ "brightness": 1, "brightness_step": 1 }),
            "either `brightness` or `brightness_step`",
        ),
        ("turn_on", json!({ "flash": "often" }), "`short` or `long`"),
        ("turn_on", json!({ "transition": "soon" }), "a number"),
        ("turn_on", json!({ "transition": "nan" }), "a number"),
        ("turn_on", json!({ "effect": null }), "a text"),
        // Home Assistant has these: one is old, one is not here yet.
        (
            "turn_on",
            json!({ "color_temp": 300 }),
            "does not take `color_temp`",
        ),
        (
            "turn_on",
            json!({ "profile": "relax" }),
            "does not take `profile`",
        ),
        (
            "turn_off",
            json!({ "rgb_color": [1, 2, 3] }),
            "does not take `rgb_color`",
        ),
        (
            "turn_off",
            json!({ "effect": "Candle" }),
            "does not take `effect`",
        ),
    ] {
        let refused = call(&home, service, data.clone()).await;
        let Err(HassError::ServiceValidationError(message)) = refused else {
            return Err(format!("{service} {data}: {refused:?}").into());
        };
        assert!(message.contains(why), "{data}: {message}");
        assert!(asked.is_empty(), "{data}");
    }
    Ok(())
}
