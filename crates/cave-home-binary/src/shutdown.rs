// SPDX-License-Identifier: Apache-2.0
//! Graceful-shutdown planning.
//!
//! Shutdown is the bring-up plan reversed: the household-facing surfaces stop
//! first (so nothing new arrives), then the pillars, then the core, the broker,
//! and finally the orchestration layer that hosts them all. This is **pure
//! planning** but for [`leave`] — the actual stop calls + signal handling live in
//! [`server`](crate::server) / [`supervisor`](crate::supervisor).

use crate::Component;
use crate::bootstrap::Plan;
use std::time::Duration;
use tokio::runtime::Runtime;

/// How long the end waits for what the system is still busy with.
const LAST: Duration = Duration::from_secs(1);

/// Ends `runtime`.
///
/// Everything that belongs to the home has stopped by then. What may be left is a question to the system that takes its time, for an address
/// in the network say, and nobody wants the answer any more.
pub fn leave(runtime: Runtime) {
    runtime.shutdown_timeout(LAST);
}

/// An ordered graceful-shutdown plan (the bring-up order, reversed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShutdownPlan {
    steps: Vec<Component>,
}

impl ShutdownPlan {
    /// Derive the shutdown plan from a bring-up [`Plan`] by reversing it.
    #[must_use]
    pub fn from_bootstrap(plan: &Plan) -> Self {
        let mut steps = plan.steps().to_vec();
        steps.reverse();
        Self { steps }
    }

    /// The shutdown steps, in stop order.
    #[must_use]
    pub fn steps(&self) -> &[Component] {
        &self.steps
    }

    /// Number of components to stop.
    #[must_use]
    pub fn len(&self) -> usize {
        self.steps.len()
    }

    /// Whether there is nothing to stop.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, ConfigLayer};
    use std::time::Instant;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn hub_plan() -> Result<Plan, Box<dyn std::error::Error>> {
        let cfg = Config::from_layers(&[ConfigLayer::defaults()])?;
        Ok(Plan::compute(&cfg)?)
    }

    /// The name server of the home does not answer.
    #[test]
    fn a_question_nobody_answers_does_not_hold_up_the_end() -> TestResult {
        let runtime = Runtime::new()?;
        let (answer, question) = std::sync::mpsc::channel::<()>();
        runtime.spawn_blocking(move || question.recv_timeout(Duration::from_secs(30)));
        // It has begun, and what is not blocked is done.
        std::thread::sleep(Duration::from_millis(50));
        let begun = Instant::now();
        leave(runtime);
        assert!(
            begun.elapsed() < Duration::from_secs(10),
            "{:?}",
            begun.elapsed()
        );
        drop(answer);
        Ok(())
    }

    #[test]
    fn shutdown_is_the_exact_reverse_of_bootstrap() -> TestResult {
        let boot = hub_plan()?;
        let down = ShutdownPlan::from_bootstrap(&boot);
        let mut expected = boot.steps().to_vec();
        expected.reverse();
        assert_eq!(down.steps(), expected.as_slice());
        assert_eq!(down.len(), boot.len());
        Ok(())
    }

    #[test]
    fn portal_stops_first_and_orchestration_last() -> TestResult {
        let down = ShutdownPlan::from_bootstrap(&hub_plan()?);
        assert_eq!(down.steps().first(), Some(&Component::Portal));
        assert_eq!(down.steps().last(), Some(&Component::Orchestration));
        Ok(())
    }

    #[test]
    fn double_reverse_returns_to_bootstrap_order() -> TestResult {
        let boot = hub_plan()?;
        let down = ShutdownPlan::from_bootstrap(&boot);
        // Reversing the shutdown plan reconstructs the bring-up order.
        let mut roundtrip = down.steps().to_vec();
        roundtrip.reverse();
        assert_eq!(roundtrip.as_slice(), boot.steps());
        Ok(())
    }
}
