// SPDX-License-Identifier: Apache-2.0
//! The start and the stop, and settings that make no sense.

use crate::support::{Scratch, TestResult, family, square, state};
use cave_home_hub::TestClock;
use cave_home_presence::{Phone, Presence, PresenceConfig, Seen, Zone};
use time::macros::datetime;

fn clock() -> cave_home_hub::Clock {
    TestClock::at(datetime!(2021-06-01 9:00 UTC)).clock()
}

#[tokio::test]
async fn settings_that_make_no_sense() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home(clock())?;
    let with = |change: &dyn Fn(&mut PresenceConfig)| {
        let mut config = family();
        change(&mut config);
        let started = Presence::start(config, home.clone());
        started.err().map(|error| error.to_string())
    };
    for (told, expected) in [
        (
            with(&|config| config.radius = -5.0),
            "the radius of your home has to be a number of metres above 0",
        ),
        (
            with(&|config| config.phones[0].id = "Ayşe's phone".to_owned()),
            "`Ayşe's phone` cannot be the id of a phone or a person — take small letters, digits \
             and `_`",
        ),
        (
            with(&|config| config.phones.push(Phone::new("ayse_phone", "Again"))),
            "two phones or two people have the id `ayse_phone`",
        ),
        (
            with(&|config| config.people[1].id = "ayse".to_owned()),
            "two phones or two people have the id `ayse`",
        ),
        (
            with(&|config| config.phones[0].consider_home = std::time::Duration::ZERO),
            "`ayse_phone` needs some time in which it may sleep, or it is never at home",
        ),
        (
            with(&|config| config.people[1].devices = vec!["light.lamp".to_owned()]),
            "`light.lamp` is no device that can say where somebody is — its id looks like \
             `device_tracker.phone`",
        ),
    ] {
        assert_eq!(told.as_deref(), Some(expected));
    }
    assert_eq!(state(&home, "zone.home"), "none", "nothing was added");
    assert!(Zone::new("Work", 91.0, 0.0, 100.0).is_err());
    assert!(Zone::new("Work", 1.0, 0.0, f64::NAN).is_err());
    home.stop().await?;
    Ok(())
}

/// A stop leaves nothing behind that goes on, and another start takes over
/// with other settings: what is not in them any more is gone.
#[tokio::test]
async fn a_second_start() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home(clock())?;
    let mut config = family();
    config.place = Some(square()?);
    config.zones = vec![Zone::new("Work", 41.1, 29.0, 100.0)?];
    let presence = Presence::start(config.clone(), home.clone())?;
    assert_eq!(state(&home, "zone.work"), "unknown");
    assert!(home.clock().place().is_some());
    presence.stop().await;
    presence.stop().await;
    for id in ["zone.work", "zone.home", "sun.sun", "person.deniz"] {
        assert_eq!(state(&home, id), "unavailable", "{id}");
    }
    assert!(home.clock().place().is_none());

    config.zones.clear();
    config.people.pop();
    config.phones.pop();
    let presence = Presence::start(config, home.clone())?;
    for id in ["zone.work", "person.deniz", "device_tracker.deniz_phone"] {
        assert_eq!(state(&home, id), "none", "{id}");
    }
    presence.report("person.ayse", Seen::OnNetwork)?;
    assert_eq!(state(&home, "person.ayse"), "home");
    presence.stop().await;
    home.stop().await?;
    Ok(())
}

/// The home stops first, which is the wrong order, and nothing hangs.
#[tokio::test]
async fn a_home_that_stops_first() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home(clock())?;
    let presence = Presence::start(family(), home.clone())?;
    home.stop().await?;
    assert!(presence.report("person.ayse", Seen::OnNetwork).is_err());
    presence.stop().await;
    assert!(Presence::start(family(), home).is_err());
    Ok(())
}

/// A person has given a zone and a phone other names. The ids stay.
#[tokio::test]
async fn names_a_person_has_given() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home(clock())?;
    let presence = Presence::start(family(), home.clone())?;
    home.entities().rename("zone.home", Some("Villa"))?;
    presence.report("person.ayse", Seen::OnNetwork)?;
    let zone = home.states().get("zone.home").ok_or("a zone")?;
    assert_eq!(
        (zone.state.as_str(), zone.name()),
        ("1", "Villa".to_owned())
    );
    assert_eq!(state(&home, "person.ayse"), "home");
    presence.stop().await;
    let presence = Presence::start(family(), home.clone())?;
    let zone = home.states().get("zone.home").ok_or("a zone")?;
    assert_eq!(zone.name(), "Villa", "after another start as well");
    presence.stop().await;
    home.stop().await?;
    Ok(())
}

/// Two at once would say everything twice.
#[tokio::test]
async fn a_start_without_a_stop() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home(clock())?;
    let presence = Presence::start(family(), home.clone())?;
    presence.report("person.ayse", Seen::OnNetwork)?;
    let second = Presence::start(PresenceConfig::default(), home.clone());
    assert_eq!(
        second.err().map(|error| error.to_string()).as_deref(),
        Some("your home looks after who is there already")
    );
    assert_eq!(state(&home, "person.ayse"), "home", "nothing has changed");
    presence.stop().await;
    let presence = Presence::start(family(), home.clone())?;
    // One that is only dropped has ended as well.
    drop(presence);
    Presence::start(family(), home.clone())?.stop().await;
    home.stop().await?;
    Ok(())
}
