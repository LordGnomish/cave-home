// SPDX-License-Identifier: Apache-2.0
//! From the start to the stop: `weather.home`, and who asks for its forecast.
//!
//! # Upstream: `homeassistant/components/met/weather.py` and
//!   `homeassistant/components/weather/entity.py` (`WeatherEntity`)

use crate::ask::{self, Answer, Failure, Trouble};
use crate::forecast::{Forecast, moment};
use crate::kept::{FILE, Kept, Shelf};
use crate::pace;
use crate::service::{answer, get_forecasts};
use crate::{ATTRIBUTION, Contact, WeatherConfig, WeatherError};
use cave_home_automation::place::Place;
use cave_home_hub::service::ServiceHandle;
use cave_home_hub::{Attributes, Clock, ControlError, Home, NewEntity, OwnEntity};
use parking_lot::Mutex;
use reqwest::{Client, Url};
use serde_json::json;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::task::{JoinHandle, spawn_blocking};

pub const DOMAIN: &str = "weather";
pub const PLATFORM: &str = "met";

/// The unique id that the weather at home has in the integration `met`.
const HOME: &str = "home";

/// `WeatherEntityFeature.FORECAST_DAILY` and `FORECAST_HOURLY`.
const FEATURES: u32 = 1 | 2;

/// How long nobody looks at the clock, which somebody may have set.
const LOOK: Duration = Duration::from_secs(60);

/// The weather of a home. A clone is the same one.
///
/// It is to be stopped before the home ([`stop`](Self::stop)). If it is only
/// dropped, it ends as well and leaves what it has shown as it is.
#[derive(Clone)]
pub struct Weather(Arc<Inner>);

struct Inner {
    home: Home,
    entity: OwnEntity,
    /// `None` until there has been an answer.
    forecast: Mutex<Option<Arc<Forecast>>>,
    /// The second of the last one.
    answered: Mutex<Option<i64>>,
    /// Told when there is another forecast.
    changed: Arc<Notify>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    service: Mutex<Option<ServiceHandle>>,
    shelf: Shelf,
}

impl fmt::Debug for Weather {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Weather").finish_non_exhaustive()
    }
}

impl Weather {
    /// Bring the weather into `home`, and keep it up to date.
    ///
    /// What was kept of the last forecast is there when this returns. The service
    /// is asked later.
    ///
    /// # Errors
    /// The home does not know its place, the address of the service makes no
    /// sense, the home has stopped, or there is no Tokio runtime here. Nothing
    /// was added then, and nobody is asked.
    pub async fn start(config: WeatherConfig, home: Home) -> Result<Self, WeatherError> {
        tokio::runtime::Handle::try_current().map_err(|_| WeatherError::NoRuntime)?;
        let place = config.place.or_else(|| home.clock().place());
        let place = place.ok_or(WeatherError::NoPlace)?;
        let url = ask::address(&config.service, &place)?;
        let client =
            ask::client(&config.contact.user_agent()).map_err(|_| WeatherError::NoRuntime)?;
        let folder = home.file_path().parent().map(Path::to_owned);
        let shelf = Shelf::below(&folder.unwrap_or_default());
        let clock = home.clock().clone();
        let begun = clock.running();
        let (kept_there, address) = (shelf.clone(), url.to_string());
        let read = spawn_blocking(move || {
            let kept = kept_there.take(&address);
            let forecast = kept.as_ref().and_then(|kept| kept.forecast.as_deref());
            let forecast = forecast.and_then(|text| Forecast::read(text.as_bytes()));
            // A note about a forecast that cannot be read is of no use.
            let kept = kept.filter(|kept| kept.forecast.is_none() || forecast.is_some());
            (kept, forecast)
        });
        let (kept, forecast) = read.await.map_err(|_| WeatherError::Stopped)?;
        let pause = first_pause(kept.as_ref(), forecast.is_some(), &clock, &config.contact);
        let kept = kept.unwrap_or_else(|| Kept {
            address: url.to_string(),
            forecast: None,
            modified: None,
            asked: 0,
            next: 0,
            answered: None,
            refused: None,
        });
        let bus = home.bus().clone();
        let mut given = Some((home, forecast.map(Arc::new), kept.answered));
        let mut started = Err(WeatherError::Stopped);
        bus.in_turn(&mut || {
            if let Some((home, forecast, answered)) = given.take() {
                started = Inner::begin(home, forecast, answered, shelf.clone());
            }
        });
        let inner = started?;
        let asker = Asker {
            client,
            contact: config.contact,
            url,
            place,
            has_one: inner.forecast.lock().is_some(),
            kept,
            shelf,
            clock,
            failures: 0,
            told: None,
            is_told_old: false,
        };
        *inner.tasks.lock() = vec![
            tokio::spawn(keep(Arc::downgrade(&inner), inner.changed.clone())),
            tokio::spawn(asker.follow(Arc::downgrade(&inner), begun, pause)),
        ];
        Ok(Self(inner))
    }

    /// Take everything out of `home` that an earlier start has left there:
    /// `weather.home`, and the forecast on the disk. This is for a home that does
    /// not want the weather any more, while none is started. Nobody is asked.
    ///
    /// # Errors
    /// The home has stopped, or there is no Tokio runtime here.
    pub async fn forget(home: &Home) -> Result<(), WeatherError> {
        tokio::runtime::Handle::try_current().map_err(|_| WeatherError::NoRuntime)?;
        for entity in home.own_entities(PLATFORM) {
            entity.remove()?;
        }
        let folder = home.file_path().parent().map(Path::to_owned);
        let shelf = Shelf::below(&folder.unwrap_or_default());
        let forgotten = spawn_blocking(move || shelf.forget()).await;
        if let Err(error) = forgotten.map_err(|_| WeatherError::Stopped)? {
            tracing::warn!(
                target: "cave_home_weather",
                "the forecast for your home is still on its disk, in `{FILE}`, and cannot be \
                 deleted ({error}) — delete it by hand"
            );
        }
        Ok(())
    }

    /// Stop, and wait until nothing goes on any more. `weather.home` is not
    /// available from then on. A second stop does nothing.
    pub async fn stop(&self) {
        let tasks = std::mem::take(&mut *self.0.tasks.lock());
        if tasks.is_empty() {
            return;
        }
        for task in tasks {
            task.abort();
            // It says that it was aborted, which is no news.
            let _ = task.await;
        }
        let kept = self.0.shelf.clone();
        let _ = spawn_blocking(move || kept.close()).await;
        let service = self.0.service.lock().take();
        drop(service);
        *self.0.forecast.lock() = None;
        // In a home that has stopped there is nothing to be done.
        let _ = self.0.entity.set_available(false);
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        for task in self.tasks.get_mut() {
            task.abort();
        }
    }
}

impl Inner {
    fn begin(
        home: Home,
        forecast: Option<Arc<Forecast>>,
        answered: Option<i64>,
        shelf: Shelf,
    ) -> Result<Arc<Self>, WeatherError> {
        let entity = home.add(
            NewEntity {
                platform: PLATFORM.to_owned(),
                unique_id: HOME.to_owned(),
                domain: DOMAIN.to_owned(),
                name: "Home".to_owned(),
                device: None,
            },
            None,
        )?;
        let inner = Arc::new(Self {
            home,
            entity,
            forecast: Mutex::new(forecast),
            answered: Mutex::new(answered),
            changed: Arc::default(),
            tasks: Mutex::default(),
            service: Mutex::default(),
            shelf,
        });
        let weather = Arc::downgrade(&inner);
        let service = inner.home.add_service(get_forecasts(), move |_, kind| {
            let weather = weather.upgrade();
            async move {
                let known = weather.and_then(|weather| {
                    let forecast = weather.forecast.lock().clone()?;
                    Some((forecast, weather.home.clock().clone()))
                });
                let gone = || ControlError::Unreachable("there is no forecast yet".to_owned());
                let (forecast, clock) = known.ok_or_else(gone)?;
                answer(&forecast, &clock, kind).map(Some)
            }
        })?;
        *inner.service.lock() = Some(service);
        inner.look();
        Ok(inner)
    }

    /// Show the weather at this moment. Returns how long that stays so.
    fn look(&self) -> Duration {
        let mut pause = LOOK;
        self.home.bus().in_turn(&mut || {
            let second = self.home.clock().now().unix_timestamp();
            let forecast = self.forecast.lock().clone();
            let now = forecast.and_then(|forecast| forecast.now(second));
            // A home that has stopped takes nothing any more, and an entity that
            // somebody has removed neither. What has not changed is no news there.
            let _ = if let Some(now) = now {
                let left = u64::try_from(now.until - second).unwrap_or_default();
                pause = LOOK.min(Duration::from_secs(left));
                let mut attributes: Attributes = now.attributes.into_iter().collect();
                attributes.extend(units().map(|(name, value)| (name.to_owned(), value)));
                let answered = self.answered.lock().map(moment);
                attributes.extend(answered.map(|at| ("last_answer".to_owned(), at)));
                let state = now.condition.unwrap_or("unknown");
                self.entity.report(state, attributes)
            } else {
                self.entity.set_available(false)
            };
        });
        pause
    }

    /// The service has answered: with another forecast, or that there is none.
    fn take(&self, forecast: Option<Forecast>, answered: i64) {
        if let Some(forecast) = forecast {
            *self.forecast.lock() = Some(Arc::new(forecast));
        }
        *self.answered.lock() = Some(answered);
        self.changed.notify_one();
    }
}

/// What `weather.home` says besides the weather.
fn units() -> [(&'static str, serde_json::Value); 7] {
    [
        ("temperature_unit", json!("°C")),
        ("pressure_unit", json!("hPa")),
        ("wind_speed_unit", json!("km/h")),
        ("visibility_unit", json!("km")),
        ("precipitation_unit", json!("mm")),
        ("attribution", json!(ATTRIBUTION)),
        ("supported_features", json!(FEATURES)),
    ]
}

/// How long a home that starts waits before it asks.
fn first_pause(kept: Option<&Kept>, has_one: bool, clock: &Clock, contact: &Contact) -> Duration {
    let Some(kept) = kept else {
        return Duration::ZERO;
    };
    // The no was for somebody else.
    if matches!(&kept.refused, Some(refused) if refused != contact.text()) {
        return Duration::ZERO;
    }
    let now = clock.now().unix_timestamp();
    let left = kept.next - now;
    // Behind a clock that was put back nobody knows when that was.
    if left > 0 && kept.asked <= now {
        Duration::from_secs(left.unsigned_abs())
    } else if has_one {
        pace::at_the_start()
    } else {
        Duration::ZERO
    }
}

/// Waits until `pause` is over that was `begun` when the clock had been running
/// for so long. What somebody has done since then is a part of it.
fn rest(
    clock: &Clock,
    begun: Duration,
    pause: Duration,
) -> impl Future<Output = ()> + Send + use<> {
    let passed = clock.running().saturating_sub(begun);
    clock.sleep(pause.saturating_sub(passed))
}

/// Go from hour to hour, for as long as somebody has the weather.
async fn keep(weather: Weak<Inner>, changed: Arc<Notify>) {
    loop {
        let Some(inner) = weather.upgrade() else {
            return;
        };
        let clock = inner.home.clock().clone();
        let begun = clock.running();
        let pause = inner.look();
        // Whoever drops the weather ends this.
        drop(inner);
        tokio::select! {
            () = rest(&clock, begun, pause) => {}
            () = changed.notified() => {}
        }
    }
}

/// Who asks the service.
struct Asker {
    client: Client,
    contact: Contact,
    url: Url,
    place: Place,
    kept: Kept,
    /// Whether there is a forecast to go by.
    has_one: bool,
    shelf: Shelf,
    clock: Clock,
    /// How often there was no answer since the last one.
    failures: u32,
    /// Why there was none, as it was told last.
    told: Option<Trouble>,
    is_told_old: bool,
}

impl Asker {
    async fn follow(mut self, weather: Weak<Inner>, mut asked: Duration, mut pause: Duration) {
        loop {
            rest(&self.clock, asked, pause).await;
            asked = self.clock.running();
            let second = self.clock.now().unix_timestamp();
            let modified = self.kept.modified.as_deref();
            let answer = ask::ask(&self.client, &self.url, modified).await;
            let mut is_refused = false;
            // What there is of a new forecast, if this was an answer.
            let (new, is_kept) = match answer {
                Ok(answer) => {
                    let named = answer.named.clone();
                    match self.read(answer).await {
                        Ok((new, wait)) => {
                            pause = wait;
                            self.succeed();
                            self.kept.answered = Some(second);
                            (Some(new), true)
                        }
                        Err(trouble) => {
                            self.fail(&trouble);
                            pause = pace::after_nothing(&named, self.failures);
                            (None, true)
                        }
                    }
                }
                Err(Failure { trouble, wait }) => {
                    self.fail(&trouble);
                    let is_a_no = matches!(trouble, Trouble::Unwanted | Trouble::Pause);
                    pause = if is_a_no {
                        pace::after_a_no(trouble == Trouble::Unwanted, wait)
                    } else {
                        pace::after_silence(self.failures)
                    };
                    is_refused = trouble == Trouble::Unwanted;
                    // Behind a router that starts again, the next start may get
                    // through.
                    (None, !trouble.is_silence())
                }
            };
            if is_kept {
                self.kept.refused = is_refused.then(|| self.contact.text().to_owned());
                self.kept.asked = second;
                let pause = i64::try_from(pause.as_secs()).unwrap_or(i64::MAX);
                self.kept.next = second.saturating_add(pause);
                self.keep().await;
            }
            let Some(inner) = weather.upgrade() else {
                return;
            };
            if let Some(new) = new {
                inner.take(new, second);
            }
        }
    }

    /// The forecast in `answer`, if it is another one than before, and how long to
    /// wait.
    async fn read(&mut self, answer: Answer) -> Result<(Option<Forecast>, Duration), Trouble> {
        if answer.is_old && !std::mem::replace(&mut self.is_told_old, true) {
            tracing::warn!(
                target: "cave_home_weather",
                "the weather service will soon stop answering your home — there may be a newer \
                 version of cave-home that it answers"
            );
        }
        let pause = pace::after_an_answer(&answer.named, &self.place);
        let new = match answer.bytes {
            None if self.has_one => None,
            None => return Err(Trouble::Nonsense),
            Some(bytes) => {
                let read = spawn_blocking(move || {
                    let forecast = Forecast::read(&bytes)?;
                    Some((forecast, String::from_utf8(bytes).ok()?))
                });
                let read = read.await.ok().flatten();
                let (forecast, text) = read.ok_or(Trouble::Nonsense)?;
                self.kept.forecast = Some(text);
                self.has_one = true;
                Some(forecast)
            }
        };
        self.kept.modified = answer.modified;
        Ok((new, pause))
    }

    async fn keep(&self) {
        let (place, kept) = (self.shelf.clone(), self.kept.clone());
        let put = spawn_blocking(move || place.put(&kept)).await;
        if let Ok(Err(error)) = put {
            tracing::warn!(
                target: "cave_home_weather",
                "the weather cannot be kept for the next start of your home ({error})"
            );
        }
    }

    fn succeed(&mut self) {
        self.failures = 0;
        if self.told.take().is_some() {
            tracing::info!(target: "cave_home_weather", "the weather service answers again");
        }
    }

    /// A reason that was not told last is told, and not each time.
    fn fail(&mut self, trouble: &Trouble) {
        self.failures = self.failures.saturating_add(1);
        if self.told.as_ref() == Some(trouble) {
            return;
        }
        self.told = Some(trouble.clone());
        let until_then = if self.has_one {
            "your home goes by the last forecast"
        } else {
            "your home does not know the weather yet"
        };
        tracing::warn!(
            target: "cave_home_weather",
            "there is no new forecast at the moment: {trouble} — {until_then}, and tries again later"
        );
    }
}
