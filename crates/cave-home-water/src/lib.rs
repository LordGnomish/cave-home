//! `cave-home-water` — the water of a home (ADR-013).
//!
//! - [`opensprinkler`] brings the controller of a garden into the running home:
//!   its stations are valves, its programmes switches, and rules water the lawn.
//!   This is the part that `cave-home run` uses.
//! - The rest is plain logic without a device: whether a circuit is to be
//!   watered now and for how long ([`decision`], [`zone`]), one circuit after the
//!   other ([`schedule`]), and whether as much water flows as should ([`flow`]),
//!   in English, German and Turkish ([`label`]). **Nothing uses it yet.** An
//!   `OpenSprinkler` decides all that by itself; this is for valves that have no
//!   controller.
//!
//! What is missing is in `parity.manifest.toml`, where the facts come from in
//! `SOURCES.md`.
//!
//! # Example
//!
//! ```
//! use cave_home_water::{decide, plan_run, Zone, ZoneState, Lang};
//!
//! // A 10-minute front-garden circuit that skips when soil is above 40% moist.
//! let front = Zone::new(1, "Front garden", 600, Some(40.0), None).unwrap();
//!
//! // Dry soil, no rain, full-season runtime, inside the morning window.
//! let decision = decide(&front, ZoneState::Idle, Some(20.0), false, 100, true);
//! assert!(decision.water);
//! assert_eq!(decision.runtime_seconds, 600);
//!
//! // The household sees a plain-language plan, never a runtime in seconds.
//! let plan = plan_run([(&front, decision)]);
//! println!("{}", plan.summary(Lang::En));
//! ```

pub mod decision;
pub mod flow;
pub mod label;
pub mod opensprinkler;
pub mod schedule;
pub mod zone;

pub use decision::{SkipReason, WaterDecision, apply_seasonal_adjust, decide};
pub use flow::{FlowFault, detect};
pub use label::Lang;
pub use schedule::{RunPlan, RunStep, plan_run};
pub use zone::{Zone, ZoneError, ZoneState};

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Charter §6.3: no implementation jargon may leak into any user-facing
    /// string this crate produces. We exercise every localised surface in all
    /// three languages and assert none contains a banned term. Mirrors the
    /// air-quality crate's `ui_strings_carry_no_implementation_jargon`.
    #[test]
    fn ui_strings_carry_no_implementation_jargon() -> TestResult {
        const BANNED: &[&str] = &[
            "valve",
            "GPIO",
            "MQTT",
            "entity_id",
            "Zigbee",
            "Z-Wave",
            "Modbus",
            "M-Bus",
            "OpenSprinkler",
            "Rachio",
            "lpm",
            "seconds",
            "threshold",
            "flow rate",
            "API",
            "pod",
            "kubelet",
        ];
        let langs = [Lang::En, Lang::De, Lang::Tr];

        let zone = Zone::new(1, "the back garden", 600, Some(40.0), None)?;

        let mut strings: Vec<String> = Vec::new();

        for lang in langs {
            // Zone label.
            strings.push(zone.friendly_label(lang));
            // Every skip reason's explanation.
            for reason in [
                SkipReason::SoilMoistSufficient,
                SkipReason::RainDelay,
                SkipReason::ZoneDisabled,
                SkipReason::OutsideWindow,
                SkipReason::SeasonalZero,
            ] {
                strings.push(reason.explain(lang).to_string());
            }
            // Decision explanations (watering + a skip).
            let watering = decide(&zone, ZoneState::Idle, Some(10.0), false, 100, true);
            let skipped = decide(&zone, ZoneState::Idle, Some(90.0), false, 100, true);
            strings.push(watering.explain(&zone, lang));
            strings.push(skipped.explain(&zone, lang));
            // Every flow-fault alert.
            for fault in [FlowFault::Healthy, FlowFault::NoFlow, FlowFault::OverFlow] {
                strings.push(fault.alert("the back garden", lang));
            }
            // Run-plan summaries (with steps and empty).
            let plan = plan_run([(&zone, watering)]);
            strings.push(plan.summary(lang));
            strings.push(
                RunPlan {
                    steps: Vec::new(),
                    total_seconds: 0,
                }
                .summary(lang),
            );
        }

        for text in &strings {
            for banned in BANNED {
                assert!(
                    !text.to_lowercase().contains(&banned.to_lowercase()),
                    "user-facing string leaks jargon {banned:?}: {text:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn engine_produces_a_complete_morning_plan() -> TestResult {
        // A small garden: front lawn (dry), beds (already moist), terrace (dry).
        let lawn = Zone::new(1, "Front lawn", 600, Some(40.0), Some(10.0))?;
        let beds = Zone::new(2, "Vegetable beds", 900, Some(40.0), None)?;
        let terrace = Zone::new(3, "Terrace pots", 300, None, None)?;

        let lawn_d = decide(&lawn, ZoneState::Idle, Some(15.0), false, 120, true);
        let beds_d = decide(&beds, ZoneState::Idle, Some(70.0), false, 120, true);
        let terrace_d = decide(&terrace, ZoneState::Idle, None, false, 120, true);

        // Beds skip (moist); lawn + terrace water at 120% season.
        assert_eq!(beds_d.reason, Some(SkipReason::SoilMoistSufficient));
        let plan = plan_run([(&lawn, lawn_d), (&beds, beds_d), (&terrace, terrace_d)]);
        assert_eq!(plan.steps.len(), 2);
        // 120% of 600 = 720, 120% of 300 = 360 -> 1080 s.
        assert_eq!(plan.total_seconds, 1080);

        // Flow check on the lawn: 10 lpm expected, 0 measured -> stuck valve.
        let fault = detect(10.0, 0.0, 0.2).ok_or("judgement possible")?;
        assert_eq!(fault, FlowFault::NoFlow);
        assert!(fault.is_fault());
        Ok(())
    }
}
