// SPDX-License-Identifier: Apache-2.0
//! The rules in `docs/devices/weather-station.md` do what the page says. The awning and
//! the valve are of other families, and this crate knows nothing about them.

use crate::support::{Hub, TestError, TestResult};
use cave_home_automation::rules;
use cave_home_garden::ecowitt::StationsConfig;
use cave_home_hub::command::{Command, Cover, Valve};
use cave_home_hub::{
    Attributes, BoxFuture, Control, ControlError, NewEntity, OwnEntity, TestClock,
};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use time::macros::datetime;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::timeout;

/// The rules of the example on the page that has `name` in it.
fn of_the_page(name: &str) -> Result<String, TestError> {
    let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/devices/weather-station.md");
    let page = std::fs::read_to_string(page)?;
    let examples = page.split("```yaml\n").skip(1);
    let mut examples = examples.filter_map(|rest| rest.split("```\n").next());
    let example = examples.find(|example| example.contains(name));
    let rules = example.and_then(|example| example.split_once("automation:\n"));
    let (_, rules) = rules.ok_or("the page has no such rule")?;
    let lines = rules.lines();
    let lines = lines.map(|line| line.strip_prefix("  ").unwrap_or(line));
    Ok(lines.collect::<Vec<_>>().join("\n"))
}

fn follow(hub: &Hub, name: &str) -> TestResult {
    let file = rules::from_text(&of_the_page(name)?).map_err(|problems| format!("{problems:?}"))?;
    assert!(!file.rules.is_empty());
    for rule in file.rules {
        hub.home.automations().add(rule.config)?;
    }
    Ok(())
}

/// A motor or a valve that writes down what it is asked for.
struct Asked(UnboundedSender<Command>);

impl Control for Asked {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let noted = self.0.send(command);
        Box::pin(async move { noted.map_err(|_| ControlError::NotSupported) })
    }
}

struct Thing {
    entity: OwnEntity,
    asked: UnboundedReceiver<Command>,
    looks: Attributes,
}

impl Thing {
    fn new(hub: &Hub, domain: &str, name: &str) -> Result<Self, TestError> {
        let (sender, asked) = unbounded_channel();
        let new = NewEntity {
            platform: "somebody".to_owned(),
            unique_id: name.to_owned(),
            domain: domain.to_owned(),
            name: name.to_owned(),
            device: None,
        };
        let entity = hub.home.add(new, Some(Arc::new(Asked(sender))))?;
        // It opens (1) and closes (2).
        let looks = Attributes::from([("supported_features".to_owned(), 3.into())]);
        Ok(Self {
            entity,
            asked,
            looks,
        })
    }

    fn is(&self, state: &str) -> TestResult {
        Ok(self.entity.report(state, self.looks.clone())?)
    }

    async fn next(&mut self) -> Result<Command, TestError> {
        let next = timeout(Duration::from_secs(30), self.asked.recv()).await;
        next.map_err(|_| "nobody asks for anything")?
            .ok_or_else(|| "it is gone".into())
    }

    /// Nobody asks it for anything. A rule that does would have done so by then.
    async fn stays(&mut self) {
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(self.asked.try_recv().is_err());
    }
}

/// The station says that there is this wind (mph) and this rain (inches an hour).
fn weather(hub: &Hub, gust: &str, rain: &str) {
    let _ = hub.hear(&[
        ("PASSKEY", "5E005301"),
        ("model", "GW2000A"),
        ("windgustmph", gust),
        ("rainratein", rain),
    ]);
}

fn garden() -> StationsConfig {
    StationsConfig {
        name: Some("Garden".to_owned()),
        ..StationsConfig::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_awning_is_out_only_while_somebody_knows_that_it_is_calm_and_dry() -> TestResult {
    // The station is not silent all the while: it is the weather that brings it in.
    let hub = Hub::with(garden())?;
    weather(&hub, "5.0", "0.000");
    let mut awning = Thing::new(&hub, "cover", "Terrace awning")?;
    awning.is("closed")?;
    follow(&hub, "Bring the awning in")?;
    let come_in = Command::Cover(Cover::Close);

    awning.is("open")?;
    weather(&hub, "20.0", "0.000");
    awning.stays().await;
    // 40 kilometres per hour.
    weather(&hub, "25.0", "0.000");
    assert_eq!(awning.next().await?, come_in);
    awning.is("closed")?;
    // Somebody opens it all the same.
    awning.is("open")?;
    assert_eq!(awning.next().await?, come_in);
    awning.is("closed")?;

    weather(&hub, "5.0", "0.000");
    awning.is("open")?;
    awning.stays().await;
    weather(&hub, "5.0", "0.010");
    assert_eq!(awning.next().await?, come_in);
    hub.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_awning_comes_in_when_the_station_says_nothing_any_more() -> TestResult {
    let hub = Hub::with(StationsConfig {
        silent_after: Duration::from_secs(3),
        ..garden()
    })?;
    weather(&hub, "5.0", "0.000");
    let mut awning = Thing::new(&hub, "cover", "Terrace awning")?;
    follow(&hub, "Bring the awning in")?;
    awning.is("open")?;
    assert_eq!(awning.next().await?, Command::Cover(Cover::Close));
    assert_eq!(
        hub.state("sensor.garden_wind_gust").as_deref(),
        Some("unavailable")
    );
    hub.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_lawn_is_watered_only_if_somebody_knows_that_it_is_dry() -> TestResult {
    let hands = TestClock::at(datetime!(2027-06-01 05:59 +2));
    let hub = Hub::by_the_clock(garden(), hands.clock().in_zone("Europe/Vienna")?)?;
    let mut lawn = Thing::new(&hub, "valve", "Lawn")?;
    lawn.is("closed")?;
    follow(&hub, "Water the lawn")?;
    let day = Duration::from_secs(24 * 3600);
    let says = |soil: &str, today: &str, now: &str| {
        let _ = hub.hear(&[
            ("PASSKEY", "5E005301"),
            ("model", "GW2000A"),
            ("soilmoisture1", soil),
            ("dailyrainin", today),
            ("rainratein", now),
        ]);
    };
    // Nobody has said anything yet.
    hands.pass(Duration::from_secs(120));
    lawn.stays().await;
    // Wet soil, and then a wet night.
    for (soil, today) in [("55", "0.000"), ("30", "0.200")] {
        says(soil, today, "0.000");
        hands.pass(day);
        lawn.stays().await;
    }
    says("30", "0.000", "0.000");
    hands.pass(day);
    assert_eq!(lawn.next().await?, Command::Valve(Valve::Open));
    lawn.is("open")?;
    says("31", "0.000", "0.040");
    assert_eq!(lawn.next().await?, Command::Valve(Valve::Close));
    hub.stop().await
}
