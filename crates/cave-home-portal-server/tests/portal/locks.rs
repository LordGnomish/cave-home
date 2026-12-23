// SPDX-License-Identifier: Apache-2.0
//! A lock that wants a code: what somebody writes on its page goes to the lock,
//! and to nothing else.

use crate::client::{Answer, Browser};
use crate::support::{Does, Hub, Scratch, TestError, TestResult};
use cave_home_hub::command::{Code, Lock};
use cave_home_hub::{Command, ControlError};
use serde_json::{Value, json};
use std::sync::LazyLock;
use tokio::sync::mpsc::error::TryRecvError;

/// A code that is nowhere else in an answer or in the log.
const CODE: &str = "258013";

/// What a lock says that knows its code.
static NOT_IT: LazyLock<ControlError> =
    LazyLock::new(|| ControlError::Unsuitable(format!("{CODE} is not the code")));

/// What a lock says that wants six digits.
fn wants_a_code() -> Value {
    json!({ "code_format": r"^\d{6}$" })
}

/// The fields of the form that asks the lock `id` for `word`.
const fn fields<'a>(
    id: &'a str,
    word: &'a str,
    code: &'a str,
    token: &'a str,
) -> [(&'a str, &'a str); 4] {
    [
        ("entity", id),
        ("action", word),
        ("code", code),
        ("token", token),
    ]
}

/// The code is in no part of `answer`.
fn has_no_code(answer: &Answer) {
    assert!(!format!("{answer:?}").contains(CODE), "{answer:?}");
}

#[tokio::test]
async fn the_code_of_the_page_arrives_at_the_lock() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (door, mut asked) = hub.add_switched("lock", "Door", "locked", Does::AsAsked)?;
    let page = format!("/device/{door}");
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/sign-out").await?.token()?;
    for (state, word, lock) in [
        ("locked", "unlock", Lock::Unlock),
        ("unlocked", "lock", Lock::Lock),
    ] {
        hub.report(&door, state, wants_a_code())?;
        // The page of the home has no button for it, and that of the lock has
        // the field.
        let home = browser.get("/").await?;
        assert!(
            !home.body.contains(&format!("value=\"{word}\"")),
            "{home:?}"
        );
        let form = browser.get(&page).await?;
        assert!(form.body.contains("name=\"code\""), "{form:?}");
        assert!(form.body.contains(&format!("value=\"{word}\"")), "{form:?}");

        let fields = fields(&door, word, CODE, &token);
        let answer = browser.submit(&page, &fields).await?;
        assert_eq!(answer.leads_to(), Some(&*page), "{answer:?}");
        assert_eq!(answer.header("set-cookie"), None);
        let code = Some(Code::new(CODE.to_owned()));
        assert_eq!(asked.try_recv(), Ok(Command::Lock(lock, code)));
    }
    assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    hub.stop().await
}

/// Ask the lock `id` with the script and without it, and expect that the page
/// says what is wrong with the code. Neither answer has it.
async fn is_not_right(browser: &mut Browser, id: &str, code: &str) -> Result<(), TestError> {
    let page = format!("/device/{id}");
    let token = browser.get("/sign-out").await?.token()?;
    let fields = fields(id, "unlock", code, &token);
    let answer = browser.post(&page, &fields).await?;
    assert_eq!(answer.status, 422, "{answer:?}");
    for says in ["The code is not right<", "Check it and try again.<"] {
        assert!(answer.body.contains(says), "{answer:?}");
    }
    has_no_code(&answer);
    let answer = browser.submit(&page, &fields).await?;
    assert_eq!(answer.leads_to(), Some(&*page), "{answer:?}");
    has_no_code(&answer);
    let after = browser.get(&page).await?;
    let says = "role=\"alert\">The code is not right. Check it and try again.<";
    assert!(after.body.contains(says), "{after:?}");
    has_no_code(&after);
    Ok(())
}

#[tokio::test]
async fn whoever_types_another_code_is_told_so() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (door, mut asked) = hub.add_switched("lock", "Door", "locked", Does::AsAsked)?;
    let (gate, mut gate_asked) =
        hub.add_switched("lock", "Gate", "locked", Does::Nothing(&NOT_IT))?;
    for id in [&door, &gate] {
        hub.report(id, "locked", wants_a_code())?;
    }
    let mut browser = hub.signed_in("en").await?;
    let before = hub.lines.all().len();
    for code in ["", "25801", "abcdef"] {
        // Somebody turns it with the key, so that it takes five more.
        for state in ["unlocked", "locked"] {
            hub.report(&door, state, wants_a_code())?;
        }
        is_not_right(&mut browser, &door, code).await?;
    }
    // Nobody has turned it.
    assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    // This one has looked at the code itself.
    is_not_right(&mut browser, &gate, CODE).await?;
    assert!(gate_asked.try_recv().is_ok());
    // The log says why, once for each lock, and in its own words.
    let lines = hub.lines.all().split_off(before);
    assert_eq!(lines.len(), 2, "{lines:?}");
    for (line, id) in lines.iter().zip(["lock.door", "lock.gate"]) {
        let why = format!("{id}: the code does not suit the lock");
        assert!(line.ends_with(&why), "{line}");
    }
    hub.stop().await
}

/// Five codes that did not work are enough for a while, whoever types them, and
/// whether the lock says so or stays as it is. The next one is not even handed
/// to it, and the page says when to try again.
#[tokio::test]
async fn after_five_codes_the_lock_waits() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (door, mut door_asked) = hub.add_switched("lock", "Door", "locked", Does::AsAsked)?;
    let (gate, mut gate_asked) =
        hub.add_switched("lock", "Gate", "locked", Does::Nothing(&NOT_IT))?;
    let (hatch, mut hatch_asked) = hub.add_switched("lock", "Hatch", "locked", Does::Silently)?;
    let mut browsers = [hub.signed_in("en").await?, hub.signed_in("en").await?];
    // One that does not even look like a code, one that the lock refuses, and
    // one of which it says nothing.
    for (id, code, status) in [
        (&door, "1", 422),
        (&gate, "111111", 422),
        (&hatch, "111111", 303),
    ] {
        hub.report(id, "locked", wants_a_code())?;
        let page = format!("/device/{id}");
        let before = hub.lines.all().len();
        for number in 0..8 {
            let browser = &mut browsers[number % 2];
            let token = browser.get("/sign-out").await?.token()?;
            let code = if number < 5 { code } else { CODE };
            let fields = fields(id, "unlock", code, &token);
            let answer = browser.post(&page, &fields).await?;
            if number < 5 {
                assert_eq!(answer.status, status, "{id} {number}: {answer:?}");
                continue;
            }
            assert_eq!(answer.status, 429, "{id} {number}: {answer:?}");
            assert!(
                answer
                    .body
                    .contains("The lock takes no code at the moment<")
            );
            has_no_code(&answer);
            // Without the script it is on the page of the lock.
            let answer = browser.submit(&page, &fields).await?;
            assert_eq!(answer.leads_to(), Some(&*page), "{answer:?}");
            let shown = browser.get(&page).await?.body;
            let says = "The lock takes no code at the moment. After five that did not work it \
                        waits for a minute. Then try again.";
            assert!(shown.contains(says), "{shown}");
        }
        let lines = hub.lines.all().split_off(before);
        let why = "it has had five codes that did not work, so the next one has to wait";
        let said = lines.iter().filter(|line| line.contains(why));
        assert_eq!(said.count(), 1, "{lines:?}");
    }
    for (asked, times) in [
        (&mut door_asked, 0),
        (&mut gate_asked, 5),
        (&mut hatch_asked, 5),
    ] {
        let mut codes = Vec::new();
        while let Ok(Command::Lock(_, code)) = asked.try_recv() {
            codes.push(code);
        }
        assert_eq!(codes.len(), times);
        assert!(!codes.contains(&Some(Code::new(CODE.to_owned()))));
    }
    hub.stop().await
}

/// Nobody who knows the code ever waits.
#[tokio::test]
async fn a_lock_that_moves_takes_the_next_code() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (door, mut asked) = hub.add_switched("lock", "Door", "locked", Does::AsAsked)?;
    let page = format!("/device/{door}");
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/sign-out").await?.token()?;
    for _ in 0..4 {
        for (state, word) in [("locked", "unlock"), ("unlocked", "lock")] {
            hub.report(&door, state, wants_a_code())?;
            let fields = fields(&door, word, CODE, &token);
            let answer = browser.post(&page, &fields).await?;
            assert_eq!(answer.status, 303, "{answer:?}");
            assert!(asked.try_recv().is_ok());
        }
    }
    hub.stop().await
}

/// Whoever has typed the right code need not look for another one.
#[tokio::test]
async fn a_lock_whose_codes_nobody_can_read_cannot_do_that() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (door, mut asked) = hub.add_switched("lock", "Door", "locked", Does::AsAsked)?;
    hub.report(&door, "locked", json!({ "code_format": r"^(\d{6}$" }))?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/sign-out").await?.token()?;
    let before = hub.lines.all().len();
    let page = format!("/device/{door}");
    let fields = fields(&door, "unlock", CODE, &token);
    let answer = browser.post(&page, &fields).await?;
    assert_eq!(answer.status, 422, "{answer:?}");
    assert!(
        answer.body.contains("The device cannot do that<"),
        "{answer:?}"
    );
    assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    let lines = hub.lines.all().split_off(before);
    let why = lines
        .iter()
        .filter(|line| line.contains(Code::UNREADABLE_FORMAT));
    assert_eq!(why.count(), 1, "{lines:?}");
    hub.stop().await
}

/// Without a field for the code there is nothing to press.
#[tokio::test]
async fn a_lock_that_wants_a_code_is_turned_on_its_own_page_alone() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (door, mut asked) = hub.add_switched("lock", "Door", "locked", Does::AsAsked)?;
    hub.report(&door, "locked", wants_a_code())?;
    let room = hub.home.areas().create("Hall")?.id;
    hub.home.entities().set_area(&door, Some(&room))?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/sign-out").await?.token()?;
    let fields = fields(&door, "unlock", CODE, &token);
    for path in ["/action", &format!("/room/{room}")] {
        let answer = browser.post(path, &fields).await?;
        assert_eq!(answer.status, 403, "{path}: {answer:?}");
        has_no_code(&answer);
    }
    assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    hub.stop().await
}
