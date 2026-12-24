// SPDX-License-Identifier: Apache-2.0
//! The page of one room, and the buttons for everything of one kind at once,
//! which the home has as well.

use super::{ANY_DIRECTION, MOVES, Pages, Section, hidden, name_in, shown};
use crate::area::{Area, Entity, Home};
use crate::html::Markup;
use crate::icon;
use crate::serving::{Address, REMOVE_ROOM, field};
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
    /// Whether nothing at all is in it, not even something that no page has a
    /// tile for. Then it can be removed.
    pub is_empty: bool,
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
            is_empty,
        } = *view;
        let address = Address::Room(room.id.clone());
        let name = shown(&room.name, words::ROOM_WITHOUT_NAME.text(self.lang));
        let title = format!("{name} – {}", self.theme.brand);
        self.document(&title, Some(&address), |body| {
            self.ways_back(body, None);
            body.element("main", &[], |main| {
                main.text_in("h1", &[ANY_DIRECTION], name);
                if devices.is_empty() {
                    let says = if is_empty {
                        words::EMPTY_ROOM
                    } else {
                        words::UNSHOWN_HERE
                    };
                    main.text_in("p", &[("class", "nothing")], says.text(self.lang));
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
                if is_empty {
                    let form = [
                        ("class", "remove"),
                        ("method", "post"),
                        ("action", &*address.forms()),
                    ];
                    main.element("form", &form, |form| {
                        hidden(form, field::ACTION, REMOVE_ROOM);
                        hidden(form, field::TOKEN, self.form_token);
                        let remove = words::REMOVE_ROOM.text(self.lang);
                        form.text_in("button", &[("type", "submit")], remove);
                    });
                }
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
            let mut attributes = vec![("method", "post"), ("action", &*action)];
            if what != Together::LightsOff {
                attributes.push(MOVES);
            }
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

    /// Links to the rooms of `home` that have no tile. There is no other way to
    /// them. The page of each says whether it is empty.
    pub(super) fn other_rooms(&self, main: &mut Markup, home: &Home) {
        const HEADING: &str = "other-rooms";
        let rooms = home.areas().iter();
        let others: Vec<&Area> = rooms
            .filter(|room| home.entities_in(&room.id).is_empty())
            .collect();
        if others.is_empty() {
            return;
        }
        main.element("nav", &[("aria-labelledby", HEADING)], |nav| {
            let heading = words::OTHER_ROOMS.text(self.lang);
            nav.text_in("h2", &[("id", HEADING)], heading);
            for room in others {
                let name = shown(&room.name, words::ROOM_WITHOUT_NAME.text(self.lang));
                let page = Address::Room(room.id.clone()).path();
                nav.text_in("a", &[("href", &page), ANY_DIRECTION], name);
            }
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
