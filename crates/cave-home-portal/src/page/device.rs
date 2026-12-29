// SPDX-License-Identifier: Apache-2.0
//! The page of one device: how it is and since when, what can be set, and what
//! else the same device measures or does.
//!
//! What can be set is for [`crate::control`] to say. All of it are forms, so
//! that it works without a script. A slider has a button at each end that goes
//! a step further, and another one that sends where the slider is. The script
//! hides that one and sends by itself.

use super::question::Place;
use super::{ANY_DIRECTION, MOVES, Pages, Section, hidden, looks, shown};
use crate::area::{Area, Domain, Entity};
use crate::control::{self, Choice, Control, Moves, Part};
use crate::html::{Attribute, Markup};
use crate::icon;
use crate::label::{Lang, Phrase};
use crate::moment::Moment;
use crate::palette::Colour;
use crate::player;
use crate::serving::{Address, field};
use crate::viewmodel::{self, ActionKind, EntityState, OPENS};
use crate::words::{self, Words};
use std::collections::HashMap;

/// What the page of one device shows.
#[derive(Clone, Copy)]
pub struct DeviceView<'a> {
    /// The device, for its name, its kind and its room.
    pub device: &'a Entity,
    /// When its state has changed last.
    pub changed: Option<Moment>,
    /// What else belongs to the same device: the temperature next to the
    /// motion.
    pub others: &'a [Entity],
    /// The state of each of them, by its id. One without a state is shown like
    /// one that does not answer.
    pub states: &'a HashMap<String, EntityState>,
    /// The rooms of the home. The device can be brought to any of them.
    pub rooms: &'a [Area],
}

/// The id of the part of the page that is about the device alone.
const HERE: &str = "here";

/// The id of its name.
const NAME: &str = "device";

/// For the script: the device is asked while a finger still moves, and not only
/// when it lets go.
const FOLLOWS: Attribute<'static> = ("data-follows", "yes");

/// The colour the field for all others has when the light shows none.
const NO_COLOUR: Colour = control::PLAIN_WHITE;

/// Where the forms of a device go, and what each of them sends.
pub(super) struct Forms<'a> {
    pub address: String,
    pub device: &'a str,
    pub token: &'a str,
    /// Whether the device has a motor.
    moves: bool,
}

impl Forms<'_> {
    /// A form that asks for `word`. What it sends besides is in `content`.
    pub(super) fn form(
        &self,
        markup: &mut Markup,
        attributes: &[Attribute<'_>],
        word: &str,
        content: impl FnOnce(&mut Markup),
    ) {
        let mut all = vec![("method", "post"), ("action", &*self.address)];
        if self.moves {
            all.push(MOVES);
        }
        all.extend_from_slice(attributes);
        markup.element("form", &all, |form| {
            hidden(form, field::ENTITY, self.device);
            hidden(form, field::ACTION, word);
            hidden(form, field::TOKEN, self.token);
            content(form);
        });
    }
}

/// A slider with a button at each end.
pub(super) struct Slider {
    /// The word for it in a form, and its id.
    pub word: &'static str,
    pub label: Words,
    /// Where it begins. All of them end at 100.
    pub least: u8,
    pub now: Option<u8>,
    /// What it stands for now, in words.
    pub says: Option<String>,
    pub buttons: [Words; 2],
    /// How far a button moves it, and to where, `None` where nobody knows from
    /// where.
    pub step: u8,
    pub steps: [Option<u8>; 2],
    /// What its ends mean, if that is not nothing and all.
    pub ends: Option<[Words; 2]>,
    /// Whether the device hears of every place on the way of a finger.
    pub follows: bool,
}

/// How far a button moves most sliders.
const TEN: u8 = 10;

impl Pages<'_> {
    /// The page of one device.
    #[must_use]
    pub fn device(&self, view: &DeviceView<'_>) -> String {
        let DeviceView {
            device,
            changed,
            others,
            states,
            rooms,
        } = *view;
        let address = Address::Device(device.id.clone());
        let name = shown(&device.name, words::DEVICE_WITHOUT_NAME.text(self.lang));
        let title = format!("{name} – {}", self.theme.brand);
        let room = rooms
            .iter()
            .find(|room| device.area.as_deref() == Some(&*room.id));
        self.document(&title, Some(&address), |body| {
            self.ways_back(body, room);
            body.element("main", &[], |main| {
                let place = [
                    ("id", HERE),
                    ("data-entity", &*device.id),
                    ("data-panel", "yes"),
                    ("aria-labelledby", NAME),
                ];
                main.element("section", &place, |section| {
                    self.panel_in(section, device, states.get(&device.id), changed);
                });
                if !others.is_empty() {
                    let others = Section {
                        id: "same-device".to_owned(),
                        class: None,
                        heading: words::SAME_DEVICE.text(self.lang),
                        icon: None,
                        room: None,
                        devices: others.iter().collect(),
                    };
                    self.section(main, &others, states, &address);
                }
                let action = format!("{}#{HERE}", address.forms());
                self.name_and_room(main, device, !others.is_empty(), rooms, &action);
            });
            self.below(body, &address);
        })
    }

    /// The part of the page of `device` that is about the device alone, the way
    /// it is in the page. `state` is as in [`DeviceView::states`].
    #[must_use]
    pub fn panel(
        &self,
        device: &Entity,
        state: Option<&EntityState>,
        changed: Option<Moment>,
    ) -> String {
        let mut markup = Markup::default();
        self.panel_in(&mut markup, device, state, changed);
        markup.finish()
    }

    fn panel_in(
        &self,
        markup: &mut Markup,
        device: &Entity,
        state: Option<&EntityState>,
        changed: Option<Moment>,
    ) {
        let unknown = EntityState::unavailable();
        let state = state.unwrap_or(&unknown);
        let controls = control::controls(device.domain, state);
        let address = Address::Device(device.id.clone());
        let forms = Forms {
            address: format!("{}#{HERE}", address.forms()),
            device: &device.id,
            token: self.form_token,
            moves: device.domain.has_a_motor(),
        };
        let tile = viewmodel::tile(device, state, self.lang);
        markup.element("div", &[("class", "panel")], |panel| {
            panel.element("div", &looks(device, state, &tile), |div| {
                div.element("span", &[("class", "icon")], |span| {
                    span.drawing(icon::drawing(&tile.icon, tile.active));
                });
                div.element("div", &[("class", "about")], |about| {
                    let name = shown(&tile.name, words::DEVICE_WITHOUT_NAME.text(self.lang));
                    about.text_in("h1", &[("id", NAME), ANY_DIRECTION], name);
                    self.status(about, device, state, &tile);
                    self.facts(about, state, &controls);
                    if device.domain == Domain::MediaPlayer {
                        for what in player::plays(state) {
                            about.text_in("p", &[("class", "facts"), ANY_DIRECTION], what);
                        }
                    }
                    if let Some(changed) = changed {
                        let said = words::LAST_CHANGE.text(self.lang);
                        let said = said.replace("{}", &changed.text(self.lang));
                        about.text_in("p", &[("class", "hint")], &said);
                    }
                });
                let asks = |kind| viewmodel::asks_first(device.domain, state, kind);
                if let Some(Control::Move(part @ Part::Cover, moves)) = controls.first() {
                    if asks(ActionKind::Open) {
                        let place = if controls.contains(&Control::ALittle) {
                            Place::PageOfOneThatStops
                        } else {
                            Place::Page
                        };
                        self.moves_of_a_door(div, &forms, device, *moves, place);
                    } else {
                        self.moves(div, &forms, *part, *moves);
                    }
                }
                if device.domain == Domain::Cover {
                    // The button of its tile does not know what it can do.
                    return;
                }
                let buttons = match controls.first() {
                    Some(Control::Player(buttons)) => &**buttons,
                    _ => &[],
                };
                let on_its_tile = tile.actions.iter().map(|action| action.kind);
                for one in on_its_tile.filter(|kind| !buttons.contains(kind)) {
                    if asks(one) {
                        self.question(
                            div,
                            device,
                            one,
                            &forms.address,
                            state.list(OPENS),
                            Place::Page,
                        );
                        continue;
                    }
                    forms.form(div, &[], one.word(), |form| {
                        let button = [("type", "submit")];
                        form.text_in("button", &button, one.caption(self.lang));
                    });
                }
                self.buttons_of_a_player(div, &forms, buttons);
            });
            for control in &controls {
                self.control(panel, &forms, control, &controls);
            }
        });
    }

    /// How bright a light is and in which colour, or how far a blind is open.
    fn facts(&self, about: &mut Markup, state: &EntityState, controls: &[Control]) {
        let percent = |now| self.percent(now);
        let mut spot = None;
        let mut facts = Vec::new();
        for control in controls {
            match control {
                Control::Brightness(Some(now @ 1..))
                | Control::Speed(Some(now @ 1..))
                | Control::Position(Part::Cover, Some(now @ 1..=99)) => facts.push(percent(*now)),
                Control::White(Some(_)) => {
                    let kelvin = state.number("color_temp_kelvin").map(control::white);
                    facts.extend(kelvin.map(|white| white.text(self.lang).to_owned()));
                }
                Control::Colour(Some(now)) => {
                    spot = Some(*now);
                    facts.push(control::name(*now).text(self.lang).to_owned());
                }
                Control::Move(Part::Cover, _)
                    if viewmodel::is_an_entrance(Domain::Cover, state) =>
                {
                    // It has no slider that says it.
                    let now = state.number("position").map(control::nearest);
                    facts.extend(now.filter(|now| (1..=99).contains(now)).map(percent));
                }
                _ => {}
            }
        }
        if facts.is_empty() {
            return;
        }
        about.element("p", &[("class", "facts")], |p| {
            if let Some(colour) = spot {
                p.spot(colour);
            }
            p.text(&facts.join(" · "));
        });
    }

    /// Something that can be set. `all` are the controls it is one of.
    fn control(&self, panel: &mut Markup, forms: &Forms<'_>, control: &Control, all: &[Control]) {
        let buttons_of = |of: Part| {
            all.iter().find_map(|control| match control {
                Control::Move(part, moves) if *part == of => Some(*moves),
                _ => None,
            })
        };
        match control {
            Control::Brightness(now) => {
                let slider = self.above_off(*now);
                self.slider(panel, forms, &slider, |_| {});
            }
            Control::White(now) => {
                let slider = Slider {
                    word: control::WHITE,
                    label: words::WHITE_LIGHT,
                    least: 0,
                    now: *now,
                    says: None,
                    buttons: [words::WARMER, words::COLDER],
                    step: TEN,
                    steps: control::steps(*now, 0, TEN),
                    ends: Some([words::WARM, words::COLD]),
                    follows: true,
                };
                self.slider(panel, forms, &slider, |_| {});
            }
            Control::Position(part, now) => {
                let moves = buttons_of(*part).filter(|_| *part == Part::Slats);
                self.how_far(panel, forms, *part, *now, moves);
            }
            Control::Move(Part::Slats, moves) => {
                // With a slider they are below that.
                let is_a_slider = |one: &Control| matches!(one, Control::Position(Part::Slats, _));
                if !all.iter().any(is_a_slider) {
                    panel.element("div", &[("class", "control")], |control| {
                        control.text_in("p", &[("class", "label")], self.says(words::SLATS));
                        self.moves(control, forms, Part::Slats, *moves);
                    });
                }
            }
            Control::Speed(now) => {
                let slider = Slider {
                    word: control::SPEED,
                    label: words::FAN_SPEED,
                    buttons: [words::SLOWER, words::FASTER],
                    // A motor takes its time for every new speed.
                    follows: false,
                    ..self.above_off(*now)
                };
                self.slider(panel, forms, &slider, |_| {});
            }
            Control::Speeds { now, all } => self.speeds(panel, forms, *now, all),
            // They are with the name of the device.
            Control::Move(Part::Cover, _) | Control::ALittle | Control::Player(_) => {}
            Control::Volume(volume) => self.volume(panel, forms, *volume),
            Control::Colour(now) => {
                let has_whites = all.iter().any(|one| matches!(one, Control::White(_)));
                self.colours(panel, forms, *now, !has_whites);
            }
            Control::Effect { now, all } => {
                let texts = [words::EFFECT, words::CHOOSE_EFFECT];
                let all = all.iter().map(|effect| (&**effect, &**effect)).collect();
                self.list(panel, forms, control::EFFECT, texts, now.as_deref(), all);
            }
            Control::Choice { of, now, all } => {
                self.choice(panel, forms, *of, now.as_deref(), all);
            }
            Control::Warmth(warmth) => self.warmth(panel, forms, warmth),
            Control::Code {
                is_of_digits,
                actions,
            } => {
                for action in actions {
                    self.code(panel, forms, *is_of_digits, *action);
                }
            }
            Control::Alarm {
                is_of_digits,
                actions,
                open,
            } => self.guard(panel, forms, *is_of_digits, actions, open),
        }
    }

    /// The slider of a light. It begins above "Off", which is another button.
    fn above_off(&self, now: Option<u8>) -> Slider {
        let off = Phrase::Off.text(self.lang);
        Slider {
            word: control::BRIGHTNESS,
            label: words::BRIGHTNESS,
            least: 1,
            now,
            says: now.map(|now| match now {
                0 => off.to_owned(),
                now => self.percent(now),
            }),
            buttons: [words::DARKER, words::BRIGHTER],
            step: TEN,
            // What is off can still be told to be more than that.
            steps: match now {
                Some(0) => [None, Some(TEN)],
                now => control::steps(now, 1, TEN),
            },
            ends: None,
            follows: true,
        }
    }

    /// Every speed of a fan with a few of them, `all` in percent. Up to three have
    /// a word, and more a number. Up to five are a button each, and more a list.
    fn speeds(&self, panel: &mut Markup, forms: &Forms<'_>, now: Option<u8>, all: &[u8]) {
        const LABEL: &str = "speeds";
        let name = |number: usize| match (all.len(), number) {
            (2 | 3, 1) => words::LOW.text(self.lang).to_owned(),
            (3, 2) => words::MEDIUM.text(self.lang).to_owned(),
            (2, 2) | (3, 3) => words::HIGH.text(self.lang).to_owned(),
            (_, number) => number.to_string(),
        };
        let speeds = (1..).zip(all);
        let speeds = speeds.map(|(number, percent)| (*percent, percent.to_string(), name(number)));
        let speeds: Vec<_> = speeds.collect();
        if all.len() > 5 {
            let choices = speeds.iter().map(|(_, value, name)| (&**value, &**name));
            let now = now.map(|now| now.to_string());
            let texts = [words::FAN_SPEED, words::CHOOSE];
            let word = control::SPEED;
            self.list(panel, forms, word, texts, now.as_deref(), choices.collect());
            return;
        }
        let attributes = [
            ("class", "control"),
            ("role", "group"),
            ("aria-labelledby", LABEL),
        ];
        panel.element("div", &attributes, |group| {
            let label = [("class", "label"), ("id", LABEL)];
            group.text_in("p", &label, self.says(words::FAN_SPEED));
            group.element("div", &[("class", "moves")], |row| {
                for (percent, value, name) in &speeds {
                    forms.form(row, &[], control::SPEED, |form| {
                        hidden(form, field::VALUE, value);
                        let is_now = now == Some(*percent);
                        let pressed = if is_now { "true" } else { "false" };
                        let button = [("type", "submit"), ("aria-pressed", pressed)];
                        form.text_in("button", &button, name);
                    });
                }
            });
        });
    }

    /// The slider for how far something is open, and below it its `moves` if they
    /// are nowhere else.
    fn how_far(
        &self,
        panel: &mut Markup,
        forms: &Forms<'_>,
        part: Part,
        now: Option<u8>,
        moves: Option<Moves>,
    ) {
        let slider = Slider {
            word: part.position(),
            label: match part {
                Part::Cover => words::HOW_FAR_OPEN,
                Part::Slats => words::SLATS,
            },
            least: 0,
            now,
            says: now.map(|now| self.percent(now)),
            buttons: [words::CLOSE_A_LITTLE, words::OPEN_A_LITTLE],
            step: TEN,
            steps: control::steps(now, 0, TEN),
            ends: None,
            // A motor that gets a new end three times a second would start anew
            // each time.
            follows: false,
        };
        self.slider(panel, forms, &slider, |below| {
            if let Some(moves) = moves {
                self.moves(below, forms, part, moves);
            }
        });
    }

    const fn says(&self, words: Words) -> &'static str {
        words.text(self.lang)
    }

    /// A number in percent, the way a language writes it.
    pub(super) fn percent(&self, now: u8) -> String {
        in_percent(self.lang).replace("{}", &now.to_string())
    }

    /// A slider, and `below` it what else there is for the same.
    pub(super) fn slider(
        &self,
        panel: &mut Markup,
        forms: &Forms<'_>,
        slider: &Slider,
        below: impl FnOnce(&mut Markup),
    ) {
        let mut attributes = vec![("class", "control")];
        if slider.ends.is_none() {
            attributes.push(("data-says", in_percent(self.lang)));
        }
        panel.element("div", &attributes, |control| {
            control.element(
                "label",
                &[("class", "label"), ("for", slider.word)],
                |label| {
                    label.text(self.says(slider.label));
                    if let Some([first, last]) = slider.ends {
                        let ends = [first, last].map(|end| self.says(end));
                        let ends = format!(" (0: {}, 100: {})", ends[0], ends[1]);
                        label.text_in("span", &[("class", "unseen")], &ends);
                    }
                },
            );
            if slider.ends.is_none() {
                // For the eye. The slider says it itself.
                let level = [("class", "level"), ("aria-hidden", "true")];
                let says = slider.says.as_deref().unwrap_or_default();
                control.text_in("span", &level, says);
            }
            control.element("div", &[("class", "slider")], |row| {
                self.step(row, forms, slider, 0);
                forms.form(row, &[("class", "slide")], slider.word, |form| {
                    let now = slider.now.unwrap_or_default().max(slider.least);
                    let (least, now) = (slider.least.to_string(), now.to_string());
                    let mut input = vec![
                        ("type", "range"),
                        ("id", slider.word),
                        ("name", field::VALUE),
                        ("min", &*least),
                        ("max", "100"),
                        ("value", &*now),
                    ];
                    if slider.word == control::WHITE {
                        input.push(("class", "white"));
                    }
                    if slider.follows {
                        input.push(FOLLOWS);
                    }
                    if let Some(says) = &slider.says {
                        input.push(("aria-valuetext", says));
                    } else if slider.now.is_none() {
                        // The handle stands somewhere. Where that is says
                        // nothing about the device.
                        input.push(("data-unknown", "yes"));
                        input.push(("aria-valuetext", self.says(words::UNKNOWN)));
                    }
                    form.void("input", &input);
                    self.set(form, slider.label);
                });
                self.step(row, forms, slider, 1);
            });
            if let Some(ends) = slider.ends {
                control.element("p", &[("class", "ends"), ("aria-hidden", "true")], |p| {
                    for end in ends {
                        p.text_in("span", &[], self.says(end));
                    }
                });
            }
            below(control);
        });
    }

    /// The button at one end of a slider: 0 is the left one.
    fn step(&self, row: &mut Markup, forms: &Forms<'_>, slider: &Slider, end: usize) {
        let to = slider.steps[end];
        let value = to.or(slider.now).unwrap_or_default().max(slider.least);
        let value = value.to_string();
        let by = format!("{}{}", ["-", ""][end], slider.step);
        let attributes = [("class", "step"), ("data-step", &*by)];
        forms.form(row, &attributes, slider.word, |form| {
            hidden(form, field::VALUE, &value);
            let mut button = vec![("type", "submit")];
            if to.is_none() {
                button.push(("disabled", ""));
            } else if to == slider.now {
                // It goes no further. The button keeps the focus.
                button.push(("aria-disabled", "true"));
            }
            form.element("button", &button, |button| {
                button.drawing(icon::drawing(["minus", "plus"][end], false));
                let says = self.says(slider.buttons[end]);
                button.text_in("span", &[("class", "unseen")], says);
            });
        });
    }

    /// The button that sends what a slider, a field or a list is at.
    pub(super) fn set(&self, form: &mut Markup, what: Words) {
        let button = [("type", "submit"), ("class", "set")];
        form.element("button", &button, |button| {
            button.text(self.says(words::SET));
            let what = format!(": {}", self.says(what));
            button.text_in("span", &[("class", "unseen")], &what);
        });
    }

    /// The buttons that open, stop and close a part of a cover.
    fn moves(&self, markup: &mut Markup, forms: &Forms<'_>, part: Part, moves: Moves) {
        let captions = [
            Phrase::ActionOpen.text(self.lang),
            self.says(words::STOP),
            Phrase::ActionClose.text(self.lang),
        ];
        let can = [moves.open, moves.stop, moves.close];
        if can == [None; 3] {
            return;
        }
        markup.element("div", &[("class", "moves")], |div| {
            for ((word, caption), can) in part.moves().into_iter().zip(captions).zip(can) {
                let Some(can) = can else {
                    continue;
                };
                forms.form(div, &[], word, |form| {
                    let mut button = vec![("type", "submit")];
                    if !can {
                        button.push(("aria-disabled", "true"));
                    }
                    form.element("button", &button, |button| {
                        button.text(caption);
                        if part == Part::Slats {
                            let of = format!(": {}", self.says(words::SLATS));
                            button.text_in("span", &[("class", "unseen")], &of);
                        }
                    });
                });
            }
        });
    }

    /// The same for what people come in by. The question is below the others:
    /// whoever wants to stop it finds that button where it was.
    fn moves_of_a_door(
        &self,
        markup: &mut Markup,
        forms: &Forms<'_>,
        door: &Entity,
        moves: Moves,
        place: Place,
    ) {
        let others = Moves {
            open: None,
            ..moves
        };
        self.moves(markup, forms, Part::Cover, others);
        if moves.open == Some(true) {
            self.question(markup, door, ActionKind::Open, &forms.address, &[], place);
        } else {
            let open = Moves {
                stop: None,
                close: None,
                ..moves
            };
            self.moves(markup, forms, Part::Cover, open);
        }
    }

    /// The colours, and a field for all others.
    fn colours(&self, panel: &mut Markup, forms: &Forms<'_>, now: Option<Colour>, has_white: bool) {
        const LABEL: &str = "colours";
        let white = has_white.then_some((words::PLAIN_WHITE, control::PLAIN_WHITE));
        let attributes = [
            ("class", "control"),
            ("role", "group"),
            ("aria-labelledby", LABEL),
        ];
        panel.element("div", &attributes, |group| {
            let label = [("class", "label"), ("id", LABEL)];
            group.text_in("p", &label, self.says(words::COLOUR));
            group.element("div", &[("class", "colours")], |colours| {
                for (name, colour) in white.into_iter().chain(control::COLOURS) {
                    forms.form(colours, &[], control::COLOUR, |form| {
                        hidden(form, field::VALUE, &colour.to_string());
                        form.element("button", &[("type", "submit")], |button| {
                            button.spot(colour);
                            button.text_in("span", &[], self.says(name));
                        });
                    });
                }
            });
            forms.form(group, &[("class", "other")], control::COLOUR, |form| {
                let label = [("for", control::COLOUR)];
                form.text_in("label", &label, self.says(words::OTHER_COLOUR));
                let now = now.unwrap_or(NO_COLOUR).to_string();
                let input = [
                    ("type", "color"),
                    ("id", control::COLOUR),
                    ("name", field::VALUE),
                    ("value", &*now),
                    FOLLOWS,
                ];
                form.void("input", &input);
                self.set(form, words::OTHER_COLOUR);
            });
        });
    }

    /// A list with the words of the home for what a device can do.
    fn choice(
        &self,
        panel: &mut Markup,
        forms: &Forms<'_>,
        of: Choice,
        now: Option<&str>,
        all: &[String],
    ) {
        let label = match of {
            Choice::Mode => words::MODE,
            Choice::Programme => words::PROGRAMME,
            Choice::FanSpeed => words::FAN_SPEED,
            Choice::Source => words::SOURCE,
        };
        let says = |name| of.says(name, self.lang).unwrap_or(name);
        let all = all.iter().map(|name| (&**name, says(name))).collect();
        self.list(panel, forms, of.word(), [label, words::CHOOSE], now, all);
    }

    /// A list to choose from, with its label and what it says as long as nothing
    /// is chosen. Of each choice there is the name for the device and that for a
    /// person.
    fn list(
        &self,
        panel: &mut Markup,
        forms: &Forms<'_>,
        word: &str,
        [label, choose]: [Words; 2],
        now: Option<&str>,
        all: Vec<(&str, &str)>,
    ) {
        forms.form(panel, &[("class", "control")], word, |form| {
            let attributes = [("class", "label"), ("for", word)];
            form.text_in("label", &attributes, self.says(label));
            let select = [("id", word), ("name", field::VALUE), ("required", "")];
            form.element("select", &select, |select| {
                if now.is_none() {
                    let none = [("value", ""), ("selected", ""), ("disabled", "")];
                    select.text_in("option", &none, self.says(choose));
                }
                for (name, says) in all {
                    let mut option = vec![("value", name), ANY_DIRECTION];
                    if now == Some(name) {
                        option.push(("selected", ""));
                    }
                    select.text_in("option", &option, says);
                }
            });
            self.set(form, label);
        });
    }

    /// The field for the code of a lock, and the button that asks for `action`
    /// with it.
    fn code(&self, panel: &mut Markup, forms: &Forms<'_>, is_of_digits: bool, action: ActionKind) {
        let class = [("class", "control code")];
        forms.form(panel, &class, action.word(), |form| {
            let id = format!("{}-{}", field::CODE, action.word());
            self.code_field(form, &id, is_of_digits, true);
            let button = [("type", "submit")];
            form.text_in("button", &button, action.caption(self.lang));
        });
    }

    /// The field for a code, with its label.
    pub(super) fn code_field(
        &self,
        form: &mut Markup,
        id: &str,
        is_of_digits: bool,
        is_required: bool,
    ) {
        let label = [("class", "label"), ("for", id)];
        form.text_in("label", &label, self.says(words::CODE));
        let mut input = vec![
            // Not "password": Firefox would offer to keep it, as the one for
            // all of the home (tried with 162). The style sheet hides it.
            ("type", "text"),
            ("id", id),
            ("name", field::CODE),
            ("autocomplete", "off"),
            // Nobody sees what a phone would make of it.
            ("autocapitalize", "none"),
            ("autocorrect", "off"),
            ("spellcheck", "false"),
        ];
        if is_required {
            input.push(("required", ""));
        }
        if is_of_digits {
            input.push(("inputmode", "numeric"));
        }
        form.void("input", &input);
    }
}

/// A number in percent. The sign is where the language has it, and `{}` where
/// the number is.
pub(super) const fn in_percent(lang: Lang) -> &'static str {
    match lang {
        Lang::En => "{}%",
        // A space that does not end a line.
        Lang::De => "{}\u{a0}%",
        Lang::Tr => "%{}",
    }
}
