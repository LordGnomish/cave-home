// SPDX-License-Identifier: Apache-2.0
//! The part of the page of a device that shows what has been: a line, a bar or
//! columns, and the same in numbers.
//!
//! The drawing is for the eye alone. Nothing in it depends on telling two
//! colours apart: what was on is a high block, what was off a line, and what
//! nobody knows a line of dots. A screen reader gets the sentence above it and
//! the table below. Its width is that of the page: everything stands at a
//! percentage of it, so that the words keep their size.

use super::Pages;
use crate::area::Entity;
use crate::html::{Attribute, Markup};
use crate::moment::Moment;
use crate::past::{On, Part, Piece, Range, Recent, Span};
use crate::serving::{Address, PAST};
use crate::viewmodel::{self, EntityState};
use crate::words::{self, Words};
use std::fmt::Write;

/// What the page of a device says about its past.
#[derive(Clone, Copy)]
pub struct PastView<'a> {
    pub span: Span,
    /// `None` if the home is too busy to say it at the moment.
    pub recent: Option<&'a Recent>,
    /// The moment a time in milliseconds is on the clock of the home.
    pub when: &'a dyn Fn(i64) -> Moment,
}

const MINUTE: i64 = 60_000;

/// The size a line is drawn in, before it is stretched to its place.
const SIZE: f64 = 1000.0;
/// Where the drawing is in its frame, in percent: the words are below it.
const TOP: f64 = 9.0;
const HEIGHT: f64 = 75.0;
const BELOW: &str = "98%";
/// The least width of something that was on for a moment, in percent.
const LEAST: f64 = 0.3;
/// Up to so many times the table says when something was on. For more it says
/// how long in each hour.
const TIMES: usize = 30;

/// What the numbers at the side of a drawing are.
#[derive(Clone, Copy)]
enum Scale {
    Amount,
    Time,
}

/// The lines across a drawing.
struct Grid {
    least: f64,
    most: f64,
    lines: Vec<f64>,
}

/// The way from a time to its place, in percent of the width.
#[derive(Clone, Copy)]
struct Width {
    from: i64,
    to: i64,
}

impl Width {
    fn of(parts: &[Part]) -> Option<Self> {
        let (from, to) = (parts.first()?.from, parts.last()?.to);
        (from < to).then_some(Self { from, to })
    }

    fn place(self, at: i64) -> f64 {
        let at = at.clamp(self.from, self.to);
        100.0 * float(at - self.from) / float(self.to - self.from)
    }
}

/// A length of time. A month in milliseconds has room in 32 bits.
fn float(milliseconds: i64) -> f64 {
    f64::from(u32::try_from(milliseconds.max(0)).unwrap_or(u32::MAX))
}

fn percent(value: f64) -> String {
    format!("{value:.2}%")
}

impl Grid {
    /// Two to five lines around everything between `least` and `most`.
    fn around(least: f64, most: f64, scale: Scale) -> Self {
        let has_zero = least >= 0.0 && least <= most - least;
        let least = if has_zero { 0.0 } else { least };
        let height = most - least;
        // Something that stays the same is in the middle.
        let height = if height > 0.0 {
            height
        } else {
            (most.abs() / 10.0).max(1.0)
        };
        let step = match scale {
            Scale::Amount => round_step(height / 3.0),
            Scale::Time => time_step(height / 3.0),
        };
        let first = (least / step).floor() * step;
        let mut lines = vec![first];
        let mut highest = first;
        while highest < most || lines.len() < 2 {
            highest += step;
            lines.push(highest);
        }
        Self {
            least: first,
            most: highest,
            lines,
        }
    }

    /// The place of `value` in the drawing, in percent from above.
    fn place(&self, value: f64) -> f64 {
        100.0 * (self.most - value) / (self.most - self.least)
    }
}

/// The next one of 1, 2, 5, 10, … and 0.5, 0.2, 0.1, … that is not below
/// `step`.
fn round_step(step: f64) -> f64 {
    let mut ten = 1.0;
    while ten < step && ten < f64::MAX / 100.0 {
        ten *= 10.0;
    }
    while ten / 10.0 >= step && ten > f64::MIN_POSITIVE * 100.0 {
        ten /= 10.0;
    }
    let steps = [ten / 5.0, ten / 2.0, ten];
    steps.into_iter().find(|one| *one >= step).unwrap_or(ten)
}

/// The same for a time in milliseconds, which goes by hours and minutes.
fn time_step(step: f64) -> f64 {
    let steps = [1, 2, 5, 10, 20, 30, 60, 120, 240, 480].map(|minutes| float(minutes * MINUTE));
    let most = steps[steps.len() - 1];
    steps.into_iter().find(|one| *one >= step).unwrap_or(most)
}

impl Pages<'_> {
    /// What `device` has done, with links to a shorter and a longer time.
    pub(super) fn past(
        &self,
        main: &mut Markup,
        (device, state): (&Entity, &EntityState),
        view: &PastView<'_>,
    ) {
        let title = format!("{PAST}-title");
        let attributes = [
            ("id", PAST),
            ("data-past", "yes"),
            ("aria-labelledby", &*title),
        ];
        main.element("section", &attributes, |section| {
            let heading = self.says(words::HISTORY);
            section.text_in("h2", &[("id", &title)], heading);
            section.element("nav", &[("aria-labelledby", &*title)], |nav| {
                for span in Span::ALL {
                    let address = Address::Device(device.id.clone()).with_past(span);
                    let mut link = vec![("href", &*address)];
                    if span == view.span {
                        link.push(("aria-current", "page"));
                    }
                    nav.text_in("a", &link, self.says(name(span)));
                }
            });
            section.element("div", &[("class", "past")], |card| {
                let Some(recent) = view.recent else {
                    card.text_in("p", &[], self.says(words::HISTORY_LATER));
                    return;
                };
                if !self.shape(card, (device, state), view, recent) {
                    card.text_in("p", &[], self.says(words::NOTHING_KNOWN));
                }
            });
        });
    }

    /// The drawing that fits, with its sentence and its table. Returns whether
    /// there was anything to draw.
    fn shape(
        &self,
        card: &mut Markup,
        (device, state): (&Entity, &EntityState),
        view: &PastView<'_>,
        recent: &Recent,
    ) -> bool {
        let Some(width) = Width::of(&recent.parts) else {
            return false;
        };
        if recent.parts.iter().any(|part| part.growth.is_some()) {
            self.counted(card, view, recent, width);
        } else if recent.line.iter().any(|point| point.value.is_some()) {
            self.line(card, view, recent, width);
        } else if recent.parts.iter().any(|part| part.on.is_some()) {
            self.on_and_off(card, (device, state), view, recent, width);
        } else {
            return false;
        }
        true
    }

    // ---- a number ----

    fn line(&self, card: &mut Markup, view: &PastView<'_>, recent: &Recent, width: Width) {
        let known = || recent.line.iter().filter_map(|point| point.value);
        let least = known()
            .map(|one| one.smallest)
            .fold(f64::INFINITY, f64::min);
        let most = known()
            .map(|one| one.largest)
            .fold(f64::NEG_INFINITY, f64::max);
        let unit = recent.unit.as_deref();
        let scale = Scale::Amount;
        let says = |value| viewmodel::measured(value, unit, self.lang);
        self.facts_of(
            card,
            &[(words::LOWEST, says(least)), (words::HIGHEST, says(most))],
        );
        let grid = Grid::around(least, most, scale);
        drawing(card, "chart sided", |svg| {
            Self::across(svg, &grid);
            self.times(svg, view, recent, width);
            let (y, height) = (percent(TOP), percent(HEIGHT));
            let view_box = format!("0 0 {SIZE} {SIZE}");
            let place = [
                ("x", "0"),
                ("y", &*y),
                ("width", "100%"),
                ("height", &*height),
                ("viewBox", &*view_box),
                ("preserveAspectRatio", "none"),
            ];
            svg.element("svg", &place, |svg| {
                for run in runs(recent) {
                    if recent.step > 0 {
                        shape(svg, "band", &band(&run, width, &grid));
                    }
                    shape(svg, "line", &path(&run, width, &grid));
                }
            });
            self.sides(svg, &grid, scale);
        });
        let heads = [words::WHEN, words::AVERAGE, words::LOWEST, words::HIGHEST];
        let rows = recent.parts.iter().rev().filter_map(|part| {
            let Range {
                mean,
                smallest,
                largest,
            } = part.number?;
            let numbers = [mean, smallest, largest].map(says);
            Some((self.part(view, *part), numbers.to_vec()))
        });
        self.in_numbers(card, &heads, rows.collect());
    }

    /// By how much a meter has grown.
    fn counted(&self, card: &mut Markup, view: &PastView<'_>, recent: &Recent, width: Width) {
        let unit = recent.unit.as_deref();
        let says = |value| viewmodel::measured(value, unit, self.lang);
        let known = |part: &Part| Some((*part, part.growth?));
        let all: Vec<_> = recent.parts.iter().filter_map(known).collect();
        let sum = all.iter().map(|(_, growth)| growth).sum();
        self.facts_of(card, &[(words::ALTOGETHER, says(sum))]);
        self.upright(card, view, recent, width, &all, Scale::Amount);
        let rows = all.iter().rev();
        let rows = rows.map(|(part, growth)| (self.part(view, *part), vec![says(*growth)]));
        self.in_numbers(card, &[words::WHEN, words::HOW_MUCH], rows.collect());
    }

    // ---- on and off ----

    fn on_and_off(
        &self,
        card: &mut Markup,
        (device, state): (&Entity, &EntityState),
        view: &PastView<'_>,
        recent: &Recent,
        width: Width,
    ) {
        let known = |part: &Part| Some((*part, part.on?));
        let all: Vec<(Part, On)> = recent.parts.iter().filter_map(known).collect();
        let lasted = all.iter().map(|(_, on)| on.lasted).sum();
        let times: u32 = all.iter().map(|(_, on)| on.times).sum();
        let [on, off] = viewmodel::names_of_on_and_off(device.domain, state, self.lang);
        card.element("p", &[("class", "facts")], |p| {
            let lasted = self.lasting(lasted);
            let often = self.says(words::HOW_OFTEN);
            p.text(&format!("{on}: {lasted} · {often}: {times}"));
        });
        if recent.pieces.is_empty() {
            let columns = all.iter().map(|(part, on)| (*part, float(on.lasted)));
            let columns: Vec<_> = columns.collect();
            self.upright(card, view, recent, width, &columns, Scale::Time);
        } else {
            self.bar(card, view, recent, width, [on, off]);
        }
        let was_on: Vec<&Piece> = recent.pieces.iter().filter(|piece| piece.is_on).collect();
        if !recent.is_rough && !was_on.is_empty() && was_on.len() <= TIMES {
            let rows = was_on.iter().rev().map(|piece| {
                let lasted = self.lasting(piece.to - piece.from);
                (Self::piece(view, recent, **piece, width), vec![lasted])
            });
            self.in_numbers(card, &[words::WHEN, words::HOW_LONG], rows.collect());
            return;
        }
        let heads = [words::WHEN, words::HOW_LONG, words::HOW_OFTEN];
        let rows = all.iter().rev().filter(|(_, on)| on.lasted > 0);
        let rows = rows.map(|(part, on)| {
            let numbers = vec![self.lasting(on.lasted), on.times.to_string()];
            (self.part(view, *part), numbers)
        });
        self.in_numbers(card, &heads, rows.collect());
    }

    /// A day from its beginning to its end, with a block where something was on.
    fn bar(
        &self,
        card: &mut Markup,
        view: &PastView<'_>,
        recent: &Recent,
        width: Width,
        [on, off]: [&str; 2],
    ) {
        drawing(card, "chart low", |svg| {
            self.times(svg, view, recent, width);
            let end = percent(width.place(recent.to));
            across_at(svg, "unknown", ("0", &end), "45%");
            for piece in &recent.pieces {
                let (from, to) = (width.place(piece.from), width.place(piece.to));
                if piece.is_on {
                    let from = from.min(100.0 - LEAST);
                    let (x, wide) = (percent(from), percent((to - from).max(LEAST)));
                    block(svg, [&x, "15%", &wide, "60%"]);
                } else {
                    across_at(svg, "off", (&percent(from), &percent(to)), "45%");
                }
            }
        });
        let is_whole = |two: &[Piece]| two[0].to == two[1].from;
        let ends = recent.pieces.first().zip(recent.pieces.last());
        let is_known = recent.pieces.windows(2).all(is_whole)
            && ends.is_some_and(|(one, last)| one.from <= width.from && last.to >= recent.to);
        card.element("p", &[("class", "key"), ("aria-hidden", "true")], |key| {
            let mut kinds = vec![("on", on), ("off", off)];
            if !is_known {
                kinds.push(("unknown", self.says(words::UNKNOWN)));
            }
            for (class, says) in kinds {
                key.element("span", &[], |one| {
                    one.element("svg", &[], |svg| {
                        if class == "on" {
                            block(svg, ["5%", "10%", "90%", "80%"]);
                        } else {
                            across_at(svg, class, ("0", "100%"), "50%");
                        }
                    });
                    one.text(says);
                });
            }
        });
    }

    // ---- what the drawings share ----

    /// A column for each hour or day in `all`, from nothing up to its number.
    fn upright(
        &self,
        card: &mut Markup,
        view: &PastView<'_>,
        recent: &Recent,
        width: Width,
        all: &[(Part, f64)],
        scale: Scale,
    ) {
        let numbers = || all.iter().map(|(_, number)| *number);
        // A meter that runs backwards has columns that hang down.
        let least = numbers().fold(0.0, f64::min);
        let grid = Grid::around(least, numbers().fold(0.0, f64::max), scale);
        let below = |value| HEIGHT.mul_add(grid.place(value) / 100.0, TOP);
        drawing(card, "chart sided", |svg| {
            Self::across(svg, &grid);
            self.times(svg, view, recent, width);
            for (part, number) in all {
                let (from, to) = (width.place(part.from), width.place(part.to));
                let (from, wide) = ((to - from).mul_add(0.12, from), (to - from) * 0.76);
                let (above, under) = (below(number.max(0.0)), below(number.min(0.0)));
                if under > above {
                    let place = [from, above, wide, under - above].map(percent);
                    block(svg, place.each_ref().map(|part| &**part));
                }
            }
            self.sides(svg, &grid, scale);
        });
    }

    fn across(svg: &mut Markup, grid: &Grid) {
        for line in &grid.lines {
            let y = percent(HEIGHT.mul_add(grid.place(*line) / 100.0, TOP));
            across_at(svg, "grid", ("0", "100%"), &y);
        }
    }

    /// The numbers at the side, each on its line. Their unit is in the sentence
    /// above: a long one would not have room here.
    fn sides(&self, svg: &mut Markup, grid: &Grid, scale: Scale) {
        for line in &grid.lines {
            let y = percent(HEIGHT.mul_add(grid.place(*line) / 100.0, TOP) + 2.0);
            let says = match scale {
                Scale::Amount => viewmodel::measured(*line, None, self.lang),
                Scale::Time if *line > 0.0 => self.lasting(milliseconds(*line)),
                Scale::Time => "0".to_owned(),
            };
            svg.text_in("text", &[("class", "side"), ("x", "0"), ("y", &y)], &says);
        }
    }

    /// The hours or days below a drawing.
    fn times(&self, svg: &mut Markup, view: &PastView<'_>, recent: &Recent, width: Width) {
        // Every other word goes where there is little room, the first one too.
        let mut is_spare = true;
        for (number, part) in recent.parts.iter().enumerate() {
            let begins = (view.when)(part.from);
            let (at, says) = match view.span {
                Span::Day if begins.hour % 6 == 0 => (part.from, begins.time()),
                Span::Week => {
                    let day = begins.weekday().text(self.lang);
                    (part.from + (part.to - part.from) / 2, day.to_owned())
                }
                Span::Month if number % 10 == 5 => (
                    part.from + (part.to - part.from) / 2,
                    begins.date(self.lang),
                ),
                _ => continue,
            };
            let place = width.place(at);
            // There is no room for it at the edge.
            if !(4.0..=96.0).contains(&place) {
                continue;
            }
            let x = percent(place);
            let class = if is_spare { "time spare" } else { "time" };
            is_spare = !is_spare;
            let attributes = [("class", class), ("x", &*x), ("y", BELOW)];
            svg.text_in("text", &attributes, &says);
        }
    }

    fn facts_of(&self, card: &mut Markup, facts: &[(Words, String)]) {
        let facts = facts.iter();
        let facts = facts.map(|(what, number)| format!("{}: {number}", self.says(*what)));
        let facts: Vec<String> = facts.collect();
        card.text_in("p", &[("class", "facts")], &facts.join(" · "));
    }

    /// The numbers behind a drawing, for whoever opens them.
    fn in_numbers(&self, card: &mut Markup, heads: &[Words], rows: Vec<(String, Vec<String>)>) {
        if rows.is_empty() {
            return;
        }
        let id = format!("{PAST}-numbers");
        card.element("details", &[("id", &id)], |details| {
            details.text_in("summary", &[], self.says(words::IN_NUMBERS));
            details.element("div", &[("class", "wide")], |wide| {
                wide.element("table", &[], |table| {
                    table.element("thead", &[], |head| {
                        head.element("tr", &[], |row| {
                            for head in heads {
                                row.text_in("th", &[("scope", "col")], self.says(*head));
                            }
                        });
                    });
                    table.element("tbody", &[], |body| {
                        for (when, numbers) in rows {
                            body.element("tr", &[], |row| {
                                row.text_in("th", &[("scope", "row")], &when);
                                for number in numbers {
                                    row.text_in("td", &[], &number);
                                }
                            });
                        }
                    });
                });
            });
        });
    }

    /// Which hour or day that is.
    fn part(&self, view: &PastView<'_>, part: Part) -> String {
        let begins = (view.when)(part.from);
        if view.span == Span::Day {
            return begins.time();
        }
        let day = begins.weekday().text(self.lang);
        format!("{day}, {}", begins.date(self.lang))
    }

    /// From when until when something was on. What began before the page does or
    /// goes on has only one of the two.
    fn piece(view: &PastView<'_>, recent: &Recent, piece: Piece, width: Width) -> String {
        let time = |at| (view.when)(at).time();
        let from = (piece.from > width.from).then(|| time(piece.from));
        let to = (piece.to < recent.to).then(|| time(piece.to));
        match (from, to) {
            (Some(from), Some(to)) => format!("{from} – {to}"),
            (Some(from), None) => format!("{from} –"),
            (None, Some(to)) => format!("– {to}"),
            (None, None) => "–".to_owned(),
        }
    }

    /// A length of time in hours and minutes.
    fn lasting(&self, milliseconds: i64) -> String {
        if (1..MINUTE).contains(&milliseconds) {
            return self.says(words::UNDER_A_MINUTE).to_owned();
        }
        let minutes = (milliseconds + MINUTE / 2) / MINUTE;
        let (hours, minutes) = (minutes / 60, minutes % 60);
        let says = |words: Words, number: i64| self.says(words).replace("{}", &number.to_string());
        match (hours, minutes) {
            (0, minutes) => says(words::MINUTES, minutes),
            (hours, 0) => says(words::HOURS, hours),
            (hours, minutes) => {
                let hours = says(words::HOURS, hours);
                format!("{hours} {}", says(words::MINUTES, minutes))
            }
        }
    }
}

const fn name(span: Span) -> Words {
    match span {
        Span::Day => words::LAST_DAY,
        Span::Week => words::LAST_WEEK,
        Span::Month => words::LAST_MONTH,
    }
}

/// A line of the grid of a time as a time: they are whole minutes.
fn milliseconds(value: f64) -> i64 {
    format!("{value:.0}").parse().unwrap_or(0)
}

fn drawing(card: &mut Markup, class: &str, content: impl FnOnce(&mut Markup)) {
    let attributes = [("class", class), ("aria-hidden", "true")];
    card.element("svg", &attributes, content);
}

/// Something that was on, or a column: left, top, width and height.
fn block(svg: &mut Markup, [x, y, width, height]: [&str; 4]) {
    let place: [Attribute<'_>; 5] = [
        ("class", "on"),
        ("x", x),
        ("y", y),
        ("width", width),
        ("height", height),
    ];
    svg.element("rect", &place, |_| {});
}

fn across_at(svg: &mut Markup, class: &str, (from, to): (&str, &str), y: &str) {
    let place = [
        ("class", class),
        ("x1", from),
        ("x2", to),
        ("y1", y),
        ("y2", y),
    ];
    svg.element("line", &place, |_| {});
}

fn shape(svg: &mut Markup, class: &str, path: &str) {
    let attributes = [("class", class), ("d", path)];
    svg.element("path", &attributes, |_| {});
}

/// A number that was known without a gap: from when to when it was what.
type Run = Vec<(i64, i64, Range)>;

fn runs(recent: &Recent) -> Vec<Run> {
    let ends = recent.line.iter().skip(1).map(|point| point.at);
    let mut runs: Vec<Run> = vec![Run::new()];
    for (point, end) in recent.line.iter().zip(ends.chain([recent.to])) {
        match (point.value, runs.last_mut()) {
            (Some(value), Some(run)) => {
                let end = if recent.step > 0 {
                    point.at + recent.step
                } else {
                    end
                };
                run.push((point.at, end.min(recent.to).max(point.at), value));
            }
            _ => runs.push(Run::new()),
        }
    }
    runs.retain(|run| !run.is_empty());
    runs
}

/// `run` as a path that goes along each value for as long as it was that.
fn along(run: &Run, width: Width, grid: &Grid, value: fn(&Range) -> f64) -> Vec<(f64, f64)> {
    let place = |at: i64, one: f64| {
        let across = width.place(at) * SIZE / 100.0;
        (across, grid.place(one) * SIZE / 100.0)
    };
    let both = |(from, to, one): &(i64, i64, Range)| {
        let value = value(one);
        [place(*from, value), place(*to, value)]
    };
    run.iter().flat_map(both).collect()
}

fn path(run: &Run, width: Width, grid: &Grid) -> String {
    written(along(run, width, grid, |one| one.mean).into_iter())
}

/// All between the smallest and the largest.
fn band(run: &Run, width: Width, grid: &Grid) -> String {
    let above = along(run, width, grid, |one| one.largest);
    let below = along(run, width, grid, |one| one.smallest);
    let around = above.into_iter().chain(below.into_iter().rev());
    written(around) + "Z"
}

/// The points as a path. One that is where the last was is left out.
fn written(points: impl Iterator<Item = (f64, f64)>) -> String {
    let mut path = String::new();
    let mut last = String::new();
    for (x, y) in points {
        let point = format!("{x:.1} {y:.1}");
        if point != last {
            let sign = if path.is_empty() { 'M' } else { 'L' };
            // Writing to a string does not fail.
            let _ = write!(path, "{sign}{point}");
            last = point;
        }
    }
    path
}
