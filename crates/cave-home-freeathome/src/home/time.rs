// SPDX-License-Identifier: Apache-2.0
//! The time, as Home Assistant writes it in the state of an event.

use time::macros::format_description;
use time::{Duration, OffsetDateTime};

/// The time of a press after one at `last`. Two of them within a millisecond
/// have two times all the same, so that an automation takes them for two
/// (`EventEntity._trigger_event`, `components/event/entity.py`).
pub fn after(last: Option<OffsetDateTime>) -> OffsetDateTime {
    let now = OffsetDateTime::now_utc();
    last.map_or(now, |last| now.max(last + Duration::MILLISECOND))
}

pub fn now() -> String {
    written(OffsetDateTime::now_utc())
}

pub fn written(time: OffsetDateTime) -> String {
    let form = format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]+00:00"
    );
    time.format(form).unwrap_or_default()
}
