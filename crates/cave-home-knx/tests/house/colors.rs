// SPDX-License-Identifier: Apache-2.0
//! Lamps with colors and whites, in each of the ways KNX has for them.

use crate::hub::Hub;
use crate::interface::Interface;
use crate::support::{TestError, TestResult};
use cave_home_knx::Payload;
use cave_home_knx::knxip::Transport;
use serde_json::{Value, json};

const ON: Payload = Payload::Small(1);
const OFF: Payload = Payload::Small(0);

fn bytes(values: &[u8]) -> Payload {
    Payload::Bytes(values.to_vec())
}

/// A house with the one lamp in `text`, which is called `Lamp`.
async fn lamp(text: &str) -> Result<(Interface, Hub), TestError> {
    let interface = Interface::start(Transport::Udp).await?;
    let hub = Hub::start(&interface, &format!("light:\n  name: Lamp\n{text}")).await?;
    Ok((interface, hub))
}

/// The hub says these things, in this order.
async fn commands(interface: &Interface, expected: &[(&str, Payload)]) -> TestResult {
    for (address, value) in expected {
        let heard = interface.command().await?;
        if (heard.0.as_str(), &heard.1) != (*address, value) {
            return Err(format!("{heard:?} instead of {address} {value:?}").into());
        }
    }
    Ok(())
}

async fn on(hub: &Hub, data: Value) -> TestResult {
    hub.call("light.turn_on", "light.lamp", data).await
}

/// One group for red, green and blue, and one for the brightness.
#[tokio::test]
async fn a_color_with_a_brightness_of_its_own() -> TestResult {
    let (interface, hub) = lamp(
        "  address: 1/0/1\n  state_address: 1/1/1\n  brightness_address: 1/0/2\n  \
         brightness_state_address: 1/1/2\n  color_address: 1/0/3\n  color_state_address: 1/1/3\n",
    )
    .await?;
    for (command, state) in [("1/0/1", "1/1/1"), ("1/0/2", "1/1/2"), ("1/0/3", "1/1/3")] {
        interface.has_actuator(command, state)?;
    }
    let off = hub.attributes("light.lamp");
    assert_eq!(
        off,
        json!({
            "supported_color_modes": ["rgb"], "color_mode": null, "brightness": null,
            "hs_color": null, "rgb_color": null, "xy_color": null,
        })
    );
    // A lamp that is dark is switched on with its color.
    on(&hub, json!({ "rgb_color": [255, 0, 0] })).await?;
    commands(&interface, &[("1/0/3", bytes(&[255, 0, 0])), ("1/0/1", ON)]).await?;
    hub.until_it_is("light.lamp", "on").await?;
    hub.until_it_has("light.lamp", "rgb_color", json!([255, 0, 0]))
        .await?;
    // One that burns is not, and with a brightness that does it.
    on(&hub, json!({ "rgb_color": [0, 0, 255], "brightness": 100 })).await?;
    commands(
        &interface,
        &[("1/0/3", bytes(&[0, 0, 255])), ("1/0/2", bytes(&[100]))],
    )
    .await?;
    hub.until_it_has("light.lamp", "brightness", json!(100))
        .await?;
    hub.until_it_has("light.lamp", "rgb_color", json!([0, 0, 255]))
        .await?;
    let shown = hub.attributes("light.lamp");
    assert_eq!(shown["color_mode"], "rgb");
    assert_eq!(shown["hs_color"], json!([240.0, 100.0]));
    assert_eq!(shown["xy_color"], json!([0.136, 0.04]));
    hub.call("light.turn_off", "light.lamp", json!({})).await?;
    commands(&interface, &[("1/0/1", OFF)]).await?;
    hub.until_it_is("light.lamp", "off").await?;
    assert_eq!(hub.attributes("light.lamp"), off);
    hub.stop().await?;
    assert_eq!(interface.mistakes(), [""; 0]);
    Ok(())
}

/// Without a group for the brightness it is in the color.
#[tokio::test]
async fn a_color_with_the_brightness_in_it() -> TestResult {
    let (interface, hub) = lamp("  address: 1/0/1\n  color_address: 1/0/3\n").await?;
    // Nobody knows its color: white, half as bright.
    on(&hub, json!({ "brightness": 128 })).await?;
    commands(&interface, &[("1/0/3", bytes(&[128, 128, 128]))]).await?;
    assert_eq!(hub.state("light.lamp").as_deref(), Some("on"));
    on(&hub, json!({ "rgb_color": [255, 100, 0] })).await?;
    commands(&interface, &[("1/0/3", bytes(&[128, 50, 0]))]).await?;
    let shown = hub.attributes("light.lamp");
    assert_eq!(shown["brightness"], 128);
    assert_eq!(shown["rgb_color"], json!([255, 100, 0]));
    interface.says("1/0/3", bytes(&[0, 0, 0]))?;
    hub.until_it_is("light.lamp", "off").await?;
    // It keeps its white if it was dark, and is as bright as asked.
    on(&hub, json!({ "brightness": 255 })).await?;
    commands(&interface, &[("1/0/3", bytes(&[255, 255, 255]))]).await?;
    hub.stop().await
}

#[tokio::test]
async fn a_color_with_white() -> TestResult {
    let (interface, hub) =
        lamp("  address: 1/0/1\n  rgbw_address: 1/0/3\n  rgbw_state_address: 1/1/3\n").await?;
    assert_eq!(
        hub.attributes("light.lamp")["supported_color_modes"],
        json!(["rgbw"])
    );
    interface.says("1/0/1", ON)?;
    interface.says("1/1/3", bytes(&[200, 100, 0, 50, 0, 0x0f]))?;
    hub.until_it_has("light.lamp", "brightness", json!(200))
        .await?;
    let shown = hub.attributes("light.lamp");
    assert_eq!(shown["color_mode"], "rgbw");
    assert_eq!(shown["rgbw_color"], json!([255, 128, 0, 64]));
    // Only the white is told.
    interface.says("1/1/3", bytes(&[9, 9, 9, 200, 0, 0x01]))?;
    hub.until_it_has("light.lamp", "rgbw_color", json!([255, 128, 0, 255]))
        .await?;
    on(
        &hub,
        json!({ "rgbw_color": [0, 0, 0, 255], "brightness": 255 }),
    )
    .await?;
    commands(&interface, &[("1/0/3", bytes(&[0, 0, 0, 255, 0, 0x0f]))]).await?;
    hub.stop().await
}

#[tokio::test]
async fn a_hue_and_a_saturation() -> TestResult {
    let (interface, hub) = lamp(
        "  address: 1/0/1\n  brightness_address: 1/0/2\n  hue_address: 1/0/3\n  \
         saturation_address: 1/0/4\n",
    )
    .await?;
    on(&hub, json!({ "hs_color": [120, 50], "brightness": 255 })).await?;
    commands(
        &interface,
        &[
            ("1/0/3", bytes(&[85])),
            ("1/0/4", bytes(&[128])),
            ("1/0/2", bytes(&[255])),
        ],
    )
    .await?;
    let shown = hub.attributes("light.lamp");
    assert_eq!(shown["supported_color_modes"], json!(["hs"]));
    assert_eq!(shown["hs_color"], json!([120.0, 50.0]));
    assert_eq!(shown["rgb_color"], json!([128, 255, 128]));
    hub.stop().await
}

#[tokio::test]
async fn a_point_in_the_color_space() -> TestResult {
    let (interface, hub) =
        lamp("  address: 1/0/1\n  xyy_address: 1/0/3\n  xyy_state_address: 1/1/3\n").await?;
    let warm = bytes(&[0x80, 0x00, 0x66, 0x66, 200, 0x03]);
    on(&hub, json!({ "xy_color": [0.5, 0.4], "brightness": 200 })).await?;
    commands(&interface, &[("1/0/3", warm.clone())]).await?;
    interface.says("1/0/1", ON)?;
    interface.says("1/1/3", warm)?;
    hub.until_it_has("light.lamp", "brightness", json!(200))
        .await?;
    let shown = hub.attributes("light.lamp");
    assert_eq!(shown["supported_color_modes"], json!(["xy"]));
    assert_eq!(shown["xy_color"], json!([0.50001, 0.4]));
    // Only the brightness is told, and only that is asked for.
    interface.says("1/1/3", bytes(&[0, 0, 0, 0, 90, 0x01]))?;
    hub.until_it_has("light.lamp", "brightness", json!(90))
        .await?;
    assert_eq!(
        hub.attributes("light.lamp")["xy_color"],
        json!([0.50001, 0.4])
    );
    on(&hub, json!({ "brightness": 20 })).await?;
    commands(&interface, &[("1/0/3", bytes(&[0, 0, 0, 0, 20, 0x01]))]).await?;
    hub.stop().await
}

/// A dimmer for each color, some with a switch of their own. There is none for
/// the lamp as a whole.
#[tokio::test]
async fn a_dimmer_for_each_color() -> TestResult {
    let (interface, hub) = lamp(
        "  individual_colors:\n    red: {address: 1/0/1, brightness_address: 1/0/2}\n    \
         green: {brightness_address: 1/0/3}\n    \
         blue: {brightness_address: 1/0/4, brightness_state_address: 1/1/4}\n",
    )
    .await?;
    interface.has_actuator("1/0/4", "1/1/4")?;
    let id = hub
        .home
        .entities()
        .get("light.lamp")
        .map(|entity| entity.unique_id);
    assert_eq!(id.as_deref(), Some("1/0/2_1/0/3_1/0/4"));
    on(
        &hub,
        json!({ "rgb_color": [255, 128, 0], "brightness": 255 }),
    )
    .await?;
    commands(
        &interface,
        &[
            ("1/0/2", bytes(&[255])),
            ("1/0/3", bytes(&[128])),
            ("1/0/4", bytes(&[0])),
        ],
    )
    .await?;
    hub.until_it_has("light.lamp", "rgb_color", json!([255, 128, 0]))
        .await?;
    assert_eq!(hub.state("light.lamp").as_deref(), Some("on"));
    hub.call("light.turn_off", "light.lamp", json!({})).await?;
    commands(
        &interface,
        &[
            ("1/0/1", OFF),
            ("1/0/3", bytes(&[0])),
            ("1/0/4", bytes(&[0])),
        ],
    )
    .await?;
    hub.until_it_is("light.lamp", "off").await?;
    on(&hub, json!({})).await?;
    commands(
        &interface,
        &[
            ("1/0/1", ON),
            ("1/0/3", bytes(&[255])),
            ("1/0/4", bytes(&[255])),
        ],
    )
    .await?;
    hub.stop().await
}

/// In kelvin, in kelvin as a decimal number, and as a part of the way from the
/// warmest to the coldest.
#[tokio::test]
async fn whites_from_warm_to_cold() -> TestResult {
    for (mode, warm, cold) in [
        ("absolute", bytes(&[0x0b, 0xb8]), bytes(&[0x13, 0x88])),
        ("absolute_float", bytes(&[0x44, 0x94]), bytes(&[0x47, 0xa1])),
        ("relative", bytes(&[0]), bytes(&[255])),
    ] {
        let (interface, hub) = lamp(&format!(
            "  address: 1/0/1\n  color_temperature_address: 1/0/3\n  color_temperature_mode: \
             {mode}\n  min_kelvin: 3000\n  max_kelvin: 5000\n"
        ))
        .await?;
        let shown = hub.attributes("light.lamp");
        assert_eq!(shown["supported_color_modes"], json!(["color_temp"]));
        assert_eq!(shown["min_color_temp_kelvin"], 3000);
        assert_eq!(shown["max_color_temp_kelvin"], 5000);
        on(&hub, json!({ "color_temp_kelvin": 3000 })).await?;
        commands(&interface, &[("1/0/3", warm), ("1/0/1", ON)]).await?;
        // Colder than it can.
        on(&hub, json!({ "color_temp_kelvin": 9000 })).await?;
        commands(&interface, &[("1/0/3", cold)]).await?;
        hub.until("the cold white", |hub| {
            let shown = hub.attributes("light.lamp");
            let kelvin = shown["color_temp_kelvin"].as_u64();
            kelvin.is_some_and(|kelvin| (4990..=5001).contains(&kelvin))
        })
        .await?;
        assert_eq!(hub.attributes("light.lamp")["color_mode"], "color_temp");
        hub.stop().await?;
    }
    Ok(())
}

/// A lamp with both shows what it was told last.
#[tokio::test]
async fn a_lamp_is_colored_or_white() -> TestResult {
    let (interface, hub) = lamp(
        "  address: 1/0/1\n  brightness_address: 1/0/2\n  color_address: 1/0/3\n  \
         color_state_address: 1/1/3\n  color_temperature_address: 1/0/4\n  \
         color_temperature_state_address: 1/1/4\n",
    )
    .await?;
    interface.has_actuator("1/0/3", "1/1/3")?;
    interface.has_actuator("1/0/4", "1/1/4")?;
    let mode = |mode: &str| hub.until_it_has("light.lamp", "color_mode", json!(mode));
    assert_eq!(
        hub.attributes("light.lamp")["supported_color_modes"],
        json!(["color_temp", "rgb"])
    );
    on(&hub, json!({ "color_temp_kelvin": 3000 })).await?;
    mode("color_temp").await?;
    on(&hub, json!({ "rgb_color": [9, 255, 9] })).await?;
    mode("rgb").await?;
    assert_eq!(
        hub.attributes("light.lamp")["color_temp_kelvin"],
        json!(null)
    );
    // The same white as before.
    on(&hub, json!({ "color_temp_kelvin": 3000 })).await?;
    mode("color_temp").await?;
    // Somebody at the wall chooses a color, and then nothing new.
    interface.says("1/1/3", bytes(&[255, 0, 0]))?;
    mode("rgb").await?;
    interface.says("1/1/4", bytes(&[0x0b, 0xb8]))?;
    interface.says("1/0/2", bytes(&[7]))?;
    hub.until_it_has("light.lamp", "brightness", json!(7))
        .await?;
    assert_eq!(hub.attributes("light.lamp")["color_mode"], "rgb");
    hub.stop().await
}
