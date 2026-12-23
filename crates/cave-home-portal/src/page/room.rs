// SPDX-License-Identifier: Apache-2.0
//! The page of one room, and the buttons for everything of one kind at once,
//! which the home has as well.

use super::{ANY_DIRECTION, Pages, Section, hidden, name_in, shown};
use crate::area::{Area, Entity};
use crate::html::Markup;
use crate::icon;
use crate::serving::{Address, field};
use crate::together::{Kinds, Together};
use crate::viewmodel::EntityState;
use crate::words::{self, Words};
use std::collections::HashMap;

/// What the page of one room shows.
#[derive(Clone, Copy)]
pub struct RoomView<'a> {
    /// The room, for its name.
    pub room: &'a Area,
    /// What is in it, in the order of the page.
    pub devices: &'a [&'a Entity],
    /// The state of each device, by its id. One without a state is shown like
    /// one that does not answer.
    pub states: &'a HashMap<String, EntityState>,
}

/// The id of the part with the buttons for everything of one kind.
const TOGETHER: &str = "together";

impl Pages<'_> {
    /// The page of one room, with everything in it.
    #[must_use]
    pub fn room(&self, view: &RoomView<'_>) -> String {
        let RoomView {
            room,
            devices,
            states,
        } = *view;
        let address = Address::Room(room.id.clone());
        let name = shown(&room.name, words::ROOM_WITHOUT_NAME.text(self.lang));
        let title = format!("{name} – {}", self.theme.brand);
        self.document(&title, Some(&address), |body| {
            self.ways_back(body, None);
            body.element("main", &[], |main| {
                main.text_in("h1", &[ANY_DIRECTION], name);
                if devices.is_empty() {
                    let empty = words::EMPTY_ROOM.text(self.lang);
                    main.text_in("p", &[("class", "nothing")], empty);
                } else {
                    let kinds = Kinds::among(devices.iter().copied(), states);
                    self.together(main, &kinds, &address);
                    let everything = Section {
                        id: "devices".to_owned(),
                        class: None,
                        heading: words::DEVICES.text(self.lang),
                        icon: None,
                        room: None,
                        devices: devices.to_vec(),
                    };
                    self.section(main, &everything, states, &address);
                }
                self.name_of_a_room(main, room, &address);
            });
            self.below(body, &address);
        })
    }

    /// The buttons for everything of one kind, if there is enough of it. What
    /// may be a door does not close by a button that says "blinds": that one
    /// asks first, and names it.
    pub(super) fn together(&self, main: &mut Markup, kinds: &Kinds<'_>, address: &Address) {
        if !kinds.has_lights() && !kinds.has_blinds() {
            return;
        }
        let action = format!("{}#{TOGETHER}", address.forms());
        let form = |markup: &mut Markup, what: Together, icon: Option<&str>, says: Words| {
            let attributes = [("method", "post"), ("action", &*action)];
            markup.element("form", &attributes, |form| {
                hidden(form, field::ACTION, what.word());
                if what == Together::EverythingClosed {
                    // What somebody has read, and nothing that comes later.
                    for other in &kinds.others {
                        hidden(form, field::NAMED, &other.id);
                    }
                }
                hidden(form, field::TOKEN, self.form_token);
                form.element("button", &[("type", "submit")], |button| {
                    self.caption(button, icon, says);
                });
            });
        };
        let place = [("id", TOGETHER), ("class", "together")];
        main.element("div", &place, |row| {
            if kinds.has_lights() {
                let bulb = Some("lightbulb");
                form(row, Together::LightsOff, bulb, words::LIGHTS_OFF);
            }
            if !kinds.has_blinds() {
                return;
            }
            let blinds = Some("blinds");
            if kinds.others.is_empty() {
                form(row, Together::BlindsDown, blinds, words::BLINDS_DOWN);
                return;
            }
            row.element("details", &[("id", "blinds")], |details| {
                details.element("summary", &[], |summary| {
                    self.caption(summary, blinds, words::BLINDS_DOWN);
                });
                // Where nothing has said that it is a blind there is no answer
                // that closes the blinds alone.
                let asks = if kinds.blinds.is_empty() {
                    words::CLOSE_THESE
                } else {
                    words::CLOSE_THESE_TOO
                };
                details.element("div", &[("class", "question")], |question| {
                    question.element("p", &[], |p| {
                        p.text(asks.text(self.lang));
                        for (number, other) in kinds.others.iter().enumerate() {
                            p.text(if number == 0 { " " } else { ", " });
                            let unnamed = words::DEVICE_WITHOUT_NAME.text(self.lang);
                            name_in(p, shown(&other.name, unnamed));
                        }
                    });
                    if !kinds.blinds.is_empty() {
                        form(question, Together::BlindsDown, None, words::ONLY_BLINDS);
                    }
                    let everything = Together::EverythingClosed;
                    form(question, everything, None, words::EVERYTHING_CLOSED);
                });
            });
        });
    }

    /// What is on a button for everything of one kind.
    fn caption(&self, button: &mut Markup, icon: Option<&str>, says: Words) {
        if let Some(icon) = icon {
            button.drawing(icon::drawing(icon, false));
        }
        button.text_in("span", &[], says.text(self.lang));
    }
}
