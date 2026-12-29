// SPDX-License-Identifier: Apache-2.0
//! The pages a household opens: the home, a room, a device, signing in and out,
//! and the one for when something went wrong.
//!
//! Everything here makes a text from what is known. Nothing is read and
//! nothing is sent; [`crate::serving`] says what a server does with it.
//!
//! Every page works without a script. A button is a form that says which
//! device and what to do, and after it the browser is back at the tile it
//! belongs to. The script (assets/portal.js) of the pages with devices on them
//! only saves loading the page again: it takes the changes from
//! [`crate::live`].
//!
//! The script is for Chrome 66, Firefox 58, Safari 12.1 (iOS 12.2) and later.
//! That is every iPad since the iPad Air and the iPad mini 2 of 2013, an
//! Android tablet with a Chrome of 2018 or later, and a television of LG or
//! Samsung since 2020. A browser that is older has the page without it.
//!
//! What a person or a device has named is text on a page and never a part of
//! it (src/html.rs). It stands in an element of its own that is set apart
//! from the direction of the text around it, so that a name which runs from
//! right to left does not turn what is next to it: `dir="auto"` where the name
//! is all there is in a line, and `<bdi>` in the middle of one.

mod alarm;
mod days;
mod device;
mod energy;
mod guard;
mod list;
mod names;
mod new_devices;
mod player;
mod question;
mod room;
mod sign_out;
mod warmth;

use crate::alarm::Alarm;
use crate::area::{Area, Domain, Entity, Home, Unshown};
use crate::card::Card;
use crate::dashboard::Dashboard;
use crate::guard::is_loud;
use crate::html::{Attribute, Markup};
use crate::icon;
use crate::label::{Lang, Phrase};
use crate::live;
use crate::serving::{self, Address, field};
use crate::theme::{Mode, Theme};
use crate::together::Kinds;
use crate::view_mode::ViewMode;
use crate::viewmodel::{self, ActionKind, EntityState, OPENS, Tile, UNHEARD};
use crate::words::{self, Words};
use question::Place;
use std::collections::HashMap;
use std::fmt::Write;

pub(crate) use alarm::ALARM;
pub use days::{Day, DaysView, Planned};
pub use device::DeviceView;
pub use energy::{Column, Energies, Part, Time, When};
pub use list::{Due, ListEntry, ListLink, ListView};
pub use new_devices::NewDevicesView;
pub use room::RoomView;

/// From this many rooms on, the page begins with links to them. Fewer are
/// found faster by looking.
const ROOMS_WITH_LINKS: usize = 4;

/// The pages for one reader.
///
/// The server makes one for a request, and one for every open stream of
/// [`crate::live`].
#[derive(Clone, Copy)]
pub struct Pages<'a> {
    /// The name of the home and its accent colour. Whether a page is light or
    /// dark is up to the device, not to [`Theme::mode`].
    ///
    /// The name is also on the page for signing in, which anybody can open.
    pub theme: &'a Theme,
    /// The language of everything that is not a name.
    pub lang: Lang,
    /// What the server gave this reader to send back with every form, so that
    /// it knows its own forms from those of another page. It is readable in
    /// the page: it must not be anything that opens the home by itself, like
    /// the value of the cookie of a sign-in.
    pub form_token: &'a str,
    /// What is dangerous at this moment. The pages with devices on them say it
    /// above everything else.
    pub alarms: &'a [Alarm],
    /// Why the form this reader has just sent has led to nothing, if it has.
    /// The page they are back on says it. That it says it once is for the
    /// server to see to.
    pub refused: Option<Problem>,
}

/// What the page of the home shows.
#[derive(Clone, Copy)]
pub struct HomeView<'a> {
    /// The devices, for their names and kinds.
    pub home: &'a Home,
    /// What is shown, and in which order.
    pub dashboard: &'a Dashboard,
    /// The state of each device, by its id. A device without one is shown
    /// like one that does not answer.
    pub states: &'a HashMap<String, EntityState>,
    /// Who is looking. The page only has what [`Dashboard::for_mode`] leaves.
    pub mode: ViewMode,
    /// Whether there is a page about its energy.
    pub has_energy: bool,
    /// For the page of a home without a device.
    pub device_sign_in: DeviceSignIn<'a>,
    /// Whether the home has a calendar. Then there is a way to [`Pages::days`].
    pub has_calendars: bool,
    /// The lists of the home. There is a way to each of them ([`Pages::list_page`]).
    pub lists: &'a [ListLink],
}

/// What a person enters in the settings of a device, so that it finds the
/// home and may come in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceSignIn<'a> {
    /// The address of the hub in the network of the home.
    pub address: &'a str,
    /// The name every device signs in with.
    pub name: &'a str,
    /// The file on the hub that has the password. The password itself is on
    /// no page.
    pub password_file: &'a str,
}

/// How somebody comes to the page for signing in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry<'a> {
    /// For the first time.
    First {
        /// The name to sign in with. It is in its field already.
        name: &'a str,
    },
    /// With a password that was not right.
    Wrong {
        /// The name to sign in with.
        name: &'a str,
    },
    /// The same after some others, so that the next try has to wait.
    WrongAgain {
        /// The name to sign in with.
        name: &'a str,
    },
    /// While too many others were signing in. Nobody has looked at the
    /// password.
    Later {
        /// The name to sign in with.
        name: &'a str,
    },
    /// With a form that is not from a page this browser has. Nobody has looked
    /// at the password.
    Failed {
        /// The name to sign in with.
        name: &'a str,
    },
    /// The same, and without the cookie that came with the page. It may be a
    /// browser that keeps none.
    NoCookie {
        /// The name to sign in with.
        name: &'a str,
    },
    /// After signing out, when the hub could not write that down: the next start
    /// of the hub undoes it.
    OutForNow {
        /// The name to sign in with.
        name: &'a str,
    },
}

/// What went wrong, as far as it makes a difference to a household.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// There is no page at this address.
    NoPage,
    /// The form token of a form is not the reader's (any more). Nothing was
    /// done.
    OldPage,
    /// The device of a form does not exist (any more).
    NoDevice,
    /// The device of a form does not answer.
    SilentDevice,
    /// Something was to be done to everything of a kind, and not all of it has
    /// answered. The others have done it.
    NotAll,
    /// The device has answered that it cannot do that, or the home has no way
    /// to ask it. A new start of the hub would change nothing.
    NotPossible,
    /// The device was asked, and has not done it. A lock may be jammed, or does
    /// not take the code.
    NotDone,
    /// A new device only comes in once somebody has pressed the button on it.
    NotPressed,
    /// The lock wants another code.
    WrongCode,
    /// The lock has had so many codes that did not work that it takes none at
    /// the moment.
    TooManyCodes,
    /// The alarm has had as many.
    TooManyCodesForTheAlarm,
    /// Something was to open that people come in by, and nobody has said yes to
    /// that.
    AskFirst,
    /// The room of a form or of an address does not exist (any more).
    NoRoom,
    /// Another room has the name a room was to get.
    RoomExists,
    /// A room was to get a name without a letter or a digit.
    RoomWithoutName,
    /// Anything else.
    Hub,
}

impl Problem {
    /// Every problem there is a page for.
    pub const ALL: [Self; 16] = [
        Self::NoPage,
        Self::OldPage,
        Self::NoDevice,
        Self::SilentDevice,
        Self::NotAll,
        Self::NotPossible,
        Self::NotDone,
        Self::NotPressed,
        Self::WrongCode,
        Self::TooManyCodes,
        Self::TooManyCodesForTheAlarm,
        Self::AskFirst,
        Self::NoRoom,
        Self::RoomExists,
        Self::RoomWithoutName,
        Self::Hub,
    ];

    /// The status code the page is sent with. The script of the page takes a
    /// code below 400 for "done".
    #[must_use]
    pub const fn status(self) -> u16 {
        match self {
            Self::NoPage | Self::NoDevice | Self::NoRoom => 404,
            Self::OldPage => 403,
            Self::RoomExists | Self::AskFirst => 409,
            Self::RoomWithoutName
            | Self::NotPossible
            | Self::NotDone
            | Self::NotPressed
            | Self::WrongCode => 422,
            Self::TooManyCodes | Self::TooManyCodesForTheAlarm => 429,
            Self::SilentDevice | Self::NotAll => 503,
            Self::Hub => 500,
        }
    }

    /// What a person notices, and what to try next.
    const fn words(self) -> (Words, Words) {
        match self {
            Self::NoPage => (words::NO_PAGE, words::NO_PAGE_NEXT),
            Self::OldPage => (words::OLD_PAGE, words::OLD_PAGE_NEXT),
            Self::NoDevice => (words::NO_DEVICE, words::NO_DEVICE_NEXT),
            Self::SilentDevice => (words::SILENT_DEVICE, words::SILENT_DEVICE_NEXT),
            Self::NotAll => (words::NOT_ALL, words::NOT_ALL_NEXT),
            Self::NotPossible => (words::NOT_POSSIBLE, words::NOT_POSSIBLE_NEXT),
            Self::NotDone => (words::NOT_DONE, words::NOT_DONE_NEXT),
            Self::NotPressed => (words::NOT_PRESSED, words::NOT_PRESSED_NEXT),
            Self::WrongCode => (words::WRONG_CODE, words::WRONG_CODE_NEXT),
            Self::TooManyCodes => (words::NO_CODE_NOW, words::NO_CODE_NOW_NEXT),
            Self::TooManyCodesForTheAlarm => {
                (words::ALARM_NO_CODE_NOW, words::ALARM_NO_CODE_NOW_NEXT)
            }
            Self::AskFirst => (words::ASK_FIRST, words::ASK_FIRST_NEXT),
            Self::NoRoom => (words::GONE_ROOM, words::NO_PAGE_NEXT),
            Self::RoomExists => (words::ROOM_EXISTS, words::OTHER_NAME_NEXT),
            Self::RoomWithoutName => (words::ROOM_NEEDS_A_NAME, words::OTHER_NAME_NEXT),
            Self::Hub => (words::HUB_PROBLEM, words::HUB_PROBLEM_NEXT),
        }
    }

    /// What to try next, for somebody who is back on the page of the form.
    /// Nobody has to go anywhere from there: the page is a new one.
    const fn next_here(self) -> Words {
        match self {
            Self::OldPage => words::OLD_PAGE_AGAIN,
            Self::NoDevice => words::NO_DEVICE_AGAIN,
            Self::NoRoom => words::OTHER_ROOM_NEXT,
            Self::AskFirst => words::ANSWER_FIRST,
            other => other.words().1,
        }
    }

    /// The id of the part of a page where somebody can put it right, if that is
    /// not where they were.
    #[must_use]
    pub const fn place(self) -> Option<&'static str> {
        match self {
            Self::NoRoom | Self::RoomExists | Self::RoomWithoutName => Some(serving::NAMES),
            Self::AskFirst => Some(serving::ASK),
            _ => None,
        }
    }
}

/// For the script: the answer to this form may come when a motor is there. It
/// waits for that, and says meanwhile that something is moving.
const MOVES: Attribute<'static> = ("data-moves", "yes");

/// The class of a section with a room.
const ROOM: Option<&str> = Some("room");

/// A part of a page: a heading and the devices under it.
struct Section<'a> {
    id: String,
    class: Option<&'static str>,
    heading: &'a str,
    icon: Option<&'a str>,
    /// The id of the room this is, if the heading leads to its page.
    room: Option<&'a str>,
    devices: Vec<&'a Entity>,
}

impl Pages<'_> {
    /// The page of the home: its favourites and scenes, then its rooms, one
    /// tile for each device.
    ///
    /// What the dashboard names and the home does not have is left out. So are
    /// the cards nothing is drawn for yet: the summary of a room, the voice
    /// assistant and everything for developers. A room without a device is a
    /// link at the end. A home with nothing to show says how its first device
    /// gets in.
    #[must_use]
    pub fn home(&self, view: &HomeView<'_>) -> String {
        let dashboard = view.dashboard.for_mode(view.mode);
        let sections = sections(view.home, &dashboard, self.lang);
        let address = Address::Home;
        self.document(&self.theme.brand, Some(&address), |body| {
            body.element("header", &[], |header| {
                header.text_in("h1", &[ANY_DIRECTION], &self.theme.brand);
                if view.has_energy {
                    let label = words::ENERGY.text(self.lang);
                    header.element("nav", &[("aria-label", label)], |nav| {
                        nav.text_in("a", &[("href", serving::ENERGY)], label);
                    });
                }
            });
            body.element("main", &[], |main| {
                self.ways_to_plans(main, view);
                if sections.is_empty() {
                    self.first_device(main, view.device_sign_in);
                    self.way_to_new_devices(main);
                } else {
                    let kinds = Kinds::among(view.home.entities(), view.states);
                    self.together(main, &kinds, &address);
                    self.links(main, &sections);
                    for section in &sections {
                        self.section(main, section, view.states, &address);
                    }
                    self.way_to_new_devices(main);
                    self.other_rooms(main, view.home);
                }
                self.unshown(main, view.home.unshown());
            });
            self.below(body, &address);
        })
    }

    /// The names of what is in the home and has no tile. Whoever has just added a
    /// robot would look for it otherwise.
    fn unshown(&self, main: &mut Markup, devices: &[Unshown]) {
        if devices.is_empty() {
            return;
        }
        main.text_in("h2", &[], words::NOT_SHOWN.text(self.lang));
        main.element("p", &[("class", "nothing")], |p| {
            for (number, device) in devices.iter().enumerate() {
                p.text(if number == 0 { "" } else { ", " });
                let unnamed = words::DEVICE_WITHOUT_NAME.text(self.lang);
                name_in(p, shown(&device.name, unnamed));
                if let Some(room) = &device.room {
                    p.text(" (");
                    name_in(p, shown(room, words::ROOM_WITHOUT_NAME.text(self.lang)));
                    p.text(")");
                }
            }
        });
    }

    /// The links at the top of a page: to the home, and to `room` if what the
    /// page is about is in one.
    fn ways_back(&self, body: &mut Markup, room: Option<&Area>) {
        body.element("header", &[], |header| {
            let label = words::WAY_BACK.text(self.lang);
            header.element("nav", &[("aria-label", label)], |nav| {
                nav.element("a", &[("href", serving::HOME)], |a| {
                    a.drawing(icon::drawing("house", false));
                    a.text_in("span", &[ANY_DIRECTION], &self.theme.brand);
                });
                if let Some(room) = room {
                    let name = shown(&room.name, words::ROOM_WITHOUT_NAME.text(self.lang));
                    let path = Address::Room(room.id.clone()).path();
                    nav.text_in("a", &[("href", &path), ANY_DIRECTION], name);
                }
            });
        });
    }

    /// What is at the end of a page with devices on it. The way out is at the
    /// end of the home alone.
    fn below(&self, body: &mut Markup, address: &Address) {
        body.element("footer", &[], |footer| {
            let still = words::STANDS_STILL.text(self.lang);
            footer.text_in("p", &[("class", "still")], still);
            if *address == Address::Home {
                let link = [("href", serving::SIGN_OUT)];
                footer.text_in("a", &link, words::SIGN_OUT.text(self.lang));
            }
        });
        // The script puts a text into these two. A screen reader says what
        // changes in them, once it is done with what it is saying.
        let spoken = [("id", "spoken"), ("class", "unseen"), ("role", "status")];
        body.text_in("div", &spoken, "");
        let why = self.why();
        let role = why.as_ref().map_or("status", |_| "alert");
        let notice = [("id", "notice"), ("class", "notice"), ("role", role)];
        body.text_in("div", &notice, &why.unwrap_or_default());
    }

    /// Why the form before has led to nothing ([`Pages::refused`]): what
    /// somebody notices, and what to try next.
    fn why(&self) -> Option<String> {
        let problem = self.refused?;
        let sentences = [problem.words().0, problem.next_here()];
        let [what, next] = sentences.map(|words| words.text(self.lang));
        Some(format!("{what}. {next}"))
    }

    /// The tile of one device, the way it is in the page of the home. `state`
    /// is as in [`HomeView::states`].
    #[must_use]
    pub fn tile(&self, entity: &Entity, state: Option<&EntityState>) -> String {
        let mut markup = Markup::default();
        self.tile_in(&mut markup, entity, state, serving::ACTION);
        markup.finish()
    }

    /// The page for signing in.
    #[must_use]
    pub fn sign_in(&self, entry: Entry<'_>) -> String {
        const MESSAGE: &str = "message";
        let says = |words: Words| words.text(self.lang);
        let title = format!("{} – {}", says(words::SIGN_IN), self.theme.brand);
        self.card(&title, |main| {
            main.text_in("h1", &[], says(words::SIGN_IN));
            let mut name = vec![
                ("id", field::NAME),
                ("name", field::NAME),
                ("type", "text"),
                ("autocomplete", "username"),
                // A phone would begin the name with a capital letter and
                // correct the rest.
                ("autocapitalize", "none"),
                ("spellcheck", "false"),
                ("required", ""),
            ];
            let mut password = vec![
                ("id", field::PASSWORD),
                ("name", field::PASSWORD),
                ("type", "password"),
                ("autocomplete", "current-password"),
                ("required", ""),
            ];
            let (value, message): (_, &[Words]) = match entry {
                Entry::First { name } => (name, &[]),
                Entry::Wrong { name } => (name, &[words::WRONG_ENTRY]),
                Entry::WrongAgain { name } => (name, &[words::WRONG_ENTRY, words::SLOW_ENTRY]),
                Entry::Later { name } => (name, &[words::LATER_ENTRY]),
                Entry::Failed { name } => (name, &[words::FAILED]),
                Entry::NoCookie { name } => (name, &[words::NO_COOKIE_ENTRY]),
                Entry::OutForNow { name } => (name, &[words::OUT_FOR_NOW]),
            };
            name.push(("value", value));
            if !message.is_empty() {
                let attributes = [("id", MESSAGE), ("class", "wrong"), ("role", "alert")];
                let sentences: Vec<_> = message.iter().map(|words| says(*words)).collect();
                main.text_in("p", &attributes, &sentences.join(" "));
            }
            if let Entry::Wrong { .. } | Entry::WrongAgain { .. } = entry {
                password.extend([("aria-invalid", "true"), ("aria-describedby", MESSAGE)]);
            }
            let form = [("method", "post"), ("action", serving::SIGN_IN)];
            main.element("form", &form, |form| {
                hidden(form, field::TOKEN, self.form_token);
                form.text_in("label", &[("for", field::NAME)], says(words::NAME));
                form.void("input", &name);
                form.text_in("label", &[("for", field::PASSWORD)], says(words::PASSWORD));
                form.void("input", &password);
                let button = [("class", "main"), ("type", "submit")];
                form.text_in("button", &button, says(words::SIGN_IN));
            });
            main.element("details", &[], |details| {
                details.text_in("summary", &[], says(words::FORGOTTEN));
                details.text_in("p", &[], says(words::FORGOTTEN_OTHERS));
                details.element("p", &[], |p| {
                    let text = says(words::FORGOTTEN_HUB);
                    let (before, after) = text.split_once("{}").unwrap_or((text, ""));
                    p.text(before);
                    name_in(p, serving::SIGN_IN_FILE);
                    p.text(after);
                });
            });
        })
    }

    /// The page for when something went wrong. It is sent with
    /// [`Problem::status`].
    #[must_use]
    pub fn problem(&self, problem: Problem) -> String {
        let (what, next) = problem.words();
        let title = format!("{} – {}", what.text(self.lang), self.theme.brand);
        self.card(&title, |main| {
            main.text_in("h1", &[], what.text(self.lang));
            main.text_in("p", &[("class", "next")], next.text(self.lang));
            let back = [("class", "main"), ("href", serving::HOME)];
            main.text_in("a", &back, words::BACK_HOME.text(self.lang));
        })
    }

    /// A page with one card in the middle and the name of the home above it.
    pub(crate) fn card(&self, title: &str, content: impl FnOnce(&mut Markup)) -> String {
        self.document(title, None, |body| {
            body.element("header", &[("class", "brand")], |header| {
                name_in(header, &self.theme.brand);
            });
            body.element("main", &[("class", "card")], content);
        })
    }

    /// A whole document. One with an address has devices on it, and the script.
    fn document(
        &self,
        title: &str,
        address: Option<&Address>,
        content: impl FnOnce(&mut Markup),
    ) -> String {
        let mut document = Markup::default();
        document.element("html", &[("lang", self.lang.tag())], |html| {
            html.element("head", &[], |head| {
                self.head(head, title, address.is_some());
            });
            let Some(address) = address else {
                html.element("body", &[], content);
                return;
            };
            let (events, forms) = (address.events(), address.forms());
            let patience = live::PATIENCE.as_secs().to_string();
            let says = |words: Words| words.text(self.lang);
            let connection = [
                ("data-connection", "none"),
                ("data-script", "none"),
                ("data-events", &*events),
                ("data-forms", &*forms),
                ("data-patience", &*patience),
                ("data-lost", says(words::LOST)),
                ("data-back", says(words::BACK)),
                ("data-failed", says(words::FAILED)),
                ("data-unheard", says(words::NO_REACTION)),
                ("data-moving", says(words::MOVING)),
            ];
            html.element("body", &connection, |body| {
                self.place_of_alarms(body);
                content(body);
            });
        });
        format!("<!doctype html>{}", document.finish())
    }

    fn head(&self, head: &mut Markup, title: &str, live: bool) {
        head.void("meta", &[("charset", "utf-8")]);
        let viewport = "width=device-width, initial-scale=1";
        head.void("meta", &[("name", "viewport"), ("content", viewport)]);
        head.text_in("title", &[], title);
        head.void(
            "meta",
            &[("name", "color-scheme"), ("content", "light dark")],
        );
        for (mode, media) in [
            (Mode::Light, "(prefers-color-scheme: light)"),
            (Mode::Dark, "(prefers-color-scheme: dark)"),
        ] {
            let page = self.theme.palette(mode).page.to_string();
            let attributes = [
                ("name", "theme-color"),
                ("media", media),
                ("content", &page),
            ];
            head.void("meta", &attributes);
        }
        head.void(
            "link",
            &[("rel", "icon"), ("href", &serving::icon_address())],
        );
        for sheet in [
            serving::colours_address(self.theme),
            serving::style_sheet_address(),
        ] {
            head.void("link", &[("rel", "stylesheet"), ("href", &sheet)]);
        }
        if live {
            let script = [("src", &*serving::script_address()), ("defer", "")];
            head.text_in("script", &script, "");
        }
    }

    /// Links to the rooms, if there are so many that one has to look for
    /// them.
    fn links(&self, main: &mut Markup, sections: &[Section<'_>]) {
        let rooms = || sections.iter().filter(|section| section.class == ROOM);
        if rooms().count() < ROOMS_WITH_LINKS {
            return;
        }
        let label = words::ROOMS.text(self.lang);
        main.element("nav", &[("aria-label", label)], |nav| {
            for room in rooms() {
                let to = format!("#{}", room.id);
                nav.text_in("a", &[("href", &to), ANY_DIRECTION], room.heading);
            }
        });
    }

    fn section(
        &self,
        main: &mut Markup,
        section: &Section<'_>,
        states: &HashMap<String, EntityState>,
        address: &Address,
    ) {
        let forms = address.forms();
        let mut attributes = vec![("aria-labelledby", &*section.id)];
        if let Some(class) = section.class {
            attributes.push(("class", class));
        }
        main.element("section", &attributes, |part| {
            let mut heading = vec![("id", &*section.id)];
            if let Address::Room(_) = address {
                // The name of the room is above it already.
                heading.push(("class", "unseen"));
            }
            part.element("h2", &heading, |h2| {
                if let Some(icon) = section.icon {
                    h2.drawing(icon::drawing(icon, false));
                }
                if let Some(room) = section.room {
                    let page = Address::Room(room.to_owned()).path();
                    h2.text_in("a", &[("href", &page), ANY_DIRECTION], section.heading);
                } else {
                    h2.text_in("span", &[ANY_DIRECTION], section.heading);
                }
            });
            // A list without its bullets is no list for some screen readers,
            // unless it says that it is one.
            part.element("ul", &[("role", "list")], |list| {
                for entity in &section.devices {
                    let place = format!("{}-{}", section.id, anchor(&entity.id));
                    let attributes = [("id", &*place), ("data-entity", &*entity.id)];
                    let action = format!("{forms}#{place}");
                    list.element("li", &attributes, |li| {
                        self.tile_in(li, entity, states.get(&entity.id), &action);
                    });
                }
            });
        });
    }

    /// One tile. Its forms go to `action`. On a page that has the id of the
    /// element around the tile, for a browser that loads the page again after a
    /// button and has to find it.
    fn tile_in(
        &self,
        markup: &mut Markup,
        entity: &Entity,
        state: Option<&EntityState>,
        action: &str,
    ) {
        let unknown = EntityState::unavailable();
        let state = state.unwrap_or(&unknown);
        let tile = viewmodel::tile(entity, state, self.lang);
        let name = shown(&tile.name, words::DEVICE_WITHOUT_NAME.text(self.lang));
        let hidden_fields = |form: &mut Markup, action: &str| {
            hidden(form, field::ENTITY, &entity.id);
            hidden(form, field::ACTION, action);
            hidden(form, field::TOKEN, self.form_token);
        };
        let icon = |markup: &mut Markup| {
            markup.element("span", &[("class", "icon")], |span| {
                span.drawing(icon::drawing(&tile.icon, tile.active));
            });
        };

        let asks = |kind| viewmodel::asks_first(entity.domain, state, kind);
        let is_a_scene = entity.domain == Domain::Scene;
        // A scene is one large button, unless it has a question.
        if let (true, [run], false) = (is_a_scene, &*tile.actions, asks(ActionKind::Run)) {
            let attributes = [
                ("class", "tile scene"),
                ("method", "post"),
                ("action", action),
                MOVES,
            ];
            markup.element("form", &attributes, |form| {
                hidden_fields(form, run.kind.word());
                form.element("button", &[("type", "submit")], |button| {
                    icon(button);
                    button.text_in("span", &[("class", "name"), ANY_DIRECTION], name);
                    let caption = run.kind.caption(self.lang);
                    button.text_in("span", &[("class", "caption")], caption);
                });
            });
            return;
        }

        markup.element("div", &looks(entity, state, &tile), |div| {
            icon(div);
            div.element("div", &[("class", "about")], |about| {
                // It leads to the page of the device from everywhere on the
                // tile but the button.
                let page = Address::Device(entity.id.clone()).path();
                about.element("h3", &[], |h3| {
                    h3.text_in("a", &[("href", &page), ANY_DIRECTION], name);
                });
                self.status(about, entity, state, &tile);
            });
            for one in tile.actions.iter().filter(|one| !asks(one.kind)) {
                let mut attributes = vec![("method", "post"), ("action", action)];
                if entity.domain.has_a_motor() {
                    attributes.push(MOVES);
                }
                div.element("form", &attributes, |form| {
                    hidden_fields(form, one.kind.word());
                    form.element("button", &[("type", "submit")], |button| {
                        button.text(one.kind.caption(self.lang));
                        // In a list of all buttons this is the lamp in the
                        // hall, not one of ten that say "Turn on".
                        button.element("span", &[("class", "unseen")], |span| {
                            span.text(": ");
                            name_in(span, name);
                        });
                    });
                });
            }
            for one in tile.actions.iter().filter(|one| asks(one.kind)) {
                self.question(
                    div,
                    entity,
                    one.kind,
                    action,
                    state.list(OPENS),
                    Place::Tile,
                );
            }
        });
    }

    /// What a device says about itself, and what to try if it does not.
    fn status(&self, about: &mut Markup, entity: &Entity, state: &EntityState, tile: &Tile) {
        let silent = !state.answers(entity.domain);
        let mut status = tile.status.clone();
        let is_warm = || state.number("current_temperature").is_some();
        if entity.domain == Domain::Climate && !silent && state.has_state() && is_warm() {
            // The temperature alone does not say whether it is on.
            status = format!("{status} · {}", viewmodel::does(state, self.lang));
        }
        if !status.is_empty() {
            about.text_in("p", &[("class", "status"), ANY_DIRECTION], &status);
        }
        if state.text(UNHEARD).is_some() {
            let hint = words::NEVER_HEARD.text(self.lang);
            about.text_in("p", &[("class", "hint")], hint);
        }
        if let (true, Some(hint)) = (silent, hint(entity.domain)) {
            about.text_in("p", &[("class", "hint")], hint.text(self.lang));
        }
    }

    /// The page of a home that has no device yet: how the first one gets in.
    fn first_device(&self, main: &mut Markup, sign_in: DeviceSignIn<'_>) {
        let says = |words: Words| words.text(self.lang);
        main.element("section", &[("class", "start")], |start| {
            start.text_in("p", &[], Phrase::EmptyHome.text(self.lang));
            start.text_in("h2", &[], says(words::FIRST_DEVICE));
            start.element("ol", &[], |steps| {
                steps.text_in("li", &[], says(words::STEP_WIFI));
                steps.element("li", &[], |step| {
                    step.text(says(words::STEP_ENTER));
                    self.what_a_device_needs(step, sign_in);
                });
                steps.text_in("li", &[], says(words::STEP_APPEARS));
            });
        });
    }

    /// What somebody enters in the settings of a device.
    fn what_a_device_needs(&self, markup: &mut Markup, sign_in: DeviceSignIn<'_>) {
        let says = |words: Words| words.text(self.lang);
        markup.element("dl", &[], |facts| {
            facts.text_in("dt", &[], says(words::ADDRESS));
            facts.element("dd", &[], |dd| name_in(dd, sign_in.address));
            facts.text_in("dt", &[], says(words::NAME));
            facts.element("dd", &[], |dd| name_in(dd, sign_in.name));
            facts.text_in("dt", &[], says(words::PASSWORD));
            facts.element("dd", &[], |dd| {
                let text = says(words::PASSWORD_FILE);
                let (before, after) = text.split_once("{}").unwrap_or((text, ""));
                dd.text(before);
                name_in(dd, sign_in.password_file);
                dd.text(after);
            });
        });
    }
}

/// The sections of the home's page, without those that would be empty.
fn sections<'a>(home: &'a Home, dashboard: &'a Dashboard, lang: Lang) -> Vec<Section<'a>> {
    let known: HashMap<&str, &Entity> = home
        .entities()
        .iter()
        .map(|entity| (entity.id.as_str(), entity))
        .collect();
    let without_name = words::ROOM_WITHOUT_NAME.text(lang);
    let mut rooms: Vec<Section<'_>> = dashboard
        .views
        .iter()
        .zip(1..)
        .map(|(view, number)| Section {
            id: format!("room-{number}"),
            class: ROOM,
            heading: shown(&view.title, without_name),
            icon: Some(&view.icon),
            room: view.room.as_deref(),
            devices: found(&known, view.cards.iter().flat_map(devices_of)),
        })
        .collect();
    // The alarm has a place of its own. It is only in a room if somebody has
    // brought it there.
    for room in rooms.iter_mut().filter(|room| room.room.is_none()) {
        room.devices.retain(|entity| entity.domain != Domain::Alarm);
    }
    // A scene has its place above. Only a room with nothing else keeps it, for
    // the way there.
    for room in &mut rooms {
        if room
            .devices
            .iter()
            .any(|entity| !is_above(entity, dashboard))
        {
            room.devices.retain(|entity| !is_above(entity, dashboard));
        }
    }
    rooms.retain(|room| !room.devices.is_empty());

    // In a small home the favourites may be all there is. They are not shown
    // twice then.
    let favourites = dashboard.favorites.iter().map(|one| &one.entity_id);
    let mut favourites = found(&known, favourites);
    let repeats_everything = rooms
        .iter()
        .flat_map(|room| &room.devices)
        .filter(|entity| entity.domain != Domain::Scene)
        .all(|entity| favourites.contains(entity));
    if repeats_everything && !rooms.is_empty() {
        favourites.clear();
    }

    let alarms = home.entities().iter();
    let mut sections = vec![
        Section {
            id: "guard".to_owned(),
            class: None,
            heading: words::ALARM.text(lang),
            icon: None,
            room: None,
            devices: alarms
                .filter(|entity| entity.domain == Domain::Alarm)
                .collect(),
        },
        Section {
            id: "favourites".to_owned(),
            class: None,
            heading: Phrase::Favorites.text(lang),
            icon: None,
            room: None,
            devices: favourites,
        },
        Section {
            id: "scenes".to_owned(),
            class: Some("scenes"),
            heading: Phrase::Scenes.text(lang),
            icon: None,
            room: None,
            devices: found(&known, &dashboard.scenes),
        },
    ];
    sections.retain(|section| !section.devices.is_empty());
    sections.extend(rooms);
    sections
}

/// Whether `entity` is a scene that is above the rooms.
fn is_above(entity: &Entity, dashboard: &Dashboard) -> bool {
    entity.domain == Domain::Scene && dashboard.scenes.contains(&entity.id)
}

/// The devices behind `ids`, each once.
fn found<'a, 'i>(
    known: &HashMap<&str, &'a Entity>,
    ids: impl IntoIterator<Item = &'i String>,
) -> Vec<&'a Entity> {
    let mut found: Vec<&Entity> = Vec::new();
    for id in ids {
        if let Some(entity) = known.get(id.as_str()) {
            if !found.iter().any(|other| other.id == entity.id) {
                found.push(entity);
            }
        }
    }
    found
}

/// The devices a card shows. A new kind of card has to be entered here, on
/// one side or the other.
fn devices_of(card: &Card) -> &[String] {
    match card {
        Card::Entity { entity_id }
        | Card::Button { entity_id }
        | Card::Thermostat { entity_id }
        | Card::Cover { entity_id }
        | Card::Light { entity_id }
        | Card::Camera { entity_id }
        | Card::SensorGraph { entity_id }
        | Card::Scene { entity_id } => std::slice::from_ref(entity_id),
        Card::Glance { entity_ids } => entity_ids,
        // Nothing is drawn for these yet.
        Card::AreaSummary { .. }
        | Card::Jarvis
        | Card::RawEntity { .. }
        | Card::ClusterTopology
        | Card::ClusterMetrics
        | Card::ServiceLb
        | Card::Logs { .. }
        | Card::Storage
        | Card::WorkloadList
        | Card::IngressRoutes
        | Card::StorageStatus
        | Card::SecurityStatus => &[],
    }
}

/// What to try with a device that does not answer. For a scene there is
/// nothing.
const fn hint(domain: Domain) -> Option<Words> {
    match domain {
        Domain::Light
        | Domain::Switch
        | Domain::Fan
        | Domain::Cover
        | Domain::Climate
        | Domain::Camera
        | Domain::MediaPlayer
        | Domain::Alarm => Some(words::CHECK_POWER),
        Domain::Lock | Domain::Sensor | Domain::BinarySensor => Some(words::CHECK_BATTERY),
        Domain::Scene => None,
    }
}

/// The attributes of the tile of a device: how it looks, whether people come in
/// by it, and whether it only measures. Somebody who listens to the page does not
/// want to hear every tenth of a degree.
fn looks(entity: &Entity, state: &EntityState, tile: &Tile) -> Vec<Attribute<'static>> {
    let silent = !state.answers(entity.domain);
    let class = match (silent, tile.active) {
        (true, _) => "tile silent",
        (false, true) => "tile on",
        (false, false) => "tile",
    };
    let mut attributes = vec![("class", class)];
    if state.text("assumed_state").is_some() {
        // It has nothing to say about what it is asked for.
        attributes.push(("data-guess", "yes"));
    }
    if matches!(entity.domain, Domain::Sensor | Domain::Climate) && !silent {
        attributes.push(("data-measures", "yes"));
    }
    if viewmodel::is_an_entrance(entity.domain, state) {
        attributes.push(("data-door", "yes"));
    }
    if entity.domain == Domain::Alarm && !silent && is_loud(state) {
        attributes.push(("data-loud", "yes"));
    }
    attributes
}

/// A field of a form that nobody sees.
fn hidden(form: &mut Markup, name: &str, value: &str) {
    form.void(
        "input",
        &[("type", "hidden"), ("name", name), ("value", value)],
    );
}

/// For an element that holds a name and nothing else: the name says which way
/// it runs. A `<bdi>` in the element would do the same, but Chromium does not
/// hyphenate the first word in one.
const ANY_DIRECTION: (&str, &str) = ("dir", "auto");

/// A name in the middle of a line.
fn name_in(markup: &mut Markup, name: &str) {
    markup.text_in("bdi", &[], name);
}

/// `name`, or `instead` if there is nothing to see in it.
fn shown<'n>(name: &'n str, instead: &'n str) -> &'n str {
    if name.chars().all(is_unseen) {
        instead
    } else {
        name
    }
}

/// Blanks, and the marks that only say where a line may break or which way a
/// text runs.
fn is_unseen(character: char) -> bool {
    character.is_whitespace()
        || character.is_control()
        || matches!(
            character,
            '\u{ad}'
                | '\u{61c}'
                | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
        )
}

/// The id of a device as a part of an id on the page, in characters that an
/// address has as they are (RFC 3986, section 2.3). Every other byte is `~`
/// and two digits, so two devices never get the same.
fn anchor(id: &str) -> String {
    let mut anchor = String::with_capacity(id.len());
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._".contains(&byte) {
            anchor.push(char::from(byte));
        } else {
            // Writing to a string does not fail.
            let _ = write!(anchor, "~{byte:02x}");
        }
    }
    anchor
}
