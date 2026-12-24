// SPDX-License-Identifier: Apache-2.0
//! The buttons that answer the home, and the question whether somebody means it.

use super::board::Answer;
use super::message::{Action, Event, Message};
use super::{now, secrets, server};
use crate::Priority;
use serde_json::Value;
use std::io;
use std::time::Duration;

/// A button with `label` for the hub at `address`, and the secret it sends.
pub fn button(address: &str, label: String) -> io::Result<(Action, String)> {
    let secret = secrets::answer()?;
    let button = Action {
        id: secrets::id()?,
        kind: "http".to_owned(),
        label,
        clear: true,
        url: format!("{address}{}", server::ANSWER_PATH),
        method: "POST".to_owned(),
        body: secret.clone(),
        ..Action::default()
    };
    Ok((button, secret))
}

/// The question whether `person` means the button `label`, which says `says`. It
/// counts for `time`.
///
/// The app cannot ask for the finger or the code of the phone, so a second button
/// has to do.
pub fn question(
    address: &str,
    person: &str,
    label: &str,
    says: Value,
    time: Duration,
) -> io::Result<(Message, Vec<Answer>)> {
    let now = now();
    let until = now + time.as_secs();
    let mut message = Message::new(secrets::id()?, Event::Message, person, now);
    message.expires = Some(until);
    message.text = Some(format!("{label}?"));
    // It shows up at once: the person has the phone in the hand.
    message.priority = Some(Priority::High.level());
    let (button, secret) = button(address, label.to_owned())?;
    message.actions.push(button);
    let answer = Answer {
        secret,
        says,
        asks: None,
        until: Some(until),
    };
    Ok((message, vec![answer]))
}
