// SPDX-License-Identifier: Apache-2.0
//! The page of a list: what to buy, what to do.

use super::{ANY_DIRECTION, HomeView, Pages, hidden, shown};
use crate::html::Markup;
use crate::icon;
use crate::label::Lang;
use crate::moment::Moment;
use crate::serving::{self, LONGEST_ENTRY, ListWish, field};
use crate::words::{self, Words};

/// What the page shows.
#[derive(Debug, Clone, Copy)]
pub struct ListView<'a> {
    /// The id of the list, for its address ([`serving::list_at`]).
    pub id: &'a str,
    pub name: &'a str,
    /// In the order of the page. `None` if the home cannot read the list.
    pub entries: Option<&'a [ListEntry]>,
    /// Whether that is everything. There can be more than fits on a page.
    pub is_all: bool,
}

/// One entry of a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListEntry {
    /// What its buttons send ([`field::ENTRY`]).
    pub id: String,
    pub name: String,
    /// What somebody has written down besides.
    pub about: Option<String>,
    /// Until when.
    pub due: Option<Due>,
    pub is_done: bool,
}

/// A day, or a time on it. The other part of a day says nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    Day(Moment),
    Time(Moment),
}

/// The way from the home to a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListLink {
    pub id: String,
    pub name: String,
}

impl Pages<'_> {
    /// The page of a list. Every button is a form that leads back to it. It has no
    /// script, and says that it stands still.
    #[must_use]
    pub fn list_page(&self, view: &ListView<'_>) -> String {
        let says = |words: Words| words.text(self.lang);
        let name = shown(view.name, says(words::LIST));
        let title = format!("{name} – {}", self.theme.brand);
        self.document(&title, None, |body| {
            self.ways_back(body, None);
            body.element("main", &[], |main| {
                main.text_in("h1", &[ANY_DIRECTION], name);
                if let Some(why) = self.why() {
                    main.text_in("p", &[("class", "wrong"), ("role", "alert")], &why);
                }
                let Some(entries) = view.entries else {
                    main.text_in("p", &[("class", "nothing")], says(words::SILENT_LIST));
                    return;
                };
                self.new_entry(main, view.id);
                let (done, left): (Vec<_>, Vec<_>) =
                    entries.iter().partition(|entry| entry.is_done);
                if left.is_empty() {
                    let nothing = says(words::NOTHING_ON_THE_LIST);
                    main.text_in("p", &[("class", "nothing")], nothing);
                }
                self.entries(main, view.id, &left);
                if !done.is_empty() {
                    main.text_in("h2", &[], says(words::DONE));
                    self.entries(main, view.id, &done);
                    self.wish(main, view.id, ListWish::RemoveDone, None, |form| {
                        let button = [("class", "second"), ("type", "submit")];
                        form.text_in("button", &button, says(words::REMOVE_DONE));
                    });
                }
                if !view.is_all {
                    let more = says(words::MORE_ON_THE_LIST);
                    main.text_in("p", &[("class", "missing")], more);
                }
            });
            body.element("footer", &[], |footer| {
                footer.text_in("p", &[("class", "still")], says(words::STANDS_STILL));
            });
        })
    }

    /// The field for one more entry.
    fn new_entry(&self, main: &mut Markup, list: &str) {
        let says = |words: Words| words.text(self.lang);
        self.wish(main, list, ListWish::Add, None, |form| {
            form.text_in("label", &[("for", field::NAME)], says(words::NEW_ENTRY));
            let longest = LONGEST_ENTRY.to_string();
            let input = [
                ("id", field::NAME),
                ("name", field::NAME),
                ("type", "text"),
                ("maxlength", &*longest),
                // The browser would offer names of people.
                ("autocomplete", "off"),
                ("dir", "auto"),
                ("required", ""),
            ];
            form.void("input", &input);
            let button = [("class", "main"), ("type", "submit")];
            form.text_in("button", &button, says(words::ADD));
        });
    }

    fn entries(&self, main: &mut Markup, list: &str, entries: &[&ListEntry]) {
        if entries.is_empty() {
            return;
        }
        main.element("ul", &[("class", "plan")], |all| {
            for entry in entries {
                all.element("li", &[("class", "entry")], |item| {
                    self.entry(item, list, entry);
                });
            }
        });
    }

    fn entry(&self, item: &mut Markup, list: &str, entry: &ListEntry) {
        let name = shown(&entry.name, words::NO_TITLE.text(self.lang));
        let with_name = |words: Words| words.text(self.lang).replacen("{}", name, 1);
        let (wish, label, drawing) = if entry.is_done {
            (ListWish::PutBack, words::PUT_BACK, "ticked")
        } else {
            (ListWish::TickOff, words::TICK_OFF, "to-tick")
        };
        let id = Some(&*entry.id);
        self.wish(item, list, wish, id, |form| {
            let label = with_name(label);
            let button = [("class", "tick"), ("type", "submit")];
            form.element("button", &button, |button| {
                button.drawing(icon::drawing(drawing, false));
                button.element("span", &[], |about| {
                    // Whoever hears the page hears what the button does, and the
                    // name once.
                    about.text_in("span", &[("class", "unseen")], &label);
                    let seen = [("class", "what"), ("aria-hidden", "true"), ANY_DIRECTION];
                    about.text_in("span", &seen, name);
                    if let Some(due) = entry.due {
                        let due = due.text(self.lang);
                        about.text_in("span", &[("class", "more")], &due);
                    }
                    if let Some(more) = &entry.about {
                        about.text_in("span", &[("class", "more"), ANY_DIRECTION], more);
                    }
                });
            });
        });
        self.wish(item, list, ListWish::Remove, id, |form| {
            let label = with_name(words::REMOVE_ENTRY);
            let button = [("class", "away"), ("type", "submit")];
            form.element("button", &button, |button| {
                button.drawing(icon::drawing("cross", false));
                button.text_in("span", &[("class", "unseen")], &label);
            });
        });
    }

    /// A form for the page of `list`.
    fn wish(
        &self,
        markup: &mut Markup,
        list: &str,
        wish: ListWish,
        entry: Option<&str>,
        content: impl FnOnce(&mut Markup),
    ) {
        let path = serving::list_at(list);
        let class = if wish == ListWish::Add {
            "new"
        } else {
            "of-a-list"
        };
        let form = [("class", class), ("method", "post"), ("action", &*path)];
        markup.element("form", &form, |form| {
            hidden(form, field::ACTION, wish.word());
            if let Some(entry) = entry {
                hidden(form, field::ENTRY, entry);
            }
            hidden(form, field::TOKEN, self.form_token);
            content(form);
        });
    }

    /// The ways from the home to what a family has written down: the next days,
    /// and each list.
    pub(super) fn ways_to_plans(&self, main: &mut Markup, view: &HomeView<'_>) {
        if !view.has_calendars && view.lists.is_empty() {
            return;
        }
        let label = words::PLANS.text(self.lang);
        main.element("nav", &[("aria-label", label)], |nav| {
            let mut way = |to: &str, drawing: &str, name: &str| {
                nav.element("a", &[("href", to)], |a| {
                    a.drawing(icon::drawing(drawing, false));
                    a.text_in("span", &[ANY_DIRECTION], name);
                });
            };
            if view.has_calendars {
                way(serving::DAYS, "calendar", words::NEXT_DAYS.text(self.lang));
            }
            for list in view.lists {
                let name = shown(&list.name, words::LIST.text(self.lang));
                way(&serving::list_at(&list.id), "list", name);
            }
        });
    }
}

impl Due {
    /// `by today`, `by 4 December`, `by tomorrow, 9:00`.
    fn text(self, lang: Lang) -> String {
        let when = match self {
            Self::Day(day) => day.day_text(lang),
            Self::Time(moment) => moment.text(lang),
        };
        words::BY.text(lang).replacen("{}", &when, 1)
    }
}
