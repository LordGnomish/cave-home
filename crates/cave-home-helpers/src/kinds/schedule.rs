// SPDX-License-Identifier: Apache-2.0
//! `schedule`: a plan for the days of the week, which is on between the times
//! that stand in it.

use super::{Data, Done, Due, Form, Helper, Kind, Saved, attributes, service};
use crate::problem::Findings;
use crate::reader::{Block, has_tag};
use crate::value;
use crate::when::{Now, Zone, clock, iso};
use crate::yaml::Node;
use cave_home_hub::Attributes;
use serde_json::{Value, json};
use time::{Date, OffsetDateTime, PrimitiveDateTime, Time};

const DAYS: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];

/// `24:00`, as Home Assistant writes the end of a day.
const END_OF_DAY: &str = "23:59:59.999999";

pub const KIND: Kind = Kind {
    domain: "schedule",
    form: Form::Named {
        article: "a",
        settings: &DAYS,
        read: |block, found| {
            let before = found.problems.len();
            block.needs("name", found);
            let days = DAYS.map(|day| read_day(block, day, found));
            (found.problems.len() == before).then_some(super::Settings::Schedule(Settings { days }))
        },
    },
    services: &[service!("get_schedule", answers)],
};

fn read_day(block: &Block<'_>, day: &str, found: &mut Findings) -> Vec<Span> {
    let nodes = block.nodes(day);
    let mut spans: Vec<(usize, Span)> = Vec::new();
    for node in nodes {
        if let Some(span) = read_span(node, found) {
            spans.push((node.line, span));
        }
    }
    spans.sort_by_key(|(_, span)| span.from);
    for pair in spans.windows(2) {
        if let [(first, before), (line, after)] = pair {
            if before.to.is_none_or(|to| to > after.from) {
                let line = *first.max(line);
                found.tell(line, format!("two of the times of {day} overlap"));
            }
        }
    }
    spans.into_iter().map(|(_, span)| span).collect()
}

fn read_span(node: &Node, found: &mut Findings) -> Option<Span> {
    let block = Block::of(node, "a time in a schedule", &["from", "to", "data"], found)?;
    block.needs("from", found);
    block.needs("to", found);
    let time = |name, found: &mut Findings| {
        block.read(name, "a time like `\"07:30\"`", found, |value| {
            let text = value.as_str()?;
            if is_midnight_at_the_end(text) {
                return (name == "to").then_some(None);
            }
            value::time_of_day(text).map(Some)
        })
    };
    let (from, to) = (time("from", found), time("to", found));
    let data = match block.get("data") {
        None => Attributes::new(),
        Some((_, node)) if has_tag(node, found) => return None,
        Some((line, node)) => match node.json() {
            Value::Object(data) if data.values().all(is_simple) => data.into_iter().collect(),
            _ => {
                let what = "`data` has names, each with a text, a number, yes or no";
                found.tell(line, what);
                return None;
            }
        },
    };
    let (from, to) = (from??, to?);
    if to.is_some_and(|to| from >= to) {
        found.tell(block.line, "`to` has to be later than `from`");
        return None;
    }
    Some(Span { from, to, data })
}

fn is_midnight_at_the_end(text: &str) -> bool {
    let mut parts = text.split(':').map(|part| part.trim().parse::<u8>().ok());
    (parts.next(), parts.next()) == (Some(Some(24)), Some(Some(0)))
}

const fn is_simple(value: &Value) -> bool {
    matches!(value, Value::Bool(_) | Value::Number(_) | Value::String(_))
}

/// From when to when it is on.
#[derive(Debug, Clone, PartialEq)]
struct Span {
    from: Time,
    /// `None` for the end of the day.
    to: Option<Time>,
    /// Attributes it has during that time.
    data: Attributes,
}

impl Span {
    fn contains(&self, time: Time) -> bool {
        self.from <= time && self.to.is_none_or(|to| time < to)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// From Monday on, each in the order of the times.
    days: [Vec<Span>; 7],
}

impl Settings {
    fn on(&self, date: Date) -> &[Span] {
        let day = usize::from(date.weekday().number_days_from_monday());
        self.days.get(day).map_or(&[], Vec::as_slice)
    }
}

pub struct Schedule {
    settings: Settings,
    /// What it shows at the moment.
    data: Option<Attributes>,
    next: Option<OffsetDateTime>,
}

impl Schedule {
    pub const fn new(settings: Settings) -> Self {
        Self {
            settings,
            data: None,
            next: None,
        }
    }

    fn look(&mut self, now: &Now) -> Done {
        let shown = now.shown();
        let mut today = self.settings.on(shown.date()).iter();
        let span = today.find(|span| span.contains(shown.time()));
        self.data = span.map(|span| span.data.clone());
        self.next = self.next_after(shown, now);
        Done::written()
    }

    /// When it changes next. Eight days are looked at: today's times are those
    /// of today in a week as well. In the night in which the clocks show an hour
    /// twice, a time is that of the hour that runs, and does not come again.
    fn next_after(&self, shown: OffsetDateTime, now: &Now) -> Option<OffsetDateTime> {
        let moment = if now.zone.is_again(now.moment) {
            Zone::last_moment
        } else {
            Zone::moment
        };
        let shown = PrimitiveDateTime::new(shown.date(), shown.time());
        let mut date = shown.date();
        for _ in 0..8 {
            let tomorrow = date.next_day()?;
            let mut moments: Vec<PrimitiveDateTime> = Vec::new();
            for Span { from, to, .. } in self.settings.on(date) {
                moments.push(PrimitiveDateTime::new(date, *from));
                let end = to.map(|to| PrimitiveDateTime::new(date, to));
                moments.push(end.unwrap_or_else(|| tomorrow.midnight()));
            }
            moments.sort();
            if let Some(next) = moments.into_iter().find(|moment| *moment > shown) {
                return Some(moment(&now.zone, next));
            }
            date = tomorrow;
        }
        None
    }
}

impl Helper for Schedule {
    fn shown(&self) -> Saved {
        let mut attributes = attributes([("next_event", json!(self.next.map(iso)))]);
        attributes.extend(self.data.clone().unwrap_or_default());
        Saved {
            state: if self.data.is_some() { "on" } else { "off" }.to_owned(),
            attributes,
        }
    }

    fn begin(&mut self, _saved: Option<&Saved>, now: &Now) -> Done {
        self.look(now)
    }

    fn change(&mut self, settings: &super::Settings, now: &Now) -> Done {
        if let super::Settings::Schedule(settings) = settings {
            self.settings = settings.clone();
        }
        self.look(now)
    }

    fn serve(&mut self, _service: &str, _data: &Data, _now: &Now) -> Result<Done, String> {
        let days = DAYS.iter().zip(&self.settings.days).map(|(day, spans)| {
            let spans = spans.iter().map(|span| {
                let to = span.to.map_or_else(|| END_OF_DAY.to_owned(), clock);
                let mut shown = json!({ "from": clock(span.from), "to": to });
                if !span.data.is_empty() {
                    shown["data"] = json!(span.data);
                }
                shown
            });
            ((*day).to_owned(), spans.collect::<Value>())
        });
        Ok(Done {
            answer: Some(Value::Object(days.collect())),
            ..Done::default()
        })
    }

    fn due(&self) -> Option<Due> {
        self.next.map(Due::At)
    }

    fn ring(&mut self, now: &Now) -> Done {
        self.look(now)
    }
}
