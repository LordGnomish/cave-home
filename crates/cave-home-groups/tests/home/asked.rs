// SPDX-License-Identifier: Apache-2.0
//! What the members of a group are asked for.

use crate::support::{Lived, TestResult};
use cave_home_hub::command::{
    Color, Command, Cover, Fan, Lock, MediaPlayer, Percent, TurnOn, Valve,
};
use serde_json::{Value, json};
use std::num::NonZeroU8;

fn of(ids: &[&str], command: &Command) -> Vec<(String, Command)> {
    let ids = ids.iter();
    ids.map(|id| ((*id).to_owned(), command.clone())).collect()
}

fn percent(value: u8) -> Result<Percent, &'static str> {
    Percent::new(value).ok_or("no part of a whole")
}

/// Every lamp gets the colour in the way it knows, and each of them once, also
/// one that is in two groups.
#[tokio::test]
async fn lamps_are_asked_once_and_in_their_own_way() -> TestResult {
    let text = "\
light:
  - {platform: group, name: Inner, entities: [light.a, light.b]}
  - {platform: group, name: Outer, entities: [light.inner, light.b, light.c]}
";
    let members = json!({
        "light.a": {"state": "off", "attributes": {"supported_color_modes": ["hs"]}},
        "light.b": {"state": "off", "attributes": {"supported_color_modes": ["brightness"]}},
        "light.c": {"state": "on", "attributes": {"supported_color_modes": ["rgb"],
            "color_mode": "rgb", "rgb_color": [1, 2, 3], "brightness": 9}},
    });
    let lived = Lived::new(text, &members)?;
    let data = json!({"entity_id": "light.outer", "hs_color": [120, 100], "brightness": 80});
    lived.call("light.turn_on", data).await?;
    let on = |color| {
        Command::TurnOn(TurnOn {
            brightness: NonZeroU8::new(80),
            color,
            ..TurnOn::default()
        })
    };
    assert_eq!(
        lived.diary.take(),
        [
            ("light.a".to_owned(), on(Some(Color::Hs(120.0, 100.0)))),
            ("light.b".to_owned(), on(None)),
            ("light.c".to_owned(), on(Some(Color::Rgb(0, 255, 0)))),
        ]
    );
    // One of them is on, so all of them go off.
    let toggle = json!({"entity_id": "light.outer"});
    lived.call("light.toggle", toggle).await?;
    let all = ["light.a", "light.b", "light.c"];
    assert_eq!(lived.diary.take(), of(&all, &Command::OFF));
    lived.stop().await
}

/// One lamp has a white of its own, and says how bright that is to be.
#[tokio::test]
async fn a_white_is_as_bright_as_somebody_wants_it() -> TestResult {
    let text = "light: {platform: group, name: L, entities: [light.a]}\n";
    let modes = json!({"supported_color_modes": ["hs", "white"], "color_mode": "hs",
        "hs_color": [1, 2], "brightness": 5});
    let members = json!({"light.a": {"state": "on", "attributes": modes}});
    let lived = Lived::new(text, &members)?;
    lived
        .call(
            "light.turn_on",
            json!({"entity_id": "light.l", "white": 70}),
        )
        .await?;
    let white = Command::TurnOn(TurnOn {
        brightness: NonZeroU8::new(70),
        color: Some(Color::White),
        ..TurnOn::default()
    });
    assert_eq!(lived.diary.take(), of(&["light.a"], &white));
    lived.stop().await
}

/// One valve knows positions and the other one does not.
#[tokio::test]
async fn valves_of_two_kinds_open_together() -> TestResult {
    let text = "valve: {platform: group, name: Garden, entities: [valve.a, valve.b]}\n";
    let members = json!({
        "valve.a": {"state": "closed", "attributes": {"supported_features": 15, "current_position": 0}},
        "valve.b": {"state": "closed", "attributes": {"supported_features": 3}},
    });
    let lived = Lived::new(text, &members)?;
    let garden = json!({"entity_id": "valve.garden"});
    for (service, position, command) in [
        ("valve.open_valve", 100, Valve::Open),
        ("valve.close_valve", 0, Valve::Close),
    ] {
        lived.call(service, garden.clone()).await?;
        assert_eq!(
            lived.diary.take(),
            [
                (
                    "valve.a".to_owned(),
                    Command::Valve(Valve::Position(percent(position)?))
                ),
                ("valve.b".to_owned(), Command::Valve(command)),
            ],
            "{service}"
        );
    }
    lived.stop().await
}

/// `light.turn_on` for a group in the old form is for the lamps in it, and
/// `homeassistant.turn_off` for everything.
#[tokio::test]
async fn a_call_for_a_group_of_anything_is_for_its_members() -> TestResult {
    let text = "\
group:
  inner: {entities: [light.a, switch.b]}
  all_of_it: {entities: [group.inner, light.a, sensor.c]}
lock: {platform: group, name: Doors, entities: [lock.a, lock.b]}
";
    let lamp = json!({"supported_color_modes": ["onoff"]});
    let members = json!({
        "light.a": {"state": "on", "attributes": lamp},
        "switch.b": {"state": "on"},
        "sensor.c": {"state": "3"},
        "lock.a": {"state": "locked"},
        "lock.b": {"state": "locked"},
    });
    let lived = Lived::new(text, &members)?;
    let whom = json!({"entity_id": "group.all_of_it"});
    lived.call("light.turn_on", whom.clone()).await?;
    assert_eq!(lived.diary.take(), of(&["light.a"], &Command::ON));
    lived.call("homeassistant.turn_off", whom).await?;
    let both = of(&["light.a", "switch.b"], &Command::OFF);
    assert_eq!(lived.diary.take(), both);
    lived
        .call("lock.unlock", json!({"entity_id": "lock.doors"}))
        .await?;
    let unlock = Command::Lock(Lock::Unlock, None);
    assert_eq!(lived.diary.take(), of(&["lock.a", "lock.b"], &unlock));
    lived.stop().await
}

/// A lamp and its group hang in the same room.
#[tokio::test]
async fn a_room_with_a_group_and_its_members_asks_each_once() -> TestResult {
    let text = "\
switch:
  - {platform: group, name: Both, entities: [switch.a, switch.b]}
  - {platform: group, name: Elsewhere, entities: [switch.c]}
";
    let members = json!({
        "switch.a": {"state": "off"},
        "switch.b": {"state": "off"},
        "switch.c": {"state": "off"},
    });
    let lived = Lived::new(text, &members)?;
    let hall = lived.home.areas().create("Hall")?;
    for id in ["switch.a", "switch.b", "switch.both", "switch.elsewhere"] {
        lived.home.entities().set_area(id, Some(&hall.id))?;
    }
    lived
        .call("switch.toggle", json!({"area_id": hall.id}))
        .await?;
    let all = ["switch.a", "switch.b", "switch.c"];
    assert_eq!(lived.diary.take(), of(&all, &Command::ON));
    lived
        .call("switch.turn_on", json!({"entity_id": "all"}))
        .await?;
    assert_eq!(lived.diary.take(), of(&all, &Command::ON));
    // Whoever names both means both.
    let both = json!({"entity_id": ["switch.both", "switch.a"]});
    lived.call("switch.turn_on", both).await?;
    let twice = ["switch.a", "switch.a", "switch.b"];
    assert_eq!(lived.diary.take(), of(&twice, &Command::ON));
    lived.stop().await
}

#[tokio::test]
async fn who_cannot_do_it_is_left_out() -> TestResult {
    let text = "\
cover: {platform: group, name: Blinds, entities: [cover.a, cover.b]}
fan: {platform: group, name: Fans, entities: [fan.a, fan.b]}
media_player: {platform: group, name: Music, entities: [media_player.a, media_player.b]}
";
    let members = json!({
        "cover.a": {"state": "open", "attributes": {"supported_features": 15, "current_position": 9}},
        "cover.b": {"state": "open", "attributes": {"supported_features": 3}},
        "fan.a": {"state": "off", "attributes": {"supported_features": 49, "percentage_step": 1.0}},
        "fan.b": {"state": "off", "attributes": {"supported_features": 48}},
        "media_player.a": {"state": "on", "attributes": {"supported_features": 1032, "volume_level": 0.5}},
        "media_player.b": {"state": "on", "attributes": {"supported_features": 8}},
    });
    let lived = Lived::new(text, &members)?;
    let cases: [(&str, Value, &[&str], Command); 6] = [
        (
            "cover.set_cover_position",
            json!({"entity_id": "cover.blinds", "position": 40}),
            &["cover.a"],
            Command::Cover(Cover::Position(percent(40)?)),
        ),
        (
            "cover.close_cover",
            json!({"entity_id": "cover.blinds"}),
            &["cover.a", "cover.b"],
            Command::Cover(Cover::Close),
        ),
        (
            "fan.set_percentage",
            json!({"entity_id": "fan.fans", "percentage": 30}),
            &["fan.a"],
            Command::Fan(Fan::Speed(percent(30)?)),
        ),
        (
            "fan.turn_off",
            json!({"entity_id": "fan.fans"}),
            &["fan.a", "fan.b"],
            Command::Fan(Fan::Off),
        ),
        (
            "media_player.volume_up",
            json!({"entity_id": "media_player.music"}),
            &["media_player.a"],
            Command::MediaPlayer(MediaPlayer::VolumeUp),
        ),
        (
            "media_player.volume_mute",
            json!({"entity_id": "media_player.music", "is_volume_muted": true}),
            &["media_player.a", "media_player.b"],
            Command::MediaPlayer(MediaPlayer::Mute(true)),
        ),
    ];
    for (service, data, who, command) in cases {
        lived.call(service, data).await?;
        assert_eq!(lived.diary.take(), of(who, &command), "{service}");
    }
    let wanted = json!({"entity_id": "cover.blinds", "tilt_position": 40});
    let tilted = lived.call("cover.set_cover_tilt_position", wanted).await;
    assert!(tilted.is_err_and(|error| error.contains("cannot do that")));
    lived.stop().await
}

#[tokio::test]
async fn a_button_for_several_says_when_it_was_pressed() -> TestResult {
    let text = "button: {platform: group, name: Bells, entities: [button.a, button.b]}\n";
    let members = json!({"button.a": {"state": "unknown"}, "button.b": {"state": "unknown"}});
    let lived = Lived::new(text, &members)?;
    assert_eq!(lived.state("button.bells").as_deref(), Some("unknown"));
    lived
        .call("button.press", json!({"entity_id": "button.bells"}))
        .await?;
    let both = of(&["button.a", "button.b"], &Command::Press);
    assert_eq!(lived.diary.take(), both);
    let pressed = lived.state("button.bells").ok_or("it is gone")?;
    assert!(
        pressed.ends_with("+00:00") && pressed.contains('T'),
        "{pressed}"
    );
    lived.stop().await
}
