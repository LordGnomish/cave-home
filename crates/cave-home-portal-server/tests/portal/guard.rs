// SPDX-License-Identifier: Apache-2.0
//! The alarm of the house on its page: the code goes to the alarm and to nothing
//! else, and the page says which windows are open.

use crate::client::{Answer, Browser};
use crate::support::{Does, Hub, Scratch, TestError, TestResult};
use cave_home_hub::command::{Alarm, Code};
use cave_home_hub::{Command, ControlError};
use serde_json::{Value, json};
use std::sync::LazyLock;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::mpsc::error::TryRecvError;

/// A code that is nowhere else in an answer or in the log.
const CODE: &str = "258013";

/// What the alarm of the house says to a wrong code.
static WRONG: LazyLock<ControlError> =
    LazyLock::new(|| ControlError::Unsuitable(Code::UNSUITABLE.to_owned()));

fn looks() -> Value {
    json!({ "supported_features": 63, "code_format": "number", "code_arm_required": true })
}

#[tokio::test]
async fn the_code_arrives_with_what_is_wanted() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (alarm, mut asked) =
        hub.add_switched("alarm_control_panel", "House", "disarmed", Does::AsAsked)?;
    let page = format!("/device/{alarm}");
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/sign-out").await?.token()?;
    let submit = async |browser: &mut Browser, word: &str, code: &str| {
        let fields = [
            ("entity", &*alarm),
            ("action", word),
            ("code", code),
            ("token", &*token),
        ];
        browser.post(&page, &fields).await
    };
    for (state, word, wanted) in [
        ("disarmed", "arm_night", Alarm::ArmNight),
        ("armed_night", "disarm", Alarm::Disarm),
        ("unknown", "disarm", Alarm::Disarm),
    ] {
        hub.report(&alarm, state, looks())?;
        let answer = submit(&mut browser, word, CODE).await?;
        assert_eq!(answer.leads_to(), Some(&*page), "{answer:?}");
        let code = Some(Code::new(CODE.to_owned()));
        assert_eq!(asked.try_recv(), Ok(Command::Alarm(wanted, code)));
    }
    // Without a code nobody is asked, and neither for what the page does not have.
    hub.report(&alarm, "armed_night", looks())?;
    for (word, code, status) in [("disarm", "", 422), ("arm_home", CODE, 403)] {
        let answer = submit(&mut browser, word, code).await?;
        assert_eq!(answer.status, status, "{answer:?}");
        assert!(!format!("{answer:?}").contains(CODE), "{answer:?}");
    }
    assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    assert!(hub.lines.all().iter().all(|line| !line.contains(CODE)));
    hub.stop().await
}

#[tokio::test]
async fn the_page_names_what_is_open() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (alarm, _) = hub.add_switched("alarm_control_panel", "House", "disarmed", Does::AsAsked)?;
    hub.report(&alarm, "disarmed", looks())?;
    for (domain, name, state, class) in [
        ("binary_sensor", "Kitchen window", "on", "window"),
        ("binary_sensor", "Bath window", "off", "window"),
        ("binary_sensor", "Hall motion", "on", "motion"),
        ("cover", "Garage", "opening", "garage"),
        ("cover", "Gate", "closed", "gate"),
        ("cover", "Blind", "open", "blind"),
        // The same door, with a sensor of its own.
        ("binary_sensor", "Garage", "on", "garage_door"),
    ] {
        let (id, _) = hub.add_switched(domain, name, state, Does::AsAsked)?;
        hub.report(&id, state, json!({ "device_class": class }))?;
    }
    let mut browser = hub.signed_in("en").await?;
    let page = browser.get(&format!("/device/{alarm}")).await?.body;
    let open: Vec<&str> = page
        .split("<p class=\"open\"><bdi>")
        .skip(1)
        .filter_map(|rest| rest.split("</bdi> is still open.</p>").next())
        .collect();
    assert_eq!(open, ["Garage", "Kitchen window"], "{page}");
    hub.stop().await
}

/// How the page answers when `code` is typed to turn the `alarm` off.
async fn type_a_code(browser: &mut Browser, alarm: &str, code: &str) -> Result<Answer, TestError> {
    let token = browser.get("/sign-out").await?.token()?;
    let fields = [
        ("entity", alarm),
        ("action", "disarm"),
        ("code", code),
        ("token", &*token),
    ];
    browser.post(&format!("/device/{alarm}"), &fields).await
}

/// How many times the alarm has been asked since the last look.
fn times(asked: &mut UnboundedReceiver<Command>) -> usize {
    std::iter::from_fn(|| asked.try_recv().ok()).count()
}

/// An alarm of another maker is like a lock: many a one does not say that a code
/// was wrong, and five of them are enough for a while. Nobody gets five more by
/// arming it in another way, which may need no code. Only when it has been
/// turned off somebody knew the code.
#[tokio::test]
async fn after_five_codes_the_alarm_of_another_maker_waits() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (alarm, mut asked) =
        hub.add_switched("alarm_control_panel", "House", "armed_away", Does::Silently)?;
    let looks =
        || json!({ "supported_features": 63, "code_format": "number", "code_arm_required": false });
    hub.report(&alarm, "armed_away", looks())?;
    let mut browsers = [hub.signed_in("en").await?, hub.signed_in("en").await?];
    for number in 0..8 {
        let answer = type_a_code(&mut browsers[number % 2], &alarm, "1111").await?;
        let status = if number < 5 { 303 } else { 429 };
        assert_eq!(answer.status, status, "{number}: {answer:?}");
    }
    assert_eq!(times(&mut asked), 5);
    for state in ["armed_home", "unavailable", "armed_night"] {
        hub.report(&alarm, state, looks())?;
    }
    let answer = type_a_code(&mut browsers[0], &alarm, CODE).await?;
    assert_eq!(answer.status, 429, "{answer:?}");
    assert!(!format!("{answer:?}").contains(CODE), "{answer:?}");
    for says in [
        "The alarm takes no code at the moment",
        "After five that did not work it waits, a minute or longer. Then try again.",
    ] {
        assert!(answer.body.contains(says), "{answer:?}");
    }
    assert_eq!(times(&mut asked), 0);
    let why = "it has had five codes that did not work, so the next one has to wait";
    let lines = hub.lines.all();
    assert_eq!(lines.iter().filter(|line| line.contains(why)).count(), 1);

    // Somebody has turned it off, at the panel in the hall.
    for state in ["disarmed", "armed_away"] {
        hub.report(&alarm, state, looks())?;
    }
    hub.report(&alarm, "disarmed", looks())?;
    let token = browsers[0].get("/sign-out").await?.token()?;
    let fields = [
        ("entity", &*alarm),
        ("action", "arm_away"),
        ("code", CODE),
        ("token", &*token),
    ];
    let page = format!("/device/{alarm}");
    let answer = browsers[0].post(&page, &fields).await?;
    assert_eq!(answer.leads_to(), Some(&*page), "{answer:?}");
    assert_eq!(times(&mut asked), 1);
    hub.stop().await
}

/// The alarm of the house knows which codes were wrong, and makes its own pauses
/// after them: the page hands it every one.
#[tokio::test]
async fn the_alarm_of_the_house_counts_the_wrong_codes_itself() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (alarm, mut asked) = hub.add_of(
        "manual",
        "alarm_control_panel",
        "House",
        "armed_away",
        Does::Nothing(&WRONG),
    )?;
    hub.report(&alarm, "armed_away", looks())?;
    let mut browser = hub.signed_in("en").await?;
    for number in 0..8 {
        let answer = type_a_code(&mut browser, &alarm, "1111").await?;
        assert_eq!(answer.status, 422, "{number}: {answer:?}");
        assert!(answer.body.contains("The code is not right<"), "{answer:?}");
    }
    assert_eq!(times(&mut asked), 8);
    let lines = hub.lines.all();
    let why = "the code does not suit the alarm";
    assert!(lines.iter().any(|line| line.contains(why)), "{lines:?}");
    hub.stop().await
}
