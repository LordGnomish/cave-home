// SPDX-License-Identifier: Apache-2.0
//! What a device has done, on its page, as somebody remembers it.

use crate::support::{Hub, Scratch, TestResult};
use cave_home_hub::BoxFuture;
use cave_home_portal::area::Domain;
use cave_home_portal::past::{On, Part, Recent, Span, Wanted};
use cave_home_portal_server::{Asked, Forgotten, Remembers};
use serde_json::json;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

const HOUR: i64 = 3_600_000;

/// Remembers that everything was on for half an hour, and what it was asked.
#[derive(Default)]
struct Somebody(Mutex<Vec<Asked>>);

impl Somebody {
    fn asked(&self) -> Vec<Asked> {
        std::mem::take(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Remembers for Somebody {
    fn recent(&self, asked: Asked) -> BoxFuture<'_, Result<Recent, Forgotten>> {
        let answer = match &*asked.id {
            "light.none" => Err(Forgotten::Nothing),
            "light.later" => Err(Forgotten::NotNow),
            _ => Ok(Recent {
                parts: vec![Part {
                    from: asked.now - HOUR,
                    to: asked.now,
                    number: None,
                    growth: None,
                    on: Some(On {
                        times: 2,
                        lasted: HOUR / 2,
                    }),
                }],
                to: asked.now,
                ..Recent::default()
            }),
        };
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(asked);
        Box::pin(async { answer })
    }
}

#[tokio::test]
async fn a_page_shows_what_somebody_remembers() -> TestResult {
    let folder = Scratch::new()?;
    let somebody = Arc::new(Somebody::default());
    let hub = Hub::start_with_past(somebody.clone(), folder.path()).await?;
    let on = || Some(("on", json!({})));
    let lamp = hub.add("light", "Lamp", on())?;
    let mut browser = hub.signed_in("en").await?;
    for (query, span) in [
        ("", Span::Day),
        ("?past=week", Span::Week),
        ("?past=month", Span::Month),
        ("?past=for-ever", Span::Day),
    ] {
        let page = browser.get(&format!("/device/{lamp}{query}")).await?;
        assert_eq!(page.status, 200);
        assert!(page.body.contains("On: 30 min · How often: 2"), "{page:?}");
        let [asked] = &somebody.asked()[..] else {
            return Err("not asked once".into());
        };
        assert_eq!((&asked.id, asked.domain), (&lamp, Domain::Light));
        assert_eq!((asked.wanted, asked.span), (Wanted::OnAndOff, span));
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
        let ago = i64::try_from(now)? - asked.now;
        assert!((0..HOUR).contains(&ago), "{ago}");
    }
    // Nothing is remembered of one, and too many ask about the other.
    for (name, has_a_part, says) in [
        ("None", false, "Lamp"),
        ("Later", true, "Your home is busy"),
    ] {
        let id = hub.add("light", name, on())?;
        let page = browser.get(&format!("/device/{id}")).await?;
        assert_eq!(page.body.contains("id=\"past\""), has_a_part, "{name}");
        assert_eq!(page.body.contains(says), has_a_part, "{name}");
    }
    hub.stop().await
}

/// Nobody is asked for somebody who is not signed in, nor about who is at home.
#[tokio::test]
async fn nobody_asks_about_what_a_page_does_not_show() -> TestResult {
    let folder = Scratch::new()?;
    let somebody = Arc::new(Somebody::default());
    let hub = Hub::start_with_past(somebody.clone(), folder.path()).await?;
    let door = hub.add(
        "binary_sensor",
        "Door",
        Some(("on", json!({"device_class": "door"}))),
    )?;
    let presence = json!({"device_class": "presence"});
    let phone = hub.add("binary_sensor", "Phone", Some(("on", presence)))?;
    let text = hub.add("sensor", "Text", Some(("some words", json!({}))))?;
    let answer = hub.browser("en").get(&format!("/device/{door}")).await?;
    assert_eq!(answer.leads_to(), Some("/sign-in"));
    let mut browser = hub.signed_in("en").await?;
    for id in [phone, text] {
        let page = browser.get(&format!("/device/{id}?past=week")).await?;
        assert_eq!(page.status, 200);
        assert!(!page.body.contains("id=\"past\""), "{id}");
    }
    assert_eq!(somebody.asked(), []);
    let page = browser.get(&format!("/device/{door}")).await?;
    assert!(page.body.contains("Open: 30 min"), "{page:?}");
    hub.stop().await
}
