// SPDX-License-Identifier: Apache-2.0
//! The page for signing out.

use super::{Pages, hidden};
use crate::serving::{self, SignOut, field};
use crate::words::{self, Words};

impl Pages<'_> {
    /// The page for signing out, of this browser or of every one there is.
    #[must_use]
    pub fn sign_out(&self) -> String {
        let says = |words: Words| words.text(self.lang);
        let title = format!("{} – {}", says(words::SIGN_OUT), self.theme.brand);
        self.card(&title, |main| {
            main.text_in("h1", &[], says(words::SIGN_OUT));
            if let Some(why) = self.why() {
                main.text_in("p", &[("class", "wrong"), ("role", "alert")], &why);
            }
            for what in SignOut::ALL {
                let form = [("method", "post"), ("action", serving::SIGN_OUT)];
                main.element("form", &form, |form| {
                    hidden(form, field::ACTION, what.word());
                    hidden(form, field::TOKEN, self.form_token);
                    let (class, caption) = match what {
                        SignOut::Here => ("main", words::SIGN_OUT_HERE),
                        SignOut::Everywhere => ("second", words::SIGN_OUT_EVERYWHERE),
                    };
                    let button = [("class", class), ("type", "submit")];
                    form.text_in("button", &button, says(caption));
                });
            }
            main.text_in("p", &[("class", "next")], says(words::SIGN_OUT_NOTE));
            let back = [("class", "back"), ("href", serving::HOME)];
            main.text_in("a", &back, says(words::BACK_HOME));
        })
    }
}
