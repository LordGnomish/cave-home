// SPDX-License-Identifier: Apache-2.0
//! What stands above everything on every page with devices on it as long as
//! there is a danger.

use super::{ANY_DIRECTION, Pages, name_in, shown};
use crate::alarm::{Alarm, Danger};
use crate::html::Markup;
use crate::serving::Address;
use crate::words;

/// The id of its place, and what the events about it are for. No device has an
/// id without a dot.
pub(crate) const ALARM: &str = "alarm";

impl Pages<'_> {
    /// What the pages say about [`Pages::alarms`], in one element. That is empty
    /// if there is nothing to say.
    #[must_use]
    pub fn alarm(&self) -> String {
        let mut markup = Markup::default();
        self.alarm_in(&mut markup);
        markup.finish()
    }

    /// Its place on a page. A screen reader says at once what comes into it.
    pub(super) fn place_of_alarms(&self, body: &mut Markup) {
        let place = [
            ("id", ALARM),
            ("class", "alarms"),
            ("data-entity", ALARM),
            ("aria-live", "assertive"),
        ];
        body.element("div", &place, |place| self.alarm_in(place));
    }

    fn alarm_in(&self, markup: &mut Markup) {
        markup.element("div", &[], |all| {
            for danger in Danger::ALL {
                let of_it = |alarm: &&Alarm| alarm.danger == danger;
                let alarms: Vec<&Alarm> = self.alarms.iter().filter(of_it).collect();
                if !alarms.is_empty() {
                    self.danger(all, danger, &alarms);
                }
            }
        });
    }

    /// One danger: what it is, where, and what to do.
    fn danger(&self, markup: &mut Markup, danger: Danger, alarms: &[&Alarm]) {
        let [what, next] = danger.words().map(|words| words.text(self.lang));
        markup.element("div", &[("class", "alarm")], |div| {
            div.text_in("strong", &[], what);
            div.element("p", &[], |p| {
                for (number, alarm) in alarms.iter().enumerate() {
                    p.text(if number == 0 { "" } else { ", " });
                    let page = Address::Device(alarm.id.clone()).path();
                    let unnamed = words::DEVICE_WITHOUT_NAME.text(self.lang);
                    let link = [("href", &*page), ANY_DIRECTION];
                    p.text_in("a", &link, shown(&alarm.name, unnamed));
                    if let Some(room) = &alarm.room {
                        p.text(" (");
                        name_in(p, shown(room, words::ROOM_WITHOUT_NAME.text(self.lang)));
                        p.text(")");
                    }
                }
            });
            div.text_in("p", &[], next);
        });
    }
}
