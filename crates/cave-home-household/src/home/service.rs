// SPDX-License-Identifier: Apache-2.0
//! What the services of a list take.
//!
//! # Upstream: `homeassistant/components/todo/services.py`

use super::PLATFORM;
use super::item::{Change, Due, Edit, Status};
use cave_home_hub::service::{EntityService, Field, Fields, Whom};
use cave_home_hub::{Clock, SupportsResponse};
use serde_json::Value;
use time::macros::format_description;
use time::{Date, Duration, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};

/// What a list can do (`TodoListEntityFeature`): all but changing the order.
pub const FEATURES: u32 = CREATE | DELETE | UPDATE | 16 | 32 | 64;
const CREATE: u32 = 1;
const DELETE: u32 = 2;
const UPDATE: u32 = 4;

/// The longest text of an entry, in bytes.
const LONGEST: usize = 16 * 1024;

const WHOM: Whom = Whom::Platform {
    platform: PLATFORM,
    domain: PLATFORM,
};

/// A time as somebody says it.
#[derive(Debug, Clone, Copy)]
pub enum Said {
    Day(Date),
    /// By the clock of the home.
    Wall(PrimitiveDateTime),
    Moment(OffsetDateTime),
}

/// The fields of an entry that a call can have besides its name. With `null` one
/// of them goes.
#[derive(Debug, Clone, Default)]
pub struct More {
    due: Edit<Said>,
    description: Edit<String>,
}

#[derive(Debug, Clone)]
pub struct New {
    pub item: String,
    more: More,
}

#[derive(Debug, Clone)]
pub struct Update {
    pub item: String,
    rename: Option<String>,
    status: Option<Status>,
    more: More,
}

pub fn add_item() -> EntityService<New> {
    EntityService::new(PLATFORM, "add_item", WHOM, |fields| {
        let item = name(fields.need("item")?)?;
        let more = more(fields)?;
        Ok(New { item, more })
    })
    .takes(&["item", "description", "due_date", "due_datetime"])
    .needs(&[CREATE])
}

pub fn update_item() -> EntityService<Update> {
    EntityService::new(PLATFORM, "update_item", WHOM, |fields| {
        let item = text(fields.need("item")?)?;
        let update = Update {
            item,
            rename: fields.get("rename").map(name).transpose()?,
            status: fields.get("status").map(status).transpose()?,
            more: more(fields)?,
        };
        let is_something = update.rename.is_some()
            || update.status.is_some()
            || !matches!(update.more.due, Edit::Keep)
            || !matches!(update.more.description, Edit::Keep);
        if is_something {
            Ok(update)
        } else {
            Err(
                "needs a `rename`, a `status`, a `description`, a `due_date` or a `due_datetime`"
                    .to_owned(),
            )
        }
    })
    .takes(&[
        "item",
        "rename",
        "status",
        "description",
        "due_date",
        "due_datetime",
    ])
    .needs(&[UPDATE])
}

pub fn remove_item() -> EntityService<Vec<String>> {
    EntityService::new(PLATFORM, "remove_item", WHOM, |fields| {
        let field = fields.need("item")?;
        each(field, |value| match value {
            Value::String(text) => Some(text.clone()),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        })
        .ok_or_else(|| field.takes("one name or several"))
    })
    .takes(&["item"])
    .needs(&[DELETE])
}

pub fn remove_completed_items() -> EntityService<()> {
    EntityService::new(PLATFORM, "remove_completed_items", WHOM, |_| Ok(())).needs(&[DELETE])
}

pub fn get_items() -> EntityService<Vec<Status>> {
    EntityService::new(PLATFORM, "get_items", WHOM, |fields| {
        let Some(field) = fields.get("status") else {
            return Ok(Vec::new());
        };
        each(field, known_status).ok_or_else(|| field.takes(STATUS))
    })
    .takes(&["status"])
    .answers(SupportsResponse::Only)
}

/// Everything in a list, or the one thing that is no list (`cv.ensure_list`).
fn each<T>(field: Field<'_>, read: impl Fn(&Value) -> Option<T>) -> Option<Vec<T>> {
    match field.value() {
        Value::Array(values) => values.iter().map(read).collect(),
        value => read(value).map(|one| vec![one]),
    }
}

const STATUS: &str = "`needs_action` or `completed`";

fn known_status(value: &Value) -> Option<Status> {
    match value.as_str()? {
        "needs_action" => Some(Status::NeedsAction),
        "completed" => Some(Status::Completed),
        _ => None,
    }
}

fn status(field: Field<'_>) -> Result<Status, String> {
    known_status(field.value()).ok_or_else(|| field.takes(STATUS))
}

fn text(field: Field<'_>) -> Result<String, String> {
    let text = field.text()?;
    if text.len() > LONGEST {
        return Err(field.takes("a shorter text"));
    }
    Ok(text)
}

/// A text with something in it.
fn name(field: Field<'_>) -> Result<String, String> {
    let text = text(field)?;
    let name = text.trim();
    if name.is_empty() {
        return Err(field.takes("a name"));
    }
    Ok(name.to_owned())
}

fn more(fields: Fields<'_>) -> Result<More, String> {
    let due = fields.one_of(&["due_date", "due_datetime"])?;
    let due = edit(due, |field| {
        let text = field.value().as_str().unwrap_or_default().trim();
        if field.name() == "due_date" {
            let day = day(text).map(Said::Day);
            return day.ok_or_else(|| field.takes("a day like `2027-01-05`"));
        }
        moment(text).ok_or_else(|| field.takes("a day and a time like `2027-01-05 09:00:00`"))
    })?;
    let description = edit(fields.get("description"), text)?;
    Ok(More { due, description })
}

/// What `field` says, read with `read` if it is not `null`.
fn edit<T>(
    field: Option<Field<'_>>,
    read: impl FnOnce(Field<'_>) -> Result<T, String>,
) -> Result<Edit<T>, String> {
    match field {
        None => Ok(Edit::Keep),
        Some(field) if field.value().is_null() => Ok(Edit::Clear),
        Some(field) => read(field).map(Edit::Set),
    }
}

/// A day of a year with four figures and no sign: the file of the list has no other.
fn day(text: &str) -> Option<Date> {
    let form = format_description!("[year]-[month padding:none]-[day padding:none]");
    let day = Date::parse(text, &form).ok();
    day.filter(|day| day.year() > 0)
}

/// `2027-01-05 09:00:00`, also without the seconds or the time, and perhaps with how far it is
/// from Greenwich behind it. A template says parts of a second as well (`now()`).
fn moment(text: &str) -> Option<Said> {
    if let Some(day) = day(text) {
        return Some(Said::Wall(day.midnight()));
    }
    let (date, clock) = text.split_once(['T', ' '])?;
    let (clock, offset) = clock.split_at(clock.find(['Z', '+', '-']).unwrap_or(clock.len()));
    let form = format_description!(
        "[hour padding:none]:[minute][optional [:[second][optional [.[subsecond]]]]]"
    );
    let time = day(date)?.with_time(Time::parse(clock, &form).ok()?);
    // `+03:00`, `+0300` or `+03`.
    let form = format_description!(
        version = 2,
        "[offset_hour sign:mandatory][optional [[offset_minute]]]"
    );
    match offset {
        "" => Some(Said::Wall(time)),
        "Z" => Some(Said::Moment(time.assume_utc())),
        offset => UtcOffset::parse(&offset.replacen(':', "", 1), &form)
            .ok()
            .map(|offset| Said::Moment(time.assume_offset(offset))),
    }
}

impl Said {
    fn at(self, clock: &Clock) -> Due {
        match self {
            Self::Day(day) => Due::Day(day),
            Self::Moment(moment) => Due::Time(clock.show(moment)),
            Self::Wall(time) => {
                let about = time.assume_utc();
                let offset_at = |moment| clock.show(moment).offset();
                // No place is a whole day away from Greenwich. In the hour that
                // there is twice it is the first one.
                let offsets = [-Duration::DAY, Duration::DAY]
                    .map(|by| offset_at(about.checked_add(by).unwrap_or(about)));
                let moments = offsets.map(|offset| time.assume_offset(offset));
                let mut shown = moments.iter();
                let shown = shown.find(|moment| offset_at(**moment) == moment.offset());
                let [before, _] = moments;
                Due::Time(clock.show(*shown.unwrap_or(&before)))
            }
        }
    }
}

impl More {
    fn due(&self, clock: &Clock) -> Edit<Due> {
        match self.due {
            Edit::Keep => Edit::Keep,
            Edit::Clear => Edit::Clear,
            Edit::Set(due) => Edit::Set(due.at(clock)),
        }
    }
}

impl New {
    pub fn due(&self, clock: &Clock) -> Option<Due> {
        self.more.due(clock).of(None)
    }

    pub fn description(&self) -> Option<String> {
        self.more.description.clone().of(None)
    }
}

impl Update {
    pub fn change(&self, clock: &Clock) -> Change {
        Change {
            summary: self.rename.clone(),
            status: self.status,
            due: self.more.due(clock),
            description: self.more.description.clone(),
        }
    }
}
