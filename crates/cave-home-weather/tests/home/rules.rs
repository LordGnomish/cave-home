// SPDX-License-Identifier: Apache-2.0
//! Rules that look at the weather, from the text of an automations.yaml.

use crate::support::{
    HOME, MORNING, Rig, Scratch, Server, TestError, TestResult, forecast, hours, istanbul, reply,
    until,
};
use std::time::Duration;
use time::macros::datetime;

/// If it will rain tonight, close the skylight.
const SKYLIGHT: &str = r#"
- alias: No rain through the roof
  triggers:
    - trigger: time
      at: "20:00:00"
  actions:
    - action: weather.get_forecasts
      target: { entity_id: weather.home }
      data: { type: hourly }
      response_variable: answer
    - variables:
        morning: "{{ (today_at('07:00') + timedelta(days=1)).isoformat() }}"
    - condition: template
      value_template: >
        {% set ns = namespace(rain=0) %}
        {% for hour in answer['weather.home'].forecast %}
          {% if as_datetime(hour.datetime) < as_datetime(morning) %}
            {% set ns.rain = ns.rain + hour.precipitation | default(0) %}
          {% endif %}
        {% endfor %}
        {{ ns.rain >= 0.2 }}
    - action: cover.close_cover
      target: { entity_id: cover.skylight }
"#;

/// A home in Istanbul with that rule, where it rains in the hour that begins at
/// `wet`, and the clock right behind eight in the evening.
async fn evening(wet: time::OffsetDateTime) -> Result<Rig, TestError> {
    let mut day = hours(MORNING, 48, "cloudy");
    for hour in &mut day {
        if hour.0 == wet {
            *hour = (wet, "rain", 0.3);
        }
    }
    let text = forecast(&day);
    let server = Server::new(move |_| reply("200 OK", "", &text)).await?;
    let place = (MORNING, "Europe/Istanbul");
    let rig = Rig::with(Scratch::new()?, place, &server, istanbul()?, SKYLIGHT).await?;
    rig.until("cloudy").await?;
    // The evening comes without internet.
    server.stop();
    rig.hands.pass(Duration::from_secs(11 * 3600 + 1));
    Ok(rig)
}

#[tokio::test]
async fn rain_at_night_closes_the_skylight() -> TestResult {
    // Six in the morning in Istanbul is still the night.
    for wet in [
        datetime!(2027-01-05 17:00 UTC),
        datetime!(2027-01-06 3:00 UTC),
    ] {
        let mut rig = evening(wet).await?;
        let at = rig.asked_at().await?;
        assert_eq!((at.hour(), at.minute()), (20, 0), "{wet}");
        rig.stop().await?;
    }
    Ok(())
}

/// Rain before the evening and after the night leaves it open.
#[tokio::test]
async fn a_dry_night_does_not() -> TestResult {
    for wet in [
        datetime!(2027-01-05 16:00 UTC),
        datetime!(2027-01-06 4:00 UTC),
    ] {
        let rig = evening(wet).await?;
        let ran = || {
            let rule = rig.home.states().get("automation.no_rain_through_the_roof");
            rule.is_some_and(|rule| {
                let last = rule.attributes.get("last_triggered");
                last.is_some_and(|last| !last.is_null())
                    && rule.attributes.get("current").is_none_or(|now| *now == 0)
            })
        };
        until(ran).await?;
        // Nobody has asked for the skylight, which this looks at.
        rig.stop().await?;
    }
    Ok(())
}

/// The state is one like all others, and changes with the hour and not some time
/// later.
#[tokio::test]
async fn a_rule_for_the_state() -> TestResult {
    let rules = "
- alias: Pouring
  triggers: { trigger: state, entity_id: weather.home, to: pouring }
  actions: { action: cover.close_cover, target: { entity_id: cover.skylight } }
";
    let mut day = hours(MORNING, 24, "cloudy");
    day[2].1 = "heavyrainshowers_day";
    let text = forecast(&day);
    let server = Server::new(move |_| reply("200 OK", "", &text)).await?;
    let place = (MORNING, "UTC");
    let mut rig = Rig::with(Scratch::new()?, place, &server, istanbul()?, rules).await?;
    rig.until("cloudy").await?;
    rig.hands.pass(Duration::from_secs(2 * 3600 - 15));
    until(|| rig.attribute(HOME, "temperature") == 1.0).await?;
    tokio::time::sleep(Duration::from_millis(60)).await;
    rig.hands.pass(Duration::from_secs(15));
    let at = rig.asked_at().await?;
    assert_eq!((at.hour(), at.minute()), (8, 0));
    assert!(at.second() < 30, "{at}");
    rig.stop().await?;
    Ok(())
}
