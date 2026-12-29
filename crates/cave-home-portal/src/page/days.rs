// SPDX-License-Identifier: Apache-2.0
//! The page with what is in the calendars for the next days.

use super::{ANY_DIRECTION, Pages, name_in, shown};
use crate::html::Markup;
use crate::icon;
use crate::label::Lang;
use crate::serving;
use crate::words::{self, Words};

/// What the page shows. The server reads it in the calendars; this crate knows
/// neither them nor a clock.
#[derive(Debug, Clone, Copy)]
pub struct DaysView<'a> {
    /// The days with something on them, in their order.
    pub days: &'a [Day],
    /// The names of the calendars that cannot be read at the moment.
    pub silent: &'a [String],
    /// Whether that is everything. There can be more than fits on a page.
    pub is_all: bool,
}

/// One day, and what is on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Day {
    /// 0 is today, and 1 is tomorrow.
    pub days_ahead: u32,
    /// 1 is Monday, and 7 is Sunday.
    pub weekday: u8,
    pub day: u8,
    /// 1 is January.
    pub month: u8,
    /// In the order of the page.
    pub entries: Vec<Planned>,
}

/// Something in a calendar, as far as it is on one day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    /// The hour and the minute at which it begins, `None` if it is there when
    /// the day begins.
    pub from: Option<(u8, u8)>,
    /// When it ends, `None` if it goes on until the day is over.
    pub until: Option<(u8, u8)>,
    pub name: String,
    pub place: Option<String>,
    /// The name of the calendar, if there is more than one.
    pub calendar: Option<String>,
    /// Whether it is certain that it takes place.
    pub is_certain: bool,
}

impl Pages<'_> {
    /// The page with the next days. It has no script, and says that it stands
    /// still.
    #[must_use]
    pub fn days(&self, view: &DaysView<'_>) -> String {
        let DaysView {
            days,
            silent,
            is_all,
        } = *view;
        let says = |words: Words| words.text(self.lang);
        let title = format!("{} – {}", says(words::NEXT_DAYS), self.theme.brand);
        self.document(&title, None, |body| {
            self.ways_back(body, None);
            body.element("main", &[], |main| {
                main.text_in("h1", &[], says(words::NEXT_DAYS));
                for name in silent {
                    let name = shown(name, says(words::CALENDAR));
                    main.element("p", &[("class", "missing")], |p| {
                        let text = says(words::SILENT_CALENDAR);
                        let (before, behind) = text.split_once("{}").unwrap_or(("", text));
                        p.text(before);
                        name_in(p, name);
                        p.text(behind);
                    });
                }
                if days.is_empty() && silent.is_empty() {
                    let nothing = says(words::NOTHING_PLANNED);
                    main.text_in("p", &[("class", "nothing")], nothing);
                }
                for day in days {
                    main.element("section", &[], |part| {
                        part.text_in("h2", &[], &day.heading(self.lang));
                        part.element("ul", &[("class", "plan")], |list| {
                            for entry in &day.entries {
                                list.element("li", &[], |item| self.planned(item, entry));
                            }
                        });
                    });
                }
                if !is_all {
                    let more = says(words::MORE_PLANNED);
                    main.text_in("p", &[("class", "missing")], more);
                }
            });
            body.element("footer", &[], |footer| {
                footer.text_in("p", &[("class", "still")], says(words::STANDS_STILL));
            });
        })
    }

    fn planned(&self, item: &mut Markup, entry: &Planned) {
        let name = shown(&entry.name, words::NO_TITLE.text(self.lang));
        item.text_in("h3", &[ANY_DIRECTION], name);
        item.text_in("p", &[("class", "when")], &entry.time(self.lang));
        for more in [&entry.place, &entry.calendar].into_iter().flatten() {
            item.text_in("p", &[("class", "more"), ANY_DIRECTION], more);
        }
        if !entry.is_certain {
            let says = words::NOT_CERTAIN.text(self.lang);
            item.text_in("p", &[("class", "more")], says);
        }
    }

    /// The way from the home to that page.
    pub(super) fn way_to_the_days(&self, main: &mut Markup) {
        let label = words::CALENDAR.text(self.lang);
        main.element("nav", &[("aria-label", label)], |nav| {
            nav.element("a", &[("href", serving::DAYS)], |a| {
                a.drawing(icon::drawing("calendar", false));
                a.text_in("span", &[], words::NEXT_DAYS.text(self.lang));
            });
        });
    }
}

impl Day {
    /// `Today · Thursday, 24 December`, `Friday, 1 January`.
    fn heading(&self, lang: Lang) -> String {
        let name = |names: &[Words], number: u8| {
            let place = usize::from(number).checked_sub(1);
            let name = place.and_then(|place| names.get(place));
            name.map_or("", |name| name.text(lang))
        };
        let (day, month) = (self.day, name(&words::MONTHS, self.month));
        let weekday = name(&words::WEEKDAYS, self.weekday);
        let date = match lang {
            Lang::En => format!("{weekday}, {day} {month}"),
            Lang::De => format!("{weekday}, {day}. {month}"),
            Lang::Tr => format!("{day} {month} {weekday}"),
        };
        let near = match self.days_ahead {
            0 => words::ON_THIS_DAY,
            1 => words::ON_THE_NEXT_DAY,
            _ => return date,
        };
        format!("{} · {date}", near.text(lang))
    }
}

impl Planned {
    /// When it is on this day.
    fn time(&self, lang: Lang) -> String {
        let clock = |(hour, minute): (u8, u8)| format!("{hour}:{minute:02}");
        let with = |words: Words, time| words.text(lang).replacen("{}", &clock(time), 1);
        match (self.from, self.until) {
            (None, None) => words::ALL_DAY.text(lang).to_owned(),
            (Some(from), None) => with(words::FROM, from),
            (None, Some(until)) => with(words::UNTIL, until),
            (Some(from), Some(until)) if from == until => clock(from),
            (Some(from), Some(until)) => format!("{} – {}", clock(from), clock(until)),
        }
    }
}
