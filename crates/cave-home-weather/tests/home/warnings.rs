// SPDX-License-Identifier: Apache-2.0
//! Warnings of the weather in a running home. The service here is a server on this
//! computer, and the warnings were made up here.

use crate::support::{
    MORNING, Scratch, Server, TestResult, add_rules, minutes, reply, state, until,
};
use cave_home_hub::{Home, TestClock};
use cave_home_weather::warnings::{ATTRIBUTION, Lang, Region, Warnings, WarningsConfig};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt as _;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

type TestError = crate::support::TestError;

const NOW: &str = "sensor.old_town_current_warning_level";
const AHEAD: &str = "sensor.old_town_advance_warning_level";

/// A warning from `start` until `end`, both on the fifth, in hours of Greenwich.
fn warning(severity: &str, about: &str, number: &str, (start, end): (u8, Option<u8>)) -> Value {
    let hour = |hour: u8| format!("2027-01-05T{hour:02}:00:00Z");
    json!({ "properties": {
        "STATUS": "Actual", "MSGTYPE": "Alert", "RESPONSETYPE": "Prepare", "EVENT": "STURMBÖEN",
        "URGENCY": "Immediate", "SEVERITY": severity, "EC_II": number, "EC_GROUP": about,
        "EC_AREA_COLOR": "251 140 0", "ONSET": hour(start), "EXPIRES": end.map(hour),
        "HEADLINE": "Amtliche WARNUNG", "DESCRIPTION": "Es ist windig.", "INSTRUCTION": null,
        "PARAMETERNAME": "gusts", "PARAMETERVALUE": "65-75 [km/h]",
    } })
}

fn ahead(mut warning: Value) -> Value {
    warning["properties"]["URGENCY"] = json!("Future");
    warning
}

fn answer(features: &[Value]) -> Vec<u8> {
    let answer = json!({ "type": "FeatureCollection", "features": features });
    reply("200 OK", "", &answer.to_string())
}

fn town(id: u32, name: &str) -> Value {
    json!({ "properties": { "WARNCELLID": id, "NAME": name } })
}

/// A service that knows some towns, and has some warnings for each of them.
#[derive(Clone, Default)]
struct Service {
    towns: Arc<Mutex<Vec<Value>>>,
    warnings: Arc<Mutex<Vec<Value>>>,
}

impl Service {
    fn new(towns: &[Value], warnings: &[Value]) -> Self {
        let service = Self::default();
        service.knows(towns);
        service.warns(warnings);
        service
    }

    fn knows(&self, towns: &[Value]) {
        *self.towns.lock().unwrap_or_else(PoisonError::into_inner) = towns.to_vec();
    }

    fn warns(&self, warnings: &[Value]) {
        *self.warnings.lock().unwrap_or_else(PoisonError::into_inner) = warnings.to_vec();
    }

    fn answer(&self, head: &str) -> Vec<u8> {
        let list = if head.contains("warngebiete_gemeinden") {
            &self.towns
        } else if head.contains("warnungen_gemeinden") {
            &self.warnings
        } else {
            return answer(&[]);
        };
        answer(&list.lock().unwrap_or_else(PoisonError::into_inner))
    }

    async fn server(&self) -> Result<Server, TestError> {
        let service = self.clone();
        Server::new(move |head| service.answer(head)).await
    }
}

/// A home that wants to be warned.
struct Rig {
    home: Home,
    hands: TestClock,
    warnings: Warnings,
    // Behind the home, which has files in it.
    scratch: Scratch,
}

fn config(server: &Server, regions: &[&str]) -> Result<WarningsConfig, TestError> {
    let regions = regions.iter().map(|region| Region::new(region));
    Ok(WarningsConfig {
        service: server.address("/ows"),
        ..WarningsConfig::new(regions.collect::<Result<_, _>>()?)
    })
}

impl Rig {
    async fn new(server: &Server) -> Result<Self, TestError> {
        Self::with(Scratch::new()?, config(server, &["Old Town"])?).await
    }

    async fn with(scratch: Scratch, config: WarningsConfig) -> Result<Self, TestError> {
        let hands = TestClock::at(MORNING);
        let home = scratch.home(&hands, "Europe/Berlin")?;
        let warnings = Warnings::start(config, home.clone()).await?;
        Ok(Self {
            home,
            hands,
            warnings,
            scratch,
        })
    }

    async fn until(&self, sensor: &str, level: &str) -> TestResult {
        let is_so = || state(&self.home, sensor) == level;
        until(is_so).await.map_err(|error| {
            let now = state(&self.home, sensor);
            format!("{sensor} is {now} and not {level}: {error}").into()
        })
    }

    fn says(&self, sensor: &str, name: &str) -> Value {
        let state = self.home.states().get(sensor);
        let value = state.and_then(|state| state.attributes.get(name).cloned());
        value.unwrap_or(Value::Null)
    }

    async fn stop(self) -> Result<Scratch, TestError> {
        self.warnings.stop().await;
        self.home.stop().await?;
        Ok(self.scratch)
    }
}

fn old_town() -> Value {
    town(809_000_001, "Old Town")
}

/// The names, states and attributes of Home Assistant.
#[tokio::test]
async fn a_warning_and_a_first_word() -> TestResult {
    let service = Service::new(
        &[old_town()],
        &[
            warning("Minor", "WIND;RAIN", "51", (5, Some(9))),
            warning("Moderate", "WIND", "52", (8, Some(18))),
            ahead(warning("Severe", "THUNDERSTORM", "40", (15, Some(20)))),
        ],
    );
    let server = service.server().await?;
    let rig = Rig::new(&server).await?;
    rig.until(NOW, "2").await?;
    rig.until(AHEAD, "3").await?;
    for (name, expected) in [
        ("friendly_name", json!("Old Town Current warning level")),
        ("attribution", json!(ATTRIBUTION)),
        ("region_name", json!("Old Town")),
        ("region_id", json!(809_000_001)),
        ("warning_count", json!(2)),
        ("level_name", json!("marked weather warning")),
        ("levels", json!({ "RAIN": 1, "WIND": 2 })),
        ("warning_1_name", json!("STURMBÖEN")),
        ("warning_1_type", json!(52)),
        ("warning_1_level", json!(2)),
        ("warning_1_headline", json!("Amtliche WARNUNG")),
        ("warning_1_description", json!("Es ist windig.")),
        ("warning_1_instruction", Value::Null),
        ("warning_1_start", json!("2027-01-05T08:00:00+00:00")),
        ("warning_1_end", json!("2027-01-05T18:00:00+00:00")),
        ("warning_1_parameters", json!({ "gusts": "65-75 [km/h]" })),
        ("warning_1_color", json!("#fb8c00")),
        ("warning_1_about", json!("gale-force gusts")),
        ("warning_2_type", json!(51)),
        ("warning_3_type", Value::Null),
    ] {
        assert_eq!(rig.says(NOW, name), expected, "{name}");
    }
    let whole = rig.says(NOW, "warning_1");
    assert_eq!(
        (&whole["event"], &whole["event_code"]),
        (&json!("STURMBÖEN"), &json!(52))
    );
    assert_eq!(
        (&whole["urgency"], &whole["level"]),
        (&json!("immediate"), &json!(2))
    );
    assert_eq!(
        rig.says(AHEAD, "warning_1_about"),
        json!("severe thunderstorms")
    );
    assert_eq!(
        rig.says(AHEAD, "level_name"),
        json!("severe weather warning")
    );
    let last = rig.says(NOW, "last_update");
    assert!(
        last.as_str()
            .unwrap_or_default()
            .starts_with("2027-01-05T06:0"),
        "{last}"
    );
    rig.stop().await?;
    Ok(())
}

/// Nothing about the home is in a question but the region, as it is written.
#[tokio::test]
async fn what_leaves_the_house() -> TestResult {
    let service = Service::new(&[old_town()], &[]);
    let server = service.server().await?;
    let rig = Rig::new(&server).await?;
    rig.until(NOW, "0").await?;
    assert_eq!(server.count(), 2);
    let requests = server
        .requests
        .lock()
        .map(|all| all.clone())
        .unwrap_or_default();
    let name = "cql_filter=name%3d%27old+town%27+or+kurzname%3d%27old+town%27 ";
    assert!(requests[0].contains(name), "{}", requests[0]);
    assert!(requests[1].contains("cql_filter=warncellid%3d%27809000001%27 "));
    for head in requests {
        let mut lines: Vec<&str> = head.trim_end().split("\r\n").skip(1).collect();
        lines.sort_unstable();
        let host = format!("host: {}", server.host());
        let expected = [
            "accept-encoding: gzip",
            "accept: application/json",
            &host,
            "user-agent: cave-home",
        ];
        assert_eq!(lines, expected);
    }
    rig.stop().await?;
    Ok(())
}

/// A warning goes when it is over, and not at the next question only. One without
/// an end holds until the service takes it back.
#[tokio::test]
async fn a_warning_that_is_over() -> TestResult {
    let service = Service::new(
        &[old_town()],
        &[
            warning("Severe", "WIND", "54", (5, Some(7))),
            warning("Minor", "WIND", "57", (5, None)),
        ],
    );
    let server = service.server().await?;
    let rig = Rig::new(&server).await?;
    rig.until(NOW, "3").await?;
    // Until ten to seven there is an answer every quarter of an hour.
    let mut asked = 2;
    for _ in 0..4 {
        rig.hands.pass(minutes(15));
        asked += 1;
        server.until_asked(asked).await?;
        rig.until(NOW, if asked < 6 { "3" } else { "1" }).await?;
    }
    assert_eq!(rig.says(NOW, "warning_count"), json!(1));
    assert_eq!(rig.says(NOW, "warning_1_end"), Value::Null);
    service.warns(&[]);
    rig.hands.pass(minutes(15));
    rig.until(NOW, "0").await?;
    assert_eq!(rig.says(NOW, "level_name"), json!("no warning"));
    assert_eq!(rig.says(NOW, "warning_1_name"), Value::Null);
    rig.stop().await?;
    Ok(())
}

/// The end is between two questions, and nobody has to ask for it, nor wait until
/// the home looks at its clock the next time.
#[tokio::test]
async fn an_end_between_two_questions() -> TestResult {
    let mut soon = warning("Severe", "WIND", "54", (5, None));
    soon["properties"]["EXPIRES"] = json!("2027-01-05T06:05:40Z");
    let server = Service::new(&[old_town()], &[soon]).server().await?;
    let rig = Rig::new(&server).await?;
    rig.until(NOW, "3").await?;
    rig.hands.pass(minutes(5));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(state(&rig.home, NOW), "3");
    rig.hands.pass(Duration::from_secs(40));
    // Without that it would be twenty seconds later.
    tokio::time::timeout(Duration::from_secs(10), rig.until(NOW, "0")).await??;
    assert_eq!(server.count(), 2);
    rig.stop().await?;
    Ok(())
}

/// Without an answer the home goes by the last one for a while. After that it does
/// not say that there is no warning.
#[tokio::test]
async fn a_service_with_trouble() -> TestResult {
    let service = Service::new(
        &[old_town()],
        &[warning("Moderate", "WIND", "52", (5, Some(23)))],
    );
    let server = service.server().await?;
    let rig = Rig::new(&server).await?;
    rig.until(NOW, "2").await?;
    for body in ["<ows:ExceptionReport/>", "{}"] {
        server.answer(move |_| reply("200 OK", "", body));
        let asked = server.count();
        rig.hands.pass(minutes(16));
        server.until_asked(asked + 1).await?;
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(state(&rig.home, NOW), "2");
    }
    rig.hands.pass(minutes(14));
    rig.until(NOW, "unavailable").await?;
    rig.until(AHEAD, "unavailable").await?;
    let answers = service.clone();
    server.answer(move |head| answers.answer(head));
    rig.hands.pass(minutes(16));
    rig.until(NOW, "2").await?;
    rig.until(AHEAD, "0").await?;
    rig.stop().await?;
    Ok(())
}

/// The awning goes in before the storm, by a rule that looks at the wind alone.
#[tokio::test]
async fn a_rule_by_the_wind() -> TestResult {
    let rules = "
- triggers:
    - trigger: template
      value_template: >-
        {{ (state_attr('sensor.old_town_current_warning_level', 'levels') or {}).get('WIND', 0) >= 2 }}
  actions:
    - event: awning
";
    let service = Service::new(
        &[old_town()],
        &[warning("Severe", "FROST", "82", (5, Some(23)))],
    );
    let server = service.server().await?;
    let rig = Rig::new(&server).await?;
    let heard = Arc::new(Mutex::new(0));
    let count = heard.clone();
    let _listening = rig.home.bus().async_listen_dyn(
        "awning",
        Arc::new(move |_: &_| {
            *count.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        }),
    );
    let heard = || *heard.lock().unwrap_or_else(PoisonError::into_inner);
    rig.until(NOW, "3").await?;
    add_rules(&rig.home, rules)?;
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(heard(), 0, "frost is no reason");
    service.warns(&[warning("Moderate", "WIND", "52", (9, Some(23)))]);
    rig.hands.pass(minutes(15));
    until(|| heard() == 1).await?;
    rig.stop().await?;
    Ok(())
}

/// A start without the internet: the sensors are there, and say that they do not
/// know. The home does not have to ask again which region it is.
#[tokio::test]
async fn a_start_without_the_internet() -> TestResult {
    let service = Service::new(
        &[old_town()],
        &[warning("Minor", "WIND", "51", (5, Some(23)))],
    );
    let server = service.server().await?;
    let rig = Rig::new(&server).await?;
    rig.until(NOW, "1").await?;
    rig.home.entities().rename(NOW, Some("Storm"))?;
    let scratch = rig.stop().await?;
    let kept = scratch.path().join("weather-warnings-kept.json");
    assert_eq!(kept.metadata()?.permissions().mode() & 0o777, 0o600);
    let config = config(&server, &["Old Town"])?;
    server.answer(|_| reply("500 Oh", "", ""));
    let rig = Rig::with(scratch, config).await?;
    assert_eq!(state(&rig.home, NOW), "unavailable");
    assert_eq!(rig.says(NOW, "friendly_name"), json!("Storm"));
    // The question about the region fails, and the one about warnings does not.
    let answers = service.clone();
    server.answer(move |head| {
        if head.contains("warngebiete") {
            reply("500 Oh", "", "")
        } else {
            answers.answer(head)
        }
    });
    rig.hands.pass(minutes(16));
    rig.until(NOW, "1").await?;
    rig.stop().await?;
    Ok(())
}

/// With two towns of one name nobody is warned for the wrong one, and a region
/// that nobody knows has no sensors.
#[tokio::test]
async fn which_region_is_not_clear() -> TestResult {
    for towns in [
        vec![],
        vec![
            town(1, "Old Town in the North"),
            town(2, "Old Town in the South"),
        ],
    ] {
        let several = towns.len() > 1;
        let service = Service::new(&towns, &[warning("Minor", "WIND", "51", (5, Some(23)))]);
        let server = service.server().await?;
        let rig = Rig::new(&server).await?;
        server.until_asked(if several { 1 } else { 4 }).await?;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(rig.home.states().all(Some("sensor")).is_empty());
        rig.hands.pass(minutes(120));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(server.count(), if several { 1 } else { 4 }, "once a day");
        // One day later it is.
        service.knows(&[old_town()]);
        rig.hands.pass(minutes(23 * 60));
        rig.until(NOW, "0").await?;
        rig.stop().await?;
    }
    Ok(())
}

/// A region that the service does not know any more has no warnings, and that is
/// not the same as none.
#[tokio::test]
async fn a_region_that_is_gone() -> TestResult {
    let service = Service::new(&[old_town()], &[]);
    let server = service.server().await?;
    let rig = Rig::new(&server).await?;
    rig.until(NOW, "0").await?;
    service.knows(&[]);
    let mut quarters = 0;
    // The last of the four questions which region that is.
    while !server.last().contains("warngebiete_kueste") {
        quarters += 1;
        assert!(quarters < 110, "nobody asks for the region any more");
        let asked = server.count();
        rig.hands.pass(minutes(15));
        server.until_asked(asked + 1).await?;
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(quarters > 90, "{quarters}");
    rig.until(NOW, "unavailable").await?;
    rig.stop().await?;
    Ok(())
}

/// Two regions, in German. What a household has taken out of its settings is gone
/// at the next start, and everything when it does not want warnings any more.
#[tokio::test]
async fn regions_come_and_go() -> TestResult {
    let server = Server::new(|head| {
        let is_old = head.contains("old+town") || head.contains("%271%27");
        if head.contains("warngebiete_gemeinden") {
            answer(&[if is_old {
                town(1, "Old Town")
            } else {
                town(2, "New Town")
            }])
        } else if is_old {
            answer(&[warning("Extreme", "WIND", "56", (5, Some(23)))])
        } else {
            answer(&[])
        }
    })
    .await?;
    let config = |regions: &[&str]| -> Result<_, TestError> {
        Ok(WarningsConfig {
            language: Lang::De,
            ..config(&server, regions)?
        })
    };
    let (old, new) = (
        "sensor.old_town_aktuelle_warnstufe",
        "sensor.new_town_aktuelle_warnstufe",
    );
    let rig = Rig::with(Scratch::new()?, config(&["Old Town", "New Town"])?).await?;
    rig.until(old, "4").await?;
    rig.until(new, "0").await?;
    assert_eq!(
        rig.says(old, "level_name"),
        json!("Warnung vor extremem Unwetter")
    );
    assert_eq!(rig.says(old, "warning_1_about"), json!("extreme Orkanböen"));
    let rig = Rig::with(rig.stop().await?, config(&["New Town"])?).await?;
    assert_eq!(state(&rig.home, old), "none");
    let kept = rig.scratch.path().join("weather-warnings-kept.json");
    assert!(!std::fs::read_to_string(&kept)?.contains("Old Town"));
    rig.until(new, "0").await?;
    rig.warnings.stop().await;
    rig.warnings.stop().await;
    assert_eq!(state(&rig.home, new), "unavailable");
    assert!(kept.exists());
    for _ in 0..2 {
        Warnings::forget(&rig.home).await?;
        assert!(rig.home.states().all(Some("sensor")).is_empty() && !kept.exists());
    }
    rig.stop().await?;
    Ok(())
}

/// Nobody holds the warnings any more: they end by themselves, and nobody is
/// asked. A home that has stopped takes none.
#[tokio::test]
async fn the_end() -> TestResult {
    let server = Service::new(&[old_town()], &[]).server().await?;
    let rig = Rig::new(&server).await?;
    rig.until(NOW, "0").await?;
    drop(rig.warnings);
    tokio::time::sleep(Duration::from_millis(20)).await;
    rig.hands.pass(minutes(60));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(server.count(), 2);
    rig.home.stop().await?;
    let told = Warnings::start(config(&server, &["Old Town"])?, rig.home).await;
    let told = told.err().map(|told| told.to_string());
    let gone = "your home does not look after the weather any more";
    assert_eq!(told.as_deref(), Some(gone));
    let mut wrong = config(&server, &["Old Town"])?;
    wrong.service = "http://example.org/".to_owned();
    let home = rig.scratch.home(&TestClock::at(MORNING), "UTC")?;
    assert!(Warnings::start(wrong, home.clone()).await.is_err());
    home.stop().await?;
    Ok(())
}
