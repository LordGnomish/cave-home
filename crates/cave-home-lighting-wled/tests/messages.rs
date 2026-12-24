// SPDX-License-Identifier: Apache-2.0
//! What a light strip says and what it is told, in the words of its public
//! interface (<https://kno.wled.ge/interfaces/json-api/>). The messages are
//! our own.

use cave_home_lighting_wled::change::{Change, Target, nightlight};
use cave_home_lighting_wled::message::{Abilities, Message, Names, Nightlight, Presets};
use cave_home_lighting_wled::white::Wiring;
use serde_json::{Value, json};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Everything about a strip with two parts.
fn both() -> Value {
    json!({
        "state": {
            "on": true, "bri": 90, "transition": 7, "ps": 4, "pl": -1,
            "nl": { "on": true, "dur": 45, "mode": 1, "tbri": 12, "rem": 600 },
            "seg": [
                { "id": 0, "start": 0, "stop": 40, "on": true, "bri": 200, "n": "Shelf",
                  "col": [[10, 20, 30, 40], [0, 0, 0, 0], [0, 0, 0, 0]],
                  "fx": 9, "sx": 11, "ix": 12, "pal": 6, "cct": 127 },
                { "id": 3, "start": 40, "stop": 60, "on": false, "bri": 1,
                  "col": [[1, 2, 3]], "fx": 0, "sx": 0, "ix": 255, "pal": 0, "cct": 2700 },
            ],
        },
        "info": {
            "ver": "0.15.0", "vid": 2_412_100, "name": "Television", "mac": "00005e005301",
            "brand": "WLED", "product": "FOSS", "arch": "ESP32-S3", "ws": 2,
            "fxcount": 187, "palcount": 71, "fs": { "u": 12, "t": 983, "pmt": 1_700_000_000 },
            "uptime": 4711,
            "leds": { "count": 60, "lc": 1, "seglc": [3, 0, 0, 7], "fps": 40.5 },
        },
    })
}

fn report(value: &Value) -> Result<cave_home_lighting_wled::message::Report, String> {
    match Message::read(value.to_string().as_bytes()) {
        Message::Report(report) => Ok(*report),
        other => Err(format!("{other:?}")),
    }
}

#[test]
fn every_field_of_the_state_is_read() -> TestResult {
    let strip = report(&both())?.strip.ok_or("no state")?;
    assert!(strip.on);
    assert_eq!(strip.brightness, 90);
    assert_eq!((strip.preset, strip.playlist), (Some(4), None));
    let nightlight = Nightlight {
        on: true,
        minutes: 45,
        brightness: 12,
    };
    assert_eq!(strip.nightlight, Some(nightlight));
    assert_eq!(strip.parts.keys().copied().collect::<Vec<_>>(), [0, 3]);
    let shelf = &strip.parts[&0];
    assert_eq!(shelf.name.as_deref(), Some("Shelf"));
    assert!(shelf.on);
    assert_eq!(shelf.brightness, 200);
    assert_eq!(shelf.color, Some([10, 20, 30, 40]));
    assert_eq!((shelf.effect, shelf.palette), (9, 6));
    assert_eq!((shelf.speed, shelf.intensity), (11, 12));
    assert_eq!(shelf.temperature, Some(127));
    assert_eq!(shelf.lights, 0..40);
    assert_eq!(shelf.abilities, None);
    let other = &strip.parts[&3];
    assert!(!other.on);
    assert_eq!(other.name, None);
    // Three bytes are a color without white.
    assert_eq!(other.color, Some([1, 2, 3, 0]));
    assert_eq!(other.temperature, Some(2700));
    Ok(())
}

#[test]
fn every_field_about_the_device_is_read() -> TestResult {
    let report = report(&both())?;
    let (info, strip) = report.info.zip(report.strip).ok_or("half a report")?;
    assert_eq!(info.mac, "00005e005301");
    assert_eq!(info.name, "Television");
    assert_eq!(info.version.as_deref(), Some("0.15.0"));
    assert_eq!(info.brand.as_deref(), Some("WLED"));
    assert_eq!(info.product.as_deref(), Some("FOSS"));
    assert_eq!(info.hardware.as_deref(), Some("esp32-s3"));
    assert!(info.pushes);
    assert_eq!(info.presets_changed, Some(1_700_000_000));
    assert_eq!(info.uptime, Some(4711));
    assert!(!info.is_matrix);
    assert_eq!(info.abilities(&strip, 0), Abilities::of(3));
    assert_eq!(info.abilities(&strip, 3), Abilities::of(7));
    // One the list does not have can do what all can do.
    assert_eq!(info.abilities(&strip, 9), Abilities::of(1));
    Ok(())
}

/// Since 16.0.0 each part says it. Before, there was a list, and what is said
/// about that differs where a part in the middle has been deleted: it has a
/// place for every number, or one for every part that there is.
#[test]
fn what_a_part_can_do_is_said_in_three_ways() -> TestResult {
    let mut both = both();
    for (list, own, expected) in [
        (json!([3, 0, 0, 7]), [None, None], [3, 7]),
        (json!([3, 7]), [None, None], [3, 7]),
        (json!([3, 7]), [Some(5), Some(6)], [5, 6]),
        (Value::Null, [Some(249), None], [1, 1]),
        (json!([]), [None, None], [1, 1]),
    ] {
        both["info"]["leds"]["seglc"] = list;
        for (part, own) in own.iter().enumerate() {
            both["state"]["seg"][part]["lc"] = json!(own);
        }
        let report = report(&both)?;
        let (info, strip) = report.info.zip(report.strip).ok_or("half a report")?;
        let found = [0, 3].map(|id| info.abilities(&strip, id));
        assert_eq!(found, expected.map(Abilities::of), "{both}");
    }
    Ok(())
}

#[test]
fn what_a_part_can_do_is_in_three_bits() {
    let can = |bits| {
        let abilities = Abilities::of(bits);
        (abilities.color, abilities.white, abilities.temperature)
    };
    assert_eq!(can(0), (false, false, false));
    assert_eq!(can(1), (true, false, false));
    assert_eq!(can(2), (false, true, false));
    assert_eq!(can(4), (false, false, true));
    assert_eq!(can(7), (true, true, true));
    // The others are reserved and can have any value.
    assert_eq!(can(0b1111_1001), (true, false, false));
}

/// Older devices say only whether there is white.
#[test]
fn a_device_without_a_list_of_abilities_has_colors() -> TestResult {
    let mut both = both();
    for (has_white, expected) in [(true, 3), (false, 1)] {
        both["info"]["leds"] = json!({ "count": 60, "rgbw": has_white });
        let report = report(&both)?;
        let (info, strip) = report.info.zip(report.strip).ok_or("half a report")?;
        assert_eq!(info.abilities(&strip, 0), Abilities::of(expected));
    }
    Ok(())
}

#[test]
fn a_device_says_whether_it_tells_of_changes_by_itself() -> TestResult {
    let mut both = both();
    for (ws, pushes) in [(json!(0), true), (json!(-1), false), (Value::Null, false)] {
        both["info"]["ws"] = ws;
        assert_eq!(report(&both)?.info.ok_or("no info")?.pushes, pushes);
    }
    Ok(())
}

/// The segment may come without its number, its switch and its brightness.
#[test]
fn a_part_that_says_little_is_counted_and_on() -> TestResult {
    let state = json!({ "on": true, "bri": 5, "seg": [
        { "start": 0, "stop": 10, "col": [[1, 1, 1]], "fx": 2 },
        { "start": 10, "stop": 20 },
    ]});
    let strip = report(&state)?.strip.ok_or("no state")?;
    assert_eq!(strip.parts.keys().copied().collect::<Vec<_>>(), [0, 1]);
    assert!(strip.parts[&0].on);
    assert_eq!(strip.parts[&0].brightness, 255);
    assert_eq!(strip.parts[&0].effect, 2);
    assert_eq!(strip.parts[&1].color, None);
    assert_eq!((strip.preset, strip.playlist), (None, None));
    assert_eq!(strip.nightlight, None);
    // Of this one nobody knows which lights it has.
    let state = json!({ "on": true, "bri": 5, "seg": [{ "id": 3 }] });
    let strip = report(&state)?.strip.ok_or("no state")?;
    assert_eq!(strip.parts[&3].lights, 0..0);
    Ok(())
}

/// The documentation has them as numbers or with six digits. Some write a `#` before
/// them or the white behind them, and saved looks have other forms.
#[test]
fn a_color_has_many_forms() -> TestResult {
    for (color, expected) in [
        (json!(["FFA000", "000000"]), Some([255, 160, 0, 0])),
        (json!(["FFA00040"]), Some([255, 160, 0, 64])),
        (json!(["#0a141e"]), Some([10, 20, 30, 0])),
        (json!(["#0a141e28"]), Some([10, 20, 30, 40])),
        (json!([[9]]), Some([9, 0, 0, 0])),
        (json!([{ "r": 1, "g": 2, "b": 3 }]), Some([1, 2, 3, 0])),
        (
            json!([{ "r": 1, "g": 2, "b": 3, "w": 4 }]),
            Some([1, 2, 3, 4]),
        ),
        // Those that say only a part of it, any color, or a white in Kelvin.
        (json!([{ "r": 1, "b": 3 }]), None),
        (json!(["r"]), None),
        (json!([4000]), None),
        (json!(["FFA0"]), None),
        (json!(["FFA00\u{e9}"]), None),
        (json!(["+FA0+0"]), None),
        (json!([[]]), None),
        (json!([[1, 2, 3, 4, 5]]), None),
        (json!([]), None),
    ] {
        let state = json!({ "on": true, "bri": 5, "seg": [{ "id": 0, "col": color }] });
        let strip = report(&state)?.strip.ok_or("no state")?;
        assert_eq!(strip.parts[&0].color, expected, "{color}");
    }
    Ok(())
}

#[test]
fn a_part_without_lights_is_none() -> TestResult {
    let state = json!({ "on": true, "bri": 5, "seg": [
        { "id": 0, "start": 0, "stop": 10 },
        { "id": 1, "start": 0, "stop": 0 },
        { "id": 2, "start": 9, "stop": 4 },
        { "id": 64, "start": 0, "stop": 9 },
        { "id": 0, "start": 0, "stop": 9, "bri": 3 },
        "nothing",
    ]});
    let strip = report(&state)?.strip.ok_or("no state")?;
    assert_eq!(strip.parts.keys().copied().collect::<Vec<_>>(), [0]);
    assert_eq!(strip.parts[&0].brightness, 255);
    Ok(())
}

#[test]
fn one_part_can_come_without_a_list() -> TestResult {
    let state = json!({ "on": false, "bri": 5, "seg": { "id": 2, "start": 0, "stop": 3 } });
    let strip = report(&state)?.strip.ok_or("no state")?;
    assert_eq!(strip.parts.keys().copied().collect::<Vec<_>>(), [2]);
    Ok(())
}

#[test]
fn values_beyond_their_limits_become_the_limit() -> TestResult {
    let state = json!({ "on": true, "bri": 4000, "ps": 251, "pl": 0, "seg": [
        { "id": 0, "col": [[300, -5, 7.9, "x"]], "sx": -1, "ix": 1e9, "fx": 12, "cct": 1e12 },
    ]});
    let strip = report(&state)?.strip.ok_or("no state")?;
    assert_eq!(strip.brightness, 255);
    assert_eq!((strip.preset, strip.playlist), (None, None));
    let part = &strip.parts[&0];
    assert_eq!(part.color, Some([255, 0, 7, 0]));
    assert_eq!((part.speed, part.intensity), (0, 255));
    assert_eq!(part.temperature, Some(u16::MAX));
    Ok(())
}

/// `/json/state` answers with the state alone, `/json/info` with the other.
#[test]
fn the_state_and_the_device_can_come_alone() -> TestResult {
    let both = both();
    let state = report(&both["state"])?;
    assert!(state.strip.is_some() && state.info.is_none());
    let only = report(&json!({ "state": both["state"] }))?;
    assert_eq!(only.strip, state.strip);
    let info = report(&json!({ "info": both["info"] }))?;
    assert!(info.strip.is_none() && info.info.is_some());
    Ok(())
}

#[test]
fn an_answer_can_be_no_state() {
    let read = |text: &str| Message::read(text.as_bytes());
    assert_eq!(read(r#"{"success":true}"#), Message::Done);
    assert_eq!(read(r#"{"error":9}"#), Message::Refused);
    // It has no memory for an answer at the moment.
    assert_eq!(read(r#"{"error":3}"#), Message::Busy);
    // A state may carry the last error next to it and is a state all the same.
    let state = r#"{"on":true,"bri":1,"seg":[],"error":4}"#;
    assert!(matches!(read(state), Message::Report(_)));
    let deep = "[".repeat(100_000);
    for nothing in [
        "",
        "pong",
        "{",
        "[1]",
        "7",
        "{}",
        r#"{"on":1,"bri":3}"#,
        r#"{"on":true}"#,
        r#"{"state":7,"info":{"name":"x"}}"#,
        &*deep,
    ] {
        assert_eq!(read(nothing), Message::Unknown, "{nothing:.40}");
    }
    assert_eq!(Message::read(&[0xff, 0xfe]), Message::Unknown);
}

/// Everything in the home goes by the address, so it has to be one.
#[test]
fn a_device_needs_an_address_of_its_own() -> TestResult {
    let mut both = both();
    for mac in ["", "00005e00530", "00005e00530g", "00:00:5e:00:53:01x"] {
        both["info"]["mac"] = json!(mac);
        assert!(report(&both)?.info.is_none(), "{mac}");
    }
    for mac in ["00005E0053AB", "00:00:5E:00:53:ab"] {
        both["info"]["mac"] = json!(mac);
        let info = report(&both)?.info.ok_or("no info")?;
        assert_eq!(info.mac, "00005e0053ab");
    }
    Ok(())
}

#[test]
fn names_are_one_short_line() -> TestResult {
    let mut both = both();
    both["info"]["name"] = json!(format!("  Tele\nvision {}", "x".repeat(500)));
    both["info"]["product"] = json!("\u{7} ");
    let info = report(&both)?.info.ok_or("no info")?;
    assert!(info.name.starts_with("Tele vision xxx"), "{}", info.name);
    assert_eq!(info.name.chars().count(), 64);
    assert_eq!(info.product, None);
    Ok(())
}

/// They would turn around whatever stands behind the name. What a picture is
/// made of stays, and what other alphabets need.
#[test]
fn a_name_does_not_say_in_which_direction_to_read() -> TestResult {
    let mut both = both();
    let marks = [
        '\u{61c}', '\u{200e}', '\u{200f}', '\u{202a}', '\u{202e}', '\u{2066}', '\u{2069}',
    ];
    for mark in marks {
        both["info"]["name"] = json!(format!("{mark}Tele{mark}vision{mark}"));
        both["state"]["seg"][0]["n"] = json!(mark.to_string());
        let report = report(&both)?;
        assert_eq!(report.info.ok_or("no info")?.name, "Television");
        assert_eq!(report.strip.ok_or("no state")?.parts[&0].name, None);
    }
    let family = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";
    both["info"]["name"] = json!(family);
    assert_eq!(report(&both)?.info.ok_or("no info")?.name, family);
    Ok(())
}

/// What a device can do changes with its software. These say when to ask.
#[test]
fn a_change_of_the_software_can_be_seen() -> TestResult {
    let mut value = both();
    let before = report(&value)?.info.ok_or("no info")?;
    value["info"]["name"] = json!("Other");
    let renamed = report(&value)?.info.ok_or("no info")?;
    assert_eq!(before.effects_version, renamed.effects_version);
    assert_eq!(before.palettes_version, renamed.palettes_version);
    value["info"]["palcount"] = json!(72);
    let palette = report(&value)?.info.ok_or("no info")?;
    assert_eq!(before.effects_version, palette.effects_version);
    assert_ne!(before.palettes_version, palette.palettes_version);
    value["info"]["ver"] = json!("16.0.0");
    let updated = report(&value)?.info.ok_or("no info")?;
    assert_ne!(before.effects_version, updated.effects_version);
    Ok(())
}

#[test]
fn effects_that_a_device_does_not_have_are_left_out() -> TestResult {
    let names = Names::read(br#"["Solid","RSVD","Blink","-","Chase","Chase",7,"","RSVD 2"]"#)
        .ok_or("no names")?;
    assert_eq!(names.list(), ["Solid", "Blink", "Chase"]);
    assert_eq!(names.name(0), Some("Solid"));
    assert_eq!(names.name(1), None);
    assert_eq!(names.name(2), Some("Blink"));
    assert_eq!(names.name(5), Some("Chase"));
    assert_eq!(names.name(200), None);
    assert_eq!(names.id("Blink"), Some(2));
    assert_eq!(names.id(" blink"), Some(2));
    // Of two with one name it is the first.
    assert_eq!(names.id("Chase"), Some(4));
    assert_eq!(names.id("RSVD"), None);
    assert_eq!(names.id(""), None);
    assert!(Names::read(b"{}").is_none());
    assert!(Names::read(b"[").is_none());
    Ok(())
}

/// The list a device sends has only those it was built with. The others have
/// numbers from the end of their range down, and the ranges are others since
/// 16.0.0 (<https://kno.wled.ge/interfaces/json-api/#palettes>).
#[test]
fn palettes_that_somebody_has_made_are_there_as_well() -> TestResult {
    let built_in = Names::read(br#"["Default","Sea"]"#).ok_or("no names")?;
    let palettes = |more: Value| {
        let mut both = both();
        for (name, value) in more.as_object().into_iter().flatten() {
            both["info"][name] = value.clone();
        }
        let info = report(&both)?.info.ok_or("no info")?;
        Ok::<_, Box<dyn std::error::Error>>(info.palettes(built_in.clone()))
    };
    assert_eq!(palettes(json!({}))?, built_in);
    let before = palettes(json!({ "palcount": 4, "cpalcount": 2 }))?;
    assert_eq!(before.list(), ["Default", "Sea", "Custom 2", "Custom 1"]);
    assert_eq!(
        (before.id("Custom 1"), before.id("Custom 2")),
        (Some(255), Some(254))
    );
    let since = palettes(json!({
        "palcount": 6, "cpalcount": 2, "cpalmax": 129, "umpalcount": 2,
        "umpalnames": ["Weather", " \u{7} "],
    }))?;
    assert_eq!(
        (since.id("Custom 1"), since.id("Custom 2")),
        (Some(200), Some(199))
    );
    assert_eq!(since.name(255), Some("Weather"));
    // One without a name that can be read.
    assert_eq!(since.name(254), Some("Usermod 2"));
    // The number of them counts, and not that of the names. Before 16.0.0 there
    // were none.
    let less = json!({ "cpalmax": 10, "umpalcount": 1, "umpalnames": ["Weather", "Tide"] });
    assert_eq!(palettes(less)?.list(), ["Default", "Sea", "Weather"]);
    let none = json!({ "umpalcount": 1, "umpalnames": ["Weather"] });
    assert_eq!(palettes(none)?, built_in);
    // More than there is room for, and a list as long as that.
    let many = palettes(json!({
        "cpalcount": 4000, "cpalmax": 129, "umpalcount": 300, "umpalnames": vec!["x"; 300],
    }))?;
    assert_eq!((many.name(1), many.name(71)), (Some("Sea"), None));
    assert_eq!(
        (many.name(72), many.name(200)),
        (Some("Custom 129"), Some("Custom 1"))
    );
    assert_eq!((many.name(201), many.name(255)), (Some("x"), Some("x")));
    let few = palettes(json!({ "cpalcount": 4000 }))?;
    assert_eq!((few.name(245), few.name(246)), (None, Some("Custom 10")));
    Ok(())
}

/// Small devices have none, and say so with nothing at all.
#[test]
fn a_device_can_have_no_palettes() {
    assert_eq!(Names::read(b"null"), Some(Names::default()));
}

/// An id is one byte.
#[test]
fn there_are_no_more_names_than_ids() -> TestResult {
    let many: Vec<String> = (0..300).map(|number| format!("E{number}")).collect();
    let names = Names::read(json!(many).to_string().as_bytes()).ok_or("no names")?;
    assert_eq!(names.list().len(), 256);
    assert_eq!(names.name(255), Some("E255"));
    Ok(())
}

#[test]
fn presets_and_playlists_are_told_apart() -> TestResult {
    let presets = Presets::read(
        json!({
            "0": {},
            "1": { "n": "Evening", "on": true, "bri": 40 },
            "2": { "n": "Party", "playlist": { "ps": [1, 7], "dur": [30], "repeat": 0 } },
            "7": { "n": "", "win": "T=1" },
            "9": { "n": "Evening" },
            "12": { "n": "Calm", "playlist": { "ps": [] } },
            "13": { "n": "Bright", "playlist": { "ps": 0 } },
            // Neither of the two, as somebody has written it.
            "14": { "n": "One", "playlist": { "ps": 5 } },
            "251": { "n": "Too far" },
            "x": { "n": "No number" },
            "15": 5,
        })
        .to_string()
        .as_bytes(),
    )
    .ok_or("no presets")?;
    // Two of one name can be told apart by their number.
    assert_eq!(
        presets.presets.sorted(),
        ["Bright", "Calm", "Evening (1)", "Evening (9)", "Preset 7"]
    );
    assert_eq!(presets.presets.id("Evening (9)"), Some(9));
    assert_eq!(presets.presets.id("Evening"), None);
    assert_eq!(presets.presets.name(7), Some("Preset 7"));
    assert_eq!(presets.playlists.list(), ["Party"]);
    assert_eq!(presets.playlists.id("Party"), Some(2));
    assert!(Presets::read(b"[]").is_none());
    let none = Presets::read(b"{}").ok_or("no presets")?;
    assert_eq!(none.presets, Names::default());
    Ok(())
}

/// Its lights are an area, with columns and rows.
#[test]
fn a_matrix_is_no_line() -> TestResult {
    let mut both = both();
    both["info"]["leds"]["matrix"] = json!({ "w": 12, "h": 5 });
    assert!(report(&both)?.info.ok_or("no info")?.is_matrix);
    Ok(())
}

/// Its configuration says which lights have a warm and a cold white of their own,
/// and whether the strip mixes the two as it is told.
#[test]
fn the_white_of_a_part_can_be_mixed() -> TestResult {
    let light = |start, len, kind| json!({ "start": start, "len": len, "type": kind });
    let read = |more: &[(&str, Value)]| {
        let mut led = json!({ "cb": 30, "cr": false, "ins": [
            light(0, 30, 30), light(30, 30, 28), light(60, 9, 45), "?",
        ]});
        for (name, value) in more {
            led[name] = value.clone();
        }
        let whole = json!({ "id": { "name": "Shelf" }, "hw": { "led": led } });
        Wiring::read(whole.to_string().as_bytes()).ok_or("no wiring")
    };
    let wiring = read(&[])?;
    assert_eq!(wiring.blend(), 30);
    for (lights, expected) in [
        (0..30, false),
        (30..60, true),
        (30..69, true),
        (29..60, false),
        (45..46, true),
        (69..90, false),
        (0..0, false),
    ] {
        assert_eq!(wiring.is_mixed(&lights, false), expected, "{lights:?}");
    }
    // Nobody knows where the lights of a matrix are.
    assert!(!wiring.is_mixed(&(30..60), true));
    let all = read(&[("ins", json!([light(0, 64, 28), light(64, 64, 32)]))])?;
    assert!(all.is_mixed(&(0..8), true));
    // It works the white out from the color, or has nothing connected.
    assert!(!read(&[("cr", json!(true))])?.is_mixed(&(30..60), false));
    assert!(!read(&[("ins", json!([]))])?.is_mixed(&(0..8), true));
    for nothing in ["", "[]", "{}", r#"{"hw":7}"#, r#"{"hw":{"led":[]}}"#] {
        assert!(Wiring::read(nothing.as_bytes()).is_none(), "{nothing}");
    }
    Ok(())
}

/// A strip with one part is switched as a whole, and the part gives way to
/// the brightness of the whole.
#[test]
fn a_command_for_the_only_part_is_one_for_the_whole_strip() {
    let change = Change {
        on: Some(true),
        brightness: Some(40),
        transition: Some(15),
        effect: Some(9),
        ..Change::default()
    };
    assert_eq!(
        change.body(Target::Part(2), true),
        json!({ "on": true, "bri": 40, "tt": 15, "v": true,
                "seg": [{ "id": 2, "on": true, "bri": 255, "fx": 9 }] })
    );
    let off = Change {
        on: Some(false),
        ..Change::default()
    };
    assert_eq!(
        off.body(Target::Part(2), true),
        json!({ "on": false, "v": true })
    );
    let on = Change {
        on: Some(true),
        ..Change::default()
    };
    assert_eq!(
        on.body(Target::Part(0), true),
        json!({ "on": true, "v": true, "seg": [{ "id": 0, "on": true }] })
    );
}

#[test]
fn a_command_for_one_of_several_parts_leaves_the_others_alone() {
    let change = Change {
        on: Some(true),
        brightness: Some(1),
        color: Some([1, 2, 3, 4]),
        temperature: Some(99),
        effect: Some(5),
        palette: Some(6),
        speed: Some(7),
        intensity: Some(8),
        transition: Some(0),
    };
    assert_eq!(
        change.body(Target::Part(1), false),
        json!({ "tt": 0, "v": true, "seg": [{ "id": 1, "on": true, "bri": 1,
                "col": [[1, 2, 3, 4]], "cct": 99, "fx": 5, "pal": 6, "sx": 7, "ix": 8 }] })
    );
    let off = Change {
        on: Some(false),
        transition: Some(3),
        ..Change::default()
    };
    assert_eq!(
        off.body(Target::Part(1), false),
        json!({ "tt": 3, "v": true, "seg": [{ "id": 1, "on": false }] })
    );
}

#[test]
fn a_command_for_the_whole_strip_names_no_part() {
    let on = Change {
        on: Some(true),
        brightness: Some(9),
        ..Change::default()
    };
    let whole = json!({ "on": true, "bri": 9, "v": true });
    assert_eq!(on.body(Target::Strip, false), whole);
    assert_eq!(on.body(Target::Strip, true), whole);
    let off = Change {
        on: Some(false),
        ..Change::default()
    };
    assert_eq!(
        off.body(Target::Strip, false),
        json!({ "on": false, "v": true })
    );
    assert_eq!(nightlight(true), json!({ "nl": { "on": true }, "v": true }));
    assert_eq!(
        nightlight(false),
        json!({ "nl": { "on": false }, "v": true })
    );
}

/// Another palette is no reason for a light to go on.
#[test]
fn a_command_that_does_not_speak_of_the_switch_leaves_it() {
    let palette = Change {
        palette: Some(6),
        ..Change::default()
    };
    let expected = json!({ "v": true, "seg": [{ "id": 2, "pal": 6 }] });
    assert_eq!(palette.body(Target::Part(2), true), expected);
    assert_eq!(palette.body(Target::Part(2), false), expected);
    let off = Change {
        on: Some(false),
        ..Change::default()
    };
    assert!(!palette.covers(&off) && !off.covers(&palette));
}

/// Of many commands only those count that leave something behind.
#[test]
fn a_later_command_covers_an_earlier_one_with_nothing_of_its_own() {
    type Set = fn(&mut Change);
    let on = Change {
        on: Some(true),
        ..Change::default()
    };
    let bright = Change {
        brightness: Some(9),
        ..on
    };
    let brighter = Change {
        brightness: Some(90),
        transition: Some(4),
        ..on
    };
    let effect = Change {
        effect: Some(1),
        ..on
    };
    let off = Change {
        on: Some(false),
        ..Change::default()
    };
    assert!(brighter.covers(&bright) && bright.covers(&brighter));
    assert!(bright.covers(&on));
    assert!(!on.covers(&bright));
    assert!(!effect.covers(&bright) && !bright.covers(&effect));
    assert!(off.covers(&off) && on.covers(&off) && off.covers(&on));
    // The strip would come back with another brightness.
    assert!(!off.covers(&bright));
    let fields: [(&str, Set); 6] = [
        ("color", |change| change.color = Some([0; 4])),
        ("temperature", |change| change.temperature = Some(0)),
        ("effect", |change| change.effect = Some(0)),
        ("palette", |change| change.palette = Some(0)),
        ("speed", |change| change.speed = Some(0)),
        ("intensity", |change| change.intensity = Some(0)),
    ];
    for (name, set) in fields {
        let mut change = bright;
        set(&mut change);
        assert!(!bright.covers(&change), "{name}");
        assert!(change.covers(&bright), "{name}");
    }
}

/// The documentation calls the field `mi`.
#[test]
fn a_mirrored_part_is_read_and_written_as_documented() -> TestResult {
    use cave_home_lighting_wled::State;
    let state = State::from_json(r#"{"on":true,"seg":[{"id":0,"start":0,"stop":4,"mi":true}]}"#)?;
    assert!(state.segments[0].mirror);
    let written: Value = serde_json::from_str(&state.to_json())?;
    assert_eq!(written["seg"][0]["mi"], json!(true));
    Ok(())
}
