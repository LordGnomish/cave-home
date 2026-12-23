// SPDX-License-Identifier: Apache-2.0
//! What goes by the clock: timers and plans, over a restart and with a clock
//! that somebody sets.

use crate::support::{Lived, TestResult, for_entity, until};
use serde_json::json;
use std::time::Duration;
use time::macros::datetime;

const TIMERS: &str = "timer:\n  kept: {duration: 600, restore: true}\n  lost: {duration: 600}\n";

async fn start(lived: &Lived) -> TestResult {
    for id in ["timer.kept", "timer.lost"] {
        lived.call("timer.start", for_entity(id)).await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_timer_goes_on_after_a_restart() -> TestResult {
    let lived = Lived::new(TIMERS)?;
    start(&lived).await?;
    let end = lived.attribute("timer.kept", "finishes_at");
    let lived = lived.restart(TIMERS, Duration::from_secs(300)).await?;
    assert_eq!(lived.state("timer.kept").as_deref(), Some("active"));
    assert_eq!(lived.state("timer.lost").as_deref(), Some("idle"));
    assert_eq!(lived.attribute("timer.kept", "finishes_at"), end);
    lived.heard.take();
    lived.hands.pass(Duration::from_secs(290));
    assert_eq!(lived.state("timer.kept").as_deref(), Some("active"));
    lived.hands.pass(Duration::from_secs(20));
    lived.becomes("timer.kept", "idle").await?;
    until("the end is heard", || lived.heard.has("timer.finished")).await?;
    let expected = json!({"entity_id": "timer.kept", "finished_at": end});
    assert_eq!(lived.heard.take()[0].1, expected);
    lived.stop().await
}

/// It was over while the home stood still, and the home hears that at the
/// start, with the time at which it was.
#[tokio::test]
async fn a_timer_that_is_over_after_a_restart_says_so() -> TestResult {
    let lived = Lived::new(TIMERS)?;
    start(&lived).await?;
    let end = lived.attribute("timer.kept", "finishes_at");
    let lived = lived.restart(TIMERS, Duration::from_secs(3600)).await?;
    assert_eq!(lived.state("timer.kept").as_deref(), Some("idle"));
    let expected = json!({"entity_id": "timer.kept", "finished_at": end});
    assert_eq!(
        lived.heard.take(),
        [("timer.finished".to_owned(), expected)]
    );
    lived.stop().await
}

/// A timer is a length of time: a clock that is set forward does not end it.
#[tokio::test]
async fn a_clock_that_is_set_forward_does_not_end_a_timer() -> TestResult {
    let lived = Lived::new(TIMERS)?;
    start(&lived).await?;
    lived.hands.set(datetime!(2025-03-03 18:00 UTC));
    lived.hands.pass(Duration::from_secs(300));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(lived.state("timer.kept").as_deref(), Some("active"));
    lived.hands.pass(Duration::from_secs(301));
    lived.becomes("timer.kept", "idle").await?;
    lived.stop().await
}

/// Somebody sets the clock back: the timer ends when the clock shows the time
/// it said, as in Home Assistant.
#[tokio::test]
async fn a_timer_ends_at_the_time_it_says() -> TestResult {
    let lived = Lived::new(TIMERS)?;
    start(&lived).await?;
    lived.hands.set(datetime!(2025-03-03 9:00 UTC));
    lived.hands.pass(Duration::from_secs(601));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(lived.state("timer.kept").as_deref(), Some("active"));
    lived.hands.pass(Duration::from_secs(3600));
    lived.becomes("timer.kept", "idle").await?;
    lived.stop().await
}

/// The time of a timer is up while the home is busy, and what it is busy with
/// is to start that timer again.
#[tokio::test(flavor = "multi_thread")]
async fn a_timer_that_is_started_in_its_last_moment_goes_on() -> TestResult {
    let lived = Lived::new(TIMERS)?;
    start(&lived).await?;
    let (home, hands) = (lived.home.clone(), lived.hands.clone());
    let runtime = tokio::runtime::Handle::current();
    let busy = std::thread::spawn(move || {
        let mut called = None;
        home.bus().in_turn(&mut || {
            hands.pass(Duration::from_secs(601));
            // Now it is waiting for its turn to say that it is over.
            std::thread::sleep(Duration::from_millis(200));
            let data = Some(for_entity("timer.kept"));
            let call = home.services().call("timer", "start", data, None, false);
            called = Some(runtime.block_on(call));
        });
        called
    });
    let called = tokio::task::spawn_blocking(move || busy.join()).await?;
    let called = called.map_err(|_| "the call has failed")?;
    called.ok_or("the home has stopped")??;
    lived.becomes("timer.lost", "idle").await?;
    // The state is written a moment before the home is told.
    until("the end is heard", || lived.heard.has("timer.finished")).await?;
    assert_eq!(lived.state("timer.kept").as_deref(), Some("active"));
    let over = lived.heard.take().into_iter();
    let over = over.filter(|(event, _)| event == "timer.finished");
    let ids: Vec<_> = over.map(|(_, data)| data["entity_id"].clone()).collect();
    assert_eq!(ids, ["timer.lost"]);
    lived.stop().await
}

/// A timer that is started again while it is about to end runs its new time.
#[tokio::test]
async fn a_timer_that_is_started_again_does_not_end_early() -> TestResult {
    let lived = Lived::new(TIMERS)?;
    for _ in 0..20 {
        lived.call("timer.start", for_entity("timer.kept")).await?;
        lived.hands.pass(Duration::from_secs(590));
    }
    assert_eq!(lived.state("timer.kept").as_deref(), Some("active"));
    assert!(!lived.heard.has("timer.finished"));
    lived.stop().await
}

const PLAN: &str = "schedule:\n  heating:\n    name: Heating\n    monday:\n      - {from: \"12:00\", to: \"13:00\"}\n";

#[tokio::test]
async fn a_plan_goes_by_the_clock() -> TestResult {
    let lived = Lived::new(PLAN)?;
    assert_eq!(lived.state("schedule.heating").as_deref(), Some("off"));
    let next = json!("2025-03-03T12:00:00+00:00");
    assert_eq!(lived.attribute("schedule.heating", "next_event"), next);
    lived.hands.pass(Duration::from_secs(2 * 3600));
    lived.becomes("schedule.heating", "on").await?;
    lived.hands.pass(Duration::from_secs(3600));
    lived.becomes("schedule.heating", "off").await?;
    let next = json!("2025-03-10T12:00:00+00:00");
    assert_eq!(lived.attribute("schedule.heating", "next_event"), next);
    lived.stop().await
}

/// A computer without a battery for its clock begins with a time of long ago
/// and is told the right one a moment later. The plan sees that within a
/// minute; in Home Assistant it waits as long as it would have at first.
#[tokio::test]
async fn a_plan_sees_that_somebody_has_set_the_clock() -> TestResult {
    let lived = Lived::new(PLAN)?;
    lived.hands.set(datetime!(2025-03-10 12:30 UTC));
    lived.hands.pass(Duration::from_secs(61));
    lived.becomes("schedule.heating", "on").await?;
    lived.hands.set(datetime!(2025-03-10 11:30 UTC));
    lived.hands.pass(Duration::from_secs(61));
    lived.becomes("schedule.heating", "off").await?;
    let next = json!("2025-03-10T12:00:00+00:00");
    assert_eq!(lived.attribute("schedule.heating", "next_event"), next);
    lived.stop().await
}
