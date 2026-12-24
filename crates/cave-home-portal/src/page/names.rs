// SPDX-License-Identifier: Apache-2.0
//! The forms for another name of a device or a room, and for another room of a
//! device.
//!
//! They are behind a heading that opens them: nobody needs them often, and
//! nobody should write into them by mistake. A name is for the people of the
//! home. What rules and scenes go by is the id, and that stays.

use super::{ANY_DIRECTION, Pages, called, hidden, shown};
use crate::area::{Area, Entity};
use crate::html::Markup;
use crate::page::Problem;
use crate::serving::{Address, LONGEST_NAME, NAMES, RENAME, field};
use crate::words::{self, Words};

impl Pages<'_> {
    /// The form for the name of `device` and its room, which is one of `rooms`
    /// or a new one. With `has_others` it asks whether what belongs to the same
    /// device goes there as well.
    pub(super) fn name_and_room(
        &self,
        main: &mut Markup,
        device: &Entity,
        has_others: bool,
        rooms: &[Area],
        action: &str,
    ) {
        self.names(main, words::NAME_AND_ROOM, action, |form| {
            hidden(form, field::ENTITY, &device.id);
            let name = device
                .own
                .map_or(&*device.name, |_| called(device, self.lang));
            self.name_field(form, field::NAME, words::NAME, name);
            self.label(form, field::ROOM, words::ROOM);
            let select = [("id", field::ROOM), ("name", field::ROOM)];
            form.element("select", &select, |select| {
                let now = rooms
                    .iter()
                    .find(|room| device.area.as_deref() == Some(&*room.id));
                let mut choice = |id: &str, name: &str, is_it: bool| {
                    let mut option = vec![("value", id), ANY_DIRECTION];
                    if is_it {
                        option.push(("selected", ""));
                    }
                    select.text_in("option", &option, name);
                };
                choice("", words::NO_ROOM.text(self.lang), now.is_none());
                for room in rooms {
                    let name = shown(&room.name, words::ROOM_WITHOUT_NAME.text(self.lang));
                    choice(&room.id, name, now.is_some_and(|now| now.id == room.id));
                }
            });
            self.name_field(form, field::NEW_ROOM, words::NEW_ROOM, "");
            if has_others {
                form.element("div", &[("class", "along")], |along| {
                    let input = [
                        ("type", "checkbox"),
                        ("id", field::OTHERS),
                        ("name", field::OTHERS),
                        ("value", "yes"),
                        ("checked", ""),
                    ];
                    along.void("input", &input);
                    self.label(along, field::OTHERS, words::TAKE_ALONG);
                });
            }
        });
    }

    /// The form for the name of `room`.
    pub(super) fn name_of_a_room(&self, main: &mut Markup, room: &Area, address: &Address) {
        self.names(main, words::RENAME_ROOM, &address.forms(), |form| {
            self.name_field(form, field::NAME, words::NAME, &room.name);
        });
    }

    fn names(
        &self,
        main: &mut Markup,
        heading: Words,
        action: &str,
        fields: impl FnOnce(&mut Markup),
    ) {
        let mut place = vec![("id", NAMES), ("class", NAMES)];
        if self.refused.and_then(Problem::place) == Some(NAMES) {
            // Whoever is back from it writes another name.
            place.push(("open", ""));
        }
        main.element("details", &place, |details| {
            details.text_in("summary", &[], heading.text(self.lang));
            let form = [("method", "post"), ("action", action)];
            details.element("form", &form, |form| {
                hidden(form, field::ACTION, RENAME);
                hidden(form, field::TOKEN, self.form_token);
                fields(form);
                let save = words::SAVE.text(self.lang);
                form.text_in("button", &[("type", "submit")], save);
            });
        });
    }

    fn label(&self, form: &mut Markup, name: &str, says: Words) {
        form.text_in("label", &[("for", name)], says.text(self.lang));
    }

    /// A field for the name of something. There has to be one, except for a
    /// room that need not be made.
    fn name_field(&self, form: &mut Markup, name: &str, says: Words, value: &str) {
        self.label(form, name, says);
        let longest = LONGEST_NAME.to_string();
        let mut input = vec![
            ("type", "text"),
            ("id", name),
            ("name", name),
            ("value", value),
            ("maxlength", &*longest),
            ("autocomplete", "off"),
            ANY_DIRECTION,
        ];
        if name == field::NAME {
            input.push(("required", ""));
        }
        form.void("input", &input);
    }
}
