// SPDX-License-Identifier: Apache-2.0
//! Rules by what is in the calendars of the home.

use crate::Home;
use cave_home_automation::calendar::Calendars;
use std::sync::Arc;

impl Home {
    /// Have the rules with a `trigger: calendar` go by `calendars` from now on,
    /// or with `None` by none. Whoever adds calendars to the home says so, and
    /// takes it back at its stop.
    ///
    /// The home owns `calendars` until then. They must not own the home: neither
    /// would ever go.
    pub fn set_calendars(&self, calendars: Option<Arc<dyn Calendars>>) {
        self.inner.states.set_calendars(calendars);
    }
}
