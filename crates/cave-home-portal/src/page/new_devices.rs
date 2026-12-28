// SPDX-License-Identifier: Apache-2.0
//! The page about what the hub has found and is not in the home yet.

use super::{DeviceSignIn, Pages, hidden, is_unseen, name_in};
use crate::html::Markup;
use crate::newcomer::{Needs, NewDevice, Search};
use crate::serving::{self, field};
use crate::words::{self, Words};

/// What the page about new devices shows.
#[derive(Clone, Copy)]
pub struct NewDevicesView<'a> {
    pub search: &'a Search,
    /// Whether somebody has added one just now.
    pub was_added: bool,
    /// For devices that sign in by themselves.
    pub device_sign_in: DeviceSignIn<'a>,
}

/// So many characters of a name are enough to know a device by.
const LONGEST_NAME: usize = 40;

/// `name` without the marks that are around it on the page, and not longer than a line
/// or two on a phone.
fn in_short(name: &str) -> String {
    let marks = ['"', '“', '”', '„', '‟', '«', '»'];
    let plain: Vec<char> = name.chars().filter(|one| !marks.contains(one)).collect();
    let mut short: String = plain.iter().take(LONGEST_NAME).collect();
    if plain.len() > LONGEST_NAME {
        short.push('…');
    }
    short
}

impl Pages<'_> {
    /// The page about what the hub has found: what each device is, and what somebody
    /// has to do for it.
    #[must_use]
    pub fn new_devices(&self, view: &NewDevicesView<'_>) -> String {
        let says = |words: Words| words.text(self.lang);
        let title = format!("{} – {}", says(words::NEW_DEVICES), self.theme.brand);
        self.card(&title, |main| {
            main.text_in("h1", &[], says(words::NEW_DEVICES));
            if let Some(why) = self.why() {
                main.text_in("p", &[("class", "wrong"), ("role", "alert")], &why);
            } else if view.was_added {
                let done = [("class", "next"), ("role", "status")];
                main.text_in("p", &done, says(words::ADDED));
            }
            let found = match view.search {
                Search::Off => Err(words::DOES_NOT_LOOK),
                Search::NotYet => Err(words::STILL_LOOKING),
                Search::Found(found) if found.is_empty() => Err(words::NOTHING_NEW),
                Search::Found(found) => Ok(found),
            };
            match found {
                Ok(found) => self.found(main, found, view.device_sign_in),
                Err(why) => main.text_in("p", &[("class", "next")], says(why)),
            }
            let back = [("class", "back"), ("href", serving::HOME)];
            main.text_in("a", &back, says(words::BACK_HOME));
        })
    }

    fn found(&self, main: &mut Markup, found: &[NewDevice], sign_in: DeviceSignIn<'_>) {
        main.element("ul", &[("role", "list"), ("class", "found")], |list| {
            for device in found {
                list.element("li", &[], |li| self.new_device(li, device));
            }
        });
        let by_itself = |one: &NewDevice| matches!(one.needs, Needs::ItsSettings(_));
        if found.iter().any(by_itself) {
            main.text_in("p", &[], words::STEP_ENTER.text(self.lang));
            self.what_a_device_needs(main, sign_in);
        }
        if found.iter().any(NewDevice::is_added_at_the_hub) {
            let who = words::WHO_ADDS_THEM.text(self.lang);
            main.text_in("p", &[("class", "next")], who);
        }
    }

    fn new_device(&self, li: &mut Markup, device: &NewDevice) {
        let sort = device.sort.words().text(self.lang);
        let name = device.name.as_deref();
        let name = name.filter(|name| !name.chars().all(is_unseen));
        let name = name.map(in_short);
        let name = name.as_deref();
        li.text_in("h2", &[], sort);
        if let Some(name) = name {
            // It can call itself anything, also what a home would say.
            let says = words::CALLS_ITSELF.text(self.lang);
            let (before, after) = says.split_once("{}").unwrap_or((says, ""));
            li.element("p", &[], |p| {
                p.text(before);
                p.text_in("bdi", &[], name);
                p.text(after);
            });
        }
        if let Some(needs) = device.words() {
            li.text_in("p", &[], needs.text(self.lang));
        }
        if let Needs::ItsSettings(address) = &device.needs {
            li.element("a", &[("href", address)], |a| {
                a.text(words::ITS_SETTINGS.text(self.lang));
                // In a list of all links this is that of one device.
                a.element("span", &[("class", "unseen")], |span| {
                    span.text(": ");
                    name_in(span, name.unwrap_or(sort));
                });
            });
        }
        if device.can_be_added {
            let form = [("method", "post"), ("action", serving::NEW_DEVICES)];
            li.element("form", &form, |form| {
                hidden(form, field::ENTITY, &device.id);
                hidden(form, field::ACTION, serving::ADD);
                hidden(form, field::TOKEN, self.form_token);
                let button = [("class", "second"), ("type", "submit")];
                form.element("button", &button, |button| {
                    button.text(words::ADD.text(self.lang));
                    button.element("span", &[("class", "unseen")], |span| {
                        span.text(": ");
                        name_in(span, name.unwrap_or(sort));
                    });
                });
            });
        }
    }

    /// The link to the page.
    pub(super) fn way_to_new_devices(&self, main: &mut Markup) {
        main.element("p", &[("class", "to-new-devices")], |p| {
            let link = [("href", serving::NEW_DEVICES)];
            p.text_in("a", &link, words::NEW_DEVICES.text(self.lang));
        });
    }
}
