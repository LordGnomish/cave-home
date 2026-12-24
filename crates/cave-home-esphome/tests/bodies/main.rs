// SPDX-License-Identifier: Apache-2.0
//! The messages, byte for byte as the client library of the protocol writes
//! them: each text here was written by `aioesphomeapi` (MIT) from the
//! values next to it, which are this project's own.

mod more;

use cave_home_esphome::messages::*;
use std::fmt::{Debug, Write};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// `message` is written as `expected`, and read from it.
fn same<M: Numbered + PartialEq + Debug>(message: &M, expected: &str) -> TestResult {
    let bytes = message.encode_to_vec();
    let mut written = String::new();
    for byte in &bytes {
        write!(written, "{byte:02x}")?;
    }
    assert_eq!(written, expected, "{message:?}");
    assert_eq!(&M::decode(bytes.as_slice())?, message);
    Ok(())
}

#[test]
fn the_beginning_of_a_connection() -> TestResult {
    same(
        &HelloRequest {
            client_info: "cave-home".into(),
            api_version_major: 1,
            api_version_minor: 21,
        },
        "0a09636176652d686f6d6510011815",
    )?;
    same(
        &HelloResponse {
            api_version_major: 1,
            api_version_minor: 21,
            server_info: "example 1".into(),
            name: "garage-node".into(),
            keepalive_interval: 300,
        },
        "080110151a096578616d706c652031220b6761726167652d6e6f646528ac02",
    )?;
    same(
        &AuthenticationRequest {
            password: "open please".into(),
        },
        "0a0b6f70656e20706c65617365",
    )?;
    same(&AuthenticationRequest::default(), "")?;
    same(&DisconnectRequest { reason: 1 }, "0801")?;
    same(
        &AuthenticationResponse {
            invalid_password: true,
        },
        "0801",
    )?;
    same(
        &GetTimeResponse {
            epoch_seconds: 0x6B2B_4D80,
        },
        "0d804d2b6b",
    )?;
    Ok(())
}

#[test]
fn things_that_are_measured() -> TestResult {
    same(
        &ListEntitiesBinarySensorResponse {
            object_id: "motion".into(),
            key: 0x0102_0304,
            name: "Motion".into(),
            device_class: "motion".into(),
            is_status_binary_sensor: true,
            disabled_by_default: true,
            icon: "mdi:run".into(),
            entity_category: 2,
            device_id: 7,
        },
        "0a066d6f74696f6e15040302011a064d6f74696f6e2a066d6f74696f6e3001380142076d64693a72756e48025007",
    )?;
    same(
        &BinarySensorStateResponse {
            key: 0x0102_0304,
            state: true,
            missing_state: true,
            device_id: 7,
        },
        "0d04030201100118012007",
    )?;
    same(
        &ListEntitiesSensorResponse {
            object_id: "temperature".into(),
            key: 8,
            name: "Temperature".into(),
            icon: "mdi:t".into(),
            unit_of_measurement: "°C".into(),
            accuracy_decimals: 1,
            force_update: true,
            device_class: "temperature".into(),
            state_class: 1,
            entity_category: 2,
            device_id: 7,
            ..ListEntitiesSensorResponse::default()
        },
        "0a0b74656d706572617475726515080000001a0b54656d70657261747572652a056d64693a743203c2b043380140014a0b74656d7065726174757265500168027007",
    )?;
    same(
        &SensorStateResponse {
            key: 8,
            state: 21.5,
            missing_state: true,
            device_id: 7,
        },
        "0d08000000150000ac4118012007",
    )?;
    same(
        &ListEntitiesTextSensorResponse {
            object_id: "note".into(),
            key: 10,
            name: "Note".into(),
            icon: "mdi:n".into(),
            entity_category: 2,
            device_class: "date".into(),
            device_id: 7,
            ..ListEntitiesTextSensorResponse::default()
        },
        "0a046e6f7465150a0000001a044e6f74652a056d64693a6e38024204646174654807",
    )?;
    same(
        &TextSensorStateResponse {
            key: 10,
            state: "all well".into(),
            missing_state: true,
            device_id: 7,
        },
        "0d0a0000001208616c6c2077656c6c18012007",
    )?;
    Ok(())
}

#[test]
fn covers() -> TestResult {
    same(
        &ListEntitiesCoverResponse {
            object_id: "door".into(),
            key: 0xA1B2_C3D4,
            name: "Door".into(),
            assumed_state: true,
            supports_position: true,
            supports_tilt: true,
            device_class: "garage".into(),
            icon: "mdi:garage".into(),
            entity_category: 1,
            supports_stop: true,
            device_id: 7,
            supports_stop_tilt: true,
            ..ListEntitiesCoverResponse::default()
        },
        "0a04646f6f7215d4c3b2a11a04446f6f722801300138014206676172616765520a6d64693a6761726167655801600168077001",
    )?;
    same(
        &CoverStateResponse {
            key: 0xA1B2_C3D4,
            legacy_state: 1,
            position: 0.25,
            tilt: 0.75,
            current_operation: 2,
            device_id: 7,
        },
        "0dd4c3b2a110011d0000803e250000403f28023007",
    )?;
    same(
        &CoverCommandRequest {
            key: 0xA1B2_C3D4,
            has_position: true,
            position: 1.0,
            has_tilt: true,
            tilt: 0.5,
            stop: true,
            device_id: 7,
            stop_tilt: true,
        },
        "0dd4c3b2a120012d0000803f30013d0000003f400148075001",
    )?;
    Ok(())
}

#[test]
fn locks() -> TestResult {
    same(
        &ListEntitiesLockResponse {
            object_id: "gate".into(),
            key: 14,
            name: "Gate".into(),
            icon: "mdi:g".into(),
            entity_category: 1,
            assumed_state: true,
            supports_open: true,
            requires_code: true,
            code_format: "^[0-9]+$".into(),
            device_id: 7,
            ..ListEntitiesLockResponse::default()
        },
        "0a0467617465150e0000001a04476174652a056d64693a6738014001480150015a085e5b302d395d2b246007",
    )?;
    same(
        &LockStateResponse {
            key: 14,
            state: 2,
            device_id: 7,
        },
        "0d0e00000010021807",
    )?;
    same(
        &LockCommandRequest {
            key: 14,
            command: 1,
            has_code: true,
            code: "2580".into(),
            device_id: 7,
        },
        "0d0e000000100118012204323538302807",
    )?;
    Ok(())
}

#[test]
fn fans() -> TestResult {
    same(
        &ListEntitiesFanResponse {
            object_id: "fan".into(),
            key: 5,
            name: "Fan".into(),
            supports_oscillation: true,
            supports_speed: true,
            supports_direction: true,
            supported_speed_count: 3,
            icon: "mdi:fan".into(),
            entity_category: 1,
            supported_preset_modes: vec!["Night".into(), "Day".into()],
            device_id: 7,
            ..ListEntitiesFanResponse::default()
        },
        "0a0366616e15050000001a0346616e280130013801400352076d64693a66616e580162054e6967687462034461796807",
    )?;
    same(
        &FanStateResponse {
            key: 5,
            state: true,
            oscillating: true,
            direction: 1,
            speed_level: 2,
            preset_mode: "Night".into(),
            device_id: 7,
        },
        "0d0500000010011801280130023a054e696768744007",
    )?;
    same(
        &FanCommandRequest {
            key: 5,
            has_state: true,
            state: true,
            has_oscillating: true,
            oscillating: true,
            has_direction: true,
            direction: 1,
            has_speed_level: true,
            speed_level: 2,
            has_preset_mode: true,
            preset_mode: "Day".into(),
            device_id: 7,
        },
        "0d050000001001180130013801400148015001580260016a034461797007",
    )?;
    Ok(())
}

#[test]
fn lights() -> TestResult {
    same(
        &ListEntitiesLightResponse {
            object_id: "lamp".into(),
            key: 6,
            name: "Lamp".into(),
            supported_color_modes: vec![35, 47, 51],
            min_mireds: 153.0,
            max_mireds: 500.0,
            effects: vec!["Rainbow".into(), "Candle".into()],
            icon: "mdi:lamp".into(),
            entity_category: 1,
            device_id: 7,
            ..ListEntitiesLightResponse::default()
        },
        "0a046c616d7015060000001a044c616d704d00001943550000fa435a075261696e626f775a0643616e646c656203232f3372086d64693a6c616d707801800107",
    )?;
    same(
        &LightStateResponse {
            key: 6,
            state: true,
            brightness: 0.5,
            color_mode: 51,
            color_brightness: 0.25,
            red: 1.0,
            green: 0.5,
            blue: 0.125,
            white: 0.75,
            color_temperature: 250.0,
            cold_white: 0.375,
            warm_white: 0.625,
            effect: "Candle".into(),
            device_id: 7,
        },
        "0d0600000010011d0000003f250000803f2d0000003f350000003e3d0000403f4500007a434a0643616e646c65550000803e5833650000c03e6d0000203f7007",
    )?;
    same(
        &LightCommandRequest {
            key: 6,
            has_state: true,
            state: true,
            has_brightness: true,
            brightness: 0.5,
            has_color_mode: true,
            color_mode: 35,
            has_color_brightness: true,
            color_brightness: 0.25,
            has_rgb: true,
            red: 1.0,
            green: 0.5,
            blue: 0.125,
            has_white: true,
            white: 0.75,
            has_color_temperature: true,
            color_temperature: 250.0,
            has_cold_white: true,
            cold_white: 0.375,
            has_warm_white: true,
            warm_white: 0.625,
            has_transition_length: true,
            transition_length: 1500,
            has_flash_length: true,
            flash_length: 2000,
            has_effect: true,
            effect: "Rainbow".into(),
            device_id: 7,
        },
        "0d060000001001180120012d0000003f30013d0000803f450000003f4d0000003e50015d0000403f60016d00007a43700178dc0b8001018801d00f9001019a01075261696e626f77a00101ad010000803eb00101b80123c00101cd010000c03ed00101dd010000203fe00107",
    )?;
    Ok(())
}

#[test]
fn switches_and_buttons() -> TestResult {
    same(
        &ListEntitiesSwitchResponse {
            object_id: "pump".into(),
            key: 9,
            name: "Pump".into(),
            icon: "mdi:pump".into(),
            assumed_state: true,
            entity_category: 1,
            device_class: "outlet".into(),
            device_id: 7,
            ..ListEntitiesSwitchResponse::default()
        },
        "0a0470756d7015090000001a0450756d702a086d64693a70756d70300140014a066f75746c65745007",
    )?;
    same(
        &SwitchStateResponse {
            key: 9,
            state: true,
            device_id: 7,
            missing_state: true,
        },
        "0d09000000100118072001",
    )?;
    same(
        &SwitchCommandRequest {
            key: 9,
            state: true,
            device_id: 7,
        },
        "0d0900000010011807",
    )?;
    same(
        &ListEntitiesButtonResponse {
            object_id: "restart".into(),
            key: 15,
            name: "Restart".into(),
            icon: "mdi:r".into(),
            entity_category: 1,
            device_class: "restart".into(),
            device_id: 7,
            ..ListEntitiesButtonResponse::default()
        },
        "0a0772657374617274150f0000001a07526573746172742a056d64693a7238014207726573746172744807",
    )?;
    same(
        &ButtonCommandRequest {
            key: 15,
            device_id: 7,
        },
        "0d0f0000001007",
    )?;
    Ok(())
}

#[test]
fn heating() -> TestResult {
    same(
        &ListEntitiesClimateResponse {
            object_id: "heating".into(),
            key: 11,
            name: "Heating".into(),
            supports_current_temperature: true,
            supports_two_point_target_temperature: true,
            supported_modes: vec![0, 3, 6],
            visual_min_temperature: 5.0,
            visual_max_temperature: 30.0,
            visual_target_temperature_step: 0.5,
            supports_action: true,
            supported_fan_modes: vec![2, 3],
            supported_swing_modes: vec![0, 1],
            supported_custom_fan_modes: vec!["Whisper".into()],
            supported_presets: vec![1, 2],
            supported_custom_presets: vec!["Guests".into()],
            icon: "mdi:h".into(),
            entity_category: 1,
            visual_current_temperature_step: 0.1,
            supports_current_humidity: true,
            supports_target_humidity: true,
            visual_min_humidity: 30.0,
            visual_max_humidity: 70.0,
            device_id: 7,
            feature_flags: 33,
            temperature_unit: 1,
            ..ListEntitiesClimateResponse::default()
        },
        "0a0768656174696e67150b0000001a0748656174696e67280130013a03000306450000a0404d0000f041550000003f60016a020203720200017a075768697370657282010201028a01064775657374739a01056d64693a68a00101ad01cdcccc3db00101b80101c5010000f041cd0100008c42d00107d80121e00101",
    )?;
    same(
        &ClimateStateResponse {
            key: 11,
            mode: 3,
            current_temperature: 19.5,
            target_temperature: 21.0,
            target_temperature_low: 18.0,
            target_temperature_high: 24.0,
            action: 3,
            fan_mode: 2,
            swing_mode: 1,
            custom_fan_mode: "Whisper".into(),
            preset: 1,
            custom_preset: "Guests".into(),
            current_humidity: 45.0,
            target_humidity: 50.0,
            device_id: 7,
            missing_state: true,
        },
        "0d0b00000010031d00009c41250000a8412d00009041350000c0414003480250015a075768697370657260016a0647756573747375000034427d00004842800107880101",
    )?;
    same(
        &ClimateCommandRequest {
            key: 11,
            has_mode: true,
            mode: 3,
            has_target_temperature: true,
            target_temperature: 21.0,
            has_target_temperature_low: true,
            target_temperature_low: 18.0,
            has_target_temperature_high: true,
            target_temperature_high: 24.0,
            has_fan_mode: true,
            fan_mode: 2,
            has_swing_mode: true,
            swing_mode: 1,
            has_custom_fan_mode: true,
            custom_fan_mode: "Whisper".into(),
            has_preset: true,
            preset: 1,
            has_custom_preset: true,
            custom_preset: "Guests".into(),
            has_target_humidity: true,
            target_humidity: 50.0,
            device_id: 7,
        },
        "0d0b0000001001180320012d0000a84130013d0000904140014d0000c04160016802700178018001018a010757686973706572900101980101a00101aa0106477565737473b00101bd0100004842c00107",
    )?;
    Ok(())
}

#[test]
fn settings() -> TestResult {
    same(
        &ListEntitiesNumberResponse {
            object_id: "delay".into(),
            key: 12,
            name: "Delay".into(),
            icon: "mdi:d".into(),
            min_value: 1.0,
            max_value: 60.0,
            step: 0.5,
            entity_category: 1,
            unit_of_measurement: "s".into(),
            mode: 2,
            device_class: "duration".into(),
            device_id: 7,
            ..ListEntitiesNumberResponse::default()
        },
        "0a0564656c6179150c0000001a0544656c61792a056d64693a64350000803f3d00007042450000003f50015a017360026a086475726174696f6e7007",
    )?;
    same(
        &NumberStateResponse {
            key: 12,
            state: 2.5,
            missing_state: true,
            device_id: 7,
        },
        "0d0c000000150000204018012007",
    )?;
    same(
        &NumberCommandRequest {
            key: 12,
            state: 2.5,
            device_id: 7,
        },
        "0d0c00000015000020401807",
    )?;
    same(
        &ListEntitiesSelectResponse {
            object_id: "mode".into(),
            key: 13,
            name: "Mode".into(),
            icon: "mdi:m".into(),
            options: vec!["Calm".into(), "Party".into()],
            entity_category: 1,
            device_id: 7,
            ..ListEntitiesSelectResponse::default()
        },
        "0a046d6f6465150d0000001a044d6f64652a056d64693a6d320443616c6d3205506172747940014807",
    )?;
    same(
        &SelectStateResponse {
            key: 13,
            state: "Calm".into(),
            missing_state: true,
            device_id: 7,
        },
        "0d0d000000120443616c6d18012007",
    )?;
    same(
        &SelectCommandRequest {
            key: 13,
            state: "Party".into(),
            device_id: 7,
        },
        "0d0d000000120550617274791807",
    )?;
    Ok(())
}

/// This one also says things that this crate leaves out.
#[test]
fn a_device_says_who_it_is() -> TestResult {
    let bytes = bytes(
        "120b6761726167652d6e6f64651a1130303a30303a35453a30303a35333a32312209323032362e31322e322a0a44656320312032303236320d6578616d706c6520626f6172643801420e6578616d706c652e6761726167654a03312e32505062074578616d706c656a0647617261676582010459617264980101a2010c080712045368656418022001aa010a0802120647617264656eb20109080112054472697665d00101",
    )?;
    let expected = DeviceInfoResponse {
        name: "garage-node".into(),
        mac_address: "00:00:5E:00:53:21".into(),
        esphome_version: "2026.12.2".into(),
        compilation_time: "Dec 1 2026".into(),
        model: "example board".into(),
        has_deep_sleep: true,
        project_name: "example.garage".into(),
        project_version: "1.2".into(),
        manufacturer: "Example".into(),
        friendly_name: "Garage".into(),
        suggested_area: "Yard".into(),
        devices: vec![SubDevice {
            device_id: 7,
            name: "Shed".into(),
            area_id: 2,
        }],
        areas: vec![AreaInfo {
            area_id: 2,
            name: "Garden".into(),
        }],
        area: Some(AreaInfo {
            area_id: 1,
            name: "Drive".into(),
        }),
    };
    assert_eq!(
        FromDevice::read(10, &bytes)?,
        FromDevice::DeviceInfo(expected)
    );
    Ok(())
}

fn bytes(hex: &str) -> Result<Vec<u8>, std::num::ParseIntError> {
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16))
        .collect()
}

#[test]
fn a_message_is_read_by_its_number() -> TestResult {
    fn read<M: Numbered>(message: &M) -> Result<FromDevice, prost::DecodeError> {
        let (number, body) = message.body();
        FromDevice::read(number, &body)
    }
    macro_rules! each {
        ($($as:ident $one:ident $message:ident)*) => {$(
            let message = $message { key: 3, device_id: 4, ..Default::default() };
            assert_eq!(read(&message)?, FromDevice::$as($as::$one(message)));
        )*};
    }
    each! {
        Listed BinarySensor ListEntitiesBinarySensorResponse
        Listed Button ListEntitiesButtonResponse
        Listed Climate ListEntitiesClimateResponse
        Listed Cover ListEntitiesCoverResponse
        Listed Fan ListEntitiesFanResponse
        Listed Light ListEntitiesLightResponse
        Listed Lock ListEntitiesLockResponse
        Listed Number ListEntitiesNumberResponse
        Listed Select ListEntitiesSelectResponse
        Listed Sensor ListEntitiesSensorResponse
        Listed Switch ListEntitiesSwitchResponse
        Listed TextSensor ListEntitiesTextSensorResponse
        Listed MediaPlayer ListEntitiesMediaPlayerResponse
        Listed AlarmControlPanel ListEntitiesAlarmControlPanelResponse
        Listed Text ListEntitiesTextResponse
        Listed Date ListEntitiesDateResponse
        Listed Time ListEntitiesTimeResponse
        Listed Event ListEntitiesEventResponse
        Listed Valve ListEntitiesValveResponse
        Listed DateTime ListEntitiesDateTimeResponse
        Listed Update ListEntitiesUpdateResponse
        Listed WaterHeater ListEntitiesWaterHeaterResponse
        State MediaPlayer MediaPlayerStateResponse
        State AlarmControlPanel AlarmControlPanelStateResponse
        State Text TextStateResponse
        State Date DateStateResponse
        State Time TimeStateResponse
        State Event EventResponse
        State Valve ValveStateResponse
        State DateTime DateTimeStateResponse
        State Update UpdateStateResponse
        State WaterHeater WaterHeaterStateResponse
        State BinarySensor BinarySensorStateResponse
        State Climate ClimateStateResponse
        State Cover CoverStateResponse
        State Fan FanStateResponse
        State Light LightStateResponse
        State Lock LockStateResponse
        State Number NumberStateResponse
        State Select SelectStateResponse
        State Sensor SensorStateResponse
        State Switch SwitchStateResponse
        State TextSensor TextSensorStateResponse
    }
    assert_eq!(read(&PingRequest {})?, FromDevice::PingRequest);
    assert_eq!(read(&PingResponse {})?, FromDevice::PingResponse);
    let goodbye = DisconnectRequest { reason: 1 };
    assert_eq!(read(&goodbye)?, FromDevice::DisconnectRequest(goodbye));
    assert_eq!(
        read(&DisconnectResponse {})?,
        FromDevice::DisconnectResponse
    );
    assert_eq!(
        read(&ListEntitiesDoneResponse {})?,
        FromDevice::ListEntitiesDone
    );
    assert_eq!(read(&GetTimeRequest {})?, FromDevice::GetTimeRequest);
    let hello = HelloResponse {
        api_version_major: 1,
        ..Default::default()
    };
    assert_eq!(read(&hello)?, FromDevice::Hello(hello));
    let wrong = AuthenticationResponse {
        invalid_password: true,
    };
    assert_eq!(read(&wrong)?, FromDevice::Authentication(wrong));
    Ok(())
}

/// A camera is one of the things nobody here knows more about. What is in the
/// body of such a message does not matter.
#[test]
fn a_message_nobody_knows_is_no_error() -> TestResult {
    assert_eq!(FromDevice::read(43, b"\xff")?, FromDevice::ListedOther);
    for number in [0, 29, 41, 93, 5000, u32::MAX] {
        assert_eq!(
            FromDevice::read(number, b"\xff")?,
            FromDevice::Other(number)
        );
    }
    Ok(())
}

/// One field of each type of the wire, with numbers nobody has used yet.
#[test]
fn fields_of_newer_devices_are_skipped() -> TestResult {
    let newer = bytes(
        "0d09000000\
        a03f9601\
        a13f0102030405060708\
        aa3f03616263\
        ad3f01020304\
        1001",
    )?;
    let expected = SwitchStateResponse {
        key: 9,
        state: true,
        ..Default::default()
    };
    assert_eq!(SwitchStateResponse::decode(newer.as_slice())?, expected);
    Ok(())
}

/// Older devices write lists of numbers one by one, newer ones in one piece.
#[test]
fn a_list_of_numbers_can_be_written_in_two_ways() -> TestResult {
    let one_by_one = ListEntitiesLightResponse::decode(bytes("60236033")?.as_slice())?;
    let in_one_piece = ListEntitiesLightResponse::decode(bytes("62022333")?.as_slice())?;
    assert_eq!(one_by_one.supported_color_modes, [35, 51]);
    assert_eq!(one_by_one, in_one_piece);
    Ok(())
}

#[test]
fn what_is_no_message_is_an_error() -> TestResult {
    for (why, broken) in [
        ("a number that is cut off", "0d0900"),
        ("a text that is longer than the message", "120548"),
        ("a text that is none", "1202c328"),
        ("a number that does not end", "18ffffffffffffffffffffff01"),
        ("a field without a number", "0001"),
        ("a type nobody knows", "0f"),
        ("a text where a truth value belongs", "1a0101"),
    ] {
        let read = FromDevice::read(27, &bytes(broken)?);
        assert!(read.is_err(), "{why}: {read:?}");
    }
    Ok(())
}
