// SPDX-License-Identifier: Apache-2.0
//! cave-home-mqtt-discovery — devices that introduce themselves.
//!
//! Many devices, and programs that speak for many of them, describe themselves
//! on the message broker of the house: what they are, where they say how they
//! are, and where they listen to what they are to do. Home Assistant calls it
//! [MQTT discovery](https://www.home-assistant.io/integrations/mqtt/#mqtt-discovery),
//! and this crate reads the same announcements for the home of the hub. A lamp
//! that introduces itself is in the home a moment later, and nobody has to set
//! up anything.
//!
//! What an announcement means, which states and attributes there are and what a
//! device is told is what Home Assistant makes of it, read in its source
//! (Apache-2.0); the release is in `parity.manifest.toml`. The tests compare the two: Home Assistant's own code has
//! been given the announcements in `tests/data`, and its answers are next to
//! them. Where the two differ, the tests say why.
//!
//! ```no_run
//! use cave_home_hub::{Home, HomeConfig};
//! use cave_home_mqtt::broker::auth::Authenticator;
//! use cave_home_mqtt::broker::{Broker, BrokerConfig};
//! use cave_home_mqtt::runtime::Server;
//! use cave_home_mqtt_discovery::MqttDiscovery;
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let broker = Broker::new(BrokerConfig::default(), Authenticator::default());
//! let server = Server::new(broker);
//! let home = Home::start(HomeConfig { data_dir: "/var/lib/cave-home".into() })?;
//! let client = server.local_client("discovery").await?;
//! let discovery = MqttDiscovery::start(client, home.clone()).await?;
//! // … `server.serve_tcp(listener)` lets the devices in. From then on:
//! let data = serde_json::json!({ "entity_id": "light.reading_lamp", "brightness": 128 });
//! home.services().call("light", "turn_on", Some(data), None, false).await?;
//! // Who relies on something stops before it.
//! discovery.stop().await;
//! home.stop().await?;
//! server.stop().await;
//! # Ok(())
//! # }
//! ```
//!
//! # What is read
//!
//! Announcements are at `homeassistant/<kind>/[<node>/]<object>/config`, one
//! for each thing, or at `homeassistant/device/[<node>/]<object>/config` for a
//! device with all its parts. The first word can be another one
//! ([`Settings`]). Names can be short or long, and `~` stands for the
//! beginning of topics. An empty message takes the thing away. A changed one
//! changes it: it keeps its id, its name in the household, its room and its
//! last state. A move from one form of announcement to the other
//! (`migrate_discovery`) does so, too. A device can hold others, a strip of
//! sockets say (`child_devices`, or `child_device` for one thing): each of them
//! is a device of its own in the home, reached through the one that holds it.
//!
//! | Kind | What there is of it |
//! |------|---------------------|
//! | `light` | the basic, the JSON and the template schema, with brightness, white, five forms of color and effects |
//! | `switch`, `button`, `event` | everything |
//! | `binary_sensor` | with `off_delay` and `expire_after` |
//! | `sensor` | with class, unit, `state_class`, `options`, `expire_after` and `last_reset_value_template` |
//! | `cover` | with position and tilt, and slats that are open halfway |
//! | `lock` | with a code, and opening the door |
//! | `climate` | with one temperature or two, humidity, modes, presets, fan and swing |
//! | `number`, `select`, `text` | everything |
//! | `date`, `time`, `datetime` | as ISO 8601 writes them, with `timezone` |
//! | `fan` | with speeds, presets, turning and direction |
//! | `valve` | with a position |
//! | `siren` | with tones, duration and volume |
//! | `scene` | everything |
//! | `vacuum` | without its rooms |
//! | `lawn_mower` | everything |
//! | `humidifier`, `water_heater` | with modes |
//! | `alarm_control_panel` | with a code, that is compared here or by the device |
//! | `update` | with what is new, and beginning it |
//! | `device_automation` | a trigger, as an `event` that a rule can wait for |
//!
//! Each of them can say in three ways whether it is there (one topic, several
//! with `availability_mode`, or none at all), and can have attributes of its
//! own.
//!
//! What is not understood is left out as a whole, never in part: a thing that
//! is there does everything it says. The log has one line for it with the topic
//! and the reason, and nothing else the device has said. It is not repeated
//! while nothing changes.
//!
//! # In the home
//!
//! - **Its id** is `default_entity_id` if there is one, or made of the room its
//!   device is in, the name of the device and its own. A thing with a `unique_id` keeps its id for ever. For
//!   one without, the place of its announcement is what it is known by.
//! - **Its state** is the last one the device has said, `unknown` before that.
//!   While the device is away it is `unavailable`, and it is as it was when the
//!   device is back.
//! - **Assumed states.** A device that never says how it is, or wants that
//!   nobody waits for it (`optimistic`), is what it was last told to be, with
//!   the attribute `assumed_state`. Nothing is assumed of any other: it changes
//!   when it says so.
//! - **Commands** come from the services of the home, by entity, by room or by
//!   device, and from the rules. If nobody listens at the topic of a command,
//!   the device is not connected. That is an error for whoever asked, and
//!   nothing has changed.
//! - **How long a command counts.** A device can say it
//!   (`message_expiry_interval`). It is told in the way it asks for (`qos`,
//!   `retain`), so the broker can keep a command until it is back. What opens
//!   something and does not say how long a command counts is told for ten seconds, at
//!   `QoS` 0 and not retained, whatever it asks for: a lock, a valve, an alarm, a
//!   lawn mower that is to start, and a cover that does not say that it is a blind, a
//!   curtain, a shade or a shutter. No gate opens later, when nobody stands in front
//!   of it any more. A switch, a scene or a
//!   button that moves a gate does not say so, and is told like every other one.
//!   Only that a valve is to close goes out as it asks for: water that runs on does
//!   more harm than a valve that closes late.
//! - **After a restart** of the hub things that were there before are there at
//!   once, `unavailable` until they have introduced themselves again. The order
//!   in which the broker hands out what it has kept does not matter. A thing is
//!   taken only from the topic it was announced at before, which is in a file in
//!   the data folder. It can move after an empty message or `migrate_discovery`
//!   at the old one. When the
//!   hub has listened everywhere it says `online` at `homeassistant/status`, and
//!   `offline` when it stops, and both are kept for devices that connect later.
//!   Many devices answer by saying everything again.
//!
//! # A device that the hub speaks to itself
//!
//! A Tasmota device can introduce itself here and be in the home by the adapter
//! for Tasmota devices as well. So can a device with `ESPHome`, a robot vacuum with
//! Valetudo and an inverter behind `OpenDTU`. It is in the home once, by its own
//! adapter. The announcement is set aside if it gives the same hardware address,
//! in full or by its last six digits as a name of the device; for a robot and an
//! inverter, if it gives the same name or serial number. That can be later, when the other adapter finds the device; the entity from the
//! announcement is removed then. It comes back when the other one has gone.
//!
//! A lock of Nuki is left to the part of the home for these locks, whatever it
//! calls itself: what has one of the topics on which that part hears or speaks,
//! below `nuki/` and the number of a lock, for a state or for commands, is not
//! shown from here, and if that is a lock, nothing else of its device is.
//!
//! # Templates
//!
//! They are read by `minijinja`, with the functions of Home Assistant for
//! numbers, texts and JSON, and give what they give there. A template of a
//! device sees its message and nothing of the home: one that asks for states,
//! for the time, for a regular expression or for `this`, or that has a macro, is
//! not understood, and neither is the announcement it is in.
//!
//! # Limits
//!
//! They are for each device, so that one with many announcements does not take
//! the home from the others.
//!
//! | What | At most | Above it |
//! |------|---------|----------|
//! | things of one device | [`MAX_ENTITIES_OF_A_DEVICE`] | the next one is left out |
//! | things, devices with those in them | [`MAX_ENTITIES`], [`MAX_DEVICES`] | the next one is left out; those the home knows keep their place |
//! | the memory for all announcements | about 64 MiB, a quarter of it for one device; an ordinary thing takes 13 KiB, and each word it can be set to 320 bytes | the next one is left out, and one that is there stays as it was; those the home knows have twice as much, so that they come back |
//! | an announcement | 32 KiB for one thing, 256 KiB for a device | it is left out |
//! | what all parts of a device have in common | 4 KiB, 16 topics that say whether they are there, 512 parts | it is left out |
//! | what `~` puts into the topics of a thing | 64 KiB | it is left out |
//! | any other message | 1 MiB | it is not looked at |
//! | the time for a message | 1 second for all things that hear it, together | those that take longer than 2 milliseconds do not hear it any more, and the log names their device |
//! | things that belong to no device | [`MAX_ENTITIES_WITHOUT_DEVICE`] | the next one is left out |
//! | a template | 4096 bytes, 64 products, 10 000 steps, fewer the more there is to look at, 256 KiB of text; its filters can add four times what it is given, or 4 KiB, and look at 20 000 items; what goes to every item of a list has 255 bytes; a list is sorted by four names | the announcement is left out, or the message is not used |
//! | a word that a device says of itself | 255 bytes | it is not used |
//! | how a text or a code has to look | 1 KiB, and 64 KiB to search for it | the thing is left out |
//! | attributes of a thing | 128, with 16 KiB, and 64 KiB of memory | the first ones that have room are used |
//! | what an event has with it | 16 KiB, and 64 KiB of memory | the event is not used |
//! | what the home is told of one thing | 20 states at once, then 5 a second | the last state is told when it is time |
//! | topics with a wildcard | 8 for a device, 64 in all | the next thing is left out |
//! | names of a device, rooms that devices make | 8 of a kind, 64 | the next name, or the room, is not used |
//! | how often a thing changes its announcement | 20 at once, then 5 a second | the last one counts when it is time |
//! | lines in the log | 256 things that are left out | one more line says that there are more |
//!
//! A message goes to one listener after the other, and what somebody wants of a
//! device comes in between. If the hub fails at something a thing has said, that
//! thing is not available until it introduces itself again, and the others go on.
//!
//! When more arrives than the client can hold, the broker drops some of it and
//! says so. The adapter then asks for everything once more, after a second, and
//! waits longer each time it happens again. How many announcements are kept for
//! the next start is up to the broker
//! ([`with_max_retained_messages`](cave_home_mqtt::runtime::Server::with_max_retained_messages)).
//!
//! # What is not here
//!
//! The other kinds (`camera`, `image`, `infrared`, `notify` and
//! more), and what
//! has no entity (`tag`). A rule cannot say `trigger: device` for a button yet;
//! it waits for the event. Units of a sensor stay: a thermometer in degrees
//! Fahrenheit shows those. A thing that is `enabled_by_default: false` is not
//! shown, because the home has no way yet to
//! switch it on, and one that is not to be seen at first
//! (`visible_by_default: false`) is seen. `parity.manifest.toml` has the whole list.

mod abbreviations;
mod adapter;
mod announcement;
mod classes;
mod colors;
mod control;
mod devices;
mod entity;
mod fields;
mod kinds;
mod moments;
mod notes;
mod origins;
mod routes;
mod template;
mod text;
mod version;
mod weight;
mod wish;

pub use adapter::{MqttDiscovery, Settings};
pub use devices::{
    MAX_DEVICES, MAX_ENTITIES, MAX_ENTITIES_OF_A_DEVICE, MAX_ENTITIES_WITHOUT_DEVICE,
};
