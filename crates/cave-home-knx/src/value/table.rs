// SPDX-License-Identifier: Apache-2.0
// Portions of xknx (MIT): copyright Julius Mittenzwei, Matthias Alphart, Marvin Wichmann and the authors of xknx
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
//! The types a sensor can have. Names, numbers, units and limits are those of
//! xknx (`xknx/dpt/`, MIT), the classes those Home Assistant gives them
//! (`components/knx/dpt.py`, Apache-2.0), in the releases that
//! `parity.manifest.toml` names.

use super::ValueType;
use crate::dpt::dpt9;

/// All of them, in the order of their numbers.
pub(super) static ALL: [ValueType; 174] = [
    ValueType::new(4, Some(1), "character").no_state_class(),
    ValueType::new(4, Some(2), "character_latin_1").no_state_class(),
    ValueType::new(5, None, "1byte_unsigned"),
    ValueType::new(5, Some(1), "percent")
        .unit("%")
        .within(0.0, 100.0),
    ValueType::new(5, Some(3), "angle")
        .unit("°")
        .state_class("measurement_angle")
        .within(0.0, 360.0),
    ValueType::new(5, Some(4), "percentU8").unit("%"),
    ValueType::new(5, Some(5), "decimal_factor"),
    ValueType::new(5, Some(6), "tariff")
        .no_state_class()
        .within(0.0, 254.0),
    ValueType::new(5, Some(10), "pulse").unit("counter pulses"),
    ValueType::new(5, Some(100), "fan_stage"),
    ValueType::new(6, None, "1byte_signed"),
    ValueType::new(6, Some(1), "percentV8").unit("%"),
    ValueType::new(6, Some(10), "counter_pulses").unit("counter pulses"),
    ValueType::new(7, None, "2byte_unsigned"),
    ValueType::new(7, Some(1), "pulse_2byte").unit("pulses"),
    ValueType::new(7, Some(2), "time_period_msec").unit("ms"),
    ValueType::new(7, Some(3), "time_period_10msec").unit("ms"),
    ValueType::new(7, Some(4), "time_period_100msec").unit("ms"),
    ValueType::new(7, Some(5), "time_period_sec").unit("s"),
    ValueType::new(7, Some(6), "time_period_min").unit("min"),
    ValueType::new(7, Some(7), "time_period_hrs").unit("h"),
    ValueType::new(7, Some(10), "prop_data_type").no_state_class(),
    ValueType::new(7, Some(11), "length_mm")
        .unit("mm")
        .device_class("distance"),
    ValueType::new(7, Some(12), "current")
        .unit("mA")
        .device_class("current"),
    ValueType::new(7, Some(13), "brightness")
        .unit("lx")
        .device_class("illuminance"),
    ValueType::new(7, Some(600), "color_temperature").unit("K"),
    ValueType::new(8, None, "2byte_signed"),
    ValueType::new(8, Some(1), "pulse_2byte_signed").unit("pulses"),
    ValueType::new(8, Some(2), "delta_time_ms").unit("ms"),
    ValueType::new(8, Some(3), "delta_time_10ms").unit("ms"),
    ValueType::new(8, Some(4), "delta_time_100ms").unit("ms"),
    ValueType::new(8, Some(5), "delta_time_sec").unit("s"),
    ValueType::new(8, Some(6), "delta_time_min").unit("min"),
    ValueType::new(8, Some(7), "delta_time_hrs").unit("h"),
    ValueType::new(8, Some(10), "percentV16").unit("%"),
    ValueType::new(8, Some(11), "rotation_angle")
        .unit("°")
        .state_class("measurement_angle"),
    ValueType::new(8, Some(12), "length_m")
        .unit("m")
        .device_class("distance"),
    ValueType::new(9, None, "2byte_float"),
    ValueType::new(9, Some(1), "temperature")
        .unit("°C")
        .device_class("temperature")
        .within(-273.0, dpt9::MAX),
    ValueType::new(9, Some(2), "temperature_difference_2byte")
        .unit("K")
        .device_class("temperature_delta"),
    ValueType::new(9, Some(3), "temperature_a").unit("K/h"),
    ValueType::new(9, Some(4), "illuminance")
        .unit("lx")
        .device_class("illuminance")
        .within(0.0, dpt9::MAX),
    ValueType::new(9, Some(5), "wind_speed_ms")
        .unit("m/s")
        .device_class("wind_speed")
        .within(0.0, dpt9::MAX),
    ValueType::new(9, Some(6), "pressure_2byte")
        .unit("Pa")
        .device_class("pressure")
        .within(0.0, dpt9::MAX),
    ValueType::new(9, Some(7), "humidity")
        .unit("%")
        .device_class("humidity")
        .within(0.0, dpt9::MAX),
    ValueType::new(9, Some(8), "ppm")
        .unit("ppm")
        .within(0.0, dpt9::MAX),
    ValueType::new(9, Some(9), "air_flow").unit("m³/h"),
    ValueType::new(9, Some(10), "time_1").unit("s"),
    ValueType::new(9, Some(11), "time_2").unit("ms"),
    ValueType::new(9, Some(20), "voltage")
        .unit("mV")
        .device_class("voltage"),
    ValueType::new(9, Some(21), "curr")
        .unit("mA")
        .device_class("current"),
    ValueType::new(9, Some(22), "power_density").unit("W/m²"),
    ValueType::new(9, Some(23), "kelvin_per_percent").unit("K/%"),
    ValueType::new(9, Some(24), "power_2byte")
        .unit("kW")
        .device_class("power"),
    ValueType::new(9, Some(25), "volume_flow")
        .unit("L/h")
        .device_class("volume_flow_rate"),
    ValueType::new(9, Some(26), "rain_amount")
        .unit("L/m²")
        .state_class("total_increasing"),
    ValueType::new(9, Some(27), "temperature_f")
        .unit("°F")
        .device_class("temperature")
        .within(-459.6, dpt9::MAX),
    ValueType::new(9, Some(28), "wind_speed_kmh")
        .unit("km/h")
        .device_class("wind_speed")
        .within(0.0, dpt9::MAX),
    ValueType::new(9, Some(29), "absolute_humidity")
        .unit("g/m³")
        .device_class("absolute_humidity")
        .within(0.0, dpt9::MAX),
    ValueType::new(9, Some(30), "concentration_ugm3")
        .unit("μg/m³")
        .within(0.0, dpt9::MAX),
    ValueType::new(9, Some(60000), "enthalpy").unit("H"),
    ValueType::new(12, None, "4byte_unsigned"),
    ValueType::new(12, Some(1), "pulse_4_ucount").unit("counter pulses"),
    ValueType::new(12, Some(100), "long_time_period_sec").unit("s"),
    ValueType::new(12, Some(101), "long_time_period_min").unit("min"),
    ValueType::new(12, Some(102), "long_time_period_hrs").unit("h"),
    ValueType::new(12, Some(1200), "volume_liquid_litre")
        .unit("L")
        .device_class("volume")
        .state_class("total"),
    ValueType::new(12, Some(1201), "volume_m3")
        .unit("m³")
        .device_class("volume")
        .state_class("total"),
    ValueType::new(13, None, "4byte_signed"),
    ValueType::new(13, Some(1), "pulse_4byte").unit("counter pulses"),
    ValueType::new(13, Some(2), "flow_rate_m3h")
        .unit("m³/h")
        .device_class("volume_flow_rate"),
    ValueType::new(13, Some(10), "active_energy")
        .unit("Wh")
        .device_class("energy")
        .state_class("total"),
    ValueType::new(13, Some(11), "apparant_energy")
        .unit("VAh")
        .state_class("total"),
    ValueType::new(13, Some(12), "reactive_energy")
        .unit("varh")
        .device_class("reactive_energy")
        .state_class("total"),
    ValueType::new(13, Some(13), "active_energy_kwh")
        .unit("kWh")
        .device_class("energy")
        .state_class("total"),
    ValueType::new(13, Some(14), "apparant_energy_kvah").unit("kVAh"),
    ValueType::new(13, Some(15), "reactive_energy_kvarh")
        .unit("kvarh")
        .device_class("reactive_energy")
        .state_class("total"),
    ValueType::new(13, Some(16), "active_energy_mwh")
        .unit("MWh")
        .device_class("energy")
        .state_class("total"),
    ValueType::new(13, Some(100), "long_delta_timesec").unit("s"),
    ValueType::new(13, Some(1200), "delta_volume_liquid_litre")
        .unit("L")
        .device_class("volume")
        .state_class("total"),
    ValueType::new(13, Some(1201), "delta_volume_m3")
        .unit("m³")
        .device_class("volume")
        .state_class("total"),
    ValueType::new(14, None, "4byte_float"),
    ValueType::new(14, Some(0), "acceleration").unit("m/s²"),
    ValueType::new(14, Some(1), "acceleration_angular").unit("rad/s²"),
    ValueType::new(14, Some(2), "activation_energy").unit("J/mol"),
    ValueType::new(14, Some(3), "activity").unit("s⁻¹"),
    ValueType::new(14, Some(4), "mol").unit("mol"),
    ValueType::new(14, Some(5), "amplitude"),
    ValueType::new(14, Some(6), "angle_rad").unit("rad"),
    ValueType::new(14, Some(7), "angle_deg")
        .unit("°")
        .state_class("measurement_angle"),
    ValueType::new(14, Some(8), "angular_momentum").unit("J s"),
    ValueType::new(14, Some(9), "angular_velocity").unit("rad/s"),
    ValueType::new(14, Some(10), "area")
        .unit("m²")
        .device_class("area"),
    ValueType::new(14, Some(11), "capacitance").unit("F"),
    ValueType::new(14, Some(12), "charge_density_surface").unit("C/m²"),
    ValueType::new(14, Some(13), "charge_density_volume").unit("C/m³"),
    ValueType::new(14, Some(14), "compressibility").unit("m²/N"),
    ValueType::new(14, Some(15), "conductance").unit("S"),
    ValueType::new(14, Some(16), "electrical_conductivity").unit("S/m"),
    ValueType::new(14, Some(17), "density").unit("kg/m³"),
    ValueType::new(14, Some(18), "electric_charge").unit("C"),
    ValueType::new(14, Some(19), "electric_current")
        .unit("A")
        .device_class("current"),
    ValueType::new(14, Some(20), "electric_current_density").unit("A/m²"),
    ValueType::new(14, Some(21), "electric_dipole_moment").unit("C m"),
    ValueType::new(14, Some(22), "electric_displacement").unit("C/m²"),
    ValueType::new(14, Some(23), "electric_field_strength").unit("V/m"),
    ValueType::new(14, Some(24), "electric_flux").unit("c"),
    ValueType::new(14, Some(25), "electric_flux_density").unit("C/m²"),
    ValueType::new(14, Some(26), "electric_polarization").unit("C/m²"),
    ValueType::new(14, Some(27), "electric_potential")
        .unit("V")
        .device_class("voltage"),
    ValueType::new(14, Some(28), "electric_potential_difference")
        .unit("V")
        .device_class("voltage"),
    ValueType::new(14, Some(29), "electromagnetic_moment").unit("A m²"),
    ValueType::new(14, Some(30), "electromotive_force")
        .unit("V")
        .device_class("voltage"),
    ValueType::new(14, Some(31), "energy")
        .unit("J")
        .device_class("energy")
        .state_class("total_increasing"),
    ValueType::new(14, Some(32), "force").unit("N"),
    ValueType::new(14, Some(33), "frequency")
        .unit("Hz")
        .device_class("frequency"),
    ValueType::new(14, Some(34), "angular_frequency").unit("rad/s"),
    ValueType::new(14, Some(35), "heatcapacity").unit("J/K"),
    ValueType::new(14, Some(36), "heatflowrate").unit("W"),
    ValueType::new(14, Some(37), "heat_quantity")
        .unit("J")
        .device_class("energy_storage"),
    ValueType::new(14, Some(38), "impedance").unit("Ω"),
    ValueType::new(14, Some(39), "length")
        .unit("m")
        .device_class("distance"),
    ValueType::new(14, Some(40), "light_quantity").unit("lm s"),
    ValueType::new(14, Some(41), "luminance").unit("cd/m²"),
    ValueType::new(14, Some(42), "luminous_flux").unit("lm"),
    ValueType::new(14, Some(43), "luminous_intensity").unit("cd"),
    ValueType::new(14, Some(44), "magnetic_field_strength").unit("A/m"),
    ValueType::new(14, Some(45), "magnetic_flux").unit("Wb"),
    ValueType::new(14, Some(46), "magnetic_flux_density").unit("T"),
    ValueType::new(14, Some(47), "magnetic_moment").unit("A m²"),
    ValueType::new(14, Some(48), "magnetic_polarization").unit("T"),
    ValueType::new(14, Some(49), "magnetization").unit("A/m"),
    ValueType::new(14, Some(50), "magnetomotive_force").unit("A"),
    ValueType::new(14, Some(51), "mass")
        .unit("kg")
        .device_class("weight")
        .state_class("total"),
    ValueType::new(14, Some(52), "mass_flux").unit("kg/s"),
    ValueType::new(14, Some(53), "momentum").unit("N/s"),
    ValueType::new(14, Some(54), "phaseanglerad").unit("rad"),
    ValueType::new(14, Some(55), "phaseangledeg")
        .unit("°")
        .state_class("measurement_angle"),
    ValueType::new(14, Some(56), "power")
        .unit("W")
        .device_class("power"),
    ValueType::new(14, Some(57), "powerfactor").device_class("power_factor"),
    ValueType::new(14, Some(58), "pressure")
        .unit("Pa")
        .device_class("pressure"),
    ValueType::new(14, Some(59), "reactance").unit("Ω"),
    ValueType::new(14, Some(60), "resistance").unit("Ω"),
    ValueType::new(14, Some(61), "resistivity").unit("Ωm"),
    ValueType::new(14, Some(62), "self_inductance").unit("H"),
    ValueType::new(14, Some(63), "solid_angle").unit("sr"),
    ValueType::new(14, Some(64), "sound_intensity").unit("W/m²"),
    ValueType::new(14, Some(65), "speed")
        .unit("m/s")
        .device_class("speed"),
    ValueType::new(14, Some(66), "stress").unit("Pa"),
    ValueType::new(14, Some(67), "surface_tension").unit("N/m"),
    ValueType::new(14, Some(68), "common_temperature")
        .unit("°C")
        .device_class("temperature"),
    ValueType::new(14, Some(69), "absolute_temperature")
        .unit("K")
        .device_class("temperature"),
    ValueType::new(14, Some(70), "temperature_difference")
        .unit("K")
        .device_class("temperature_delta"),
    ValueType::new(14, Some(71), "thermal_capacity").unit("J/K"),
    ValueType::new(14, Some(72), "thermal_conductivity").unit("W/mK"),
    ValueType::new(14, Some(73), "thermoelectric_power").unit("V/K"),
    ValueType::new(14, Some(74), "time_seconds").unit("s"),
    ValueType::new(14, Some(75), "torque").unit("Nm"),
    ValueType::new(14, Some(76), "volume")
        .unit("m³")
        .device_class("volume")
        .state_class("total"),
    ValueType::new(14, Some(77), "volume_flux")
        .unit("m³/s")
        .device_class("volume_flow_rate"),
    ValueType::new(14, Some(78), "weight").unit("N"),
    ValueType::new(14, Some(79), "work").unit("J"),
    ValueType::new(14, Some(80), "apparent_power")
        .unit("VA")
        .device_class("apparent_power"),
    ValueType::new(14, Some(1200), "volume_flux_meter")
        .unit("m³/h")
        .device_class("volume_flow_rate"),
    ValueType::new(14, Some(1201), "volume_flux_ls")
        .unit("L/s")
        .device_class("volume_flow_rate"),
    ValueType::new(16, Some(0), "string").no_state_class(),
    ValueType::new(16, Some(1), "latin_1").no_state_class(),
    ValueType::new(17, Some(1), "scene_number").no_state_class(),
    ValueType::new(29, None, "8byte_signed"),
    ValueType::new(29, Some(10), "active_energy_8byte")
        .unit("Wh")
        .device_class("energy")
        .state_class("total"),
    ValueType::new(29, Some(11), "apparant_energy_8byte")
        .unit("VAh")
        .state_class("total"),
    ValueType::new(29, Some(12), "reactive_energy_8byte")
        .unit("varh")
        .device_class("reactive_energy")
        .state_class("total"),
    ValueType::new(234, Some(1), "language_code_alpha2").no_state_class(),
    ValueType::new(234, Some(2), "region_code_alpha2").no_state_class(),
];
