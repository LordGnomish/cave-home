// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
//
//! The meter models: 201 to 204 with whole numbers and scale factors, 211 to
//! 214 with floating point numbers. Where each value is comes from the
//! definitions of the models, <https://github.com/sunspec/models>
//! (`json/model_203.json`, `json/model_213.json`), counted from the first
//! register behind the head of the model:
//!
//! | value | 201 to 204 | 211 to 214 |
//! |---|---|---|
//! | `W`, power of all phases | 16, scale 20 | 26 |
//! | `TotWhExp`, `TotWhImp` | 36 and 44, scale 52 | 58 and 66 |
//! | `Evt` | 103 | 122 |

use cave_home_solar_sunspec::{DecodeError, MeterReading, decode_meter};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// What a meter of model 203 says: 105 registers.
fn build_meter_203() -> Vec<u16> {
    let mut p = vec![0u16; 105];

    // --- Total AC current: A raw = 250, A_SF = -1  =>  25.0 A ---
    p[0] = 250; // A raw (int16)
    p[4] = 0xFFFF; // A_SF = -1 (int16, two's complement)

    // --- Total real power: W raw = 1500, W_SF = 0  =>  1500 W ---
    p[16] = 1500u16; // W raw (int16)
    p[20] = 0; // W_SF = 0  => 1500 * 10^0 = 1500 W

    // --- Total real energy exported: TotWhExp acc32 ---
    // 0x0000_2710 = 10_000  =>  with TotWh_SF = 0  =>  10_000 Wh
    p[36] = 0x0000; // TotWhExp hi word
    p[37] = 0x2710; // TotWhExp lo word  => 0x00002710 = 10_000

    // --- Total real energy imported: TotWhImp acc32 ---
    // high = 0x0001, low = 0x86A0  =>  0x000186A0 = 100_000 Wh
    p[44] = 0x0001; // TotWhImp hi word
    p[45] = 0x86A0; // TotWhImp lo word  => 0x000186A0 = 100_000

    // --- Energy scale factor: TotWh_SF = 0  => energy as-is in Wh ---
    p[52] = 0; // TotWh_SF = 0

    // --- Meter event flags: 0 => no events present ---
    p[103] = 0x0000; // Evt hi
    p[104] = 0x0000; // Evt lo

    p
}

#[test]
fn decode_model_203_total_real_power_scaled() -> TestResult {
    let p = build_meter_203();
    let r: MeterReading = decode_meter(203, &p)?;

    // W raw 1500 * 10^(W_SF=0) = 1500 W
    assert!((r.total_real_power_w.ok_or("point is implemented")? - 1500.0).abs() < 1e-6);
    Ok(())
}

#[test]
fn decode_model_203_power_scale_factor_applied() -> TestResult {
    // W_SF = 1  =>  1500 * 10^1 = 15_000 W
    let mut p = build_meter_203();
    p[16] = 1500u16; // W raw
    p[20] = 1; // W_SF = 1
    let r = decode_meter(203, &p)?;
    assert!((r.total_real_power_w.ok_or("point is implemented")? - 15_000.0).abs() < 1e-6);
    Ok(())
}

#[test]
fn decode_model_203_imported_energy_acc32() -> TestResult {
    let p = build_meter_203();
    let r = decode_meter(203, &p)?;

    // TotWhImp: hi=0x0001, lo=0x86A0 => 0x000186A0 = 100_000; TotWh_SF=0 => 100_000 Wh
    assert!((r.total_energy_imported_wh.ok_or("point is implemented")? - 100_000.0).abs() < 1e-6);
    Ok(())
}

#[test]
fn decode_model_203_exported_energy_acc32() -> TestResult {
    let p = build_meter_203();
    let r = decode_meter(203, &p)?;

    // TotWhExp: 0x00002710 = 10_000; TotWh_SF=0 => 10_000 Wh
    assert!((r.total_energy_exported_wh.ok_or("point is implemented")? - 10_000.0).abs() < 1e-6);
    Ok(())
}

#[test]
fn decode_model_203_no_events_present() -> TestResult {
    let p = build_meter_203();
    let r = decode_meter(203, &p)?;
    // Evt = 0 => no meter events flagged.
    assert!(!r.has_event);
    Ok(())
}

#[test]
fn decode_model_203_event_flag_present() -> TestResult {
    let mut p = build_meter_203();
    p[103] = 0x0000;
    p[104] = 0x0004; // some non-zero event bit set
    let r = decode_meter(203, &p)?;
    assert!(r.has_event);
    Ok(())
}

#[test]
fn never_accumulated_import_energy_is_none() -> TestResult {
    // acc32 == 0 is the SunSpec "not accumulated" sentinel => None, not 0.
    let mut p = build_meter_203();
    p[44] = 0;
    p[45] = 0;
    let r = decode_meter(203, &p)?;
    assert!(r.total_energy_imported_wh.is_none());
    Ok(())
}

#[test]
fn unimplemented_power_is_none() -> TestResult {
    // int16 sentinel 0x8000 => the meter does not implement total real power.
    let mut p = build_meter_203();
    p[16] = 0x8000; // INT16 not-implemented sentinel
    let r = decode_meter(203, &p)?;
    assert!(r.total_real_power_w.is_none());
    Ok(())
}

#[test]
fn truncated_payload_is_error_not_panic() {
    // Too short to reach the energy/event block => OutOfBounds, never a panic.
    let p = vec![0u16; 30];
    assert!(matches!(
        decode_meter(203, &p),
        Err(DecodeError::OutOfBounds { .. })
    ));
}

#[test]
fn non_meter_model_id_rejected() {
    let p = build_meter_203();
    assert!(matches!(
        decode_meter(103, &p),
        Err(DecodeError::UnsupportedModel { model_id: 103 })
    ));
}

#[test]
fn meter_reading_decode_integer_associated_fn() -> TestResult {
    // Mirror InverterReading::decode_integer — the associated constructor the
    // free `decode_meter` dispatches to.
    let p = build_meter_203();
    let r = MeterReading::decode_integer(203, &p)?;
    assert!((r.total_real_power_w.ok_or("point is implemented")? - 1500.0).abs() < 1e-6);
    Ok(())
}

#[test]
fn every_kind_of_wiring_is_read_the_same_way() -> TestResult {
    let p = build_meter_203();
    for model_id in 201..=204 {
        let r = decode_meter(model_id, &p)?;
        assert_eq!(r.total_real_power_w, Some(1500.0), "model {model_id}");
        assert_eq!(r.total_energy_exported_wh, Some(10_000.0));
    }
    Ok(())
}

/// Put `value` into two registers from `at` on.
fn put(p: &mut [u16], at: usize, value: f32) {
    for (register, bytes) in p[at..].iter_mut().zip(value.to_be_bytes().chunks_exact(2)) {
        *register = u16::from_be_bytes([bytes[0], bytes[1]]);
    }
}

#[test]
fn a_meter_with_floating_point_numbers() -> TestResult {
    let mut p = vec![0u16; 124];
    put(&mut p, 26, -2480.5);
    put(&mut p, 58, 1_250_000.0);
    put(&mut p, 66, 640_000.0);
    p[123] = 0x0080;
    for model_id in 211..=214 {
        let r = decode_meter(model_id, &p)?;
        assert_eq!(r.total_real_power_w, Some(-2480.5), "model {model_id}");
        assert_eq!(r.total_energy_exported_wh, Some(1_250_000.0));
        assert_eq!(r.total_energy_imported_wh, Some(640_000.0));
        assert!(r.has_event);
    }
    Ok(())
}

/// A set of flags whose highest bit is set is one the meter does not have.
#[test]
fn a_meter_without_flags_has_no_event() -> TestResult {
    let mut p = build_meter_203();
    for flags in [[0xFFFF, 0xFFFF], [0x8000, 0]] {
        p[103..105].copy_from_slice(&flags);
        assert!(!decode_meter(203, &p)?.has_event);
    }
    Ok(())
}
