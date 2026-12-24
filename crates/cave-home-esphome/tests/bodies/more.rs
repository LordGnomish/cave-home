// SPDX-License-Identifier: Apache-2.0
//! Valves, texts, dates and times, updates, water heaters, alarms and media
//! players, compared in the same way.

use crate::{TestResult, same};
use cave_home_esphome::messages::*;

#[test]
fn a_media_player() -> TestResult {
    same(
        &ListEntitiesMediaPlayerResponse {
            object_id: "radio".into(),
            key: 20,
            name: "Radio".into(),
            icon: "mdi:r".into(),
            disabled_by_default: true,
            entity_category: 1,
            supports_pause: true,
            device_id: 7,
            feature_flags: 12,
        },
        "0a05726164696f15140000001a05526164696f2a056d64693a723001380140015007580c",
    )?;
    same(
        &MediaPlayerStateResponse {
            key: 20,
            state: 2,
            volume: 0.5,
            muted: true,
            device_id: 7,
        },
        "0d1400000010021d0000003f20012807",
    )?;
    Ok(())
}

#[test]
fn an_alarm() -> TestResult {
    same(
        &ListEntitiesAlarmControlPanelResponse {
            object_id: "alarm".into(),
            key: 21,
            name: "Alarm".into(),
            icon: "mdi:a".into(),
            entity_category: 1,
            supported_features: 3,
            requires_code: true,
            requires_code_to_arm: true,
            device_id: 7,
            ..ListEntitiesAlarmControlPanelResponse::default()
        },
        "0a05616c61726d15150000001a05416c61726d2a056d64693a6138014003480150015807",
    )?;
    same(
        &AlarmControlPanelStateResponse {
            key: 21,
            state: 2,
            device_id: 7,
        },
        "0d1500000010021807",
    )?;
    Ok(())
}

#[test]
fn a_text() -> TestResult {
    same(
        &ListEntitiesTextResponse {
            object_id: "greeting".into(),
            key: 22,
            name: "Greeting".into(),
            icon: "mdi:g".into(),
            entity_category: 1,
            min_length: 1,
            max_length: 20,
            pattern: "[a-z]+".into(),
            mode: 1,
            device_id: 7,
            ..ListEntitiesTextResponse::default()
        },
        "0a086772656574696e6715160000001a084772656574696e672a056d64693a6738014001481452065b612d7a5d2b58016007",
    )?;
    same(
        &TextStateResponse {
            key: 22,
            state: "hello".into(),
            missing_state: true,
            device_id: 7,
        },
        "0d16000000120568656c6c6f18012007",
    )?;
    Ok(())
}

#[test]
fn a_date() -> TestResult {
    same(
        &ListEntitiesDateResponse {
            object_id: "day".into(),
            key: 23,
            name: "Day".into(),
            icon: "mdi:d".into(),
            entity_category: 1,
            device_id: 7,
            ..ListEntitiesDateResponse::default()
        },
        "0a0364617915170000001a034461792a056d64693a6438014007",
    )?;
    same(
        &DateStateResponse {
            key: 23,
            missing_state: true,
            year: 2026,
            month: 12,
            day: 23,
            device_id: 7,
        },
        "0d17000000100118ea0f200c28173007",
    )?;
    Ok(())
}

#[test]
fn a_time() -> TestResult {
    same(
        &ListEntitiesTimeResponse {
            object_id: "wake".into(),
            key: 24,
            name: "Wake".into(),
            icon: "mdi:w".into(),
            entity_category: 1,
            device_id: 7,
            ..ListEntitiesTimeResponse::default()
        },
        "0a0477616b6515180000001a0457616b652a056d64693a7738014007",
    )?;
    same(
        &TimeStateResponse {
            key: 24,
            missing_state: true,
            hour: 6,
            minute: 45,
            second: 30,
            device_id: 7,
        },
        "0d1800000010011806202d281e3007",
    )?;
    Ok(())
}

#[test]
fn an_event() -> TestResult {
    same(
        &ListEntitiesEventResponse {
            object_id: "bell".into(),
            key: 25,
            name: "Bell".into(),
            icon: "mdi:b".into(),
            entity_category: 1,
            device_class: "doorbell".into(),
            event_types: vec!["press".into(), "hold".into()],
            device_id: 7,
            ..ListEntitiesEventResponse::default()
        },
        "0a0462656c6c15190000001a0442656c6c2a056d64693a6238014208646f6f7262656c6c4a0570726573734a04686f6c645007",
    )?;
    same(
        &EventResponse {
            key: 25,
            event_type: "hold".into(),
            device_id: 7,
        },
        "0d190000001204686f6c641807",
    )?;
    Ok(())
}

#[test]
fn a_valve() -> TestResult {
    same(
        &ListEntitiesValveResponse {
            object_id: "water".into(),
            key: 26,
            name: "Water".into(),
            icon: "mdi:v".into(),
            entity_category: 1,
            device_class: "water".into(),
            assumed_state: true,
            supports_position: true,
            supports_stop: true,
            device_id: 7,
            ..ListEntitiesValveResponse::default()
        },
        "0a057761746572151a0000001a0557617465722a056d64693a763801420577617465724801500158016007",
    )?;
    same(
        &ValveStateResponse {
            key: 26,
            position: 0.5,
            current_operation: 1,
            device_id: 7,
        },
        "0d1a000000150000003f18012007",
    )?;
    Ok(())
}

#[test]
fn a_date_with_a_time() -> TestResult {
    same(
        &ListEntitiesDateTimeResponse {
            object_id: "start".into(),
            key: 27,
            name: "Start".into(),
            icon: "mdi:s".into(),
            entity_category: 1,
            device_id: 7,
            ..ListEntitiesDateTimeResponse::default()
        },
        "0a057374617274151b0000001a0553746172742a056d64693a7338014007",
    )?;
    same(
        &DateTimeStateResponse {
            key: 27,
            missing_state: true,
            epoch_seconds: 1000,
            device_id: 7,
        },
        "0d1b00000010011de80300002007",
    )?;
    Ok(())
}

#[test]
fn an_update() -> TestResult {
    same(
        &ListEntitiesUpdateResponse {
            object_id: "software".into(),
            key: 28,
            name: "Software".into(),
            icon: "mdi:u".into(),
            entity_category: 1,
            device_class: "firmware".into(),
            device_id: 7,
            ..ListEntitiesUpdateResponse::default()
        },
        "0a08736f667477617265151c0000001a08536f6674776172652a056d64693a75380142086669726d776172654807",
    )?;
    same(
        &UpdateStateResponse {
            key: 28,
            missing_state: true,
            in_progress: true,
            has_progress: true,
            progress: 40.0,
            current_version: "1.2".into(),
            latest_version: "1.10".into(),
            title: "Example".into(),
            release_summary: "New".into(),
            release_url: "https://example.com/1.10".into(),
            device_id: 7,
        },
        "0d1c0000001001180120012d000020423203312e323a04312e313042074578616d706c654a034e6577521868747470733a2f2f6578616d706c652e636f6d2f312e31305807",
    )?;
    Ok(())
}

#[test]
fn a_water_heater() -> TestResult {
    same(
        &ListEntitiesWaterHeaterResponse {
            object_id: "boiler".into(),
            key: 29,
            name: "Boiler".into(),
            icon: "mdi:b".into(),
            entity_category: 1,
            device_id: 7,
            min_temperature: 30.0,
            max_temperature: 65.0,
            target_temperature_step: 0.5,
            supported_modes: vec![0, 1, 5],
            supported_features: 31,
            temperature_unit: 2,
            ..ListEntitiesWaterHeaterResponse::default()
        },
        "0a06626f696c6572151d0000001a06426f696c657222056d64693a6230013807450000f0414d00008242550000003f5a03000105601f6802",
    )?;
    same(
        &WaterHeaterStateResponse {
            key: 29,
            current_temperature: 48.5,
            target_temperature: 55.0,
            mode: 1,
            device_id: 7,
            state: 3,
            missing_state: true,
        },
        "0d1d00000015000042421d00005c422001280730034801",
    )?;
    Ok(())
}

/// What the home asks of them.
#[test]
fn what_they_are_told() -> TestResult {
    same(
        &MediaPlayerCommandRequest {
            key: 20,
            has_command: true,
            command: 12,
            has_volume: true,
            volume: 0.5,
            has_media_url: true,
            media_url: "http://example.com/a.mp3".into(),
            has_announcement: true,
            announcement: true,
            device_id: 7,
        },
        "0d140000001001180c20012d0000003f30013a18687474703a2f2f6578616d706c652e636f6d2f612e6d7033\
         400148015007",
    )?;
    same(
        &AlarmControlPanelCommandRequest {
            key: 21,
            command: 6,
            code: "2580".into(),
            device_id: 7,
        },
        "0d1500000010061a04323538302007",
    )?;
    same(
        &TextCommandRequest {
            key: 22,
            state: "hello".into(),
            device_id: 7,
        },
        "0d16000000120568656c6c6f1807",
    )?;
    same(
        &DateCommandRequest {
            key: 23,
            year: 2026,
            month: 12,
            day: 24,
            device_id: 7,
        },
        "0d1700000010ea0f180c20182807",
    )?;
    same(
        &TimeCommandRequest {
            key: 24,
            hour: 6,
            minute: 30,
            second: 15,
            device_id: 7,
        },
        "0d180000001006181e200f2807",
    )?;
    same(
        &ValveCommandRequest {
            key: 26,
            has_position: true,
            position: 0.25,
            stop: true,
            device_id: 7,
        },
        "0d1a00000010011d0000803e20012807",
    )?;
    same(
        &DateTimeCommandRequest {
            key: 27,
            epoch_seconds: 1_782_000_000,
            device_id: 7,
        },
        "0d1b000000158029376a1807",
    )?;
    same(
        &UpdateCommandRequest {
            key: 28,
            command: 1,
            device_id: 7,
        },
        "0d1c00000010011807",
    )?;
    same(
        &WaterHeaterCommandRequest {
            key: 29,
            has_fields: 99,
            mode: 5,
            target_temperature: 55.5,
            device_id: 7,
            state: 3,
        },
        "0d1d000000106318052500005e4228073003",
    )
}

/// What is secret, or may be, is not in what is printed.
#[test]
fn what_nobody_is_to_read() {
    let secret = || "2580".to_owned();
    let printed = [
        format!("{:?}", AuthenticationRequest { password: secret() }),
        format!(
            "{:?}",
            LockCommandRequest {
                key: 1,
                code: secret(),
                ..LockCommandRequest::default()
            }
        ),
        format!(
            "{:?}",
            AlarmControlPanelCommandRequest {
                key: 1,
                code: secret(),
                ..AlarmControlPanelCommandRequest::default()
            }
        ),
        format!(
            "{:?}",
            TextCommandRequest {
                key: 1,
                state: secret(),
                ..TextCommandRequest::default()
            }
        ),
        format!(
            "{:?}",
            State::Text(TextStateResponse {
                key: 1,
                state: secret(),
                ..TextStateResponse::default()
            })
        ),
    ];
    for printed in printed {
        assert!(!printed.contains("2580"), "{printed}");
        assert!(printed.contains(": .."), "{printed}");
    }
}
