// SPDX-License-Identifier: Apache-2.0
//! The question before something opens that people come in by: a garage, a gate,
//! a door, and every lock. It is behind the button, and it works without a
//! script.

use super::{MOVES, Pages, hidden, name_in, shown};
use crate::area::{Domain, Entity};
use crate::html::Markup;
use crate::page::Problem;
use crate::serving::{ASK, YES, field};
use crate::viewmodel::ActionKind;
use crate::words;

impl Pages<'_> {
    /// The button for `kind` on a tile of `entity`, or on its page if
    /// `is_its_page`. It opens the question, and the button in there sends the
    /// answer to `action`.
    pub(super) fn question(
        &self,
        markup: &mut Markup,
        entity: &Entity,
        kind: ActionKind,
        action: &str,
        is_its_page: bool,
    ) {
        let name = shown(&entity.name, words::DEVICE_WITHOUT_NAME.text(self.lang));
        let mut place = vec![("class", "ask")];
        if is_its_page {
            place.push(("id", ASK));
            if self.refused == Some(Problem::AskFirst) {
                place.push(("open", ""));
            }
        }
        let (asks, yes) = if entity.domain == Domain::Lock {
            (words::ASK_UNLOCK, words::YES_UNLOCK)
        } else {
            (words::ASK_OPEN, words::YES_OPEN)
        };
        markup.element("details", &place, |details| {
            details.element("summary", &[], |summary| {
                summary.text(kind.caption(self.lang));
                if !is_its_page {
                    summary.element("span", &[("class", "unseen")], |span| {
                        span.text(": ");
                        name_in(span, name);
                    });
                }
            });
            details.element("div", &[("class", "question")], |question| {
                question.element("p", &[], |p| {
                    let sentence = asks.text(self.lang);
                    let (before, after) = sentence.split_once("{}").unwrap_or((sentence, ""));
                    p.text(before);
                    name_in(p, name);
                    if let Some(room) = &entity.area_name {
                        p.text(" (");
                        name_in(p, shown(room, words::ROOM_WITHOUT_NAME.text(self.lang)));
                        p.text(")");
                    }
                    p.text(after);
                });
                let form = [("method", "post"), ("action", action), MOVES];
                question.element("form", &form, |form| {
                    hidden(form, field::ENTITY, &entity.id);
                    hidden(form, field::ACTION, kind.word());
                    hidden(form, field::SURE, YES);
                    hidden(form, field::TOKEN, self.form_token);
                    let button = [("type", "submit")];
                    form.text_in("button", &button, yes.text(self.lang));
                });
            });
        });
    }
}
