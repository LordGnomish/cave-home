// SPDX-License-Identifier: Apache-2.0
//! Devices that need a person once: `cave-home hue pair`, and what belongs to
//! it, `hue find` and `hue forget`, and `cave-home vicare sign-in` for the heat
//! pump.
//!
//! What comes of it is a file in the data folder. The home looks for it, also
//! while it runs ([`crate::adapters`]), and the file belongs to the user it runs
//! as.

use crate::adapters::{account, for_its_user, forget_the_account};
use crate::configuration::no_home_in;
use cave_home_hue::home::{
    FindError, FoundBridge, Language, PairedBridge, PairingError, StoredError, ask_hue_for_bridges,
    digits, find_bridges,
};
use cave_home_hvac::home::{SignIn, SignInError};
use std::fmt::Write as _;
use std::future::{Future, pending};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::{Instant, sleep};

/// How long somebody has to get to the bridge and press its button.
const PATIENCE: Duration = Duration::from_secs(90);

/// How often the bridge is asked meanwhile.
const AGAIN: Duration = Duration::from_secs(1);

/// How often somebody can say which bridge they mean.
const ANSWERS: usize = 3;

/// The log and the commands are in this language.
const ENGLISH: Language = Language::English;

/// The person at the command.
pub struct Person<S, A> {
    /// Tells them something.
    pub say: S,
    /// Asks them something. `None` if nobody is there to answer.
    pub ask: A,
}

/// What a bridge is to the home.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    New,
    /// The home is paired with it.
    Ours,
    /// The home was paired with it, and the bridge does not know that any more.
    PairAgain,
    /// The home is paired with it, and it does not say whether it knows that.
    Silent,
    /// It cannot be used.
    TooOld,
}

/// A bridge that has answered.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    bridge: FoundBridge,
    state: State,
}

/// Make the Hue bridge at `address` a part of the home with its data in
/// `folder`. The other bridges of the home stay in it.
///
/// # Errors
/// What is the matter, and what to do about it. Nothing has changed then.
pub async fn pair_hue_at<S: FnMut(&str)>(
    folder: &Path,
    address: &str,
    say: &mut S,
) -> Result<String, String> {
    let damaged = damaged_in(folder);
    let paired = until_pressed(|| PairedBridge::pair(folder, address), say).await;
    let paired = paired.map_err(|error| told(&error, folder))?;
    let mut done = "Your Hue bridge belongs to your home now. If your home is running, its lamps \
                    are on the page within a minute."
        .to_owned();
    let still_damaged = damaged_in(folder);
    for path in damaged.iter().filter(|path| !still_damaged.contains(path)) {
        let path = path.display();
        let _ = write!(
            done,
            "\n`{path}` could not be read any more. What was in it is in `{path}.damaged` now."
        );
    }
    let others = PairedBridge::all(folder).into_iter().flatten();
    let others = others.filter(|other| other.bridge_id() != paired.bridge_id());
    for other in others {
        let (host, short) = (other.host(), other.digits());
        let _ = write!(
            done,
            "\nThe bridge {short} at {host} stays in your home as well. If the new one has taken \
             its place, `cave-home hue forget {short}` removes it."
        );
    }
    Ok(done)
}

/// Look for a Hue bridge and make it a part of the home with its data in
/// `folder`. Hue on the internet is asked for it only with `ask_hue`.
///
/// # Errors
/// As for [`pair_hue_at`].
pub async fn pair_hue<S, A>(
    folder: &Path,
    ask_hue: bool,
    person: &mut Person<S, A>,
) -> Result<String, String>
where
    S: FnMut(&str) + Send,
    A: FnMut(&str) -> Option<String> + Send,
{
    // Before somebody has gone to the bridge.
    for error in PairedBridge::all(folder)
        .into_iter()
        .filter_map(Result::err)
    {
        if let StoredError::Unreadable { reason, .. } = error {
            return Err(told(&PairingError::NotSaved { reason }, folder));
        }
    }
    let seen = look(folder, ask_hue, &mut person.say).await?;
    (person.say)(&listed(&seen));
    let Some(bridge) = choose(&seen, &mut person.ask)? else {
        return Ok("Your Hue bridge belongs to your home already. Nothing was changed.".to_owned());
    };
    let host = bridge.host.clone();
    pair_hue_at(folder, &host, &mut person.say).await
}

/// Which Hue bridges there are in the network of the home, and what they are to
/// the home with its data in `folder`.
///
/// # Errors
/// There is none.
pub async fn find_hue<S>(folder: &Path, ask_hue: bool, say: &mut S) -> Result<String, String>
where
    S: FnMut(&str) + Send,
{
    let seen = look(folder, ask_hue, say).await?;
    let mut list = listed(&seen);
    if seen.iter().any(Seen::is_free) {
        list.push_str("\n`cave-home hue pair` makes one of them a part of your home.");
    }
    Ok(list)
}

/// Have the home with its data in `folder` forget the Hue bridge `which`: the
/// last six digits of its id, all of them, or its address. Somebody has to say
/// yes to that.
///
/// # Errors
/// It is not clear which one that is, nobody has said yes, or it cannot be
/// removed. Nothing has changed then.
pub fn forget_hue(
    folder: &Path,
    which: Option<&str>,
    ask: &mut impl FnMut(&str) -> Option<String>,
) -> Result<String, String> {
    let mut paired = Vec::new();
    let mut unusable = None;
    for one in PairedBridge::all(folder) {
        match one {
            Ok(bridge) => paired.push(bridge),
            Err(StoredError::Unreadable { reason, .. }) => {
                return Err(told(&PairingError::NotSaved { reason }, folder));
            }
            Err(error) => unusable = Some(error),
        }
    }
    // Those whose files are missing, and whose lamps are still there.
    let lost = PairedBridge::lost(folder);
    let of_lost = which.and_then(|which| {
        let id = which.to_ascii_lowercase();
        lost.iter().find(|lost| **lost == id || digits(lost) == id)
    });
    if let Some(id) = of_lost {
        let question = format!(
            "Your home does not know how to reach the bridge {} any more. Its lamps leave your \
             home, with the names and rooms you gave them here. Type yes if you want that:",
            digits(id)
        );
        return forget_lost(folder, id, &question, ask);
    }
    if paired.is_empty() && lost.is_empty() {
        let error = unusable.unwrap_or(StoredError::NotPaired);
        // Its file can be lost, and its lamps are still there.
        return match which {
            Some(digits) if matches!(error, StoredError::NotPaired) => {
                let question = "Your home does not know how to reach any Hue bridge. All Hue \
                                lamps that are still in it leave it, with the names and rooms \
                                you gave them here. Type yes if you want that:";
                forget_lost(folder, digits, question, ask)
            }
            _ => Err(error.message(ENGLISH).to_owned()),
        };
    }
    let is_meant = |bridge: &&PairedBridge| {
        which.is_some_and(|which| {
            let id = which.to_ascii_lowercase();
            bridge.host() == which || bridge.bridge_id() == id || bridge.digits() == id
        })
    };
    let Some(bridge) = paired.iter().find(is_meant) else {
        let mut error = which.map_or_else(
            || "Say which bridge your home has to forget:".to_owned(),
            |which| format!("There is no bridge `{which}` in your home, but there is:"),
        );
        for bridge in &paired {
            let _ = write!(
                error,
                "\n  cave-home hue forget {}    the one at {}",
                bridge.digits(),
                bridge.host()
            );
        }
        for id in &lost {
            let digits = digits(id);
            let _ = write!(
                error,
                "\n  cave-home hue forget {digits}    nobody can say how to reach it any more"
            );
        }
        return Err(error);
    };
    let (digits, host) = (bridge.digits(), bridge.host());
    says_yes(
        &format!(
            "The bridge {digits} at {host} leaves your home with all its lamps, and with the names \
             and rooms you gave them here. Type yes if you want that:"
        ),
        ask,
    )?;
    bridge
        .forget(folder)
        .map_err(|reason| told(&PairingError::NotSaved { reason }, folder))?;
    Ok(format!(
        "Your home has forgotten the bridge {digits}. Its lamps leave the page within a minute, or \
         with the next start. The Hue app still lists your home until you remove it there."
    ))
}

/// The same for a bridge that has no file in `folder` any more, by its `digits`,
/// if somebody says yes to `question`.
fn forget_lost(
    folder: &Path,
    digits: &str,
    question: &str,
    ask: &mut impl FnMut(&str) -> Option<String>,
) -> Result<String, String> {
    says_yes(question, ask)?;
    PairedBridge::forget_lost(folder, digits).map_err(|reason| {
        if reason.kind() == ErrorKind::InvalidInput {
            format!(
                "`{digits}` is not what is printed on a bridge: these are six digits or letters."
            )
        } else {
            told(&PairingError::NotSaved { reason }, folder)
        }
    })?;
    Ok("The Hue lamps leave your home within a minute, or with the next start.".to_owned())
}

/// Whether somebody says yes to `question`. Nothing happens otherwise.
fn says_yes(question: &str, ask: &mut impl FnMut(&str) -> Option<String>) -> Result<(), String> {
    let answer = ask(question).unwrap_or_default();
    if answer.trim().eq_ignore_ascii_case("yes") {
        Ok(())
    } else {
        Err("Nothing was changed.".to_owned())
    }
}

impl Seen {
    /// Whether the home can be paired with it.
    const fn is_free(&self) -> bool {
        matches!(self.state, State::New | State::PairAgain)
    }
}

/// The files in `folder` that are damaged.
fn damaged_in(folder: &Path) -> Vec<PathBuf> {
    let errors = PairedBridge::all(folder)
        .into_iter()
        .filter_map(Result::err);
    let paths = errors.filter_map(|error| match error {
        StoredError::Damaged { path } => Some(path),
        _ => None,
    });
    paths.collect()
}

/// Look for bridges, and at what each of them is to the home.
async fn look<S>(folder: &Path, ask_hue: bool, say: &mut S) -> Result<Vec<Seen>, String>
where
    S: FnMut(&str) + Send,
{
    let found = if ask_hue {
        say("Asking Hue on the internet which bridges are in your home …");
        ask_hue_for_bridges().await
    } else {
        say("Looking for Hue bridges in your home network …");
        find_bridges().await
    };
    let found = found.map_err(|error| {
        let mut said = error.message(ENGLISH).to_owned();
        if matches!(error, FindError::NothingFound) {
            said.push_str(
                "\nIf the Hue app shows its address, put that behind the command: `cave-home hue \
                 pair 192.0.2.21`.",
            );
            if !ask_hue {
                said.push_str(" With `--ask-hue` your home asks Hue on the internet instead.");
            }
        }
        said
    })?;
    let paired: Vec<PairedBridge> = PairedBridge::all(folder).into_iter().flatten().collect();
    let mut seen = Vec::new();
    for bridge in found {
        let ours = paired
            .iter()
            .find(|one| one.bridge_id() == bridge.bridge_id);
        let state = match ours {
            _ if bridge.is_too_old => State::TooOld,
            None => State::New,
            Some(ours) => match ours.is_known_at(&bridge.host).await {
                Some(true) => State::Ours,
                Some(false) => State::PairAgain,
                None => State::Silent,
            },
        };
        seen.push(Seen { bridge, state });
    }
    Ok(seen)
}

/// The bridges for a person, each with a number: where it is, what is printed on
/// it, and what is to be known about it.
fn listed(seen: &[Seen]) -> String {
    let width = seen.iter().map(|one| one.bridge.host.len()).max();
    let width = width.unwrap_or_default();
    let lines = (1..).zip(seen).map(|(number, one)| {
        let about = match one.state {
            State::New => "",
            State::Ours => "belongs to your home",
            State::PairAgain => "does not know your home any more",
            State::Silent => "belongs to your home, but is busy just now",
            State::TooOld => "is too old or needs an update",
        };
        let (host, short) = (&one.bridge.host, one.bridge.digits());
        let line = format!("{number:>3}  {host:width$}  {short}  {about}");
        line.trim_end().to_owned()
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// The bridge to be paired: the only one that can be, or the one that somebody
/// chooses. `None` if the home has all that there are.
fn choose<'s>(
    seen: &'s [Seen],
    ask: &mut impl FnMut(&str) -> Option<String>,
) -> Result<Option<&'s FoundBridge>, String> {
    let free: Vec<&FoundBridge> = seen
        .iter()
        .filter(|one| one.is_free())
        .map(|one| &one.bridge)
        .collect();
    let first = match free[..] {
        [] if seen
            .iter()
            .any(|one| matches!(one.state, State::Ours | State::Silent)) =>
        {
            return Ok(None);
        }
        [] => return Err(PairingError::TooOld.message(ENGLISH).to_owned()),
        [only] => return Ok(Some(only)),
        [first, ..] => first,
    };
    let mut question = "Which one? Its last six digits are printed on it. Type its number:";
    for _ in 0..ANSWERS {
        let Some(answer) = ask(question) else {
            break;
        };
        let number = answer.trim().parse::<usize>().ok();
        let one = number.and_then(|number| seen.get(number.checked_sub(1)?));
        if let Some(one) = one.filter(|one| one.is_free()) {
            return Ok(Some(&one.bridge));
        }
        question = "That is not the number of a bridge you can add. Type its number:";
    }
    Err(format!(
        "There are several bridges. Say which one by its address: `cave-home hue pair {}`, for \
         example.",
        first.host
    ))
}

/// What somebody types, `None` if nobody does.
#[must_use]
pub fn typed() -> Option<String> {
    let mut line = String::new();
    let length = io::stdin().read_line(&mut line).ok()?;
    (length > 0).then_some(line)
}

/// Has `pair` ask the bridge until somebody has pressed its button, but not longer
/// than [`PATIENCE`]. `say` is given what they have to do.
async fn until_pressed<T, F>(
    pair: impl Fn() -> F,
    say: &mut impl FnMut(&str),
) -> Result<T, PairingError>
where
    F: Future<Output = Result<T, PairingError>>,
{
    let end = Instant::now() + PATIENCE;
    let mut is_asked = false;
    loop {
        match pair().await {
            Err(PairingError::ButtonNotPressed) if Instant::now() < end => {}
            done => return done,
        }
        if !is_asked {
            say("Press the big button on your Hue bridge now.");
            is_asked = true;
        }
        sleep(AGAIN).await;
    }
}

/// What a person reads whose bridge is no part of the home in `folder`.
fn told(error: &PairingError, folder: &Path) -> String {
    let reason = match error {
        PairingError::NotSaved { reason } => Some(reason.kind()),
        _ => None,
    };
    match reason {
        Some(ErrorKind::PermissionDenied) => for_its_user(folder),
        Some(ErrorKind::NotFound) => no_home_in(folder),
        _ => error.message(ENGLISH).to_owned(),
    }
}

/// How long somebody has to sign in in their browser.
const TIME_TO_SIGN_IN: Duration = Duration::from_secs(15 * 60);

/// Has somebody sign in with the maker of the heat pump, for the home with its data
/// in `folder`. `say` is given what they have to do, and `typed` has what they
/// write meanwhile, a line each.
///
/// # Errors
/// What is the matter, and what to do about it. Nobody is signed in then, or
/// whoever was before still is.
pub async fn sign_in_vicare(
    folder: &Path,
    mut say: impl FnMut(&str),
    mut typed: UnboundedReceiver<String>,
) -> Result<String, String> {
    let maker = account(folder)?;
    let sign_in = SignIn::begin(&maker, folder).map_err(|error| not_signed_in(&error, folder))?;
    let listener = where_it_comes_back(&maker.redirect).await;
    say(&format!(
        "Open this address in a browser, on this computer or on any other:\n\n{}\n\nSign in \
         there, and allow your home to ask about your heat pump. Then the browser goes to an \
         address that begins with {}\nIf it cannot show that page, that is all right: copy the \
         whole address out of the browser, paste it here and press Enter.",
        sign_in.address(),
        maker.redirect
    ));
    let mut comes_back = pin!(async {
        match &listener {
            Some(listener) => sign_in.listen(listener, TIME_TO_SIGN_IN).await,
            None => pending().await,
        }
    });
    let mut too_late = pin!(sleep(TIME_TO_SIGN_IN));
    let mut is_typing = true;
    let signed_in = loop {
        let line = tokio::select! {
            signed_in = &mut comes_back => break signed_in,
            () = &mut too_late => break Err(SignInError::Nobody),
            line = typed.recv(), if is_typing => line,
        };
        match line {
            Some(line) if line.trim().is_empty() => {}
            Some(line) => match sign_in.finish(&line).await {
                Err(error @ (SignInError::NotTheAnswer | SignInError::Away)) => {
                    say(&sentence(&error));
                }
                done => break done,
            },
            // Nobody can type anything here, and nobody comes back by themselves.
            None if listener.is_none() => break Err(SignInError::Nobody),
            None => is_typing = false,
        }
    };
    signed_in.map_err(|error| not_signed_in(&error, folder))?;
    let what_now = "You are signed in. If you have written `vicare:` since your home started, start \
                    it again with `sudo systemctl restart cave-home`. Otherwise your heat pump is \
                    in it within a minute.";
    Ok(what_now.to_owned())
}

/// Forgets the sign-in with the maker of the heat pump, for the home with its data
/// in `folder`.
///
/// # Errors
/// What is the matter, and what to do about it. Nothing has changed then.
pub fn sign_out_vicare(folder: &Path) -> Result<String, String> {
    forget_the_account(folder)?;
    let what_now = "Your home asks the maker of your heat pump nothing any more. If extra heat was \
                    on, set the hot water as you want it at the heat pump. On the maker's page \
                    for developers you can remove the client as well.";
    Ok(what_now.to_owned())
}

/// Listens at `redirect` for the browser that comes back, if that is an address of
/// this computer that nobody else uses.
async fn where_it_comes_back(redirect: &str) -> Option<TcpListener> {
    let place = redirect.strip_prefix("http://")?.split('/').next()?;
    let (host, port) = place.rsplit_once(':').unwrap_or((place, "80"));
    // The browser asks there first, or as soon as nobody answers at ::1.
    let host = if host == "localhost" {
        "127.0.0.1"
    } else {
        host
    };
    let listener = TcpListener::bind(format!("{host}:{port}")).await;
    listener.ok()
}

/// What a person reads who is not signed in.
fn not_signed_in(error: &SignInError, folder: &Path) -> String {
    match error {
        SignInError::NotSaved(reason) if reason.kind() == ErrorKind::PermissionDenied => {
            for_its_user(folder)
        }
        error => sentence(error),
    }
}

/// `error` as a sentence of its own.
fn sentence(error: &SignInError) -> String {
    let text = error.to_string();
    let mut letters = text.chars();
    let first = letters.next().map(|first| first.to_uppercase().to_string());
    format!("{}{}.", first.unwrap_or_default(), letters.as_str())
}

/// What somebody types at `input` from now on, a line each. It is read by a thread
/// of its own, which nobody waits for: a person may never press Enter.
#[must_use]
pub fn typed_at(input: io::Stdin) -> UnboundedReceiver<String> {
    let (sender, typed) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for line in input.lines() {
            let Ok(line) = line else { break };
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    typed
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether the bridge belongs to the home if somebody presses the button after
    /// so many seconds, how long that takes, and what they are told meanwhile.
    async fn pressed_after(seconds: u64) -> (bool, u64, Vec<String>) {
        let begin = Instant::now();
        let ask = || async move {
            let is_pressed = begin.elapsed().as_secs() >= seconds;
            is_pressed
                .then_some(())
                .ok_or(PairingError::ButtonNotPressed)
        };
        let mut said = Vec::new();
        let paired = until_pressed(ask, &mut |words: &str| said.push(words.to_owned())).await;
        (paired.is_ok(), begin.elapsed().as_secs(), said)
    }

    #[tokio::test(start_paused = true)]
    async fn somebody_has_a_while_to_get_to_the_bridge() {
        let press = "Press the big button on your Hue bridge now.".to_owned();
        assert_eq!(pressed_after(0).await, (true, 0, Vec::new()));
        assert_eq!(pressed_after(40).await, (true, 40, vec![press.clone()]));
        assert_eq!(pressed_after(600).await, (false, 90, vec![press]));
    }

    fn seen(number: u8, state: State) -> Seen {
        let bridge = FoundBridge {
            host: format!("192.0.2.{number}"),
            bridge_id: format!("00005e0053{number:02x}"),
            is_too_old: state == State::TooOld,
        };
        Seen { bridge, state }
    }

    /// Which of `seen` is taken if somebody says `answers`, and what they read.
    fn chosen(seen: &[Seen], answers: &[&str]) -> (Result<Option<String>, String>, Vec<String>) {
        let mut said = Vec::new();
        let mut answers = answers.iter();
        let mut ask = |question: &str| {
            said.push(question.to_owned());
            answers.next().map(|answer| format!("{answer}\n"))
        };
        let chosen = choose(seen, &mut ask);
        let host = chosen.map(|chosen| chosen.map(|bridge| bridge.host.clone()));
        (host, said)
    }

    #[test]
    fn the_only_bridge_is_taken_and_one_of_several_is_chosen() {
        let new = |number| seen(number, State::New);
        let host = |number| Ok(Some(format!("192.0.2.{number}")));
        assert_eq!(chosen(&[new(21)], &[]), (host(21), Vec::new()));
        // The others are no question.
        let one = [
            seen(20, State::Ours),
            seen(21, State::PairAgain),
            seen(22, State::TooOld),
        ];
        assert_eq!(chosen(&one, &[]), (host(21), Vec::new()));

        let several = [new(21), seen(22, State::Ours), new(23)];
        assert_eq!(chosen(&several, &["3"]).0, host(23));
        assert_eq!(chosen(&several, &[" 1 "]).0, host(21));
        for no_answer in ["2", "0", "4", "", "x", "-1"] {
            let (taken, said) = chosen(&several, &[no_answer, "1"]);
            assert_eq!((taken, said.len()), (host(21), 2), "{no_answer}");
        }
        // Nobody is there, or nobody finds the right answer.
        for answers in [&[][..], &["x", "x", "x", "1"]] {
            let (taken, _) = chosen(&several, answers);
            let error = taken.err().unwrap_or_default();
            assert!(error.contains("`cave-home hue pair 192.0.2.21`"), "{error}");
        }
    }

    #[test]
    fn whoever_has_nothing_to_choose_reads_why() {
        let ours = [seen(20, State::Ours), seen(21, State::TooOld)];
        assert_eq!(chosen(&ours, &[]), (Ok(None), Vec::new()));
        // It has not said that somebody has to press its button.
        assert_eq!(chosen(&[seen(20, State::Silent)], &[]).0, Ok(None));
        let (none, _) = chosen(&[seen(21, State::TooOld)], &[]);
        let error = none.err().unwrap_or_default();
        assert!(error.contains("too old"), "{error}");
    }

    #[test]
    fn a_bridge_is_told_by_its_number_its_address_and_what_is_printed_on_it() {
        let list = listed(&[
            seen(21, State::New),
            seen(122, State::Ours),
            seen(23, State::PairAgain),
            seen(24, State::TooOld),
            seen(25, State::Silent),
        ]);
        let expected = "  1  192.0.2.21   005315
  2  192.0.2.122  00537a  belongs to your home
  3  192.0.2.23   005317  does not know your home any more
  4  192.0.2.24   005318  is too old or needs an update
  5  192.0.2.25   005319  belongs to your home, but is busy just now";
        assert_eq!(list, expected);
    }

    #[test]
    fn nobody_is_forgotten_without_a_yes() {
        for (answer, is_yes) in [
            (Some("yes\n"), true),
            (Some(" Yes "), true),
            (Some("y"), false),
            (Some("no"), false),
            (Some(""), false),
            (None, false),
        ] {
            let said = says_yes("Is it so?", &mut |_: &str| answer.map(str::to_owned));
            assert_eq!(said.is_ok(), is_yes, "{answer:?}");
        }
    }

    #[test]
    fn whoever_cannot_leave_anything_there_is_told_what_to_do() {
        let folder = Path::new("/var/lib/cave-home");
        for (kind, expected) in [
            (ErrorKind::PermissionDenied, "put `sudo` in front"),
            (
                ErrorKind::NotFound,
                "There is no home in `/var/lib/cave-home` yet",
            ),
            (ErrorKind::StorageFull, "free space"),
        ] {
            let reason = kind.into();
            let told = told(&PairingError::NotSaved { reason }, folder);
            assert!(told.contains(expected), "{told}");
        }
        let told = told(&PairingError::NotABridge, folder);
        assert!(told.contains("another device"), "{told}");
    }
}
