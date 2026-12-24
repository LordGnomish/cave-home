// SPDX-License-Identifier: Apache-2.0
//! What is inside the frames: the messages of the native API that a home
//! needs, by their numbers.
//!
//! The numbers, the names and the types of the fields are those of `api.proto`
//! in `aioesphomeapi` (MIT), the client library of the protocol. Fields
//! and messages a home has no use for are left out: a field that is not known
//! is skipped when a message is read, so a newer device can say more.
//!
//! The reading and writing of the fields is that of [`prost`]. What a device
//! has not set is the zero of its type, as proto3 has it.
//!
//! ```
//! use cave_home_esphome::messages::{FromDevice, Numbered, State, SwitchStateResponse};
//!
//! let (number, body) = SwitchStateResponse { key: 9, state: true, ..Default::default() }.body();
//! let read = FromDevice::read(number, &body)?;
//! assert!(matches!(read, FromDevice::State(State::Switch(on)) if on.state));
//! # Ok::<(), prost::DecodeError>(())
//! ```

use prost::DecodeError;
use std::fmt;

pub use prost::Message;

/// A message that has a number of its own in the protocol.
pub trait Numbered: Message + Default {
    /// The `id` of the message in `api.proto`.
    const NUMBER: u32;

    /// The number and the bytes of this message, for a frame.
    fn body(&self) -> (u32, Vec<u8>) {
        (Self::NUMBER, self.encode_to_vec())
    }
}

/// The Rust type for a type of `api.proto`. An enum is an `int32`: a newer
/// device can send a value nobody knows here.
macro_rules! field_type {
    (string) => { String };
    (bool) => { bool };
    (float) => { f32 };
    (fixed32) => { u32 };
    (uint32) => { u32 };
    (int32) => { i32 };
    (string repeated) => { Vec<String> };
    (int32 repeated) => { Vec<i32> };
}

/// Messages as `api.proto` lists them: the number and the name of a message,
/// then the number, the name and the type of each field. `Eq` is for those
/// without a `float`, and `skip_debug` for those with something in them that
/// nobody is to read in a log: they have a `Debug` of their own below.
macro_rules! messages {
    ($(
        $(#[$doc:meta])*
        $number:literal $name:ident $($eq:ident)? $(, $skip:ident)? { $($tag:tt $field:ident: $($kind:ident)+;)* }
    )*) => {$(
        $(#[$doc])*
        #[derive(Clone, PartialEq, $($eq,)? Message)]
        $(#[prost($skip)])?
        pub struct $name {
            $(
                #[prost($($kind,)+ tag = $tag)]
                pub $field: field_type!($($kind)+),
            )*
        }

        impl Numbered for $name {
            const NUMBER: u32 = $number;
        }
    )*};
}

messages! {
    /// The first message of a connection: who the client is.
    1 HelloRequest Eq {
        1 client_info: string;
        2 api_version_major: uint32;
        3 api_version_minor: uint32;
    }
    /// Which version of the protocol the device speaks, its name, and after how
    /// many seconds of quiet it wants to be asked whether it is there, 0 if it
    /// does not mind.
    2 HelloResponse Eq {
        1 api_version_major: uint32;
        2 api_version_minor: uint32;
        3 server_info: string;
        4 name: string;
        5 keepalive_interval: uint32;
    }
    /// The password. Devices since 2026.1.0 have none and take no notice.
    3 AuthenticationRequest Eq, skip_debug {
        1 password: string;
    }
    /// Comes at once when the password is wrong, and perhaps never else.
    4 AuthenticationResponse Eq {
        1 invalid_password: bool;
    }
    /// One side is about to close the connection. The reason is 0 for none in
    /// particular, and 1 when the time to set up the device is over.
    5 DisconnectRequest Eq {
        1 reason: int32;
    }
    /// The other side knows. The connection is closed now.
    6 DisconnectResponse Eq {}
    /// Is anybody there?
    7 PingRequest Eq {}
    /// Yes.
    8 PingResponse Eq {}
    /// Who are you?
    9 DeviceInfoRequest Eq {}
    /// What can you do?
    11 ListEntitiesRequest Eq {}
    /// That was everything.
    19 ListEntitiesDoneResponse Eq {}
    /// Tell your states, now and whenever one changes.
    20 SubscribeStatesRequest Eq {}
    /// What time is it?
    36 GetTimeRequest Eq {}
    /// The time, in seconds since 1970.
    37 GetTimeResponse Eq {
        1 epoch_seconds: fixed32;
    }

    /// Something that is on or off, and is not switched.
    12 ListEntitiesBinarySensorResponse Eq {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        5 device_class: string;
        6 is_status_binary_sensor: bool;
        7 disabled_by_default: bool;
        8 icon: string;
        9 entity_category: int32;
        10 device_id: uint32;
    }
    21 BinarySensorStateResponse Eq {
        1 key: fixed32;
        2 state: bool;
        3 missing_state: bool;
        4 device_id: uint32;
    }

    /// A blind, a garage door.
    13 ListEntitiesCoverResponse Eq {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        5 assumed_state: bool;
        6 supports_position: bool;
        7 supports_tilt: bool;
        8 device_class: string;
        9 disabled_by_default: bool;
        10 icon: string;
        11 entity_category: int32;
        12 supports_stop: bool;
        13 device_id: uint32;
        14 supports_stop_tilt: bool;
    }
    /// `position` and `tilt` are 0 for closed and 1 for open.
    22 CoverStateResponse {
        1 key: fixed32;
        2 legacy_state: int32;
        3 position: float;
        4 tilt: float;
        5 current_operation: int32;
        6 device_id: uint32;
    }
    30 CoverCommandRequest {
        1 key: fixed32;
        4 has_position: bool;
        5 position: float;
        6 has_tilt: bool;
        7 tilt: float;
        8 stop: bool;
        9 device_id: uint32;
        10 stop_tilt: bool;
    }

    14 ListEntitiesFanResponse Eq {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        5 supports_oscillation: bool;
        6 supports_speed: bool;
        7 supports_direction: bool;
        8 supported_speed_count: int32;
        9 disabled_by_default: bool;
        10 icon: string;
        11 entity_category: int32;
        12 supported_preset_modes: string repeated;
        13 device_id: uint32;
    }
    23 FanStateResponse Eq {
        1 key: fixed32;
        2 state: bool;
        3 oscillating: bool;
        5 direction: int32;
        6 speed_level: int32;
        7 preset_mode: string;
        8 device_id: uint32;
    }
    31 FanCommandRequest Eq {
        1 key: fixed32;
        2 has_state: bool;
        3 state: bool;
        6 has_oscillating: bool;
        7 oscillating: bool;
        8 has_direction: bool;
        9 direction: int32;
        10 has_speed_level: bool;
        11 speed_level: int32;
        12 has_preset_mode: bool;
        13 preset_mode: string;
        14 device_id: uint32;
    }

    15 ListEntitiesLightResponse {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        9 min_mireds: float;
        10 max_mireds: float;
        11 effects: string repeated;
        12 supported_color_modes: int32 repeated;
        13 disabled_by_default: bool;
        14 icon: string;
        15 entity_category: int32;
        16 device_id: uint32;
    }
    /// Everything but the temperature, which is in mireds, is from 0 to 1.
    24 LightStateResponse {
        1 key: fixed32;
        2 state: bool;
        3 brightness: float;
        4 red: float;
        5 green: float;
        6 blue: float;
        7 white: float;
        8 color_temperature: float;
        9 effect: string;
        10 color_brightness: float;
        11 color_mode: int32;
        12 cold_white: float;
        13 warm_white: float;
        14 device_id: uint32;
    }
    32 LightCommandRequest {
        1 key: fixed32;
        2 has_state: bool;
        3 state: bool;
        4 has_brightness: bool;
        5 brightness: float;
        6 has_rgb: bool;
        7 red: float;
        8 green: float;
        9 blue: float;
        10 has_white: bool;
        11 white: float;
        12 has_color_temperature: bool;
        13 color_temperature: float;
        14 has_transition_length: bool;
        15 transition_length: uint32;
        16 has_flash_length: bool;
        17 flash_length: uint32;
        18 has_effect: bool;
        19 effect: string;
        20 has_color_brightness: bool;
        21 color_brightness: float;
        22 has_color_mode: bool;
        23 color_mode: int32;
        24 has_cold_white: bool;
        25 cold_white: float;
        26 has_warm_white: bool;
        27 warm_white: float;
        28 device_id: uint32;
    }

    /// Something that is measured.
    16 ListEntitiesSensorResponse Eq {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        5 icon: string;
        6 unit_of_measurement: string;
        7 accuracy_decimals: int32;
        8 force_update: bool;
        9 device_class: string;
        10 state_class: int32;
        11 legacy_last_reset_type: int32;
        12 disabled_by_default: bool;
        13 entity_category: int32;
        14 device_id: uint32;
    }
    25 SensorStateResponse {
        1 key: fixed32;
        2 state: float;
        3 missing_state: bool;
        4 device_id: uint32;
    }

    17 ListEntitiesSwitchResponse Eq {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        5 icon: string;
        6 assumed_state: bool;
        7 disabled_by_default: bool;
        8 entity_category: int32;
        9 device_class: string;
        10 device_id: uint32;
    }
    26 SwitchStateResponse Eq {
        1 key: fixed32;
        2 state: bool;
        3 device_id: uint32;
        4 missing_state: bool;
    }
    33 SwitchCommandRequest Eq {
        1 key: fixed32;
        2 state: bool;
        3 device_id: uint32;
    }

    18 ListEntitiesTextSensorResponse Eq {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        5 icon: string;
        6 disabled_by_default: bool;
        7 entity_category: int32;
        8 device_class: string;
        9 device_id: uint32;
    }
    27 TextSensorStateResponse Eq {
        1 key: fixed32;
        2 state: string;
        3 missing_state: bool;
        4 device_id: uint32;
    }

    46 ListEntitiesClimateResponse {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        5 supports_current_temperature: bool;
        6 supports_two_point_target_temperature: bool;
        7 supported_modes: int32 repeated;
        8 visual_min_temperature: float;
        9 visual_max_temperature: float;
        10 visual_target_temperature_step: float;
        12 supports_action: bool;
        13 supported_fan_modes: int32 repeated;
        14 supported_swing_modes: int32 repeated;
        15 supported_custom_fan_modes: string repeated;
        16 supported_presets: int32 repeated;
        17 supported_custom_presets: string repeated;
        18 disabled_by_default: bool;
        19 icon: string;
        20 entity_category: int32;
        21 visual_current_temperature_step: float;
        22 supports_current_humidity: bool;
        23 supports_target_humidity: bool;
        24 visual_min_humidity: float;
        25 visual_max_humidity: float;
        26 device_id: uint32;
        27 feature_flags: uint32;
        28 temperature_unit: int32;
    }
    47 ClimateStateResponse {
        1 key: fixed32;
        2 mode: int32;
        3 current_temperature: float;
        4 target_temperature: float;
        5 target_temperature_low: float;
        6 target_temperature_high: float;
        8 action: int32;
        9 fan_mode: int32;
        10 swing_mode: int32;
        11 custom_fan_mode: string;
        12 preset: int32;
        13 custom_preset: string;
        14 current_humidity: float;
        15 target_humidity: float;
        16 device_id: uint32;
        17 missing_state: bool;
    }
    48 ClimateCommandRequest {
        1 key: fixed32;
        2 has_mode: bool;
        3 mode: int32;
        4 has_target_temperature: bool;
        5 target_temperature: float;
        6 has_target_temperature_low: bool;
        7 target_temperature_low: float;
        8 has_target_temperature_high: bool;
        9 target_temperature_high: float;
        12 has_fan_mode: bool;
        13 fan_mode: int32;
        14 has_swing_mode: bool;
        15 swing_mode: int32;
        16 has_custom_fan_mode: bool;
        17 custom_fan_mode: string;
        18 has_preset: bool;
        19 preset: int32;
        20 has_custom_preset: bool;
        21 custom_preset: string;
        22 has_target_humidity: bool;
        23 target_humidity: float;
        24 device_id: uint32;
    }

    49 ListEntitiesNumberResponse {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        5 icon: string;
        6 min_value: float;
        7 max_value: float;
        8 step: float;
        9 disabled_by_default: bool;
        10 entity_category: int32;
        11 unit_of_measurement: string;
        12 mode: int32;
        13 device_class: string;
        14 device_id: uint32;
    }
    50 NumberStateResponse {
        1 key: fixed32;
        2 state: float;
        3 missing_state: bool;
        4 device_id: uint32;
    }
    51 NumberCommandRequest {
        1 key: fixed32;
        2 state: float;
        3 device_id: uint32;
    }

    52 ListEntitiesSelectResponse Eq {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        5 icon: string;
        6 options: string repeated;
        7 disabled_by_default: bool;
        8 entity_category: int32;
        9 device_id: uint32;
    }
    53 SelectStateResponse Eq {
        1 key: fixed32;
        2 state: string;
        3 missing_state: bool;
        4 device_id: uint32;
    }
    54 SelectCommandRequest Eq {
        1 key: fixed32;
        2 state: string;
        3 device_id: uint32;
    }

    58 ListEntitiesLockResponse Eq {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        5 icon: string;
        6 disabled_by_default: bool;
        7 entity_category: int32;
        8 assumed_state: bool;
        9 supports_open: bool;
        10 requires_code: bool;
        11 code_format: string;
        12 device_id: uint32;
    }
    59 LockStateResponse Eq {
        1 key: fixed32;
        2 state: int32;
        3 device_id: uint32;
    }
    60 LockCommandRequest Eq, skip_debug {
        1 key: fixed32;
        2 command: int32;
        3 has_code: bool;
        4 code: string;
        5 device_id: uint32;
    }

    61 ListEntitiesButtonResponse Eq {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        5 icon: string;
        6 disabled_by_default: bool;
        7 entity_category: int32;
        8 device_class: string;
        9 device_id: uint32;
    }
    62 ButtonCommandRequest Eq {
        1 key: fixed32;
        2 device_id: uint32;
    }

    63 ListEntitiesMediaPlayerResponse Eq {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        5 icon: string;
        6 disabled_by_default: bool;
        7 entity_category: int32;
        8 supports_pause: bool;
        10 device_id: uint32;
        11 feature_flags: uint32;
    }
    64 MediaPlayerStateResponse {
        1 key: fixed32;
        2 state: int32;
        3 volume: float;
        4 muted: bool;
        5 device_id: uint32;
    }
    65 MediaPlayerCommandRequest {
        1 key: fixed32;
        2 has_command: bool;
        3 command: int32;
        4 has_volume: bool;
        5 volume: float;
        6 has_media_url: bool;
        7 media_url: string;
        8 has_announcement: bool;
        9 announcement: bool;
        10 device_id: uint32;
    }

    94 ListEntitiesAlarmControlPanelResponse Eq {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        5 icon: string;
        6 disabled_by_default: bool;
        7 entity_category: int32;
        8 supported_features: uint32;
        9 requires_code: bool;
        10 requires_code_to_arm: bool;
        11 device_id: uint32;
    }
    95 AlarmControlPanelStateResponse Eq {
        1 key: fixed32;
        2 state: int32;
        3 device_id: uint32;
    }
    96 AlarmControlPanelCommandRequest Eq, skip_debug {
        1 key: fixed32;
        2 command: int32;
        3 code: string;
        4 device_id: uint32;
    }

    97 ListEntitiesTextResponse Eq {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        5 icon: string;
        6 disabled_by_default: bool;
        7 entity_category: int32;
        8 min_length: uint32;
        9 max_length: uint32;
        10 pattern: string;
        11 mode: int32;
        12 device_id: uint32;
    }
    98 TextStateResponse Eq, skip_debug {
        1 key: fixed32;
        2 state: string;
        3 missing_state: bool;
        4 device_id: uint32;
    }
    99 TextCommandRequest Eq, skip_debug {
        1 key: fixed32;
        2 state: string;
        3 device_id: uint32;
    }

    100 ListEntitiesDateResponse Eq {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        5 icon: string;
        6 disabled_by_default: bool;
        7 entity_category: int32;
        8 device_id: uint32;
    }
    101 DateStateResponse Eq {
        1 key: fixed32;
        2 missing_state: bool;
        3 year: uint32;
        4 month: uint32;
        5 day: uint32;
        6 device_id: uint32;
    }
    102 DateCommandRequest Eq {
        1 key: fixed32;
        2 year: uint32;
        3 month: uint32;
        4 day: uint32;
        5 device_id: uint32;
    }

    103 ListEntitiesTimeResponse Eq {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        5 icon: string;
        6 disabled_by_default: bool;
        7 entity_category: int32;
        8 device_id: uint32;
    }
    104 TimeStateResponse Eq {
        1 key: fixed32;
        2 missing_state: bool;
        3 hour: uint32;
        4 minute: uint32;
        5 second: uint32;
        6 device_id: uint32;
    }
    105 TimeCommandRequest Eq {
        1 key: fixed32;
        2 hour: uint32;
        3 minute: uint32;
        4 second: uint32;
        5 device_id: uint32;
    }

    107 ListEntitiesEventResponse Eq {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        5 icon: string;
        6 disabled_by_default: bool;
        7 entity_category: int32;
        8 device_class: string;
        9 event_types: string repeated;
        10 device_id: uint32;
    }
    108 EventResponse Eq {
        1 key: fixed32;
        2 event_type: string;
        3 device_id: uint32;
    }

    109 ListEntitiesValveResponse Eq {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        5 icon: string;
        6 disabled_by_default: bool;
        7 entity_category: int32;
        8 device_class: string;
        9 assumed_state: bool;
        10 supports_position: bool;
        11 supports_stop: bool;
        12 device_id: uint32;
    }
    110 ValveStateResponse {
        1 key: fixed32;
        2 position: float;
        3 current_operation: int32;
        4 device_id: uint32;
    }
    111 ValveCommandRequest {
        1 key: fixed32;
        2 has_position: bool;
        3 position: float;
        4 stop: bool;
        5 device_id: uint32;
    }

    112 ListEntitiesDateTimeResponse Eq {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        5 icon: string;
        6 disabled_by_default: bool;
        7 entity_category: int32;
        8 device_id: uint32;
    }
    113 DateTimeStateResponse Eq {
        1 key: fixed32;
        2 missing_state: bool;
        3 epoch_seconds: fixed32;
        4 device_id: uint32;
    }
    114 DateTimeCommandRequest Eq {
        1 key: fixed32;
        2 epoch_seconds: fixed32;
        3 device_id: uint32;
    }

    116 ListEntitiesUpdateResponse Eq {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        5 icon: string;
        6 disabled_by_default: bool;
        7 entity_category: int32;
        8 device_class: string;
        9 device_id: uint32;
    }
    117 UpdateStateResponse {
        1 key: fixed32;
        2 missing_state: bool;
        3 in_progress: bool;
        4 has_progress: bool;
        5 progress: float;
        6 current_version: string;
        7 latest_version: string;
        8 title: string;
        9 release_summary: string;
        10 release_url: string;
        11 device_id: uint32;
    }
    118 UpdateCommandRequest Eq {
        1 key: fixed32;
        2 command: int32;
        3 device_id: uint32;
    }

    132 ListEntitiesWaterHeaterResponse {
        1 object_id: string;
        2 key: fixed32;
        3 name: string;
        4 icon: string;
        5 disabled_by_default: bool;
        6 entity_category: int32;
        7 device_id: uint32;
        8 min_temperature: float;
        9 max_temperature: float;
        10 target_temperature_step: float;
        11 supported_modes: int32 repeated;
        12 supported_features: uint32;
        13 temperature_unit: int32;
    }
    133 WaterHeaterStateResponse {
        1 key: fixed32;
        2 current_temperature: float;
        3 target_temperature: float;
        4 mode: int32;
        5 device_id: uint32;
        6 state: uint32;
        9 missing_state: bool;
    }
    /// `has_fields` says which of the others count, a bit for each.
    134 WaterHeaterCommandRequest {
        1 key: fixed32;
        2 has_fields: uint32;
        3 mode: int32;
        4 target_temperature: float;
        5 device_id: uint32;
        6 state: uint32;
    }
}

/// Stands for what is not to be read.
struct Hidden;

impl fmt::Debug for Hidden {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("..")
    }
}

impl fmt::Debug for AuthenticationRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut shown = f.debug_struct("AuthenticationRequest");
        shown.field("password", &Hidden).finish()
    }
}

impl fmt::Debug for LockCommandRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LockCommandRequest")
            .field("key", &self.key)
            .field("command", &self.command)
            .field("has_code", &self.has_code)
            .field("code", &Hidden)
            .field("device_id", &self.device_id)
            .finish()
    }
}

impl fmt::Debug for AlarmControlPanelCommandRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AlarmControlPanelCommandRequest")
            .field("key", &self.key)
            .field("command", &self.command)
            .field("code", &Hidden)
            .field("device_id", &self.device_id)
            .finish()
    }
}

/// A text can be a password.
impl fmt::Debug for TextCommandRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextCommandRequest")
            .field("key", &self.key)
            .field("state", &Hidden)
            .field("device_id", &self.device_id)
            .finish()
    }
}

/// A text can be a password.
impl fmt::Debug for TextStateResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextStateResponse")
            .field("key", &self.key)
            .field("state", &Hidden)
            .field("missing_state", &self.missing_state)
            .field("device_id", &self.device_id)
            .finish()
    }
}

/// Who the device is.
#[derive(Clone, PartialEq, Eq, Message)]
pub struct DeviceInfoResponse {
    /// The name in the network, `garage-node` say.
    #[prost(string, tag = 2)]
    pub name: String,
    #[prost(string, tag = 3)]
    pub mac_address: String,
    #[prost(string, tag = 4)]
    pub esphome_version: String,
    #[prost(string, tag = 5)]
    pub compilation_time: String,
    #[prost(string, tag = 6)]
    pub model: String,
    /// It sleeps most of the time, and cannot be reached then.
    #[prost(bool, tag = 7)]
    pub has_deep_sleep: bool,
    #[prost(string, tag = 8)]
    pub project_name: String,
    #[prost(string, tag = 9)]
    pub project_version: String,
    #[prost(string, tag = 12)]
    pub manufacturer: String,
    /// The name for people, `Garage` say.
    #[prost(string, tag = 13)]
    pub friendly_name: String,
    #[prost(string, tag = 16)]
    pub suggested_area: String,
    /// The devices that this one speaks for.
    #[prost(message, repeated, tag = 20)]
    pub devices: Vec<SubDevice>,
    #[prost(message, repeated, tag = 21)]
    pub areas: Vec<AreaInfo>,
    #[prost(message, optional, tag = 22)]
    pub area: Option<AreaInfo>,
}

impl Numbered for DeviceInfoResponse {
    const NUMBER: u32 = 10;
}

/// A device that another one speaks for (`DeviceInfo` in `api.proto`).
#[derive(Clone, PartialEq, Eq, Message)]
pub struct SubDevice {
    #[prost(uint32, tag = 1)]
    pub device_id: u32,
    #[prost(string, tag = 2)]
    pub name: String,
    #[prost(uint32, tag = 3)]
    pub area_id: u32,
}

/// A room, as the device calls it.
#[derive(Clone, PartialEq, Eq, Message)]
pub struct AreaInfo {
    #[prost(uint32, tag = 1)]
    pub area_id: u32,
    #[prost(string, tag = 2)]
    pub name: String,
}

/// The numbers of the messages that list things this crate knows no more
/// about: camera, siren, infrared and radio.
const OTHER_THINGS: [u32; 4] = [43, 55, 135, 148];

/// Something a device can do or tell, as it lists it.
#[derive(Debug, Clone, PartialEq)]
pub enum Listed {
    BinarySensor(ListEntitiesBinarySensorResponse),
    Button(ListEntitiesButtonResponse),
    Climate(ListEntitiesClimateResponse),
    Cover(ListEntitiesCoverResponse),
    Fan(ListEntitiesFanResponse),
    Light(ListEntitiesLightResponse),
    Lock(ListEntitiesLockResponse),
    Number(ListEntitiesNumberResponse),
    Select(ListEntitiesSelectResponse),
    Sensor(ListEntitiesSensorResponse),
    Switch(ListEntitiesSwitchResponse),
    TextSensor(ListEntitiesTextSensorResponse),
    MediaPlayer(ListEntitiesMediaPlayerResponse),
    AlarmControlPanel(ListEntitiesAlarmControlPanelResponse),
    Text(ListEntitiesTextResponse),
    Date(ListEntitiesDateResponse),
    Time(ListEntitiesTimeResponse),
    Event(ListEntitiesEventResponse),
    Valve(ListEntitiesValveResponse),
    DateTime(ListEntitiesDateTimeResponse),
    Update(ListEntitiesUpdateResponse),
    WaterHeater(ListEntitiesWaterHeaterResponse),
}

/// How one of them is.
#[derive(Debug, Clone, PartialEq)]
pub enum State {
    BinarySensor(BinarySensorStateResponse),
    Climate(ClimateStateResponse),
    Cover(CoverStateResponse),
    Fan(FanStateResponse),
    Light(LightStateResponse),
    Lock(LockStateResponse),
    Number(NumberStateResponse),
    Select(SelectStateResponse),
    Sensor(SensorStateResponse),
    Switch(SwitchStateResponse),
    TextSensor(TextSensorStateResponse),
    MediaPlayer(MediaPlayerStateResponse),
    AlarmControlPanel(AlarmControlPanelStateResponse),
    Text(TextStateResponse),
    Date(DateStateResponse),
    Time(TimeStateResponse),
    Event(EventResponse),
    Valve(ValveStateResponse),
    DateTime(DateTimeStateResponse),
    Update(UpdateStateResponse),
    WaterHeater(WaterHeaterStateResponse),
}

/// The same of every kind of thing: `$from` with the message in it as `$one`.
macro_rules! each_listed {
    ($from:expr, $one:ident => $value:expr) => {
        match $from {
            Listed::BinarySensor($one) => $value,
            Listed::Button($one) => $value,
            Listed::Climate($one) => $value,
            Listed::Cover($one) => $value,
            Listed::Fan($one) => $value,
            Listed::Light($one) => $value,
            Listed::Lock($one) => $value,
            Listed::Number($one) => $value,
            Listed::Select($one) => $value,
            Listed::Sensor($one) => $value,
            Listed::Switch($one) => $value,
            Listed::TextSensor($one) => $value,
            Listed::MediaPlayer($one) => $value,
            Listed::AlarmControlPanel($one) => $value,
            Listed::Text($one) => $value,
            Listed::Date($one) => $value,
            Listed::Time($one) => $value,
            Listed::Event($one) => $value,
            Listed::Valve($one) => $value,
            Listed::DateTime($one) => $value,
            Listed::Update($one) => $value,
            Listed::WaterHeater($one) => $value,
        }
    };
}

impl Listed {
    /// What its messages call it. Other kinds, and other devices behind this
    /// one, may have the same key.
    #[must_use]
    pub const fn key(&self) -> u32 {
        each_listed!(self, one => one.key)
    }

    /// The device behind this one that it belongs to, 0 for this one.
    #[must_use]
    pub const fn device_id(&self) -> u32 {
        each_listed!(self, one => one.device_id)
    }

    /// Its name in small letters from a to z. Newer devices leave it out.
    #[must_use]
    pub fn object_id(&self) -> &str {
        each_listed!(self, one => &one.object_id)
    }

    /// Its name, empty if it is called like the device.
    #[must_use]
    pub fn name(&self) -> &str {
        each_listed!(self, one => &one.name)
    }

    #[must_use]
    pub fn icon(&self) -> &str {
        each_listed!(self, one => &one.icon)
    }

    /// Whoever set up the device does not want it to be shown.
    #[must_use]
    pub const fn is_disabled_by_default(&self) -> bool {
        each_listed!(self, one => one.disabled_by_default)
    }
}

/// A message from a device.
#[derive(Debug, Clone, PartialEq)]
pub enum FromDevice {
    Hello(HelloResponse),
    Authentication(AuthenticationResponse),
    DisconnectRequest(DisconnectRequest),
    DisconnectResponse,
    PingRequest,
    PingResponse,
    DeviceInfo(DeviceInfoResponse),
    Listed(Listed),
    /// It lists something this crate knows no more about.
    ListedOther,
    ListEntitiesDone,
    State(State),
    GetTimeRequest,
    /// Anything else, by its number. Its body has not been read.
    Other(u32),
}

impl FromDevice {
    /// Read the message with this number.
    ///
    /// # Errors
    /// `body` is not such a message.
    pub fn read(number: u32, body: &[u8]) -> Result<Self, DecodeError> {
        fn listed<M: Numbered>(
            body: &[u8],
            one: fn(M) -> Listed,
        ) -> Result<FromDevice, DecodeError> {
            M::decode(body).map(|message| FromDevice::Listed(one(message)))
        }
        fn state<M: Numbered>(body: &[u8], one: fn(M) -> State) -> Result<FromDevice, DecodeError> {
            M::decode(body).map(|message| FromDevice::State(one(message)))
        }
        match number {
            HelloResponse::NUMBER => HelloResponse::decode(body).map(Self::Hello),
            AuthenticationResponse::NUMBER => {
                AuthenticationResponse::decode(body).map(Self::Authentication)
            }
            DisconnectRequest::NUMBER => {
                DisconnectRequest::decode(body).map(Self::DisconnectRequest)
            }
            DisconnectResponse::NUMBER => Ok(Self::DisconnectResponse),
            PingRequest::NUMBER => Ok(Self::PingRequest),
            PingResponse::NUMBER => Ok(Self::PingResponse),
            DeviceInfoResponse::NUMBER => DeviceInfoResponse::decode(body).map(Self::DeviceInfo),
            ListEntitiesDoneResponse::NUMBER => Ok(Self::ListEntitiesDone),
            GetTimeRequest::NUMBER => Ok(Self::GetTimeRequest),
            12 => listed(body, Listed::BinarySensor),
            13 => listed(body, Listed::Cover),
            14 => listed(body, Listed::Fan),
            15 => listed(body, Listed::Light),
            16 => listed(body, Listed::Sensor),
            17 => listed(body, Listed::Switch),
            18 => listed(body, Listed::TextSensor),
            46 => listed(body, Listed::Climate),
            49 => listed(body, Listed::Number),
            52 => listed(body, Listed::Select),
            58 => listed(body, Listed::Lock),
            61 => listed(body, Listed::Button),
            21 => state(body, State::BinarySensor),
            22 => state(body, State::Cover),
            23 => state(body, State::Fan),
            24 => state(body, State::Light),
            25 => state(body, State::Sensor),
            26 => state(body, State::Switch),
            27 => state(body, State::TextSensor),
            47 => state(body, State::Climate),
            50 => state(body, State::Number),
            53 => state(body, State::Select),
            59 => state(body, State::Lock),
            63 => listed(body, Listed::MediaPlayer),
            94 => listed(body, Listed::AlarmControlPanel),
            97 => listed(body, Listed::Text),
            100 => listed(body, Listed::Date),
            103 => listed(body, Listed::Time),
            107 => listed(body, Listed::Event),
            109 => listed(body, Listed::Valve),
            112 => listed(body, Listed::DateTime),
            116 => listed(body, Listed::Update),
            132 => listed(body, Listed::WaterHeater),
            64 => state(body, State::MediaPlayer),
            95 => state(body, State::AlarmControlPanel),
            98 => state(body, State::Text),
            101 => state(body, State::Date),
            104 => state(body, State::Time),
            108 => state(body, State::Event),
            110 => state(body, State::Valve),
            113 => state(body, State::DateTime),
            117 => state(body, State::Update),
            133 => state(body, State::WaterHeater),
            other if OTHER_THINGS.contains(&other) => Ok(Self::ListedOther),
            other => Ok(Self::Other(other)),
        }
    }
}
