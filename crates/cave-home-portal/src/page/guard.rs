// SPDX-License-Identifier: Apache-2.0
//! Turning the alarm of the house on and off.
//!
//! It is one form with a button for each way, so that the code is typed once. The
//! large keys are for a tablet on the wall. They write into the field of the code,
//! which works without them: only the script makes them do that, and only with it
//! can they be seen.

use super::device::Forms;
use super::{Pages, hidden, name_in};
use crate::html::{Attribute, Markup};
use crate::icon;
use crate::serving::field;
use crate::viewmodel::ActionKind;
use crate::words;

/// The id of the field for the code.
const CODE: &str = "alarm-code";

/// The keys, in the order of a telephone. The last but two is for taking a digit
/// back.
const KEYS: [&str; 12] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "", "0", "-"];

/// For the script: the answer may take longer.
const WAITS: (&str, &str) = ("data-waits", "yes");

impl Pages<'_> {
    pub(super) fn guard(
        &self,
        panel: &mut Markup,
        forms: &Forms<'_>,
        is_of_digits: Option<bool>,
        actions: &[(ActionKind, bool)],
        open: &[String],
    ) {
        // It is there also when it is empty. The form stays where it is then, with
        // what somebody is typing, when a window closes.
        panel.element("div", &[], |sentences| {
            for name in open {
                sentences.element("p", &[("class", "open")], |p| {
                    let sentence = words::STILL_OPEN.text(self.lang);
                    let (before, after) = sentence.split_once("{}").unwrap_or((sentence, ""));
                    p.text(before);
                    name_in(p, name);
                    p.text(after);
                });
            }
            if !open.is_empty() {
                let says = words::OPEN_IS_NOT_NOTICED.text(self.lang);
                sentences.text_in("p", &[("class", "hint")], says);
            }
        });
        forms.form_of_buttons(panel, &[("class", "control guard"), WAITS], |form| {
            if let Some(is_of_digits) = is_of_digits {
                let all_need_it = actions.iter().all(|(_, needs)| *needs);
                self.code_field(form, CODE, is_of_digits, all_need_it);
                if is_of_digits {
                    self.keys(form);
                }
            }
            form.element("div", &[("class", "ways")], |ways| {
                for (kind, _) in actions {
                    let button = [
                        ("type", "submit"),
                        ("name", field::ACTION),
                        ("value", kind.word()),
                    ];
                    ways.text_in("button", &button, kind.caption(self.lang));
                }
            });
        });
    }

    fn keys(&self, form: &mut Markup) {
        form.element("div", &[("class", "keys")], |keys| {
            for key in KEYS {
                if key.is_empty() {
                    keys.text_in("span", &[], "");
                    continue;
                }
                let button = [("type", "button"), ("data-key", key)];
                keys.element("button", &button, |button| {
                    if key == "-" {
                        button.drawing(icon::drawing("back", false));
                        let says = words::TAKE_BACK.text(self.lang);
                        button.text_in("span", &[("class", "unseen")], says);
                    } else {
                        button.text(key);
                    }
                });
            }
        });
    }
}

impl Forms<'_> {
    /// A form whose buttons say what they ask for.
    fn form_of_buttons(
        &self,
        markup: &mut Markup,
        attributes: &[Attribute<'_>],
        content: impl FnOnce(&mut Markup),
    ) {
        let mut all = vec![("method", "post"), ("action", &*self.address)];
        all.extend_from_slice(attributes);
        markup.element("form", &all, |form| {
            hidden(form, field::ENTITY, self.device);
            hidden(form, field::TOKEN, self.token);
            content(form);
        });
    }
}
