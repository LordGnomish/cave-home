// SPDX-License-Identifier: Apache-2.0
//! The devices in the home: what the family sees of them, what it can ask of
//! them, and what the home does by itself when a button is pressed.

use crate::support::{
    Scratch, TestError, TestResult, add, config, is_so, running, start, until, waiting,
};
use cave_home_automation::rules;
use cave_home_hub::feature::light::{EFFECT, FLASH, TRANSITION};
use cave_home_hub::{Home, HomeConfig, NewEntity, OwnEntity, State, color};
use cave_home_zigbee::home::{Zigbee, device_of, things_of};
use cave_home_zigbee::mesh::{
    DEVICES_FILE, Eui64, Mesh, MeshError, MeshEvent, MeshStatus, NETWORK_FILE,
};
use cave_home_zigbee::zcl::data_type::AttributeValue;
use cave_home_zigbee_stick::captured;
use cave_home_zigbee_stick::devices::{Bolt, Device};
use cave_home_zigbee_stick::stick::{Fault, Stick};
use serde_json::{Value, json};

const LAMP: u64 = 0x0200_0000_0000_00a1;
const PLUG: u64 = 0x0200_0000_0000_00a2;
const BUTTON: u64 = 0x0200_0000_0000_00a3;
const CLIMATE: u64 = 0x0200_0000_0000_00b1;
const SENSOR: u64 = 0x0200_0000_0000_00b2;
const ROOM: u64 = 0x0200_0000_0000_00b3;

/// A home with a stick in it.
struct House {
    stick: Stick,
    mesh: Mesh,
    home: Home,
    zigbee: Zigbee,
}

impl House {
    async fn new(scratch: &Scratch, devices: Vec<Device>) -> Result<Self, TestError> {
        Self::with(Stick::new(14).await?, scratch, devices).await
    }

    async fn with(
        stick: Stick,
        scratch: &Scratch,
        devices: Vec<Device>,
    ) -> Result<Self, TestError> {
        let mesh = start(&stick, scratch).await?;
        Self::on(mesh, stick, scratch, devices).await
    }

    async fn on(
        mesh: Mesh,
        stick: Stick,
        scratch: &Scratch,
        devices: Vec<Device>,
    ) -> Result<Self, TestError> {
        let home = Home::start(HomeConfig {
            data_dir: scratch.path().to_owned(),
        })?;
        let zigbee = Zigbee::start(home.clone(), mesh.clone());
        add(&stick, &mesh, devices).await?;
        Ok(Self {
            stick,
            mesh,
            home,
            zigbee,
        })
    }

    async fn stop(self) -> Result<Stick, TestError> {
        self.zigbee.stop().await;
        self.mesh.stop().await?;
        self.home.stop().await?;
        Ok(self.stick)
    }

    fn state(&self, entity: &str) -> Option<State> {
        self.home.states().get(entity)
    }

    async fn until_it_is(&self, entity: &str, state: &str) -> Result<State, TestError> {
        let found = until(entity, || {
            self.state(entity).filter(|found| found.state == state)
        });
        found.await.map_err(|error| {
            let now = self.state(entity).map(|state| state.state);
            format!("{error}: {state} expected, it is {now:?}").into()
        })
    }

    async fn until_it_has(&self, entity: &str, name: &str, value: &Value) -> TestResult {
        is_so(&format!("{entity} has {name} {value}"), || {
            self.state(entity)
                .is_some_and(|state| state.attributes.get(name) == Some(value))
        })
        .await
    }

    async fn call(&self, domain: &str, service: &str, data: Value) -> TestResult {
        let services = self.home.services();
        services
            .call(domain, service, Some(data), None, false)
            .await?;
        Ok(())
    }

    fn act(
        &self,
        address: u64,
        what: impl FnOnce(&mut Device) -> Vec<cave_home_zigbee_stick::devices::Said>,
    ) {
        self.stick.with(|world| {
            world.act(address, what);
        });
    }
}

#[tokio::test]
async fn a_lamp_is_switched_and_dimmed() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::lamp(LAMP)]).await?;
    let lamp = "light.colour_lamp";
    let state = house.until_it_is(lamp, "off").await?;
    assert_eq!(state.name(), "Colour lamp");
    assert_eq!(
        state.attributes["supported_color_modes"],
        json!(["color_temp", "xy"])
    );
    // A lamp that is off shows nothing.
    assert_eq!(state.attributes["brightness"], Value::Null);
    let known = house.home.devices().list();
    assert_eq!(known.len(), 1);
    assert_eq!(known[0].manufacturer.as_deref(), Some("Example"));
    assert_eq!(known[0].model.as_deref(), Some("Colour lamp"));

    house
        .call("light", "turn_on", json!({ "entity_id": lamp }))
        .await?;
    let state = house.until_it_is(lamp, "on").await?;
    assert_eq!(state.attributes["brightness"], json!(255));
    house
        .call(
            "light",
            "turn_on",
            json!({ "entity_id": lamp, "brightness": 128 }),
        )
        .await?;
    house.until_it_has(lamp, "brightness", &json!(128)).await?;
    // 128 of 255 is 127.5 of 254.
    let level = house
        .stick
        .with(|world| world.device(LAMP).value(11, 8, 0).map(<[u8]>::to_vec));
    assert_eq!(level, Some(vec![127]));
    // As dark as it can be is not off, which the lowest level would be (ZCL
    // revision 8, 3.10.2.1.2). The next one is 2.
    house
        .call(
            "light",
            "turn_on",
            json!({ "entity_id": lamp, "brightness": 1 }),
        )
        .await?;
    house.until_it_has(lamp, "brightness", &json!(2)).await?;
    house
        .call("light", "turn_off", json!({ "entity_id": lamp }))
        .await?;
    house.until_it_is(lamp, "off").await?;
    house.stop().await?;
    Ok(())
}

/// A lamp from the time before Zigbee 3.0 names another profile, and answers to
/// this one.
#[tokio::test]
async fn an_older_lamp_is_a_lamp_as_well() -> TestResult {
    let scratch = Scratch::new()?;
    let mut lamp = Device::plug(LAMP);
    lamp.endpoints[0].profile = 0xc05e;
    // On/Off light of Light Link; a plug would be 0x0010.
    lamp.endpoints[0].kind = 0x0000;
    let house = House::new(&scratch, vec![lamp]).await?;
    house.until_it_is("light.plug", "off").await?;
    house
        .call("light", "turn_on", json!({ "entity_id": "light.plug" }))
        .await?;
    house.until_it_is("light.plug", "on").await?;
    house.stop().await?;
    Ok(())
}

/// Its coldest white is warmer than its warmest, so neither is believed.
#[tokio::test]
async fn a_lamp_that_contradicts_itself_shines_all_the_same() -> TestResult {
    let scratch = Scratch::new()?;
    let mut device = Device::lamp(LAMP);
    for (attribute, mired) in [(0x400b, 500_u16), (0x400c, 153)] {
        let kept = device.attributes.get_mut(&(11, 0x300, attribute));
        kept.ok_or("no limit")?.1 = mired.to_le_bytes().to_vec();
    }
    let house = House::new(&scratch, vec![device]).await?;
    let lamp = "light.colour_lamp";
    house.until_it_is(lamp, "off").await?;
    let warm = json!({ "entity_id": lamp, "color_temp_kelvin": 2700 });
    house.call("light", "turn_on", warm).await?;
    house
        .until_it_has(lamp, "color_temp_kelvin", &json!(2702))
        .await?;
    house.stop().await?;
    Ok(())
}

/// Each number belongs to one sensor.
#[tokio::test]
async fn sensors_have_numbers_of_their_own() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::zone(SENSOR, 0x0015)]).await?;
    add(
        &house.stick,
        &house.mesh,
        vec![Device::zone(SENSOR + 1, 0x002a)],
    )
    .await?;
    let numbers = house
        .stick
        .with(|world| (world.device(SENSOR).zone, world.device(SENSOR + 1).zone));
    assert_eq!(numbers, (Some(0), Some(1)));
    house.stop().await?;
    Ok(())
}

/// What a lamp was told since this was asked last: cluster, command, payload.
fn told(house: &House) -> Vec<(u16, u8, Vec<u8>)> {
    house
        .stick
        .with(|world| std::mem::take(&mut world.device(LAMP).commands))
}

/// In all the ways the home has for it, which the lamp gets in one of its own.
#[tokio::test]
async fn a_lamp_gets_a_colour() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::lamp(LAMP)]).await?;
    let lamp = "light.colour_lamp";
    let state = house.until_it_is(lamp, "off").await?;
    // 500 and 153 mired.
    assert_eq!(state.attributes["min_color_temp_kelvin"], json!(2000));
    assert_eq!(state.attributes["max_color_temp_kelvin"], json!(6535));
    assert_eq!(state.attributes["hs_color"], Value::Null);

    let warm = json!({ "entity_id": lamp, "color_temp_kelvin": 2700, "brightness": 255 });
    house.call("light", "turn_on", warm).await?;
    // 370 mired are 2702 kelvin.
    house
        .until_it_has(lamp, "color_temp_kelvin", &json!(2702))
        .await?;
    house
        .until_it_has(lamp, "color_mode", &json!("color_temp"))
        .await?;
    let state = house.until_it_is(lamp, "on").await?;
    // The colour of this white, as Home Assistant reckons it.
    let (hue, saturation) = color::kelvin_to_hs(2702);
    assert_eq!(state.attributes["hs_color"], json!([hue, saturation]));
    let (red, green, blue) = color::hs_to_rgb(hue, saturation);
    assert_eq!(state.attributes["rgb_color"], json!([red, green, blue]));
    let (x, y) = color::hs_to_xy(hue, saturation);
    assert_eq!(state.attributes["xy_color"], json!([x, y]));
    // Warmer and colder than it can be is as warm and as cold as it can be.
    for (wanted, kelvin) in [(1000, 2000), (9000, 6535)] {
        let white = json!({ "entity_id": lamp, "color_temp_kelvin": wanted });
        house.call("light", "turn_on", white).await?;
        house
            .until_it_has(lamp, "color_temp_kelvin", &json!(kelvin))
            .await?;
    }

    let red = json!({ "entity_id": lamp, "xy_color": [0.7, 0.3] });
    house.call("light", "turn_on", red).await?;
    house.until_it_has(lamp, "color_mode", &json!("xy")).await?;
    house
        .until_it_has(lamp, "xy_color", &json!([0.7, 0.3]))
        .await?;
    let state = house.state(lamp).ok_or("no lamp")?;
    assert_eq!(state.attributes["color_temp_kelvin"], Value::Null);
    let (red, green, blue) = color::xy_to_rgb(0.7, 0.3);
    assert_eq!(state.attributes["rgb_color"], json!([red, green, blue]));
    let (hue, saturation) = color::xy_to_hs(0.7, 0.3);
    assert_eq!(state.attributes["hs_color"], json!([hue, saturation]));

    // 1 is more than the numbers of the lamp can say (5.2.2.2.1.4).
    told(&house);
    let edge = json!({ "entity_id": lamp, "xy_color": [1, 0] });
    house.call("light", "turn_on", edge).await?;
    let last = told(&house).pop().ok_or("nothing was said")?;
    assert_eq!(last, (0x300, 7, vec![0xff, 0xfe, 0, 0, 4, 0]));
    // The service there was before the home had colours is gone.
    assert!(!house.home.services().has_service("zigbee", "set_light"));
    house.stop().await?;
    Ok(())
}

#[tokio::test]
async fn an_older_lamp_has_hue_and_saturation() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::older_lamp(LAMP)]).await?;
    let lamp = "light.colour_lamp";
    let state = house.until_it_is(lamp, "off").await?;
    assert_eq!(state.attributes["supported_color_modes"], json!(["hs"]));
    // Neither whites nor effects, but it blinks and changes slowly.
    assert_eq!(
        state.attributes["supported_features"],
        json!(FLASH | TRANSITION)
    );
    assert!(!state.attributes.contains_key("effect_list"));
    assert!(!state.attributes.contains_key("min_color_temp_kelvin"));
    told(&house);
    let pink = json!({ "entity_id": lamp, "hs_color": [350, 50] });
    house.call("light", "turn_on", pink).await?;
    // 254 is the whole circle, and all of the saturation (5.2.2.2.1.1).
    let last = told(&house).pop().ok_or("nothing was said")?;
    assert_eq!(last, (0x300, 6, vec![247, 127, 4, 0]));
    house.until_it_has(lamp, "color_mode", &json!("hs")).await?;
    house
        .until_it_has(lamp, "hs_color", &json!([350.079, 50.0]))
        .await?;
    house.stop().await?;
    Ok(())
}

#[tokio::test]
async fn a_lamp_takes_its_time() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::lamp(LAMP)]).await?;
    let lamp = "light.colour_lamp";
    let state = house.until_it_is(lamp, "off").await?;
    assert_eq!(
        state.attributes["supported_features"],
        json!(EFFECT | FLASH | TRANSITION)
    );
    told(&house);
    let slowly = |more: Value| {
        let mut data = json!({ "entity_id": lamp, "transition": 2.5 });
        for (name, value) in more.as_object().into_iter().flatten() {
            data[name] = value.clone();
        }
        data
    };
    let on = slowly(json!({ "brightness": 128, "xy_color": [0.5, 0.25] }));
    house.call("light", "turn_on", on).await?;
    let said = told(&house);
    // To level 127 in 25 tenths of a second, and the loop of colours ends.
    assert_eq!(said[0], (8, 4, vec![127, 25, 0]));
    assert_eq!(said[1].1, 0x44);
    assert_eq!(said[2], (0x300, 7, vec![0, 0x80, 0, 0x40, 25, 0]));
    assert_eq!(said.len(), 3);
    house.until_it_is(lamp, "on").await?;

    // Off by way of the lowest level, which then is the one it has. It comes
    // back as bright as it was all the same, once.
    let off = slowly(json!({}));
    house.call("light", "turn_off", off.clone()).await?;
    assert_eq!(told(&house), [(8, 4, vec![1, 25, 0])]);
    house.until_it_is(lamp, "off").await?;
    // One that is off goes off as ever, and what it was is not forgotten.
    house.call("light", "turn_off", off.clone()).await?;
    assert_eq!(told(&house), [(6, 0, vec![])]);
    let on = json!({ "entity_id": lamp });
    house.call("light", "turn_on", on.clone()).await?;
    assert_eq!(told(&house), [(8, 4, vec![127, 4, 0])]);
    house.until_it_has(lamp, "brightness", &json!(128)).await?;
    house.call("light", "turn_on", on.clone()).await?;
    assert_eq!(told(&house), [(6, 1, vec![])]);

    // While it is on its way, how dark it is by then says nothing, neither to
    // one who wants it off nor to one who wants it on again.
    house.call("light", "turn_off", off.clone()).await?;
    let half_way = || {
        house.act(LAMP, |device| {
            let mut said = device.set(11, 8, 0, &[60]);
            said.extend(device.set(11, 6, 0, &[1]));
            said
        });
    };
    half_way();
    house.call("light", "turn_off", off.clone()).await?;
    half_way();
    told(&house);
    house.call("light", "turn_on", on.clone()).await?;
    assert_eq!(told(&house), [(8, 4, vec![127, 4, 0])]);

    // Another brightness is asked for, and that is the one it has from then on.
    house.call("light", "turn_off", off).await?;
    let darker = json!({ "entity_id": lamp, "brightness": 50 });
    house.call("light", "turn_on", darker).await?;
    told(&house);
    house.call("light", "turn_on", on.clone()).await?;
    assert_eq!(told(&house), [(6, 1, vec![])]);

    // It joins once more, and is the same lamp.
    let off = json!({ "entity_id": lamp, "transition": 0.1 });
    house.call("light", "turn_off", off.clone()).await?;
    house.until_it_is(lamp, "off").await?;
    let mut events = house.mesh.subscribe().1;
    let time = std::time::Duration::from_secs(100);
    house.mesh.permit_join(time).await?;
    house.stick.with(|world| {
        world.device(LAMP).reset();
        let device = world.device(LAMP).clone();
        assert!(world.join(device));
    });
    until("it is set up", || {
        let event = events.try_recv().ok()?;
        matches!(event, MeshEvent::Device(_)).then_some(())
    })
    .await?;
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    told(&house);
    house.call("light", "turn_on", on.clone()).await?;
    assert_eq!(told(&house), [(8, 4, vec![50, 4, 0])]);

    // Somebody has made it brighter with a button since. That counts.
    house.call("light", "turn_off", off).await?;
    house.until_it_is(lamp, "off").await?;
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    house.act(LAMP, |device| device.set(11, 8, 0, &[200]));
    told(&house);
    house.call("light", "turn_on", on).await?;
    assert_eq!(told(&house), [(6, 1, vec![])]);
    house.stop().await?;
    Ok(())
}

/// It has colours and cannot be dimmed, so it is not asked how bright it is.
#[tokio::test]
async fn a_lamp_that_cannot_be_dimmed_goes_off_at_once() -> TestResult {
    let scratch = Scratch::new()?;
    let mut lamp = Device::lamp(LAMP);
    lamp.endpoints[0].inputs.retain(|cluster| *cluster != 8);
    let house = House::new(&scratch, vec![lamp]).await?;
    let lamp = "light.colour_lamp";
    house.until_it_is(lamp, "off").await?;
    house.stick.with(|world| {
        let device = world.device(LAMP);
        device.commands.clear();
        // Read Attributes
        device.ignores.push(0);
    });
    let off = json!({ "entity_id": lamp, "transition": 2 });
    house.call("light", "turn_off", off).await?;
    assert_eq!(told(&house), [(6, 0, vec![])]);
    house.stop().await?;
    Ok(())
}

/// It does not report, so it is asked, and once more when it is done.
#[tokio::test]
async fn a_lamp_is_asked_when_it_has_had_its_time() -> TestResult {
    let scratch = Scratch::new()?;
    let lamp = Device {
        reports: false,
        ..Device::lamp(LAMP)
    };
    let house = House::new(&scratch, vec![lamp]).await?;
    let lamp = "light.colour_lamp";
    house.until_it_is(lamp, "off").await?;
    let on = json!({ "entity_id": lamp, "brightness": 128, "transition": 1 });
    house.call("light", "turn_on", on).await?;
    house.until_it_has(lamp, "brightness", &json!(128)).await?;
    // Its first answer was on the way there.
    house.stick.with(|world| {
        if let Some((_, level)) = world.device(LAMP).attributes.get_mut(&(11, 8, 0)) {
            *level = vec![100];
        }
    });
    house.until_it_has(lamp, "brightness", &json!(100)).await?;
    house.stop().await?;
    Ok(())
}

#[tokio::test]
async fn a_lamp_runs_through_its_colours() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::lamp(LAMP)]).await?;
    let lamp = "light.colour_lamp";
    let state = house.until_it_is(lamp, "off").await?;
    assert_eq!(state.attributes["effect_list"], json!(["off", "colorloop"]));
    assert_eq!(state.attributes["effect"], Value::Null);
    let with = |name: &str, value: Value| json!({ "entity_id": lamp, name: value });
    house
        .call("light", "turn_on", with("effect", json!("colorloop")))
        .await?;
    house
        .until_it_has(lamp, "effect", &json!("colorloop"))
        .await?;
    // A colour ends it, or the lamp would take no notice.
    house
        .call("light", "turn_on", with("xy_color", json!([0.7, 0.3])))
        .await?;
    house
        .until_it_has(lamp, "xy_color", &json!([0.7, 0.3]))
        .await?;
    house.until_it_has(lamp, "effect", &json!("off")).await?;
    house
        .call("light", "turn_on", with("effect", json!("colorloop")))
        .await?;
    house
        .until_it_has(lamp, "effect", &json!("colorloop"))
        .await?;
    house
        .call("light", "turn_on", with("effect", json!("off")))
        .await?;
    house.until_it_has(lamp, "effect", &json!("off")).await?;

    // It has no such effect, and nothing else is done either.
    told(&house);
    let refused = house
        .call("light", "turn_on", with("effect", json!("party")))
        .await;
    assert!(refused.is_err());
    assert_eq!(told(&house).len(), 0);
    house.stop().await?;
    Ok(())
}

/// The first wish takes several commands. Those of the second come after all of
/// them, and what the lamp does then is the second.
#[tokio::test]
async fn two_wishes_do_not_mix() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::lamp(LAMP)]).await?;
    let lamp = "light.colour_lamp";
    house.until_it_is(lamp, "off").await?;
    told(&house);
    let first = json!({
        "entity_id": lamp, "xy_color": [0.7, 0.3], "effect": "colorloop", "flash": "short",
    });
    let second = json!({ "entity_id": lamp, "xy_color": [0.2, 0.2], "brightness": 100 });
    let (one, other) = tokio::join!(
        house.call("light", "turn_on", first),
        house.call("light", "turn_on", second)
    );
    one?;
    other?;
    let commands: Vec<(u16, u8)> = told(&house)
        .iter()
        .map(|(cluster, command, _)| (*cluster, *command))
        .collect();
    let first = [(6, 1), (0x300, 0x07), (0x300, 0x44), (3, 0)];
    let second = [(8, 4), (0x300, 0x44), (0x300, 0x07)];
    assert_eq!(commands, [&first[..], &second[..]].concat());
    house.until_it_has(lamp, "effect", &json!("off")).await?;
    house.stop().await?;
    Ok(())
}

#[tokio::test]
async fn a_lamp_flashes() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::lamp(LAMP)]).await?;
    let lamp = "light.colour_lamp";
    house.until_it_is(lamp, "off").await?;
    told(&house);
    let flash = |how: &str| json!({ "entity_id": lamp, "flash": how });
    // It identifies itself for so many seconds (3.5.2.3.1).
    for (how, seconds) in [("short", 1), ("long", 15)] {
        house.call("light", "turn_on", flash(how)).await?;
        assert_eq!(told(&house), [(6, 1, vec![]), (3, 0, vec![seconds, 0])]);
    }
    // When it goes off it just does that.
    house.call("light", "turn_off", flash("short")).await?;
    assert_eq!(told(&house), [(6, 0, vec![])]);
    house.stop().await?;
    Ok(())
}

/// It can neither be dimmed nor flash, and says so.
#[tokio::test]
async fn a_lamp_that_is_on_or_off_is_asked_for_nothing_else() -> TestResult {
    let scratch = Scratch::new()?;
    let mut lamp = Device::plug(LAMP);
    lamp.endpoints[0].kind = 0x0100;
    lamp.endpoints[0].inputs = vec![0, 6];
    let house = House::new(&scratch, vec![lamp]).await?;
    let state = house.until_it_is("light.plug", "off").await?;
    assert_eq!(state.attributes["supported_color_modes"], json!(["onoff"]));
    assert_eq!(state.attributes["supported_features"], json!(0));
    told(&house);
    let much = json!({
        "entity_id": "light.plug", "brightness": 9, "transition": 3, "flash": "long",
        "effect": "colorloop", "color_temp_kelvin": 2700,
    });
    house.call("light", "turn_on", much).await?;
    let off = json!({ "entity_id": "light.plug", "transition": 3 });
    house.call("light", "turn_off", off).await?;
    assert_eq!(told(&house), [(6, 1, vec![]), (6, 0, vec![])]);
    house.stop().await?;
    Ok(())
}

#[tokio::test]
async fn a_plug_is_a_switch() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::plug(PLUG)]).await?;
    let plug = "switch.plug";
    house.until_it_is(plug, "off").await?;
    house
        .call("switch", "toggle", json!({ "entity_id": plug }))
        .await?;
    house.until_it_is(plug, "on").await?;
    // By hand at the plug.
    house.act(PLUG, |device| device.set(1, 6, 0, &[0]));
    house.until_it_is(plug, "off").await?;

    house.stick.with(|world| world.device(PLUG).listens = false);
    let refused = house
        .call("switch", "turn_on", json!({ "entity_id": plug }))
        .await;
    let error = refused.err().ok_or("it obeys without power")?.to_string();
    assert!(error.contains("does not answer"), "{error}");
    house.until_it_is(plug, "unavailable").await?;

    // It was on when the stick was pulled out, and somebody has switched it off
    // by hand meanwhile. That it was on is not said again: a rule could take
    // that for news.
    house.stick.with(|world| world.rejoin(PLUG));
    house.until_it_is(plug, "off").await?;
    house
        .call("switch", "turn_on", json!({ "entity_id": plug }))
        .await?;
    house.until_it_is(plug, "on").await?;
    house.stick.with(|world| world.plugged = false);
    house.until_it_is(plug, "unavailable").await?;
    let (sender, mut states) = tokio::sync::mpsc::unbounded_channel();
    let listener = move |event: &cave_home_hub::Event| {
        let state = event.data["new_state"]["state"].as_str().map(str::to_owned);
        // The test may be over.
        let _ = sender.send(state);
    };
    let _listening = house
        .home
        .bus()
        .async_listen_dyn("state_changed", std::sync::Arc::new(listener));
    house.stick.with(|world| {
        if let Some((_, state)) = world.device(PLUG).attributes.get_mut(&(1, 6, 0)) {
            *state = vec![0];
        }
        world.plugged = true;
    });
    house.until_it_is(plug, "off").await?;
    let mut said = Vec::new();
    while let Ok(state) = states.try_recv() {
        said.extend(state);
    }
    assert_eq!(said, ["unknown", "off"]);
    house.stop().await?;
    Ok(())
}

/// The home starts, and the stick takes a moment. The lock was away before that and
/// does not go away: a rule that says so when it does is quiet.
#[tokio::test]
async fn a_lock_does_not_go_away_with_a_start() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::lock(DOOR, false)]).await?;
    house.until_it_is("lock.lock", "locked").await?;
    let stick = house.stop().await?;

    let home = Home::start(HomeConfig {
        data_dir: scratch.path().to_owned(),
    })?;
    let (sender, mut states) = tokio::sync::mpsc::unbounded_channel();
    let listener = move |event: &cave_home_hub::Event| {
        let state = event.data["new_state"]["state"].as_str().map(str::to_owned);
        // The test may be over.
        let _ = sender.send(state);
    };
    let _listening = home
        .bus()
        .async_listen_dyn("state_changed", std::sync::Arc::new(listener));
    let mesh = Mesh::start(config(&stick, &scratch))?;
    let zigbee = Zigbee::start(home.clone(), mesh.clone());
    is_so("it is locked", || {
        home.states().is_state("lock.lock", "locked")
    })
    .await?;
    let mut said = Vec::new();
    while let Ok(state) = states.try_recv() {
        said.extend(state);
    }
    assert_eq!(said, ["unavailable", "unknown", "locked"]);
    let house = House {
        stick,
        mesh,
        home,
        zigbee,
    };
    house.stop().await?;
    Ok(())
}

/// It has no reporting, so it is asked after each command.
#[tokio::test]
async fn a_plug_that_does_not_report_is_asked() -> TestResult {
    let scratch = Scratch::new()?;
    let plug = Device {
        reports: false,
        ..Device::plug(PLUG)
    };
    let house = House::new(&scratch, vec![plug]).await?;
    house.until_it_is("switch.plug", "off").await?;
    house
        .call("switch", "turn_on", json!({ "entity_id": "switch.plug" }))
        .await?;
    house.until_it_is("switch.plug", "on").await?;
    house.stop().await?;
    Ok(())
}

/// The name of a thing, and whether it can be reached.
fn is_known(house: &House, entity: &str) -> Option<(String, bool)> {
    let state = house.state(entity)?;
    Some((state.name(), state.state != "unavailable"))
}

/// That a device is not in the list does not say that it is gone: the list can
/// be lost, or be an older copy that somebody has put back.
#[tokio::test]
async fn things_wait_for_their_device_with_their_names() -> TestResult {
    let scratch = Scratch::new()?;
    let list = scratch.path().join(DEVICES_FILE);
    let house = House::new(&scratch, vec![Device::plug(PLUG)]).await?;
    house.until_it_is("switch.plug", "off").await?;
    let stick = house.stop().await?;
    let older = std::fs::read(&list)?;

    let house = House::with(stick, &scratch, vec![Device::lamp(LAMP)]).await?;
    let lamp = "light.colour_lamp";
    house.until_it_is(lamp, "off").await?;
    for (entity, name) in [("switch.plug", "Kettle"), (lamp, "Reading lamp")] {
        house.home.entities().rename(entity, Some(name))?;
    }
    let mut stick = house.stop().await?;

    std::fs::write(&list, older)?;
    // Also when it is started twice before the lamp says something.
    for _ in 0..2 {
        let house = House::with(stick, &scratch, Vec::new()).await?;
        house.until_it_is("switch.plug", "off").await?;
        let known = is_known(&house, lamp);
        assert_eq!(known, Some(("Reading lamp".to_owned(), false)));
        stick = house.stop().await?;
    }
    std::fs::remove_file(&list)?;
    let house = House::with(stick, &scratch, Vec::new()).await?;
    house.act(PLUG, |device| device.set(1, 6, 0, &[1]));
    house.act(LAMP, |device| device.set(11, 6, 0, &[1]));
    house.until_it_is("switch.plug", "on").await?;
    house.until_it_is(lamp, "on").await?;
    let named = |entity| is_known(&house, entity).map(|(name, _)| name);
    assert_eq!(named("switch.plug").as_deref(), Some("Kettle"));
    assert_eq!(named(lamp).as_deref(), Some("Reading lamp"));
    house.stop().await?;
    Ok(())
}

/// A device that somebody has removed takes its things with it, also if the home
/// was not there when it happened.
#[tokio::test]
async fn the_things_of_a_removed_device_go() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::plug(PLUG), Device::lamp(LAMP)]).await?;
    house.until_it_is("switch.plug", "off").await?;
    let stick = house.stop().await?;
    let mesh = start(&stick, &scratch).await?;
    let home = Home::start(HomeConfig {
        data_dir: scratch.path().to_owned(),
    })?;
    assert_eq!(device_of(&home, "switch.plug"), Some(Eui64(PLUG)));
    assert_eq!(device_of(&home, "switch.none"), None);
    let of_the_lamp = things_of(&home, Eui64(LAMP));
    let of_the_lamp: Vec<_> = of_the_lamp.iter().filter_map(OwnEntity::id).collect();
    assert_eq!(of_the_lamp, ["light.colour_lamp"]);
    home.stop().await?;
    mesh.remove(Eui64(PLUG)).await?;
    mesh.stop().await?;
    let house = House::with(stick, &scratch, Vec::new()).await?;
    is_so("it is gone", || house.state("switch.plug").is_none()).await?;
    house.until_it_is("light.colour_lamp", "off").await?;

    // It is added again, and stays.
    let plug = house.stick.with(|world| {
        world.device(PLUG).reset();
        world.device(PLUG).clone()
    });
    add(&house.stick, &house.mesh, vec![plug]).await?;
    house.until_it_is("switch.plug", "off").await?;
    let stick = house.stop().await?;
    let house = House::with(stick, &scratch, Vec::new()).await?;
    house.until_it_is("switch.plug", "off").await?;
    house.stop().await?;
    Ok(())
}

/// The devices of the old network are added to the new one again, with the names
/// and the rooms they had. What is not, goes after 30 days.
#[tokio::test]
async fn a_new_network_keeps_the_things_of_the_old_one_for_a_while() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::plug(PLUG), Device::lamp(LAMP)]).await?;
    house.until_it_is("switch.plug", "off").await?;
    let lamp = "light.colour_lamp";
    house.until_it_is(lamp, "off").await?;
    house
        .home
        .entities()
        .rename("switch.plug", Some("Kettle"))?;
    let stick = house.stop().await?;

    std::fs::remove_file(scratch.path().join(NETWORK_FILE))?;
    stick.with(|world| world.plugged = false);
    let mesh = Mesh::start(config(&stick, &scratch))?;
    waiting(&mesh).await?;
    let home = Home::start(HomeConfig {
        data_dir: scratch.path().to_owned(),
    })?;
    let zigbee = Zigbee::start(home.clone(), mesh.clone());
    let house = House {
        stick,
        mesh,
        home,
        zigbee,
    };
    house.stick.with(|world| world.plugged = true);
    is_so("it waits for somebody", || {
        matches!(&*house.mesh.status().borrow(), MeshStatus::Waiting(why) if why.contains("missing"))
    })
    .await?;
    house.mesh.begin_anew().await?;
    assert_eq!(house.mesh.devices(), []);
    let kettle = |is_there| Some(("Kettle".to_owned(), is_there));
    assert_eq!(is_known(&house, "switch.plug"), kettle(false));
    let plug = house.stick.with(|world| {
        world.device(PLUG).reset();
        world.device(PLUG).clone()
    });
    add(&house.stick, &house.mesh, vec![plug]).await?;
    house.until_it_is("switch.plug", "off").await?;
    assert_eq!(is_known(&house, "switch.plug"), kettle(true));
    let mut stick = house.stop().await?;

    // When the lamp was lost, in seconds since 1970.
    let list = scratch.path().join(DEVICES_FILE);
    let text = std::fs::read_to_string(&list)?;
    let mut kept: Value = serde_json::from_str(&text)?;
    let now = kept["gone"][Eui64(LAMP).to_string()]
        .as_u64()
        .ok_or("nothing is noted")?;
    let day = 24 * 3600;
    // Before 2026 is a clock that had not been set.
    for (since, stays) in [(now - 29 * day, true), (7, true), (now - 31 * day, false)] {
        kept["gone"][Eui64(LAMP).to_string()] = json!(since);
        std::fs::write(&list, kept.to_string())?;
        let house = House::with(stick, &scratch, Vec::new()).await?;
        if stays {
            house.until_it_is("switch.plug", "off").await?;
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            assert!(house.state(lamp).is_some(), "{since}");
        } else {
            is_so("it is gone", || house.state(lamp).is_none()).await?;
        }
        stick = house.stop().await?;
    }
    Ok(())
}

/// Its entity comes when everything about it is known. It has said "open"
/// before that, and sleeps after the last question.
#[tokio::test]
async fn what_a_sensor_tells_while_it_is_set_up_counts() -> TestResult {
    let scratch = Scratch::new()?;
    let mut sensor = Device::zone(SENSOR, 0x0015);
    // It has something else besides, which is asked for after its zone.
    let mut other = sensor.endpoints[0].clone();
    (other.id, other.kind, other.inputs) = (2, 0x0302, vec![0, 0x402]);
    sensor.endpoints.push(other);
    let house = House::new(&scratch, Vec::new()).await?;
    let time = std::time::Duration::from_secs(100);
    house.mesh.permit_join(time).await?;
    assert!(house.stick.with(|world| world.join(sensor)));
    // From the moment it has its number until it is asked about the other part.
    is_so("it has its number", || {
        house
            .stick
            .with(|world| world.device(SENSOR).zone.is_some())
    })
    .await?;
    house.stick.with(|world| {
        world.act(SENSOR, |device| device.alarm(1));
        // Nobody can ask it for its state any more.
        world.device(SENSOR).ignores.push(0);
    });
    is_so("it is there", || {
        house
            .home
            .states()
            .all(None)
            .iter()
            .any(|state| state.entity_id.starts_with("binary_sensor.") && state.state == "on")
    })
    .await?;
    house.stop().await?;
    Ok(())
}

/// Somebody has removed the plug from the home, and its id belongs to a thing of
/// another family now. What the plug says is nothing to that one.
#[tokio::test]
async fn a_removed_entity_speaks_for_nobody_else() -> TestResult {
    let scratch = Scratch::new()?;
    let devices = vec![
        Device::plug(PLUG),
        Device::lamp(LAMP),
        Device::climate(CLIMATE),
    ];
    let house = House::new(&scratch, devices).await?;
    house.until_it_is("switch.plug", "off").await?;
    house
        .until_it_is("sensor.climate_illuminance", "100")
        .await?;
    house.home.remove_entity("switch.plug")?;
    house.home.remove_entity("sensor.climate_temperature")?;
    let other = house.home.add(
        NewEntity {
            platform: "example".to_owned(),
            unique_id: "1".to_owned(),
            domain: "switch".to_owned(),
            name: "Plug".to_owned(),
            device: None,
        },
        None,
    )?;
    assert_eq!(other.id().as_deref(), Some("switch.plug"));
    other.report("off", cave_home_hub::Attributes::new())?;
    house.act(PLUG, |device| device.set(1, 6, 0, &[1]));
    house.stick.with(|world| world.leave(PLUG));
    // And the others go on.
    let on = json!({ "entity_id": "light.colour_lamp" });
    house.call("light", "turn_on", on).await?;
    house.until_it_is("light.colour_lamp", "on").await?;
    house.until_it_is("switch.plug", "off").await?;
    house.mesh.remove(Eui64(PLUG)).await?;
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    house.until_it_is("switch.plug", "off").await?;
    let home = house.home.clone();
    house.zigbee.stop().await;
    assert!(home.states().is_state("switch.plug", "off"));
    // Neither the other things of the same device nor those of others are
    // forgotten because of that.
    for other in ["light.colour_lamp", "sensor.climate_illuminance"] {
        assert!(home.states().is_state(other, "unavailable"), "{other}");
    }
    house.mesh.stop().await?;
    home.stop().await?;
    Ok(())
}

#[tokio::test]
async fn sensors_tell_how_it_is_in_a_room() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::climate(CLIMATE)]).await?;
    for (entity, state, unit, class) in [
        ("sensor.climate_temperature", "21.5", "°C", "temperature"),
        ("sensor.climate_humidity", "45.6", "%", "humidity"),
        ("sensor.climate_illuminance", "100", "lx", "illuminance"),
        ("sensor.climate_battery", "90", "%", "battery"),
    ] {
        let found = house.until_it_is(entity, state).await?;
        assert_eq!(found.attributes["unit_of_measurement"], json!(unit));
        assert_eq!(found.attributes["device_class"], json!(class));
    }
    // All of them belong to one device.
    assert_eq!(house.home.devices().list().len(), 1);

    let set = |attribute: u16, bytes: [u8; 2]| {
        house.act(CLIMATE, |device| device.set(1, attribute, 0, &bytes));
    };
    set(0x402, (-505_i16).to_le_bytes());
    house
        .until_it_is("sensor.climate_temperature", "-5.05")
        .await?;
    // The value that says that there is none.
    set(0x402, 0x8000_u16.to_le_bytes());
    house
        .until_it_is("sensor.climate_temperature", "unknown")
        .await?;
    set(0x400, 0_u16.to_le_bytes());
    // Too dark to be measured.
    house.until_it_is("sensor.climate_illuminance", "0").await?;
    house.act(CLIMATE, |device| device.set(1, 1, 0x21, &[0xff]));
    house
        .until_it_is("sensor.climate_battery", "unknown")
        .await?;
    house.stop().await?;
    Ok(())
}

/// It sleeps when the stick is back. How warm it was says nothing about now,
/// but a battery is as it was.
#[tokio::test]
async fn a_battery_is_known_while_its_device_sleeps() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::climate(CLIMATE)]).await?;
    let battery = "sensor.climate_battery";
    house.until_it_is(battery, "90").await?;
    house
        .until_it_is("sensor.climate_temperature", "21.5")
        .await?;
    house.stick.with(|world| {
        world.device(CLIMATE).listens = false;
        world.plugged = false;
    });
    house.until_it_is(battery, "unavailable").await?;
    house.stick.with(|world| world.plugged = true);
    house.until_it_is(battery, "90").await?;
    house
        .until_it_is("sensor.climate_temperature", "unknown")
        .await?;
    house.stop().await?;
    Ok(())
}

#[tokio::test]
async fn sensors_tell_that_something_has_happened() -> TestResult {
    for (kind, class) in [
        (0x0015, "opening"),
        (0x000d, "motion"),
        (0x0028, "smoke"),
        (0x002a, "moisture"),
        (0x002b, "carbon_monoxide"),
    ] {
        let scratch = Scratch::new()?;
        let house = House::new(&scratch, vec![Device::zone(SENSOR, kind)]).await?;
        let sensor = "binary_sensor.sensor";
        let state = house.until_it_is(sensor, "off").await?;
        assert_eq!(state.attributes["device_class"], json!(class));
        house.act(SENSOR, |device| device.alarm(0x0001));
        let state = house.until_it_is(sensor, "on").await?;
        assert_eq!(state.attributes["battery_low"], json!(false));
        // Closed again, and the battery is nearly empty.
        house.act(SENSOR, |device| device.alarm(0x0008));
        let state = house.until_it_is(sensor, "off").await?;
        assert_eq!(state.attributes["battery_low"], json!(true));
        house.stop().await?;
    }
    Ok(())
}

/// Some do not take the number they are given, and ask for one.
#[tokio::test]
async fn a_sensor_that_asks_for_its_number_gets_the_same() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::zone(SENSOR, 0x0015)]).await?;
    let number = house.stick.with(|world| world.device(SENSOR).zone.take());
    assert!(number.is_some());
    house.act(SENSOR, Device::ask_for_zone);
    is_so("it has its number", || {
        house.stick.with(|world| world.device(SENSOR).zone) == number
    })
    .await?;
    house.stop().await?;
    Ok(())
}

#[tokio::test]
async fn somebody_is_in_the_room() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::occupancy(ROOM)]).await?;
    let room = "binary_sensor.occupancy";
    let state = house.until_it_is(room, "off").await?;
    assert_eq!(state.attributes["device_class"], json!("occupancy"));
    house.act(ROOM, |device| device.set(2, 0x406, 0, &[1]));
    house.until_it_is(room, "on").await?;
    house.act(ROOM, |device| device.set(2, 0x406, 0, &[0]));
    house.until_it_is(room, "off").await?;
    house.stop().await?;
    Ok(())
}

/// As a person writes it into `automations.yaml`.
const RULES: &str = r"
- id: hall
  alias: The button in the hall
  triggers:
    - trigger: event
      event_type: zigbee_event
      event_data:
        entity_id: event.button
        event_type: toggle
  actions:
    - action: light.toggle
      target:
        entity_id: light.colour_lamp
- id: dimmer
  alias: The button in the hall, held down
  triggers:
    - trigger: event
      event_type: zigbee_event
      event_data:
        entity_id: event.button
        event_type: move_down
  actions:
    - action: light.turn_on
      target:
        entity_id: light.colour_lamp
      data:
        brightness: 10
";

/// Milestone M2 (ROADMAP.md): devices pair, report, and are controllable via
/// the automation engine.
#[tokio::test]
async fn a_button_switches_a_lamp_by_a_rule() -> TestResult {
    let scratch = Scratch::new()?;
    let devices = vec![Device::lamp(LAMP), Device::button(BUTTON)];
    let house = House::new(&scratch, devices).await?;
    let read = rules::from_text(RULES).map_err(|problems| format!("{problems:?}"))?;
    for rule in read.rules {
        house.home.automations().add(rule.config)?;
    }
    let lamp = "light.colour_lamp";
    house.until_it_is(lamp, "off").await?;
    let before = house.until_it_is("event.button", "unknown").await?;
    assert_eq!(before.name(), "Button");
    house
        .until_it_has("event.button", "event_type", &Value::Null)
        .await?;
    house
        .until_it_has("event.button", "device_class", &json!("button"))
        .await?;

    house.act(BUTTON, |device| device.press(6, 2, &[]));
    house.until_it_is(lamp, "on").await?;
    let pressed = house.state("event.button").ok_or("no button")?;
    assert_eq!(pressed.attributes["event_type"], json!("toggle"));
    // The time it was pressed, as Home Assistant has it.
    assert!(pressed.state.ends_with("+00:00"), "{}", pressed.state);

    house.act(BUTTON, |device| device.press(8, 5, &[1, 50]));
    house.until_it_has(lamp, "brightness", &json!(10)).await?;

    // The same message once more: it was repeated on the way.
    house.act(BUTTON, |device| {
        let mut said = device.press(6, 2, &[]);
        said.extend(said.clone());
        said
    });
    house.until_it_is(lamp, "off").await?;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let commands = house
        .stick
        .with(|world| world.device(LAMP).commands.clone());
    assert_eq!(commands.len(), 3, "{commands:?}");
    house.stop().await?;
    Ok(())
}

/// Its battery is heard of for the first time long after that.
#[tokio::test]
async fn when_a_button_was_pressed_stays() -> TestResult {
    let scratch = Scratch::new()?;
    let mut button = Device::button(BUTTON);
    let battery = button.attributes.remove(&(1, 1, 0x21)).ok_or("none")?;
    let house = House::new(&scratch, vec![button]).await?;
    house.until_it_is("event.button", "unknown").await?;
    assert!(house.state("sensor.button_battery").is_none());
    house.act(BUTTON, |device| device.press(6, 1, &[]));
    house
        .until_it_has("event.button", "event_type", &json!("on"))
        .await?;
    let pressed = house.state("event.button").map(|state| state.state);
    house.act(BUTTON, |device| {
        device.attributes.insert((1, 1, 0x21), battery);
        device.report(1, 1, 0x21)
    });
    house.until_it_is("sensor.button_battery", "90").await?;
    assert_eq!(
        house.state("event.button").map(|state| state.state),
        pressed
    );
    house.stop().await?;
    Ok(())
}

#[tokio::test]
async fn every_way_to_press_a_button_has_a_name() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::button(BUTTON)]).await?;
    house.until_it_is("event.button", "unknown").await?;
    for (cluster, command, payload, name) in [
        (6, 0, &[][..], "off"),
        (6, 1, &[], "on"),
        (6, 2, &[], "toggle"),
        (8, 1, &[0, 50], "move_up"),
        (8, 5, &[1, 50], "move_down"),
        (8, 2, &[0, 43, 5, 0], "step_up"),
        (8, 6, &[1, 43, 5, 0], "step_down"),
        (8, 3, &[], "stop"),
        (8, 7, &[], "stop"),
    ] {
        house.act(BUTTON, |device| device.press(cluster, command, payload));
        house
            .until_it_has("event.button", "event_type", &json!(name))
            .await?;
    }
    let state = house.state("event.button").ok_or("no button")?;
    let types = state.attributes["event_types"].as_array().map(Vec::len);
    assert!(types.is_some_and(|count| count >= 8));
    house.stop().await?;
    Ok(())
}

#[tokio::test]
async fn names_and_ids_stay_and_what_cannot_be_reached_says_so() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::lamp(LAMP), Device::plug(PLUG)]).await?;
    let lamp = "light.colour_lamp";
    house.until_it_is(lamp, "off").await?;
    house.home.entities().rename(lamp, Some("Reading lamp"))?;
    house.stick.with(|world| world.plugged = false);
    waiting(&house.mesh).await?;
    house.until_it_is(lamp, "unavailable").await?;
    house.until_it_is("switch.plug", "unavailable").await?;
    house.stick.with(|world| world.plugged = true);
    house.until_it_is(lamp, "off").await?;
    house.until_it_is("switch.plug", "off").await?;
    let stick = house.stop().await?;

    let house = House::with(stick, &scratch, Vec::new()).await?;
    let state = house.until_it_is(lamp, "off").await?;
    assert_eq!(state.name(), "Reading lamp");
    assert_eq!(house.home.entities().list().len(), 2);

    // Removed for good, in the network and in the home.
    house.mesh.remove(Eui64(PLUG)).await?;
    is_so("the plug is gone", || house.state("switch.plug").is_none()).await?;
    assert_eq!(house.home.devices().list().len(), 1);
    house.stop().await?;
    Ok(())
}

/// The home can go first.
#[tokio::test]
async fn a_home_that_has_stopped_is_left_alone() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::plug(PLUG)]).await?;
    house.until_it_is("switch.plug", "off").await?;
    house.home.stop().await?;
    house.act(PLUG, |device| device.set(1, 6, 0, &[1]));
    house.zigbee.stop().await;
    house.mesh.stop().await?;
    Ok(())
}

const BLIND: u64 = 0x0200_0000_0000_00c1;

/// 0 is closed in the home, and open for the blind.
#[tokio::test]
async fn a_blind_goes_where_it_shall() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::blind(BLIND, 0x08, 0x1b)]).await?;
    let blind = "cover.blind";
    let state = house.until_it_is(blind, "open").await?;
    assert_eq!(state.attributes["device_class"], json!("blind"));
    assert_eq!(state.attributes["supported_features"], json!(255));
    assert_eq!(state.attributes["current_position"], json!(100));
    assert_eq!(state.attributes["current_tilt_position"], json!(100));
    assert_eq!(state.attributes["open_tilt_position"], json!(100));
    assert_eq!(state.attributes["closed_tilt_positions"], json!([0]));
    let of = json!({ "entity_id": blind });
    house.call("cover", "close_cover", of.clone()).await?;
    let state = house.until_it_is(blind, "closed").await?;
    assert_eq!(state.attributes["current_position"], json!(0));
    let to = json!({ "entity_id": blind, "position": 30 });
    house.call("cover", "set_cover_position", to).await?;
    house
        .until_it_has(blind, "current_position", &json!(30))
        .await?;
    house.until_it_is(blind, "open").await?;
    let to = json!({ "entity_id": blind, "tilt_position": 80 });
    house.call("cover", "set_cover_tilt_position", to).await?;
    house
        .until_it_has(blind, "current_tilt_position", &json!(80))
        .await?;
    house.call("cover", "open_cover_tilt", of.clone()).await?;
    house
        .until_it_has(blind, "current_tilt_position", &json!(100))
        .await?;
    // The slats alone: the blind itself stays.
    house
        .until_it_has(blind, "current_position", &json!(30))
        .await?;
    house.call("cover", "stop_cover", of).await?;
    let commands = house
        .stick
        .with(|world| world.device(BLIND).commands.clone());
    let commands: Vec<_> = commands
        .iter()
        .filter(|(cluster, _, _)| *cluster == 0x102)
        .map(|(_, command, payload)| (*command, payload.clone()))
        .collect();
    let expected = [
        (1, vec![]),
        (5, vec![70]),
        (8, vec![20]),
        (8, vec![0]),
        (2, vec![]),
    ];
    assert_eq!(commands, expected);
    house.stop().await?;
    Ok(())
}

/// Some do not know where they are, and some have only slats.
#[tokio::test]
async fn a_blind_can_do_no_more_than_it_says() -> TestResult {
    const SLATS: u64 = BLIND + 1;
    let scratch = Scratch::new()?;
    let simple = Device::blind(BLIND, 0x04, 0x03);
    let house = House::new(&scratch, vec![simple, Device::blind(SLATS, 0x07, 0x13)]).await?;
    let (curtain, slats) = ("cover.blind", "cover.blind_2");
    house
        .until_it_has(curtain, "supported_features", &json!(11))
        .await?;
    let state = house.until_it_is(curtain, "unknown").await?;
    assert_eq!(state.attributes["device_class"], json!("curtain"));
    house
        .call("cover", "open_cover", json!({ "entity_id": curtain }))
        .await?;
    let state = house.until_it_is(slats, "open").await?;
    assert_eq!(state.attributes["supported_features"], json!(240));
    house
        .call("cover", "close_cover_tilt", json!({ "entity_id": slats }))
        .await?;
    house.until_it_is(slats, "closed").await?;
    house.stop().await?;
    Ok(())
}

const VALVE: u64 = 0x0200_0000_0000_00d1;

#[tokio::test]
async fn a_radiator_is_as_warm_as_somebody_wants() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::radiator(VALVE)]).await?;
    let radiator = "climate.radiator";
    let state = house.until_it_is(radiator, "heat").await?;
    for (name, expected) in [
        ("hvac_modes", json!(["off", "heat"])),
        ("current_temperature", json!(19.5)),
        ("temperature", json!(20.0)),
        ("temperature_unit", json!("°C")),
        ("min_temp", json!(5.0)),
        ("max_temp", json!(30.0)),
        ("supported_features", json!(385)),
    ] {
        assert_eq!(state.attributes.get(name), Some(&expected), "{name}");
    }
    let to = json!({ "entity_id": radiator, "temperature": 21.5 });
    house.call("climate", "set_temperature", to).await?;
    house
        .until_it_has(radiator, "temperature", &json!(21.5))
        .await?;
    house
        .call("climate", "turn_off", json!({ "entity_id": radiator }))
        .await?;
    house.until_it_is(radiator, "off").await?;
    let to = json!({ "entity_id": radiator, "temperature": 18, "hvac_mode": "heat" });
    house.call("climate", "set_temperature", to).await?;
    house.until_it_is(radiator, "heat").await?;
    house
        .until_it_has(radiator, "temperature", &json!(18.0))
        .await?;
    // Somebody turns its wheel.
    house.act(VALVE, |valve| {
        valve.set(1, 0x201, 0x12, &2300_i16.to_le_bytes())
    });
    house
        .until_it_has(radiator, "temperature", &json!(23.0))
        .await?;
    house.until_it_is("sensor.radiator_battery", "90").await?;
    // The valve has its own mind about what is too warm.
    let warm = vec![(0x12, AttributeValue::Int16(3100))];
    let refused = house.mesh.write(Eui64(VALVE), 1, 0x201, warm).await;
    assert!(matches!(refused, Err(MeshError::Refused)), "{refused:?}");
    house.stop().await?;
    Ok(())
}

#[tokio::test]
async fn an_air_conditioner_has_two_temperatures() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::air_conditioner(VALVE)]).await?;
    let cooler = "climate.air_conditioner";
    let state = house.until_it_is(cooler, "heat").await?;
    assert_eq!(
        state.attributes["hvac_modes"],
        json!(["off", "heat", "cool", "heat_cool"])
    );
    assert_eq!(state.attributes["supported_features"], json!(387));
    assert_eq!(state.attributes["temperature"], json!(20.0));
    assert_eq!(state.attributes["hvac_action"], json!("idle"));
    let to = json!({ "entity_id": cooler, "hvac_mode": "cool" });
    house.call("climate", "set_hvac_mode", to).await?;
    let state = house.until_it_is(cooler, "cool").await?;
    assert_eq!(state.attributes["temperature"], json!(26.0));
    assert_eq!(state.attributes["min_temp"], json!(16.0));
    // Of the one that counts now.
    let to = json!({ "entity_id": cooler, "temperature": 24 });
    house.call("climate", "set_temperature", to).await?;
    house
        .until_it_has(cooler, "temperature", &json!(24.0))
        .await?;
    let to = json!({ "entity_id": cooler, "hvac_mode": "heat_cool",
        "target_temp_low": 19, "target_temp_high": 25 });
    house.call("climate", "set_temperature", to).await?;
    house.until_it_is(cooler, "heat_cool").await?;
    house
        .until_it_has(cooler, "target_temp_low", &json!(19.0))
        .await?;
    house
        .until_it_has(cooler, "target_temp_high", &json!(25.0))
        .await?;
    house
        .until_it_has(cooler, "temperature", &Value::Null)
        .await?;
    house.act(VALVE, |device| device.set(1, 0x201, 0x29, &[2, 0]));
    house
        .until_it_has(cooler, "hvac_action", &json!("cooling"))
        .await?;
    house.stop().await?;
    Ok(())
}

const DOOR: u64 = 0x0200_0000_0000_00e1;

#[tokio::test]
async fn a_lock_obeys_whoever_knows_its_code() -> TestResult {
    let scratch = Scratch::new()?;
    let locks = vec![Device::lock(DOOR, true), Device::lock(DOOR + 1, false)];
    let house = House::new(&scratch, locks).await?;
    let (careful, simple) = ("lock.lock", "lock.lock_2");
    let state = house.until_it_is(careful, "locked").await?;
    assert!(state.attributes.contains_key("code_format"));
    let unlock = |entity: &str, code: Option<&str>| {
        let mut data = json!({ "entity_id": entity });
        if let Some(code) = code {
            data["code"] = json!(code);
        }
        house.call("lock", "unlock", data)
    };
    // The home itself asks for one.
    assert!(unlock(careful, None).await.is_err());
    assert_eq!(
        house.stick.with(|world| world.device(DOOR).commands.len()),
        0
    );
    // Whether it is right only the lock knows, and it says so.
    let refused = unlock(careful, Some("1111")).await;
    let refused = refused.err().map(|error| error.to_string());
    let why = refused.unwrap_or_default();
    assert!(
        why.contains("the device has not done it: look whether"),
        "{why}"
    );
    let state = house.state(careful).map(|state| state.state);
    assert_eq!(state.as_deref(), Some("locked"));
    unlock(careful, Some("2468")).await?;
    house.until_it_is(careful, "unlocked").await?;

    let state = house.until_it_is(simple, "locked").await?;
    assert_eq!(state.attributes.get("code_format"), None);
    unlock(simple, None).await?;
    house.until_it_is(simple, "unlocked").await?;
    house
        .call("lock", "lock", json!({ "entity_id": simple }))
        .await?;
    house.until_it_is(simple, "locked").await?;
    // Somebody comes in with a key.
    house.act(DOOR + 1, |lock| lock.set(1, 0x101, 0, &[2]));
    house.until_it_is(simple, "unlocked").await?;
    house.act(DOOR + 1, |lock| lock.set(1, 0x101, 0, &[1]));
    house.until_it_is(simple, "locked").await?;
    // The bolt is stuck half way: nobody may take that for locked.
    house.act(DOOR + 1, |lock| lock.set(1, 0x101, 0, &[0]));
    house.until_it_is(simple, "unlocked").await?;
    house.stop().await?;
    Ok(())
}

/// A house with a lock at its door that behaves like `bolt`, and does not report.
async fn with_a_lock(scratch: &Scratch, bolt: Bolt) -> Result<House, TestError> {
    let lock = Device {
        bolt,
        reports: false,
        ..Device::lock(DOOR, false)
    };
    let house = House::new(scratch, vec![lock]).await?;
    house.until_it_is("lock.lock", "locked").await?;
    Ok(house)
}

/// Its motor takes a while. Until the lock says that it is there, nobody else does.
#[tokio::test]
async fn a_lock_is_on_its_way_until_it_says_that_it_is_there() -> TestResult {
    let scratch = Scratch::new()?;
    let bolt = Bolt {
        takes: std::time::Duration::from_millis(150),
        ..Bolt::default()
    };
    let house = with_a_lock(&scratch, bolt).await?;
    let door = json!({ "entity_id": "lock.lock" });
    let mut seen = Vec::new();
    for (service, way, end) in [
        ("unlock", "unlocking", "unlocked"),
        ("lock", "locking", "locked"),
    ] {
        house.call("lock", service, door.clone()).await?;
        is_so(end, || {
            let state = house.state("lock.lock").map(|state| state.state);
            if seen.last() != state.as_ref() {
                seen.extend(state.clone());
            }
            state.as_deref() == Some(end)
        })
        .await?;
        assert_eq!(seen, [way, end]);
        seen.clear();
    }
    house.stop().await?;
    Ok(())
}

/// It says that it obeys, and is not locked. After a while the home says what is.
#[tokio::test]
async fn a_bolt_that_is_stuck_is_not_locked() -> TestResult {
    let scratch = Scratch::new()?;
    let house = with_a_lock(&scratch, Bolt::default()).await?;
    house.act(DOOR, |lock| {
        lock.bolt.is_stuck = true;
        lock.set(1, 0x101, 0, &[2])
    });
    let door = json!({ "entity_id": "lock.lock" });
    house.call("lock", "lock", door).await?;
    house.until_it_is("lock.lock", "unlocked").await?;
    let asked = house.stick.with(|world| world.device(DOOR).asked);
    // It does not report, so it is asked now and then, and somebody has a key.
    house.stick.with(|world| {
        let lock = world.device(DOOR);
        lock.attributes.insert((1, 0x101, 0), (0x30, vec![1]));
    });
    house.until_it_is("lock.lock", "locked").await?;
    assert!(house.stick.with(|world| world.device(DOOR).asked) > asked);
    house.stop().await?;
    Ok(())
}

/// A lock that does not say how it is after an order, or at all, is neither locked
/// nor unlocked for the home.
#[tokio::test]
async fn a_lock_that_says_nothing_is_unknown() -> TestResult {
    let scratch = Scratch::new()?;
    let mut bolt = Bolt::default();
    let house = with_a_lock(&scratch, bolt.clone()).await?;
    // It obeys, says so, and no longer answers what it is asked.
    house.act(DOOR, |lock| {
        lock.ignores = vec![0x00];
        Vec::new()
    });
    let door = json!({ "entity_id": "lock.lock" });
    house.call("lock", "unlock", door.clone()).await?;
    let state = house.state("lock.lock").map(|state| state.state);
    assert_eq!(state.as_deref(), Some("unlocking"));
    // Not even for a moment what it was before.
    let then = until("it is over", || {
        let state = house.state("lock.lock").map(|state| state.state);
        state.filter(|state| state != "unlocking")
    });
    assert_eq!(then.await?, "unknown");

    // It is itself again, but for its answer to an order.
    bolt.is_mute = true;
    house.act(DOOR, |lock| {
        lock.ignores.clear();
        lock.bolt = bolt;
        Vec::new()
    });
    house.until_it_is("lock.lock", "unlocked").await?;
    let orders = || {
        let commands = house
            .stick
            .with(|world| world.device(DOOR).commands.clone());
        commands
            .iter()
            .filter(|(cluster, ..)| *cluster == 0x101)
            .count()
    };
    let before = orders();
    assert!(house.call("lock", "lock", door).await.is_err());
    // It has the order. Told twice it could undo what somebody does meanwhile.
    assert_eq!(orders(), before + 1);
    house.until_it_is("lock.lock", "locked").await?;

    // And it is not asked for ever without a word.
    house.act(DOOR, |lock| {
        lock.ignores = vec![0x00];
        Vec::new()
    });
    house.until_it_is("lock.lock", "unknown").await?;
    house.stop().await?;
    Ok(())
}

/// It reports, and is out of reach for a moment after an order. Nobody waits an hour
/// for its next report.
#[tokio::test]
async fn a_lock_that_was_silent_is_asked_again_soon() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::lock(DOOR, false)]).await?;
    house.until_it_is("lock.lock", "locked").await?;
    house.act(DOOR, |lock| {
        lock.ignores = vec![0x00];
        lock.bolt.takes = std::time::Duration::from_millis(1);
        Vec::new()
    });
    let door = json!({ "entity_id": "lock.lock" });
    house.call("lock", "unlock", door).await?;
    house.until_it_is("lock.lock", "unknown").await?;
    house.act(DOOR, |lock| {
        lock.ignores.clear();
        Vec::new()
    });
    house.until_it_is("lock.lock", "unlocked").await?;
    house.stop().await?;
    Ok(())
}

/// Somebody opens the door, and while the bolt moves somebody else wants to lock it
/// with a wrong code. The lock refuses that one alone.
#[tokio::test]
async fn an_order_that_is_refused_changes_nothing() -> TestResult {
    let scratch = Scratch::new()?;
    let lock = Device {
        bolt: Bolt {
            takes: std::time::Duration::from_millis(150),
            ..Bolt::default()
        },
        reports: false,
        ..Device::lock(DOOR, true)
    };
    let house = House::new(&scratch, vec![lock]).await?;
    house.until_it_is("lock.lock", "locked").await?;
    let with = |code: &str| json!({ "entity_id": "lock.lock", "code": code });
    let state = || house.state("lock.lock").map(|state| state.state);
    house.call("lock", "unlock", with("2468")).await?;
    assert!(house.call("lock", "lock", with("1111")).await.is_err());
    // Not for a moment what it was before the first of them.
    let then = until("it is there", || {
        state().filter(|state| state.ends_with("ed"))
    });
    assert_eq!(then.await?, "unlocked");

    // It does not say how it is any more. That it says no is no answer to that.
    house.act(DOOR, |lock| {
        lock.ignores = vec![0x00];
        Vec::new()
    });
    house.until_it_is("lock.lock", "unknown").await?;
    assert!(house.call("lock", "lock", with("1111")).await.is_err());
    let then = until("it is over", || state().filter(|state| state != "locking"));
    assert_eq!(then.await?, "unknown");
    house.stop().await?;
    Ok(())
}

/// What devices have told that people have. See
/// [`cave_home_zigbee_stick::captured`].
#[tokio::test]
async fn locks_that_people_have_are_in_the_home() -> TestResult {
    for reports in [true, false] {
        let scratch = Scratch::new()?;
        let locks = captured::locks(DOOR);
        let devices = locks.iter().map(|lock| Device {
            reports,
            ..lock.device.clone()
        });
        let house = House::new(&scratch, devices.collect()).await?;
        for lock in locks {
            let (file, address) = (lock.file, lock.device.address);
            let things = things_of(&house.home, Eui64(address));
            let mut ids = things.iter().filter_map(OwnEntity::id);
            let id = ids.find(|id| id.starts_with("lock."));
            let Some(state) = lock.state else {
                assert_eq!(id, None, "{file}");
                continue;
            };
            let id = id.ok_or(file)?;
            let shown = house.until_it_is(&id, state).await?;
            assert_eq!(shown.attributes.get("code_format"), None, "{file}");
            // Also of the one that tells its name at its second endpoint.
            assert_eq!(shown.name(), lock.name, "{file}");
            let other = if state == "locked" { "unlock" } else { "lock" };
            for service in [other, if state == "locked" { "lock" } else { "unlock" }] {
                house
                    .call("lock", service, json!({ "entity_id": id }))
                    .await
                    .map_err(|error| format!("{file}: {error}"))?;
                house.until_it_is(&id, &format!("{service}ed")).await?;
            }
            // Somebody uses the keypad: the lock tells what has happened, and is
            // asked how it is now.
            house.act(address, |device| {
                let place = (lock.endpoint, 0x101, 0);
                device.attributes.insert(place, (0x30, vec![1]));
                let locked = [0x00, 0x01, 1, 0, 0, 0, 0, 0, 0];
                let said = [&[0x09, 0x77, 0x20][..], &locked].concat();
                vec![(0x0104, 0x101, lock.endpoint, said)]
            });
            house.until_it_is(&id, "locked").await?;
            let open = house
                .stick
                .with(|world| world.device(address).open_messages);
            assert_eq!(open, 0, "{file}");
        }
        house.stop().await?;
    }
    Ok(())
}

/// The file is from a version that did not know blinds. The blind is asked once
/// more what it can do.
#[tokio::test]
async fn a_blind_from_before_is_asked_what_it_can_do() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::blind(BLIND, 0x00, 0x0b)]).await?;
    house.until_it_is("cover.blind", "open").await?;
    let stick = house.stop().await?;
    let path = scratch.path().join(DEVICES_FILE);
    let mut file: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    let endpoint = file["devices"][0]["endpoints"][0].as_object_mut();
    let endpoint = endpoint.ok_or("no endpoint")?;
    for name in ["cover", "climate", "lock"] {
        assert!(endpoint.remove(name).is_some(), "{name}");
    }
    std::fs::write(&path, serde_json::to_vec(&file)?)?;
    let house = House::with(stick, &scratch, Vec::new()).await?;
    house
        .until_it_has("cover.blind", "supported_features", &json!(15))
        .await?;
    house.until_it_is("cover.blind", "open").await?;
    house.stop().await?;
    Ok(())
}

/// Its ends are taught to a blind after it has joined, and the owner of a lock can
/// say at the lock that it wants a code from now on.
#[tokio::test]
async fn what_a_device_can_do_is_asked_again() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mut settings = config(&stick, &scratch);
    settings.timing.learn = std::time::Duration::from_millis(200);
    settings.timing.look = std::time::Duration::from_millis(50);
    let mesh = Mesh::start(settings)?;
    running(&mesh).await?;
    let devices = vec![Device::blind(BLIND, 0x00, 0x03), Device::lock(DOOR, false)];
    let house = House::on(mesh, stick, &scratch, devices).await?;
    let (blind, lock) = ("cover.blind", "lock.lock");
    house
        .until_it_has(blind, "supported_features", &json!(11))
        .await?;
    house.until_it_is(lock, "locked").await?;
    house.stick.with(|world| {
        let attributes = &mut world.device(BLIND).attributes;
        attributes.insert((1, 0x102, 7), (0x18, vec![0x0b]));
        attributes.insert((1, 0x102, 8), (0x20, vec![40]));
        let attributes = &mut world.device(DOOR).attributes;
        attributes.insert((1, 0x101, 0x33), (0x10, vec![1]));
    });
    house
        .until_it_has(blind, "supported_features", &json!(15))
        .await?;
    house
        .until_it_has(blind, "current_position", &json!(60))
        .await?;
    house
        .until_it_has(lock, "code_format", &json!(r"^\d+$"))
        .await?;
    // One that leaves something out, or does not answer, can do what it could
    // before.
    house
        .stick
        .with(|world| world.device(BLIND).attributes.remove(&(1, 0x102, 7)));
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let state = house.state(blind).ok_or("no blind")?;
    assert_eq!(state.attributes["supported_features"], json!(15));
    house.act(BLIND, |blind| {
        blind.ignores = vec![0];
        Vec::new()
    });
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let state = house.state(blind).ok_or("no blind")?;
    assert_eq!(state.attributes["supported_features"], json!(15));
    house.stop().await?;
    Ok(())
}

/// Somebody has taught a blind its ends while the hub was off. That is not found
/// out a day later.
#[tokio::test]
async fn what_a_device_can_do_is_asked_at_the_start() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::blind(BLIND, 0x00, 0x03)]).await?;
    let (blind, can) = ("cover.blind", "supported_features");
    house.until_it_has(blind, can, &json!(11)).await?;
    let stick = house.stop().await?;
    stick.with(|world| {
        let attributes = &mut world.device(BLIND).attributes;
        attributes.insert((1, 0x102, 7), (0x18, vec![0x0b]));
    });
    let house = House::with(stick, &scratch, Vec::new()).await?;
    house.until_it_has(blind, can, &json!(15)).await?;
    house.stop().await?;
    Ok(())
}

/// A lock that does not say for once whether it is locked, when it is asked what it
/// can do. Nobody knows then how the door is, and it is not said to be locked.
#[tokio::test]
async fn a_lock_that_leaves_its_state_out_is_still_a_lock() -> TestResult {
    let scratch = Scratch::new()?;
    let stick = Stick::new(14).await?;
    let mut settings = config(&stick, &scratch);
    settings.timing.learn = std::time::Duration::from_millis(200);
    settings.timing.look = std::time::Duration::from_millis(50);
    let mesh = Mesh::start(settings)?;
    running(&mesh).await?;
    let lock = Device {
        reports: false,
        ..Device::lock(DOOR, false)
    };
    let house = House::on(mesh, stick, &scratch, vec![lock]).await?;
    house.until_it_is("lock.lock", "locked").await?;
    let state = house
        .stick
        .with(|world| world.device(DOOR).attributes.remove(&(1, 0x101, 0)));
    assert!(state.is_some());
    house.until_it_is("lock.lock", "unknown").await?;
    // Somebody opens the door, and the lock says how it is again.
    house.act(DOOR, |lock| {
        lock.attributes.insert((1, 0x101, 0), (0x30, vec![2]));
        Vec::new()
    });
    house.until_it_is("lock.lock", "unlocked").await?;
    house.stop().await?;
    Ok(())
}

/// The lock has the order and has answered. That the stick does not know so is no
/// reason to give the order once more.
#[tokio::test]
async fn an_answer_counts_also_without_a_confirmation() -> TestResult {
    let scratch = Scratch::new()?;
    let house = with_a_lock(&scratch, Bolt::default()).await?;
    house
        .stick
        .with(|world| world.fault = Some(Fault::ConfirmsNothing));
    let door = json!({ "entity_id": "lock.lock" });
    house.call("lock", "unlock", door).await?;
    house.until_it_is("lock.lock", "unlocked").await?;
    let commands = house
        .stick
        .with(|world| world.device(DOOR).commands.clone());
    let orders = commands.iter().filter(|(cluster, ..)| *cluster == 0x101);
    assert_eq!(orders.count(), 1);
    house.stop().await?;
    Ok(())
}

/// It has never said whether it cools as well, and sleeps. A rule that sets it does
/// not wait until it wakes up.
#[tokio::test]
async fn nobody_waits_for_a_radiator_that_sleeps() -> TestResult {
    let scratch = Scratch::new()?;
    let mut radiator = Device::radiator(VALVE);
    radiator.attributes.remove(&(1, 0x201, 0x1b));
    let house = House::new(&scratch, vec![radiator]).await?;
    house.until_it_is("climate.radiator", "heat").await?;
    house.act(VALVE, |valve| {
        valve.listens = false;
        Vec::new()
    });
    let to = json!({ "entity_id": "climate.radiator", "temperature": 21 });
    let limit = std::time::Duration::from_secs(20);
    let called = tokio::time::timeout(limit, house.call("climate", "set_temperature", to));
    assert!(called.await?.is_err());
    house.stop().await?;
    Ok(())
}
