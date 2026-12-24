// SPDX-License-Identifier: Apache-2.0
//! The temperatures on the page of a thermostat: how warm it is, how warm it is
//! to be, and below that a large button for colder and one for warmer. The
//! slider is for whoever wants to go further.

use super::device::Forms;
use super::{Pages, hidden};
use crate::html::Markup;
use crate::icon;
use crate::label::Lang;
use crate::serving::field;
use crate::warmth::{Degrees, Dial, HIGH, LOW, ONE, Wanted, Warmth};
use crate::words::{self, Words};

/// How a temperature is written, with the number in the place of `{}`.
const DEGREES: &str = "{}°";

/// One temperature that can be set.
struct Shown {
    /// The word for it in a form, and its id.
    word: &'static str,
    label: Words,
    dial: Dial,
    /// How warm it is, where that is said.
    is: Option<Degrees>,
    /// The word of the other one, and where that is.
    other: Option<(&'static str, Degrees)>,
}

impl Pages<'_> {
    pub(super) fn warmth(&self, panel: &mut Markup, forms: &Forms<'_>, warmth: &Warmth) {
        let shown = match warmth.wanted {
            Wanted::One(dial) => vec![Shown {
                word: ONE,
                label: words::WANTED,
                dial,
                is: warmth.is,
                other: None,
            }],
            Wanted::Between([low, high]) => vec![
                Shown {
                    word: LOW,
                    label: words::NOT_COLDER,
                    dial: low,
                    is: warmth.is,
                    other: Some((HIGH, high.now)),
                },
                Shown {
                    word: HIGH,
                    label: words::NOT_WARMER,
                    dial: high,
                    is: None,
                    other: Some((LOW, low.now)),
                },
            ],
        };
        for one in &shown {
            self.dial(panel, forms, one);
        }
    }

    fn dial(&self, panel: &mut Markup, forms: &Forms<'_>, shown: &Shown) {
        let &Shown {
            word,
            label,
            dial,
            is,
            ..
        } = shown;
        let place = [("class", "control warmth"), ("data-says", DEGREES)];
        panel.element("div", &place, |control| {
            if let Some(is) = is {
                control.element("p", &[], |p| {
                    let now = words::NOW.text(self.lang);
                    p.text_in("span", &[("class", "label")], now);
                    let is = degrees(&is.tenths(), self.lang);
                    p.text_in("span", &[("class", "degrees")], &is);
                });
            }
            let wanted = degrees(&dial.now.to_string(), self.lang);
            control.element("div", &[], |div| {
                let attributes = [("class", "label"), ("for", word)];
                div.text_in("label", &attributes, label.text(self.lang));
                // For the eye. The slider says it itself.
                let level = [("class", "level degrees"), ("aria-hidden", "true")];
                div.text_in("span", &level, &wanted);
            });
            control.element("div", &[("class", "moves")], |row| {
                self.half_a_degree(row, forms, shown);
            });
            forms.form(control, &[("class", "slide")], word, |form| {
                let ends = [dial.least, dial.most, dial.step, dial.now];
                let [least, most, step, now] = ends.map(|one| one.to_string());
                let input = [
                    ("type", "range"),
                    ("id", word),
                    ("name", field::VALUE),
                    ("min", &*least),
                    ("max", &*most),
                    ("step", &*step),
                    ("value", &*now),
                    ("aria-valuetext", &*wanted),
                ];
                form.void("input", &input);
                other_of(form, shown);
                self.set(form, label);
            });
        });
    }

    /// The two buttons, the colder one first.
    fn half_a_degree(&self, row: &mut Markup, forms: &Forms<'_>, shown: &Shown) {
        let &Shown {
            word, label, dial, ..
        } = shown;
        // Two temperatures have the same buttons. The eye sees which one of them
        // a button is for.
        let for_which = shown.other.map(|_| format!(": {}", label.text(self.lang)));
        let by = dial.by().to_string();
        let ends = [
            (format!("-{by}"), "minus", words::COLDER),
            (by, "plus", words::WARMER),
        ];
        for ((by, sign, says), to) in ends.into_iter().zip(dial.next()) {
            let step = [("class", "step"), ("data-step", &*by)];
            forms.form(row, &step, word, |form| {
                hidden(form, field::VALUE, &to.to_string());
                other_of(form, shown);
                let mut button = vec![("type", "submit")];
                if to == dial.now {
                    // It goes no further. The button keeps the focus.
                    button.push(("aria-disabled", "true"));
                }
                form.element("button", &button, |button| {
                    button.drawing(icon::drawing(sign, false));
                    button.element("span", &[], |span| {
                        span.text(says.text(self.lang));
                        if let Some(which) = &for_which {
                            span.text_in("span", &[("class", "unseen")], which);
                        }
                    });
                });
            });
        }
    }
}

/// Where the other one of two temperatures is. The script puts in where it was
/// moved to a moment ago.
fn other_of(form: &mut Markup, shown: &Shown) {
    if let Some((word, now)) = shown.other {
        let input = [
            ("type", "hidden"),
            ("name", field::OTHER),
            ("value", &*now.to_string()),
            ("data-of", word),
        ];
        form.void("input", &input);
    }
}

/// `number` the way a language writes it.
fn degrees(number: &str, lang: Lang) -> String {
    let number = match lang {
        Lang::En => number.to_owned(),
        Lang::De | Lang::Tr => number.replace('.', ","),
    };
    DEGREES.replace("{}", &number)
}
