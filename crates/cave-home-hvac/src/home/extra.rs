// SPDX-License-Identifier: Apache-2.0
//! More heat for a while, and the way back from it.
//!
//! When the sun shines, a heat pump can put more of it into the hot water and
//! the rooms than they need just then. What was set before is written into a
//! file before the first value is raised, so that the way back is known also
//! after a restart or a power cut in the middle.

use super::entities::circuits;
use super::files;
use super::orders::{MoreHeat, NotDone};
use super::point::{Point, Readings, Takes, Value, What, number, text};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// The file in the data folder.
pub const FILE_NAME: &str = "heat-pump-extra-heat.json";

/// The word for a device that is to take electricity that is there anyway.
const RECOMMENDED: &str = "recommended";
const NORMAL: &str = "normal";

/// How much warmer it gets when somebody only says that there is heat to spare.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ExtraHeat {
    /// How long, in minutes, and a day at most. It is over earlier when the switch is turned off.
    pub minutes: u32,
    /// How many degrees warmer the hot water.
    pub hot_water_by: f64,
    /// How many degrees warmer the rooms.
    pub rooms_by: f64,
}

/// Two hours, five degrees more for the hot water and none for the rooms: what
/// a person hardly notices.
impl Default for ExtraHeat {
    fn default() -> Self {
        Self {
            minutes: 120,
            hot_water_by: 5.0,
            rooms_by: 0.0,
        }
    }
}

/// One value that has been raised.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Raised {
    pub point: Point,
    pub before: Value,
    pub to: Value,
    /// What the home had it raised to before that. The device may say so for a
    /// while.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier: Vec<Value>,
}

impl Raised {
    /// Whether `now` is how it was at some time since it was raised, by what the
    /// home has done.
    fn is_known(&self, now: &Value) -> bool {
        let mut known = [&self.to, &self.before].into_iter().chain(&self.earlier);
        known.any(|known| now.is_as_good_as(known))
    }
}

/// More heat, from when it was wished until everything is as it was before.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// When it is over, in seconds since 1970.
    pub until: i64,
    /// How long it was to last then, in seconds.
    pub lasts: i64,
    pub raised: Vec<Raised>,
}

impl ExtraHeat {
    /// Whether it makes sense: for a day at most, and warmer rather than colder.
    pub(super) fn is_sensible(&self) -> bool {
        i64::from(self.minutes) * 60 <= A_DAY
            && (0.0..=50.0).contains(&self.hot_water_by)
            && WARMER_ROOMS.contains(&self.rooms_by)
    }
}

/// How much warmer the rooms can get, in degrees. Whoever writes 21 means how warm
/// they are to be.
pub const WARMER_ROOMS: RangeInclusive<f64> = 0.0..=5.0;

/// Nobody means more than that, in seconds.
pub const A_DAY: i64 = 24 * 60 * 60;

impl Record {
    /// Whether it is over at `now`. The clock of a small computer may have been
    /// wrong until just before, and nothing lasts longer than was wished.
    pub fn is_over(&mut self, now: i64) -> bool {
        self.lasts = self.lasts.clamp(0, A_DAY);
        self.until = self.until.min(now.saturating_add(self.lasts));
        now >= self.until
    }

    /// Whether the device says that it has done all of it.
    pub fn is_done(&self, readings: &Readings) -> bool {
        self.raised.iter().all(|raised| {
            super::point::value(readings, raised.point)
                .is_some_and(|now| now.is_as_good_as(&raised.to))
        })
    }

    /// Leave alone what somebody has set to something else meanwhile: a person
    /// who wants it cooler does not want it as it was before.
    pub fn forget_what_was_changed(&mut self, readings: &Readings) -> bool {
        let all = self.raised.len();
        self.raised.retain(|raised| {
            super::point::value(readings, raised.point).is_none_or(|now| raised.is_known(now))
        });
        self.raised.len() < all
    }
}

/// What can be raised at all in a device that says `readings`.
fn raisable(readings: &Readings) -> Vec<Point> {
    let mut points = vec![What::HotWaterTarget.of(0)];
    // How warm the rooms of a circuit are on a normal day.
    points.extend(circuits(readings).into_iter().map(|circuit| {
        let wanted = What::WantedTemperature.of(circuit);
        if readings.contains_key(&wanted) {
            wanted
        } else {
            What::NormalTemperature.of(circuit)
        }
    }));
    points
}

/// Whether the device can take the wish of the electricity supply.
fn takes_the_wish(readings: &Readings) -> bool {
    let takes = readings
        .get(&What::SmartGrid.of(0))
        .and_then(|known| known.takes.as_ref());
    matches!(takes, Some(Takes::Words(words))
        if [RECOMMENDED, NORMAL].iter().all(|word| words.iter().any(|known| known == word)))
}

/// Whether there is any way to have more heat.
pub fn is_possible(readings: &Readings) -> bool {
    let is_a_number = |point: &Point| {
        let takes = readings.get(point).and_then(|known| known.takes.as_ref());
        matches!(takes, Some(Takes::Number(_)))
    };
    takes_the_wish(readings) || raisable(readings).iter().any(is_a_number)
}

/// What to raise for `wish`. `now` is what counts already, which is what the
/// way back goes to.
///
/// # Errors
/// There is nothing to raise.
pub fn plan(
    readings: &Readings,
    usual: ExtraHeat,
    wish: MoreHeat,
    now: Option<&Record>,
) -> Result<Vec<Raised>, NotDone> {
    let before = |point: Point| {
        let known = now.and_then(|now| now.raised.iter().find(|raised| raised.point == point));
        known.map(|raised| raised.before.clone())
    };
    let earlier = |point: Point, to: &Value| -> Vec<Value> {
        let known = now.and_then(|now| now.raised.iter().find(|raised| raised.point == point));
        let known = known.into_iter();
        let all = known.flat_map(|raised| raised.earlier.iter().chain([&raised.to]));
        all.filter(|value| *value != to).cloned().collect()
    };
    let is_plain = wish.hot_water.is_none() && wish.rooms_by.is_none();
    if is_plain && takes_the_wish(readings) {
        let point = What::SmartGrid.of(0);
        let current = text(readings, point).filter(|word| *word != RECOMMENDED);
        let current = Value::Text(current.unwrap_or(NORMAL).to_owned());
        let to = Value::Text(RECOMMENDED.to_owned());
        return Ok(vec![Raised {
            point,
            before: before(point).unwrap_or(current),
            earlier: earlier(point, &to),
            to,
        }]);
    }
    let mut raised = Vec::new();
    for point in raisable(readings) {
        let known = readings.get(&point);
        let Some(Takes::Number(limits)) = known.and_then(|known| known.takes.as_ref()) else {
            continue;
        };
        let Some(current) = number(readings, point) else {
            continue;
        };
        let start = before(point).and_then(|value| value.number());
        let start = start.unwrap_or(current);
        let is_hot_water = point.what == What::HotWaterTarget;
        let wanted = if is_hot_water {
            wish.hot_water.unwrap_or(start + usual.hot_water_by)
        } else {
            start + wish.rooms_by.unwrap_or(usual.rooms_by)
        };
        let to = limits.not_above(wanted);
        if to > start {
            raised.push(Raised {
                point,
                before: Value::Number(start),
                earlier: earlier(point, &Value::Number(to)),
                to: Value::Number(to),
            });
        }
    }
    if raised.is_empty() {
        let why = "the heat pump is set that warm already".to_owned();
        return Err(NotDone::Unsuitable(why));
    }
    // What was raised before stays so until all of it is over.
    let others = now.into_iter().flat_map(|now| &now.raised);
    let others: Vec<Raised> = others
        .filter(|old| raised.iter().all(|new| new.point != old.point))
        .cloned()
        .collect();
    raised.extend(others);
    Ok(raised)
}

/// All records of a home, by the key of the device, in their file.
#[derive(Clone)]
pub struct Records {
    path: PathBuf,
    known: Arc<Mutex<BTreeMap<String, Record>>>,
}

impl Records {
    /// Read the file at `path`. One that makes no sense is an error: it may
    /// hold the way back.
    pub fn open(path: PathBuf) -> io::Result<Self> {
        let known = match files::read(&path)? {
            Some(content) => serde_json::from_slice(&content)?,
            None => BTreeMap::new(),
        };
        Ok(Self {
            path,
            known: Arc::new(Mutex::new(known)),
        })
    }

    fn known(&self) -> MutexGuard<'_, BTreeMap<String, Record>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn of(&self, device: &str) -> Option<Record> {
        self.known().get(device).cloned()
    }

    /// Whether there is one for a device that is not among `others`.
    pub fn is_any_but(&self, others: &BTreeSet<String>) -> bool {
        self.known().keys().any(|device| !others.contains(device))
    }

    /// Keep `record` for `device`, or none.
    pub fn keep(&self, device: &str, record: Option<Record>) -> io::Result<()> {
        let mut known = self.known();
        let mut new = known.clone();
        match record {
            Some(record) => new.insert(device.to_owned(), record),
            None => new.remove(device),
        };
        if *known == new {
            return Ok(());
        }
        if new.is_empty() {
            files::remove(&self.path)?;
        } else {
            files::write(&self.path, &serde_json::to_vec_pretty(&new)?)?;
        }
        *known = new;
        drop(known);
        Ok(())
    }
}

/// After so many seconds somebody has long set the hot water as they want it.
const LONG_AGO: i64 = 7 * A_DAY;

/// Whether extra heat was on, and somebody may still have to set the water by hand.
///
/// That is what the file in `folder` says at `now`, in seconds since 1970. It is so
/// for a week, and for as long as the file does not say when it was.
#[must_use]
pub fn is_left_warmer(folder: &Path, now: i64) -> bool {
    let Ok(content) = files::read(&folder.join(FILE_NAME)) else {
        return true;
    };
    let Some(content) = content else {
        return false;
    };
    let known: Option<BTreeMap<String, Record>> = serde_json::from_slice(&content).ok();
    let known = known.filter(|known| !known.is_empty());
    known.is_none_or(|known| {
        let mut all = known.values();
        all.any(|record| now < record.until.saturating_add(LONG_AGO))
    })
}

/// `time` in whole seconds.
pub fn seconds(time: Duration) -> i64 {
    i64::try_from(time.as_secs()).unwrap_or(i64::MAX)
}
