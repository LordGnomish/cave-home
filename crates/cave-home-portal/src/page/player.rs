// SPDX-License-Identifier: Apache-2.0
//! What plays: the buttons of a remote control, and how loud it is.

use super::Pages;
use super::device::{Forms, Slider};
use crate::control;
use crate::html::Markup;
use crate::icon;
use crate::player::Volume;
use crate::viewmodel::ActionKind;
use crate::words::{self, Words};

/// What one press on the button at the end of the slider is, in percent. Ten are
/// a lot for an ear.
const STEP: u8 = 5;

impl Pages<'_> {
    /// `buttons` in one line. Those that go to another track are a drawing, as on
    /// every remote control.
    pub(super) fn buttons_of_a_player(
        &self,
        markup: &mut Markup,
        forms: &Forms<'_>,
        buttons: &[ActionKind],
    ) {
        if buttons.is_empty() {
            return;
        }
        markup.element("div", &[("class", "moves")], |row| {
            for kind in buttons {
                forms.form(row, &[], kind.word(), |form| {
                    form.element("button", &[("type", "submit")], |button| {
                        let says = kind.caption(self.lang);
                        let name = match kind {
                            ActionKind::Previous => "previous",
                            ActionKind::Next => "next",
                            _ => return button.text(says),
                        };
                        button.drawing(icon::drawing(name, false));
                        button.text_in("span", &[("class", "unseen")], says);
                    });
                });
            }
        });
    }

    pub(super) fn volume(&self, panel: &mut Markup, forms: &Forms<'_>, volume: Volume) {
        if !volume.can_be_set {
            panel.element("div", &[("class", "control")], |control| {
                let label = [("class", "label")];
                control.text_in("p", &label, words::VOLUME.text(self.lang));
                control.element("div", &[("class", "moves")], |row| {
                    self.plain(row, forms, control::QUIETER, words::QUIETER);
                    self.plain(row, forms, control::LOUDER, words::LOUDER);
                    self.silence(row, forms, volume);
                });
            });
            return;
        }
        let says = match (volume.is_muted, volume.now) {
            (Some(true), _) => Some(words::MUTED.text(self.lang).to_owned()),
            (_, now) => now.map(|now| self.percent(now)),
        };
        let slider = Slider {
            word: control::VOLUME,
            label: words::VOLUME,
            least: 0,
            now: volume.now,
            says,
            buttons: [words::QUIETER, words::LOUDER],
            step: STEP,
            steps: control::steps(volume.now, 0, STEP),
            ends: None,
            follows: true,
        };
        self.slider(panel, forms, &slider, |below| {
            if volume.is_muted.is_some() {
                below.element("div", &[("class", "moves")], |row| {
                    self.silence(row, forms, volume);
                });
            }
        });
    }

    /// The button for silence, or for the end of it.
    fn silence(&self, row: &mut Markup, forms: &Forms<'_>, volume: Volume) {
        match volume.is_muted {
            Some(true) => self.plain(row, forms, control::UNMUTE, words::UNMUTE),
            Some(false) => self.plain(row, forms, control::MUTE, words::MUTE),
            None => {}
        }
    }

    /// A button that asks for `word` and `says` it.
    fn plain(&self, row: &mut Markup, forms: &Forms<'_>, word: &str, says: Words) {
        forms.form(row, &[], word, |form| {
            form.text_in("button", &[("type", "submit")], says.text(self.lang));
        });
    }
}
