// SPDX-License-Identifier: Apache-2.0
//! The time, as Home Assistant writes it in the state of an event.

use time::OffsetDateTime;
use time::macros::format_description;

pub fn now() -> String {
    let form = format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]+00:00"
    );
    OffsetDateTime::now_utc().format(form).unwrap_or_default()
}
