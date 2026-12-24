// SPDX-License-Identifier: Apache-2.0
//! The clock: when a device is asked again, and that nothing runs while there
//! is nothing to do.
//!
//! The clock of these tests stands still while something can be done and then
//! moves to the next moment somebody waits for. There are no sockets here: a
//! simulated device would answer in real time.

use crate::log::Log;
use crate::support::{Changes, Scratch, TestError, TestResult, broker, within};
use cave_home_devices::tasmota::Tasmota;
use cave_home_hub::Home;
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{LocalClient, Server};
use std::time::Duration;
use tokio::runtime::Handle;
use tokio::task::coop::unconstrained;
use tokio::time::{Instant, sleep, timeout};

const HOUR: Duration = Duration::from_secs(3600);

/// A broker without a listener, a home, the adapter, and somebody who hears
/// what devices are asked and speaks for them.
pub struct Silence {
    _server: Server,
    pub home: Home,
    adapter: Tasmota,
    pub ear: LocalClient,
    _scratch: Scratch,
}

impl Silence {
    pub async fn new() -> Result<Self, TestError> {
        Self::on(broker()).await
    }

    async fn on(server: Server) -> Result<Self, TestError> {
        let scratch = Scratch::new()?;
        let home = scratch.home()?;
        let client = server.local_client("tasmota").await?;
        let adapter = Tasmota::start(client, home.clone()).await?;
        let ear = server.local_client("ear").await?;
        ear.subscribe("cmnd/#").await?;
        Ok(Self {
            _server: server,
            home,
            adapter,
            ear,
            _scratch: scratch,
        })
    }

    pub async fn says(&self, topic: &str, payload: &str) -> TestResult {
        let publisher = self.ear.publisher();
        let payload = payload.to_owned();
        publisher.publish(topic, payload, QoS::AtMostOnce).await?;
        Ok(())
    }

    /// The lamp says who it is and everything else it would be asked for, with
    /// `report` at the end.
    async fn introduce(&mut self, report: &str) -> TestResult {
        for (topic, payload) in [
            (
                "stat/lamp/STATUS5",
                r#"{"StatusNET":{"Mac":"00:00:5E:00:53:01"}}"#,
            ),
            ("stat/lamp/RESULT", r#"{"DeviceName":"Reading lamp"}"#),
            ("stat/lamp/STATUS", r#"{"Status":{"Module":1}}"#),
            ("tele/lamp/STATE", report),
        ] {
            self.says(topic, payload).await?;
        }
        self.questions().await?;
        Ok(())
    }

    /// Everything devices are asked until nobody asks for an hour: when, in
    /// seconds, and the topic.
    async fn questions(&mut self) -> Result<Vec<(f64, String)>, TestError> {
        let begin = Instant::now();
        let mut questions = Vec::new();
        while let Ok(Some(message)) = timeout(HOUR, self.ear.next()).await {
            questions.push((begin.elapsed().as_secs_f64(), message.topic));
            // Two devices have no more to say than that.
            if questions.len() > 100 {
                return Err(format!("it asks and asks: {:?}", questions.last()).into());
            }
        }
        Ok(questions)
    }

    pub async fn stop(self) -> TestResult {
        within("the stop of the adapter", self.adapter.stop()).await?;
        Ok(self.home.stop().await?)
    }
}

#[tokio::test(start_paused = true)]
async fn a_device_that_never_answers_is_asked_with_growing_pauses_and_then_left_alone() -> TestResult
{
    let mut home = Silence::new().await?;
    home.says("tele/lamp/LWT", "Online").await?;
    let questions = home.questions().await?;
    // It has a moment to begin to listen. Then six times each: ADR-036,
    // decision 5.
    let first = [0.5, 1.5, 3.5, 7.5, 15.5, 31.5, 63.5];
    for ((at, topic), expected) in questions.iter().zip(first) {
        assert!((at - expected).abs() < 0.1, "{topic} after {at} seconds");
    }
    assert_eq!(questions.len(), 5 * 6);

    // Its next report says that it is there: it gets another chance.
    let report = r#"{"Uptime":"0T00:05:00","POWER":"ON"}"#;
    home.says("tele/lamp/STATE", report).await?;
    assert_eq!(home.questions().await?.len(), 4 * 6);
    home.stop().await
}

#[tokio::test(start_paused = true)]
async fn every_device_is_asked_in_its_own_time() -> TestResult {
    let mut home = Silence::new().await?;
    home.says("tele/one/LWT", "Online").await?;
    sleep(Duration::from_millis(400)).await;
    home.says("tele/two/LWT", "Online").await?;
    let questions = home.questions().await?;
    let expected = [
        (0.1, "cmnd/one/Status"),
        (0.5, "cmnd/two/Status"),
        (1.1, "cmnd/one/Status"),
        (1.5, "cmnd/two/Status"),
        (3.1, "cmnd/one/Status"),
        (3.5, "cmnd/two/Status"),
    ];
    for ((at, topic), (expected_at, expected_topic)) in questions.iter().zip(expected) {
        assert_eq!(topic, expected_topic);
        assert!((at - expected_at).abs() < 0.1, "{topic} after {at} seconds");
    }
    home.stop().await
}

/// It was in the home before, and nobody can say whether it is the same one.
#[tokio::test(start_paused = true)]
async fn a_lamp_that_comes_back_and_never_says_who_it_is_is_named_in_the_log() -> TestResult {
    let (log, _listening) = Log::new();
    let mut home = Silence::new().await?;
    let address = r#"{"StatusNET":{"Mac":"00:00:5E:00:53:01"}}"#;
    let report = r#"{"Uptime":"0T00:05:00","POWER":"ON"}"#;
    for (topic, payload) in [
        ("tele/lamp/LWT", "Online"),
        ("stat/lamp/STATUS5", address),
        ("stat/lamp/RESULT", r#"{"DeviceName":"Reading lamp"}"#),
        ("stat/lamp/STATUS", r#"{"Status":{"Module":1}}"#),
        ("tele/lamp/STATE", report),
    ] {
        home.says(topic, payload).await?;
    }
    home.questions().await?;
    let id = "switch.reading_lamp";
    assert!(home.home.states().is_state(id, "on"));
    home.says("tele/lamp/LWT", "Offline").await?;
    home.says("tele/lamp/LWT", "Online").await?;
    home.says("stat/lamp/POWER", "ON").await?;
    home.questions().await?;
    assert!(home.home.states().is_state(id, "unavailable"));
    let lines = log.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("does not say which device it is"),
        "{lines:?}"
    );
    home.stop().await
}

/// Somebody may still be there, and is asked as often as a device that has just
/// connected, but for nothing else. A lamp without power keeps its topic, one
/// that has moved to another one does not.
#[tokio::test(start_paused = true)]
async fn after_a_last_will_it_is_asked_for_a_while_who_is_there() -> TestResult {
    let (log, _listening) = Log::new();
    let id = "switch.reading_lamp";
    for (last_will, keeps_its_topic) in [("Offline", true), ("", false)] {
        let mut home = Silence::new().await?;
        home.says("tele/lamp/LWT", "Online").await?;
        home.introduce(r#"{"Uptime":"0T00:05:00","POWER":"ON"}"#)
            .await?;
        assert!(home.home.states().is_state(id, "on"));

        home.says("tele/lamp/LWT", last_will).await?;
        let questions = home.questions().await?;
        let times = [0.5, 1.5, 3.5, 7.5, 15.5, 31.5];
        assert_eq!(questions.len(), times.len(), "{questions:?}");
        for ((at, topic), expected) in questions.iter().zip(times) {
            assert_eq!(topic, "cmnd/lamp/Status");
            assert!((at - expected).abs() < 0.1, "asked after {at} seconds");
        }
        assert!(home.home.states().is_state(id, "unavailable"));
        // Now something is said there that is no proof of a device.
        home.says("stat/lamp/POWER", "OFF").await?;
        let times = if keeps_its_topic { times.len() } else { 0 };
        assert_eq!(home.questions().await?.len(), times, "after {last_will:?}");
        assert!(home.home.states().is_state(id, "unavailable"));
        // A regular report is one, and has its outputs in it: that is asked for
        // everything else, and does not say who it is.
        let report = r#"{"Uptime":"0T00:10:00","POWER":"ON"}"#;
        home.says("tele/lamp/STATE", report).await?;
        assert_eq!(home.questions().await?.len(), 4 * 6, "after {last_will:?}");
        assert!(home.home.states().is_state(id, "unavailable"));
        assert_eq!(log.lines().len(), 1, "{:?}", log.lines());
        log.forget();
        home.stop().await?;
    }
    Ok(())
}

/// Somebody has cleared the last will of a lamp that is there, and the lamp has
/// answered. It is like any other then, and keeps its topic when it has no power.
#[tokio::test(start_paused = true)]
async fn a_lamp_that_has_answered_keeps_its_topic_when_it_loses_its_power() -> TestResult {
    let mut home = Silence::new().await?;
    let report = r#"{"Uptime":"0T00:05:00","POWER":"ON"}"#;
    for last_will in ["Online", ""] {
        home.says("tele/lamp/LWT", last_will).await?;
        home.introduce(report).await?;
        assert!(home.home.states().is_state("switch.reading_lamp", "on"));
    }
    home.says("tele/lamp/LWT", "Offline").await?;
    assert_eq!(home.questions().await?.len(), 6);
    // That is no proof of a device, and may be from one all the same.
    home.says("stat/lamp/POWER", "OFF").await?;
    assert_eq!(home.questions().await?.len(), 6);
    home.stop().await
}

/// Nobody waits for an answer of a lamp that has no power. That it owes one is
/// not said either when somebody else is asked, long after it has gone.
#[tokio::test(start_paused = true)]
async fn a_lamp_that_has_gone_is_no_line_while_another_one_is_asked() -> TestResult {
    let (log, _listening) = Log::new();
    let mut home = Silence::new().await?;
    home.says("tele/lamp/LWT", "Online").await?;
    home.introduce(r#"{"Uptime":"0T00:05:00","POWER":"ON"}"#)
        .await?;
    home.says("tele/lamp/LWT", "Offline").await?;
    assert_eq!(home.questions().await?.len(), 6);
    home.says("tele/other/LWT", "Online").await?;
    let its_address = r#"{"StatusNET":{"Mac":"00:00:5E:00:53:0B"}}"#;
    home.says("stat/other/STATUS5", its_address).await?;
    let questions = home.questions().await?;
    assert_ne!(questions, []);
    for (_, topic) in questions {
        assert!(topic.starts_with("cmnd/other/"), "{topic}");
    }
    assert_eq!(log.lines(), Vec::<String>::new());
    home.stop().await
}

/// The last thing a lamp has said before it goes can arrive behind its last
/// will. It is not about the other one with this topic, which is still there
/// and dark.
#[tokio::test(start_paused = true)]
async fn what_was_said_in_doubt_is_not_about_whoever_answers() -> TestResult {
    let mut home = Silence::new().await?;
    let is_dark = r#"{"Uptime":"0T00:05:00","POWER":"OFF"}"#;
    home.says("tele/lamp/LWT", "Online").await?;
    home.introduce(is_dark).await?;
    let mut changes = Changes::of(&home.home);
    home.says("tele/lamp/LWT", "Offline").await?;
    home.says("stat/lamp/POWER", "ON").await?;
    home.introduce(is_dark).await?;
    let states = changes.so_far("switch.reading_lamp");
    assert_eq!(states, ["unavailable", "unknown", "off"]);
    home.stop().await
}

/// What was kept is fetched once more when messages got lost. A last will that
/// says the same as before is no news then.
#[tokio::test(start_paused = true)]
async fn a_last_will_that_is_only_fetched_again_asks_nobody() -> TestResult {
    let mut home = Silence::on(broker().with_max_queued_bytes(16 * 1024)).await?;
    let publisher = home.ear.publisher();
    home.says("tele/lamp/LWT", "Online").await?;
    home.says(
        "stat/lamp/STATUS5",
        r#"{"StatusNET":{"Mac":"00:00:5E:00:53:01"}}"#,
    )
    .await?;
    home.questions().await?;
    publisher
        .publish_retained("tele/lamp/LWT", "Offline", QoS::AtMostOnce)
        .await?;
    assert_eq!(home.questions().await?.len(), 6);
    // The adapter has its turn after this, and not in between.
    let much = async {
        for number in 0..200 {
            home.says(&format!("tele/meter{number}/SENSOR"), "{}")
                .await?;
        }
        TestResult::Ok(())
    };
    unconstrained(much).await?;
    assert_eq!(home.questions().await?, []);
    home.stop().await
}

/// A device can need longer to listen than it is given. Then it does not hear
/// the first question, and the one that was there before answers alone.
#[tokio::test(start_paused = true)]
async fn a_second_device_that_listens_late_is_named_in_the_log() -> TestResult {
    let (log, _listening) = Log::new();
    let mut home = Silence::new().await?;
    let one = r#"{"StatusNET":{"Mac":"00:00:5E:00:53:01"}}"#;
    let other = r#"{"StatusNET":{"Mac":"00:00:5E:00:53:0B"}}"#;
    home.says("tele/lamp/LWT", "Online").await?;
    home.says("stat/lamp/STATUS5", one).await?;
    // Nobody has more to say. At the end everybody is asked who is there.
    let questions = home.questions().await?;
    assert_eq!(questions.len(), 4 * 6 + 1);
    assert_eq!(log.lines(), Vec::<String>::new());
    for address in [one, other] {
        home.says("stat/lamp/STATUS5", address).await?;
    }
    home.questions().await?;
    let lines = log.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("two devices have the topic `lamp`"),
        "{lines:?}"
    );
    home.stop().await
}

/// There is more than one gap when the hub is too slow for a while.
#[tokio::test(start_paused = true)]
async fn after_several_gaps_in_a_row_every_device_is_asked_again_once() -> TestResult {
    // Room for some dozens of messages.
    let mut home = Silence::on(broker().with_max_queued_bytes(16 * 1024)).await?;
    home.says("tele/lamp/LWT", "Online").await?;
    home.questions().await?;
    for _ in 0..3 {
        // The adapter has its turn after this, and not in between.
        let much = async {
            for number in 0..200 {
                let topic = format!("tele/meter{number}/SENSOR");
                home.says(&topic, "{}").await?;
            }
            TestResult::Ok(())
        };
        unconstrained(much).await?;
        sleep(Duration::from_millis(10)).await;
    }
    let questions = home.questions().await?;
    let times: Vec<f64> = questions.iter().take(3).map(|(at, _)| at.round()).collect();
    assert_eq!(times, [1.0, 2.0, 4.0]);
    assert_eq!(questions.len(), 5 * 6);
    home.stop().await
}

#[tokio::test(start_paused = true)]
async fn nothing_runs_while_there_is_nothing_to_ask() -> TestResult {
    let mut home = Silence::new().await?;
    let wakes = || Handle::current().metrics().worker_park_count(0);
    // Nobody is there, then somebody has been asked often enough, then
    // somebody has gone.
    for (topic, payload) in [
        ("tele/x/y", ""),
        ("tele/lamp/LWT", "Online"),
        ("tele/other/LWT", "Offline"),
    ] {
        home.says(topic, payload).await?;
        home.questions().await?;
        let before = wakes();
        sleep(24 * HOUR).await;
        // A clock takes a few steps itself for so long a time. Somebody who
        // looks every minute would be seen.
        let during = wakes() - before;
        assert!(during < 24, "it woke {during} times in a day");
    }
    home.stop().await
}
