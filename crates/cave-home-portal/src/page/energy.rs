// SPDX-License-Identifier: Apache-2.0
//! The page about the energy of the home: what the roof has made, what came and
//! went, and how much of it was its own.

use super::Pages;
use crate::html::{Attribute, Markup};
use crate::label::Lang;
use crate::serving;
use crate::viewmodel::rounded;
use crate::words::{self, Words};
use std::fmt::Write;

/// What stretch of time the page is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Time {
    /// Since midnight, with a column for each hour.
    Today,
    /// Since Monday, with a column for each day.
    Week,
    /// Since the first of the month, with a column for each day.
    Month,
}

impl Time {
    /// All of them, in the order of the page.
    pub const ALL: [Self; 3] = [Self::Today, Self::Week, Self::Month];

    /// The address of the page about it.
    #[must_use]
    pub const fn path(self) -> &'static str {
        match self {
            Self::Today => serving::ENERGY,
            Self::Week => "/energy/week",
            Self::Month => "/energy/month",
        }
    }

    /// What the page at `path` is about, `None` if it is another page.
    #[must_use]
    pub fn of(path: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|time| time.path() == path)
    }

    const fn words(self) -> Words {
        match self {
            Self::Today => words::TODAY,
            Self::Week => words::THIS_WEEK,
            Self::Month => words::THIS_MONTH,
        }
    }
}

/// A part of the home that energy comes from or goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Grid,
    Sun,
    Battery,
    Car,
}

impl Part {
    const fn words(self) -> Words {
        match self {
            Self::Grid => words::GRID,
            Self::Sun => words::SUN,
            Self::Battery => words::BATTERY,
            Self::Car => words::CAR,
        }
    }
}

/// Which hour or day a column is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// The hour that begins then, on the clock of the home. When the clock is put
    /// back a day has one of them twice.
    Hour(u8),
    Day {
        /// In the month, from 1.
        day: u8,
        /// In the week, 0 for Monday.
        weekday: u8,
    },
}

/// Where the energy came from that the home has taken in an hour or on a day, in
/// kWh.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Column {
    pub when: When,
    pub sun: f64,
    pub battery: f64,
    pub grid: f64,
}

/// What the page shows. Every amount is in kWh, and `None` if it is not known or
/// the home has nothing of the kind.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Energies {
    /// What the home has taken.
    pub used: Option<f64>,
    /// How much of that did not come from the grid, from 0 to 1.
    pub own: Option<f64>,
    /// What went into cars.
    pub cars: Option<f64>,
    pub sun: Option<f64>,
    pub from_grid: Option<f64>,
    pub to_grid: Option<f64>,
    pub from_battery: Option<f64>,
    pub to_battery: Option<f64>,
    /// The hour or the day from which on the meters are known, if that is not the
    /// first one of the time.
    pub since: Option<When>,
    /// The parts that should say something and do not, with the hour or the day in
    /// which they were heard last. Every number is from before that.
    pub silent: Vec<(Part, When)>,
    /// The parts the home has, and of which nothing is known.
    pub missing: Vec<Part>,
    /// Every hour or day of the time in its order, those to come as well.
    pub columns: Vec<Column>,
}

impl Energies {
    /// Whether there is nothing to say.
    fn is_empty(&self) -> bool {
        let Self {
            used,
            cars,
            sun,
            from_grid,
            from_battery,
            missing,
            ..
        } = self;
        let all = [used, cars, sun, from_grid, from_battery];
        missing.is_empty() && all.into_iter().all(Option::is_none)
    }
}

/// A part of a column: the class that has its colour, its name, and how much it is.
type Source = (&'static str, Words, fn(&Column) -> f64);

/// The three parts of a column, from the bottom to the top.
const SOURCES: [Source; 3] = [
    ("of-sun", words::SUN, |column| column.sun),
    ("of-battery", words::BATTERY, |column| column.battery),
    ("of-grid", words::GRID, |column| column.grid),
];

/// The field of the picture, in its own units. On a phone one of them is about a
/// pixel.
const WIDTH: f64 = 340.0;
const HEIGHT: f64 = 170.0;
/// Where the columns stand, and how high the highest can be.
const LEFT: f64 = 34.0;
const GROUND: f64 = 148.0;
const HIGHEST: f64 = 134.0;
/// Columns are no wider than this.
const WIDEST: f64 = 22.0;
/// Between the parts of a column, and between two columns.
const GAP: f64 = 2.0;

impl Pages<'_> {
    /// The page about the energy of the home in the time `time`.
    #[must_use]
    pub fn energy(&self, time: Time, energies: &Energies) -> String {
        let says = |words: Words| words.text(self.lang);
        let title = format!("{} – {}", says(words::ENERGY), self.theme.brand);
        self.document(&title, None, |body| {
            self.ways_back(body, None);
            body.element("main", &[("class", "energy")], |main| {
                main.text_in("h1", &[], says(words::ENERGY));
                main.element("nav", &[("aria-label", says(words::TIMES))], |nav| {
                    for one in Time::ALL {
                        let mut link = vec![("href", one.path())];
                        if one == time {
                            link.push(("aria-current", "page"));
                        }
                        nav.text_in("a", &link, says(one.words()));
                    }
                });
                if energies.is_empty() {
                    main.text_in("p", &[("class", "nothing")], says(words::NOTHING_YET));
                    return;
                }
                self.what_was_used(main, energies);
                if let Some(since) = energies.since {
                    let since = says(words::COUNTED_SINCE).replace("{}", &self.when(since));
                    main.text_in("p", &[("class", "nothing")], &since);
                }
                for (part, when) in &energies.silent {
                    let heard = says(words::HEARD_LAST).replace("{}", &self.when(*when));
                    let silent = format!("{}: {heard}", says(part.words()));
                    main.text_in("p", &[("class", "nothing")], &silent);
                }
                self.what_is_missing(main, &energies.missing);
                self.amounts(main, energies);
                if energies.used.is_some() {
                    self.picture(main, energies);
                }
            });
            body.element("footer", &[], |footer| {
                footer.text_in("p", &[], says(words::STANDS_STILL));
            });
        })
    }

    fn what_was_used(&self, main: &mut Markup, energies: &Energies) {
        let Some(used) = energies.used else {
            return;
        };
        main.element("section", &[], |part| {
            part.text_in("h2", &[], words::HAS_USED.text(self.lang));
            part.text_in("p", &[("class", "amount")], &self.amount(used));
            if let Some(own) = energies.own {
                let share = rounded(own.clamp(0.0, 1.0) * 100.0, 0);
                let share = super::device::in_percent(self.lang).replace("{}", &share);
                let own = words::OF_YOUR_OWN.text(self.lang).replace("{}", &share);
                part.text_in("p", &[], &own);
            }
        });
    }

    fn what_is_missing(&self, main: &mut Markup, missing: &[Part]) {
        if missing.is_empty() {
            return;
        }
        let names: Vec<&str> = missing
            .iter()
            .map(|part| part.words().text(self.lang))
            .collect();
        let not_known = words::NOT_KNOWN.text(self.lang);
        let not_known = not_known.replace("{}", &names.join(", "));
        main.text_in("p", &[("class", "nothing")], &not_known);
        if missing.iter().any(|part| *part != Part::Car) {
            let follows = words::NO_USE.text(self.lang);
            main.text_in("p", &[("class", "nothing")], follows);
        }
    }

    fn amounts(&self, main: &mut Markup, energies: &Energies) {
        let (of_that, alone) = match energies.used {
            Some(_) => (energies.cars, None),
            None => (None, energies.cars),
        };
        let amounts = [
            of_that,
            energies.sun,
            energies.from_grid,
            energies.to_grid,
            energies.from_battery,
            energies.to_battery,
            alone,
        ];
        if amounts.iter().all(Option::is_none) {
            return;
        }
        main.element("dl", &[("class", "amounts")], |list| {
            for (name, amount) in [
                (words::INTO_CAR, of_that),
                (words::SUN_MADE, energies.sun),
                (words::FROM_GRID, energies.from_grid),
                (words::TO_GRID, energies.to_grid),
                (words::FROM_BATTERY, energies.from_battery),
                (words::TO_BATTERY, energies.to_battery),
                (words::FOR_CAR, alone),
            ] {
                let Some(amount) = amount else {
                    continue;
                };
                list.text_in("dt", &[], name.text(self.lang));
                list.text_in("dd", &[], &self.amount(amount));
            }
        });
    }

    /// The columns, what their parts are, and the numbers behind them.
    fn picture(&self, main: &mut Markup, energies: &Energies) {
        const HEADING: &str = "where-from";
        let columns = &energies.columns;
        let sources: Vec<_> = SOURCES
            .into_iter()
            .filter(|(.., of)| columns.iter().any(|column| of(column) > 0.0))
            .collect();
        if sources.is_empty() {
            return;
        }
        main.element("section", &[("aria-labelledby", HEADING)], |part| {
            let heading = words::WHERE_FROM.text(self.lang);
            part.text_in("h2", &[("id", HEADING)], heading);
            part.element("ul", &[("class", "legend"), ("role", "list")], |legend| {
                for (class, name, _) in &sources {
                    legend.element("li", &[], |li| {
                        li.text_in("span", &[("class", class), ("aria-hidden", "true")], "");
                        li.text(name.text(self.lang));
                    });
                }
            });
            self.columns(part, columns);
            part.element("details", &[], |details| {
                details.text_in("summary", &[], words::ALL_NUMBERS.text(self.lang));
                self.table(details, columns);
            });
        });
    }

    fn columns(&self, part: &mut Markup, columns: &[Column]) {
        let sum = |column: &Column| SOURCES.iter().map(|(.., of)| of(column).max(0.0)).sum();
        let largest = columns.iter().map(sum).fold(0.0, f64::max);
        let line = clean_step(largest);
        let height = |amount: f64| amount / largest * HIGHEST;
        let slot = (WIDTH - LEFT) / as_f64(columns.len());
        let width = (slot - GAP).min(WIDEST);
        let view = format!("0 0 {WIDTH} {HEIGHT}");
        // The table has every number for whoever does not see it.
        let picture = [
            ("class", "columns"),
            ("viewBox", &*view),
            ("aria-hidden", "true"),
        ];
        part.element("svg", &picture, |svg| {
            for number in 0..=5 {
                let amount = line * f64::from(number);
                if amount > largest {
                    break;
                }
                let y = GROUND - height(amount);
                shape(svg, "line", &format!("M{LEFT} {y:.1}H{WIDTH}"), |_| {});
                let label = self.number(amount);
                note(svg, "end", LEFT - 4.0, y + 4.0, &label);
            }
            note(svg, "end", LEFT - 4.0, 9.0, "kWh");
            for (at, column) in columns.iter().enumerate() {
                let left = slot.mul_add(as_f64(at), LEFT) + (slot - width) / 2.0;
                if has_label(column.when, columns.len()) {
                    let label = self.when(column.when);
                    note(svg, "middle", left + width / 2.0, HEIGHT - 6.0, &label);
                }
                svg.element("g", &[], |group| {
                    let mut said = self.when(column.when);
                    for (_, name, of) in SOURCES {
                        if of(column) > 0.0 {
                            // Writing to a string does not fail.
                            let (name, amount) = (name.text(self.lang), self.amount(of(column)));
                            let _ = write!(said, " · {name}: {amount}");
                        }
                    }
                    group.text_in("title", &[], &said);
                    // It is easier to meet than the column itself.
                    let (x, field) = (left - (slot - width) / 2.0, slot);
                    let all = format!("M{x:.1} 0h{field:.1}v{GROUND}h-{field:.1}z");
                    shape(group, "field", &all, |_| {});
                    let mut ground = GROUND;
                    let parts = SOURCES.map(|(class, _, of)| (class, height(of(column))));
                    let top = parts.iter().rposition(|(_, high)| *high > 0.0);
                    for (at, (class, high)) in parts.into_iter().enumerate() {
                        if high <= 0.0 {
                            continue;
                        }
                        let is_top = top == Some(at);
                        let gap = if is_top { 0.0 } else { GAP / 2.0 };
                        let drawn = (high - gap).max(0.5);
                        let path = bar((left, ground), (width, drawn), is_top);
                        shape(group, class, &path, |_| {});
                        ground -= high;
                    }
                });
            }
        });
    }

    fn table(&self, details: &mut Markup, columns: &[Column]) {
        let says = |words: Words| words.text(self.lang);
        details.element("table", &[], |table| {
            table.text_in("caption", &[], "kWh");
            table.element("thead", &[], |head| {
                head.element("tr", &[], |row| {
                    let [sun, battery, grid] = SOURCES.map(|(_, name, _)| name);
                    for name in [words::TIME, sun, battery, grid, words::TOGETHER] {
                        row.text_in("th", &[("scope", "col")], says(name));
                    }
                });
            });
            table.element("tbody", &[], |body| {
                for column in columns {
                    let amounts = SOURCES.map(|(.., of)| of(column).max(0.0));
                    let all: f64 = amounts.iter().sum();
                    if all <= 0.0 {
                        continue;
                    }
                    body.element("tr", &[], |row| {
                        row.text_in("th", &[("scope", "row")], &self.when(column.when));
                        for amount in amounts.into_iter().chain([all]) {
                            row.text_in("td", &[], &self.number(amount));
                        }
                    });
                }
            });
        });
    }

    /// `14:00`, `Mon 21`.
    fn when(&self, when: When) -> String {
        match when {
            When::Hour(hour) => format!("{hour}:00"),
            When::Day { day, weekday } => {
                let weekday = words::DAYS.get(usize::from(weekday));
                let weekday = weekday.map_or("", |weekday| weekday.text(self.lang));
                format!("{weekday} {day}")
            }
        }
    }

    fn amount(&self, kwh: f64) -> String {
        // A space that does not end a line.
        format!("{}\u{a0}kWh", self.number(kwh))
    }

    /// One decimal, and for less than 1 two: nobody has used nothing with a
    /// kettle.
    fn number(&self, kwh: f64) -> String {
        let decimals = if kwh.abs() < 1.0 { 2 } else { 1 };
        let number = rounded(kwh, decimals);
        match self.lang {
            Lang::En => number,
            Lang::De | Lang::Tr => number.replace('.', ","),
        }
    }
}

/// A part of a column on the ground `(left, bottom)`: square there, and round at
/// its end if it is the last one.
fn bar((left, bottom): (f64, f64), (width, height): (f64, f64), is_top: bool) -> String {
    if !is_top {
        return format!("M{left:.1} {bottom:.1}v-{height:.1}h{width:.1}v{height:.1}z");
    }
    let round = (width / 2.0).min(4.0).min(height);
    let (up, across) = (height - round, 2.0f64.mul_add(-round, width));
    format!(
        "M{left:.1} {bottom:.1}v-{up:.1}q0-{round:.1} {round:.1}-{round:.1}h{across:.1}q{round:.1} 0 \
         {round:.1} {round:.1}v{up:.1}z"
    )
}

/// Whether there is room for the name of a column. In a month that is one day a
/// week.
const fn has_label(when: When, of: usize) -> bool {
    match when {
        When::Hour(hour) => hour % 6 == 0,
        When::Day { weekday, .. } => of <= 7 || weekday == 0,
    }
}

fn shape(svg: &mut Markup, class: &str, path: &str, content: impl FnOnce(&mut Markup)) {
    svg.element("path", &[("class", class), ("d", path)], content);
}

/// A small text in the picture.
fn note(svg: &mut Markup, anchor: &str, x: f64, y: f64, text: &str) {
    let (x, y) = (format!("{x:.1}"), format!("{y:.1}"));
    let attributes: [Attribute<'_>; 3] = [("text-anchor", anchor), ("x", &x), ("y", &y)];
    svg.text_in("text", &attributes, text);
}

/// How far apart the lines behind the columns are, so that there are two to five
/// of them and each stands for a number that is easy to read.
fn clean_step(largest: f64) -> f64 {
    if !(largest.is_finite() && largest > 0.0) {
        return f64::INFINITY;
    }
    let ten = 10.0f64.powf((largest / 4.0).log10().floor());
    let steps = [1.0, 2.0, 5.0, 10.0].map(|step| step * ten);
    let step = steps.into_iter().find(|step| *step >= largest / 4.0);
    step.unwrap_or(10.0 * ten)
}

fn as_f64(count: usize) -> f64 {
    u32::try_from(count).map_or(f64::MAX, f64::from)
}

#[cfg(test)]
mod tests {
    use super::clean_step;

    #[test]
    fn the_lines_stand_for_numbers_that_are_easy_to_read() {
        for (largest, step) in [
            (0.03, 0.01),
            (0.9, 0.5),
            (1.0, 0.5),
            (3.7, 1.0),
            (4.1, 2.0),
            (19.0, 5.0),
            (38.0, 10.0),
        ] {
            let given = clean_step(largest);
            assert!((given - step).abs() < 1e-9, "{largest}: {given}");
        }
        assert!(clean_step(0.0).is_infinite());
        assert!(clean_step(f64::NAN).is_infinite());
    }
}
