// SPDX-License-Identifier: Apache-2.0
//! The forecast in the running home, next to what really came (ADR-035).
//!
//! ```no_run
//! use cave_home_hub::{Home, HomeConfig};
//! use cave_home_solar_forecast::home::{Roofs, SolarForecast, SolarForecastConfig};
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let home = Home::start(HomeConfig { data_dir: "/var/lib/cave-home".into() })?;
//! let text = "
//! latitude: 52.5
//! longitude: 13.4
//! roofs:
//!   - modules_power: 6200
//!     declination: 30
//!     azimuth: 180
//! clouds:
//!   tomorrow: sensor.clouds_tomorrow
//! production:
//!   - sensor.roof_total_energy
//! ";
//! let config = SolarForecastConfig {
//!     file: Some("/var/lib/cave-home/solar_today.json".into()),
//!     ..SolarForecastConfig::of(Roofs::from_text(text)?)
//! };
//! let forecast = SolarForecast::start(config, &home)?;
//! forecast.stop().await;
//! home.stop().await?;
//! # Ok(())
//! # }
//! ```
//!
//! # What the home gets
//!
//! The sensors of the forecast in Home Assistant (`components/forecast_solar`,
//! release 2026.5.2), under the same unique ids: `energy_production_today`,
//! `energy_production_today_remaining`, `energy_production_tomorrow`,
//! `energy_current_hour`, `energy_next_hour`, `power_production_now`,
//! `power_highest_peak_time_today` and `power_highest_peak_time_tomorrow`. The
//! two for a whole day have the attribute `hours`, with the kWh of each hour by
//! the moment it begins, and `clouds`, the percentage they were made with, or
//! `null` for a clear sky.
//!
//! If the file names the sensors that count what the roofs make, there is
//! `energy_produced_today` as well: what really came, with the same `hours`,
//! and `expected`, what the forecast had for the day until now. What was
//! counted while the hub was not running is in the sum and in no hour.
//!
//! # What it is worth
//!
//! It is arithmetic: where the sun is, how the roof lies, and what a clear sky
//! lets through. It knows no trees, no snow and no weather. Clouds come from
//! sensors that somebody else fills; when one that is named says nothing, the
//! forecast is `unknown` and not that of a clear sky.

mod file;

pub use file::{MAX_BYTES, Problem, Roofs, USUAL_EFFICIENCY};

use crate::hours::{energy_between, peak_between, power_at};
use cave_home_energy::day::{Calendar, Day, DaySums};
use cave_home_energy::{Board, Kept, Kind, Lang, Name, Slips, Thing, moment, number, read_number};
use cave_home_hub::{Attributes, DeviceInfo, Event, Home, Refused};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::runtime::Handle;
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;
use tokio::time::sleep;

const LOG: &str = "cave_home_solar_forecast";
const PLATFORM: &str = "forecast_solar";

/// How long before an hour what is counted then may have been counted last.
const SHORTLY: time::Duration = time::Duration::minutes(5);

/// What the sun does is worked out anew after so many seconds, and not at every
/// look: each time is a change that the home keeps.
const STEP_S: i64 = 5 * 60;

/// The settings of the forecast.
#[derive(Debug, Clone, PartialEq)]
pub struct SolarForecastConfig {
    pub roofs: Roofs,
    pub language: Lang,
    /// Where what was made today is kept over a restart.
    pub file: Option<PathBuf>,
    /// How often it looks at the clock and at what was made.
    pub look: Duration,
}

impl SolarForecastConfig {
    /// The usual settings for these roofs.
    #[must_use]
    pub const fn of(roofs: Roofs) -> Self {
        Self {
            roofs,
            language: Lang::En,
            file: None,
            look: Duration::from_secs(30),
        }
    }
}

/// Why there is no forecast.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("there is nothing the forecast could run on")]
pub struct NoRuntime;

/// The forecast of a home, from the start to the stop.
///
/// It is to be [stopped](Self::stop). One that is only dropped ends as well,
/// some time later, and does not keep what it has counted last.
#[derive(Debug)]
pub struct SolarForecast {
    stop: oneshot::Sender<()>,
    running: JoinHandle<()>,
    /// It ends when the sensors are in the home.
    looked: Option<oneshot::Receiver<()>>,
}

impl SolarForecast {
    /// Keep the forecast in `home` up to date until it is stopped. It runs on
    /// the tokio runtime this is called on.
    ///
    /// # Errors
    /// There is no such runtime.
    pub fn start(config: SolarForecastConfig, home: &Home) -> Result<Self, NoRuntime> {
        let runtime = Handle::try_current().map_err(|_| NoRuntime)?;
        let (stop, stopped) = oneshot::channel();
        let (look, looked) = oneshot::channel();
        let running = runtime.spawn(run(config, home.clone(), stopped, look));
        Ok(Self {
            stop,
            running,
            looked: Some(looked),
        })
    }

    /// Wait until its sensors are in the home. Rules that are read afterwards find
    /// them.
    pub async fn first_look(&mut self) {
        if let Some(looked) = self.looked.take() {
            // Without a word it has ended, and there is nothing to wait for.
            let _ = looked.await;
        }
    }

    /// Stop, and wait until nothing of it runs any more. Its sensors stay in
    /// the home and are not available.
    pub async fn stop(self) {
        // Nobody hears it if it has ended already.
        let _ = self.stop.send(());
        if let Err(error) = self.running.await {
            tracing::error!(
                target: LOG,
                "the solar forecast has ended: {error} — start your home again"
            );
        }
    }
}

/// What was made on a day.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Made {
    sums: DaySums,
    /// The sum when it was looked at last, and when that was.
    last: Option<(f64, i64)>,
    /// In kWh, by the second in which the hour began.
    hours: BTreeMap<i64, f64>,
}

async fn run(
    config: SolarForecastConfig,
    home: Home,
    mut stopped: oneshot::Receiver<()>,
    looked: oneshot::Sender<()>,
) {
    let mut looked = Some(looked);
    let Roofs {
        clouds_today,
        clouds_tomorrow,
        production,
        ..
    } = &config.roofs;
    let sensors: BTreeSet<String> = clouds_today
        .iter()
        .chain(clouds_tomorrow)
        .chain(production)
        .cloned()
        .collect();
    let changed = Arc::new(Notify::new());
    let teller = changed.clone();
    let listener = move |event: &Event| {
        let entity = event.data["entity_id"].as_str();
        if entity.is_some_and(|entity| sensors.contains(entity)) {
            teller.notify_one();
        }
    };
    let _listening = home
        .bus()
        .async_listen_dyn("state_changed", Arc::new(listener));
    let look = config.look;
    let (mut kept, made) = Kept::new(config.file.clone()).loaded().await;
    let mut keeper = Keeper {
        calendar: Calendar::of(home.clock()),
        slips: Slips::since(home.clock().now()),
        board: Board::new(home, PLATFORM),
        config,
        made,
    };
    loop {
        if keeper.look().is_err() {
            // The home has stopped.
            break;
        }
        if let Some(looked) = looked.take() {
            // Nobody may wait for it.
            let _ = looked.send(());
        }
        kept = kept.saved_now_and_then(keeper.made.clone()).await;
        tokio::select! {
            biased;
            _ = &mut stopped => break,
            () = changed.notified() => {}
            () = sleep(look) => {}
        }
    }
    let _ = keeper.board.take_away("");
    kept.saved(keeper.made).await;
}

struct Keeper {
    config: SolarForecastConfig,
    calendar: Calendar,
    board: Board,
    made: Made,
    slips: Slips,
}

/// How much of the sky clouds cover.
#[derive(Debug, Clone, PartialEq)]
enum Clouds {
    /// Nobody is asked: the sky is clear.
    Nobody,
    /// From 0 to 1.
    Part(f64),
    /// This sensor says nothing.
    Missing(String),
}

impl Clouds {
    const fn part(&self) -> Option<f64> {
        match self {
            Self::Nobody => Some(0.0),
            Self::Part(part) => Some(*part),
            Self::Missing(_) => None,
        }
    }

    fn attribute(&self) -> (String, Value) {
        match self {
            Self::Nobody => ("clouds".to_owned(), Value::Null),
            Self::Part(part) => ("clouds".to_owned(), json!((part * 100.0).round())),
            Self::Missing(name) => ("missing".to_owned(), json!([name])),
        }
    }
}

impl Keeper {
    fn look(&mut self) -> Result<(), Refused> {
        let now = self.board.home().clock().now();
        let roofs = &self.config.roofs;
        let clouds = roofs.clouds_today.iter().chain(&roofs.clouds_tomorrow);
        let names = clouds.chain(&roofs.production);
        for slip in self.slips.find(self.board.home(), now, names) {
            tracing::warn!(
                target: LOG,
                "your home has no `{slip}`, which you have named for the forecast — `cave-home devices` \
                 shows what your sensors are called"
            );
        }
        let days = [self.calendar.day(now, 0), self.calendar.day(now, 1)];
        let [Some(today), Some(tomorrow)] = days else {
            return Ok(());
        };
        // What the sun does is worked out for the last full five minutes.
        let later = now.unix_timestamp().rem_euclid(STEP_S);
        let step = (now - time::Duration::seconds(later)).max(today.start);
        let clouds = [
            self.clouds(self.config.roofs.clouds_today.as_ref()),
            self.clouds(self.config.roofs.clouds_tomorrow.as_ref()),
        ];
        self.forecast(step, [today, tomorrow], &clouds)?;
        self.really([now, step], &today, clouds[0].part())
    }

    fn clouds(&self, sensor: Option<&String>) -> Clouds {
        let Some(sensor) = sensor else {
            return Clouds::Nobody;
        };
        let state = self.board.home().states().get(sensor);
        let percent = state.as_ref().and_then(|state| state.state.parse().ok());
        let percent = percent.filter(|percent| (0.0..=100.0).contains(percent));
        let missing = || state.map_or_else(|| sensor.clone(), |state| state.name());
        percent.map_or_else(
            || Clouds::Missing(missing()),
            |percent| Clouds::Part(percent / 100.0),
        )
    }

    fn energy(&self, start: OffsetDateTime, end: OffsetDateTime, clouds: f64) -> f64 {
        let Roofs { site, roofs, .. } = &self.config.roofs;
        let (start, end) = (start.unix_timestamp(), end.unix_timestamp());
        energy_between(*site, roofs, start, end, clouds)
    }

    fn forecast(
        &mut self,
        now: OffsetDateTime,
        days: [Day; 2],
        clouds: &[Clouds; 2],
    ) -> Result<(), Refused> {
        let Roofs { site, roofs, .. } = self.config.roofs.clone();
        let parts = clouds.each_ref().map(Clouds::part);
        for (id, day, clouds) in [
            ("energy_production_today", days[0], &clouds[0]),
            ("energy_production_tomorrow", days[1], &clouds[1]),
        ] {
            let mut more = Attributes::from([clouds.attribute()]);
            let mut sum = None;
            if let Some(clouds) = clouds.part() {
                let hours = day.hours().map(|hour| {
                    let end = (hour + time::Duration::hours(1)).min(day.end);
                    (hour.unix_timestamp(), self.energy(hour, end, clouds))
                });
                let hours: BTreeMap<i64, f64> = hours.collect();
                sum = Some(hours.values().sum());
                more.insert("hours".to_owned(), self.hours(&hours, &day));
            }
            let state = sum.and_then(number);
            self.show(id, Kind::EnergyExpected, state.as_deref(), more)?;
        }
        let [today, _] = days;
        let hour = |later: i64| {
            let hour = time::Duration::hours(1);
            // By the clock of the house, whose hours need not begin with those
            // of UTC.
            let whole = (now - today.start).whole_hours() + later;
            let start = today.start + hour * i32::try_from(whole).unwrap_or(0);
            let clouds = parts[usize::from(start >= today.end)];
            clouds.map(|clouds| self.energy(start, start + hour, clouds))
        };
        let left = parts[0].map(|clouds| self.energy(now, today.end, clouds));
        let (this_hour, next_hour) = (hour(0), hour(1));
        for (id, value) in [
            ("energy_production_today_remaining", left),
            ("energy_current_hour", this_hour),
            ("energy_next_hour", next_hour),
        ] {
            let state = value.and_then(number);
            self.show(
                id,
                Kind::EnergyExpected,
                state.as_deref(),
                Attributes::new(),
            )?;
        }
        let power = parts[0].map(|clouds| {
            let power = power_at(site, &roofs, now.unix_timestamp(), clouds);
            (power * 1000.0).round()
        });
        self.show(
            "power_production_now",
            Kind::Power,
            power.and_then(number).as_deref(),
            Attributes::new(),
        )?;
        for (id, day) in [
            ("power_highest_peak_time_today", days[0]),
            ("power_highest_peak_time_tomorrow", days[1]),
        ] {
            let (start, end) = (day.start.unix_timestamp(), day.end.unix_timestamp());
            let peak = peak_between(site, &roofs, start, end);
            let peak = peak.and_then(|peak| OffsetDateTime::from_unix_timestamp(peak).ok());
            let peak = peak.and_then(moment);
            self.show(id, Kind::Moment, peak.as_deref(), Attributes::new())?;
        }
        Ok(())
    }

    /// What the roofs have really made.
    fn really(
        &mut self,
        [now, step]: [OffsetDateTime; 2],
        day: &Day,
        clouds: Option<f64>,
    ) -> Result<(), Refused> {
        let production = &self.config.roofs.production;
        if production.is_empty() {
            return Ok(());
        }
        let (mut values, mut missing) = (BTreeMap::new(), Vec::new());
        for sensor in production {
            let state = self.board.home().states().get(sensor);
            let value = state
                .as_ref()
                .and_then(|state| read_number(&state.state, &state.attributes));
            if value.is_none() {
                missing.push(state.map_or_else(|| sensor.clone(), |state| state.name()));
            }
            values.insert(sensor.clone(), value);
        }
        let began_before = self.made.sums.began(day);
        self.made.sums.hear(now, day, &values);
        let began = self.made.sums.began(day);
        if began != began_before {
            // Another day, or the first one.
            self.made.hours.clear();
            self.made.last = began.map(|began| (0.0, began.unix_timestamp()));
        }
        let mut more = Attributes::new();
        let mut state = None;
        if let (true, Some(began)) = (missing.is_empty(), began) {
            let sums = production
                .iter()
                .filter_map(|name| self.made.sums.sum(name));
            let sum = sums.sum();
            self.made.count(sum, now, day);
            state = number(sum);
            let hours = self.hours(&self.made.hours, day);
            more.insert("hours".to_owned(), hours);
            if let Ok(began) = began.format(&Rfc3339) {
                more.insert("last_reset".to_owned(), json!(began));
            }
            let expected = clouds.map(|clouds| self.energy(began, step.max(began), clouds));
            let expected = expected.map(|energy| (energy * 1000.0).round() / 1000.0);
            more.insert("expected".to_owned(), json!(expected));
        } else {
            more.insert("missing".to_owned(), json!(missing));
        }
        self.show(
            "energy_produced_today",
            Kind::EnergySince,
            state.as_deref(),
            more,
        )
    }

    /// The energy of each hour of `day`, by when it begins.
    fn hours(&self, hours: &BTreeMap<i64, f64>, day: &Day) -> Value {
        let of_day = day.hours().filter_map(|hour| {
            let energy = hours.get(&hour.unix_timestamp())?;
            let name = self.calendar.local(hour).format(&Rfc3339).ok()?;
            Some((name, json!((energy * 1000.0).round() / 1000.0)))
        });
        Value::Object(of_day.collect::<Map<_, _>>())
    }

    fn show(
        &mut self,
        id: &'static str,
        kind: Kind,
        state: Option<&str>,
        more: Attributes,
    ) -> Result<(), Refused> {
        let thing = Thing {
            unique_id: id.to_owned(),
            kind,
            name: name(id).text(self.config.language).to_owned(),
        };
        let device = DeviceInfo {
            identifiers: vec![(PLATFORM.to_owned(), "roofs".to_owned())],
            ..DeviceInfo::default()
        };
        self.board.show(&device, &thing, state, more)?;
        Ok(())
    }
}

impl Made {
    /// The roofs have made `sum` on `day` until `now`.
    fn count(&mut self, sum: f64, now: OffsetDateTime, day: &Day) {
        let hour = day.hours().take_while(|hour| *hour <= now).last();
        if let (Some(hour), Some((before, at))) = (hour, self.last) {
            // Nobody knows into which hours it belongs if it was longer ago.
            if at >= (hour - SHORTLY).unix_timestamp() {
                *self.hours.entry(hour.unix_timestamp()).or_default() += sum - before;
            }
        }
        self.last = Some((sum, now.unix_timestamp()));
    }
}

/// What the sensor with this unique id is called.
fn name(id: &str) -> Name {
    match id {
        "energy_production_today" => Name::new(
            "Estimated energy production - today",
            "Erwartete Solarenergie heute",
            "Bugün beklenen güneş enerjisi",
        ),
        "energy_production_today_remaining" => Name::new(
            "Estimated energy production - remaining today",
            "Erwartete Solarenergie bis heute Abend",
            "Bugün daha beklenen güneş enerjisi",
        ),
        "energy_production_tomorrow" => Name::new(
            "Estimated energy production - tomorrow",
            "Erwartete Solarenergie morgen",
            "Yarın beklenen güneş enerjisi",
        ),
        "energy_current_hour" => Name::new(
            "Estimated energy production - this hour",
            "Erwartete Solarenergie in dieser Stunde",
            "Bu saatte beklenen güneş enerjisi",
        ),
        "energy_next_hour" => Name::new(
            "Estimated energy production - next hour",
            "Erwartete Solarenergie in der nächsten Stunde",
            "Gelecek saatte beklenen güneş enerjisi",
        ),
        "power_production_now" => Name::new(
            "Estimated power production - now",
            "Erwartete Solarleistung jetzt",
            "Şu an beklenen güneş gücü",
        ),
        "power_highest_peak_time_today" => Name::new(
            "Highest power peak time - today",
            "Meiste Sonne heute",
            "Bugün güneşin en güçlü olduğu saat",
        ),
        "power_highest_peak_time_tomorrow" => Name::new(
            "Highest power peak time - tomorrow",
            "Meiste Sonne morgen",
            "Yarın güneşin en güçlü olduğu saat",
        ),
        _ => Name::new(
            "Energy produced today",
            "Erzeugte Solarenergie heute",
            "Bugün üretilen güneş enerjisi",
        ),
    }
}
