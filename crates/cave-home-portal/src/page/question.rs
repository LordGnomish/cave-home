// SPDX-License-Identifier: Apache-2.0
//! The question before something opens that people come in by: a garage, a gate,
//! a door, every lock, and a scene that opens one of these. It is behind the
//! button, and it works without a script. One that can stop on its way has a
//! second answer: a little.

use super::{MOVES, Pages, hidden, name_in, shown};
use crate::area::{Domain, Entity};
use crate::control;
use crate::html::Markup;
use crate::page::Problem;
use crate::serving::{ASK, YES, field};
use crate::viewmodel::ActionKind;
use crate::words;

/// Where a question is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    /// On a tile, which is for what people do most.
    Tile,
    /// On the page of the device.
    Page,
    /// The same for one that can be opened a little.
    PageOfOneThatStops,
}

impl Pages<'_> {
    /// The button for `kind` on `place`, which is about `entity`. It opens the
    /// question, and the buttons in there send the answer to `action`. A scene
    /// has the names of what it `opens` in it.
    pub(super) fn question(
        &self,
        markup: &mut Markup,
        entity: &Entity,
        kind: ActionKind,
        action: &str,
        opens: &[String],
        on: Place,
    ) {
        let without_name = words::DEVICE_WITHOUT_NAME.text(self.lang);
        let name = shown(&entity.name, without_name);
        let is_its_page = on != Place::Tile;
        let mut place = vec![("class", "ask")];
        if is_its_page {
            place.push(("id", ASK));
            if self.refused == Some(Problem::AskFirst) {
                place.push(("open", ""));
            }
        }
        let (asks, yes) = match entity.domain {
            Domain::Lock => (words::ASK_UNLOCK, words::YES_UNLOCK),
            Domain::Scene => (words::ASK_RUN, words::YES_RUN),
            _ => (words::ASK_OPEN, words::YES_OPEN),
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
                    if entity.domain == Domain::Scene {
                        for (number, opened) in opens.iter().enumerate() {
                            p.text(if number == 0 { "" } else { ", " });
                            name_in(p, shown(opened, without_name));
                        }
                        p.text(after);
                        return;
                    }
                    name_in(p, name);
                    if let Some(room) = &entity.area_name {
                        p.text(" (");
                        name_in(p, shown(room, words::ROOM_WITHOUT_NAME.text(self.lang)));
                        p.text(")");
                    }
                    p.text(after);
                });
                let mut answers = vec![(kind.word(), yes)];
                if on == Place::PageOfOneThatStops {
                    answers.push((control::OPEN_A_LITTLE, words::OPEN_A_LITTLE));
                }
                for (word, says) in answers {
                    let form = [("method", "post"), ("action", action), MOVES];
                    question.element("form", &form, |form| {
                        hidden(form, field::ENTITY, &entity.id);
                        hidden(form, field::ACTION, word);
                        hidden(form, field::SURE, YES);
                        hidden(form, field::TOKEN, self.form_token);
                        let button = [("type", "submit")];
                        form.text_in("button", &button, says.text(self.lang));
                    });
                }
            });
        });
    }
}
