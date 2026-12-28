// SPDX-License-Identifier: Apache-2.0
//! The page about the energy of the home.

use crate::serving::has_headers;
use crate::support::{Hub, Scratch, TestResult};
use cave_home_hub::BoxFuture;
use cave_home_portal::page::{Energies, Time};
use cave_home_portal::serving::PAGE_HEADERS;
use cave_home_portal_server::EnergySource;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Knows of everything but this month, and counts how often it is asked.
#[derive(Default)]
struct Counts {
    is_there: AtomicBool,
    asked: AtomicU32,
}

impl EnergySource for Counts {
    fn is_there(&self) -> bool {
        self.is_there.load(Ordering::Relaxed)
    }

    fn energies(&self, time: Time) -> BoxFuture<'_, Option<Energies>> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        let sun = match time {
            Time::Today => 4.5,
            Time::Week => 31.0,
            Time::Month => return Box::pin(async { None }),
        };
        let energies = Energies {
            sun: Some(sun),
            ..Energies::default()
        };
        Box::pin(async { Some(energies) })
    }
}

#[tokio::test]
async fn somebody_who_is_signed_in_sees_what_the_roof_has_made() -> TestResult {
    let folder = Scratch::new()?;
    let source = Arc::new(Counts::default());
    let hub = Hub::start_counting(source.clone(), folder.path()).await?;
    let mut family = hub.signed_in("en").await?;
    // It counts from now on: an adapter can be later than the page.
    assert_eq!(family.get("/energy").await?.status, 404);
    assert!(!family.get("/").await?.body.contains("/energy"));
    source.is_there.store(true, Ordering::Relaxed);
    assert!(family.get("/").await?.body.contains("href=\"/energy\""));

    // Nobody else learns when the house takes nothing.
    let mut stranger = hub.browser("en");
    for path in ["/energy", "/energy/week"] {
        assert_eq!(stranger.get(path).await?.leads_to(), Some("/sign-in"));
    }
    assert_eq!(source.asked.load(Ordering::Relaxed), 0);

    let today = family.get("/energy").await?;
    assert_eq!(today.status, 200);
    has_headers(&today, PAGE_HEADERS);
    assert!(today.body.contains("4.5\u{a0}kWh"), "{}", today.body);
    let week = family.get("/energy/week").await?;
    assert!(week.body.contains("31\u{a0}kWh"), "{}", week.body);
    assert_eq!(family.get("/energy/month").await?.status, 500);
    assert_eq!(family.get("/energy/year").await?.status, 404);
    hub.stop().await
}
