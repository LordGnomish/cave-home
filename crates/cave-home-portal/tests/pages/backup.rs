// SPDX-License-Identifier: Apache-2.0
//! What the page of the home says about the copies of the home.

use crate::html::{self, Element};
use crate::{States, TestResult, page_of, pages};
use cave_home_portal::area::{Area, Domain, Entity, Home, Own};
use cave_home_portal::label::{Lang, Phrase};
use cave_home_portal::moment::Moment;
use cave_home_portal::page::DeviceView;
use cave_home_portal::theme::Theme;
use cave_home_portal::viewmodel::EntityState;
use cave_home_portal::words::{self, Words};

const LAST: &str = "sensor.last_backup";
const PROBLEM: &str = "binary_sensor.backup_problem";

/// Every word that the home has for a problem with its copies, and one that this
/// page does not know yet, with what the page says.
pub const KINDS: [(&str, Words); 9] = [
    ("no_place", words::NO_BACKUP_YET),
    ("not_there", words::BACKUP_NOT_THERE),
    ("no_room", words::BACKUP_NO_ROOM),
    ("not_allowed", words::BACKUP_NOT_ALLOWED),
    ("worn_out", words::BACKUP_WORN_OUT),
    ("incomplete", words::BACKUP_INCOMPLETE),
    ("too_long", words::BACKUP_TOO_LONG),
    ("other", words::NO_NEW_BACKUP),
    ("something_new", words::NO_NEW_BACKUP),
];

fn own(id: &str, domain: Domain, own: Own) -> Entity {
    let mut entity = Entity::new(id, "", domain, None::<String>);
    entity.own = Some(own);
    entity
}

/// It was made at seventeen minutes past three.
fn last_night() -> EntityState {
    EntityState::on_off("2026-12-24T02:17:00+00:00")
        .with_string("device_class", "timestamp")
        .with_moment(Moment {
            days_ago: 0,
            year: 2026,
            month: 12,
            day: 24,
            hour: 3,
            minute: 17,
        })
}

pub fn wrong(kind: &str) -> EntityState {
    EntityState::on_off("on")
        .with_string("device_class", "problem")
        .with_string("kind", kind)
}

/// `home`, which says that something is wrong with its copies, and when the last
/// one was made.
pub fn with_a_problem(mut home: Home, mut states: States, kind: &str) -> (Home, States) {
    home.say_own(own(PROBLEM, Domain::BinarySensor, Own::BackupProblem));
    home.say_own(own(LAST, Domain::Sensor, Own::LastBackup));
    states.insert(PROBLEM.to_owned(), wrong(kind));
    states.insert(LAST.to_owned(), last_night());
    (home, states)
}

/// The section about the copies, if there is one.
fn about_the_copies(page: &Element, lang: Lang) -> Option<&Element> {
    let sections = page.all("section");
    let heading = words::BACKUP.text(lang);
    let is_it = |section: &&Element| section.only("h2").is_ok_and(|h2| h2.words() == heading);
    sections.into_iter().find(is_it)
}

/// It is the last thing on the page, in the language of whoever reads it, with the
/// reason and what to do.
#[test]
fn what_is_wrong_with_the_copies_is_said_with_what_to_do() -> TestResult {
    let mut home = Home::new();
    home.add_area(Area::new("a", "Zimmer-A", "sofa"));
    home.add_entity(Entity::new("light.a", "Ding-1", Domain::Light, Some("a")));
    for lang in Lang::ALL {
        for (kind, says) in KINDS {
            let (home, states) = with_a_problem(home.clone(), States::new(), kind);
            let page = page_of(&home, &states, lang)?;
            let copies = about_the_copies(&page, lang).ok_or("nothing about the copies")?;
            let sections = page.all("section");
            assert_eq!(
                sections.last().map(|last| last.words()),
                Some(copies.words())
            );
            let [problem, last] = copies.all("li")[..] else {
                return Err(format!("{copies:?}").into());
            };
            assert_eq!(
                problem.only("h3")?.words(),
                words::BACKUP_PROBLEM.text(lang)
            );
            assert!(
                problem.words().contains(says.text(lang)),
                "{kind}: {problem:?}"
            );
            assert!(problem.words().contains(words::DETECTED.text(lang)));
            assert_eq!(last.only("h3")?.words(), words::LAST_BACKUP.text(lang));
            assert!(last.words().contains("3:17"), "{last:?}");
            // There is nothing to press.
            assert_eq!(copies.all("form").len(), 0);
        }
    }
    Ok(())
}

/// What a person types stands at the end, in every language.
#[test]
fn a_home_without_copies_says_how_to_begin() {
    let theme = Theme::cave_home_default();
    let problem = own(PROBLEM, Domain::BinarySensor, Own::BackupProblem);
    for lang in Lang::ALL {
        let html = pages(&theme, lang).tile(&problem, Some(&wrong("no_place")));
        let command = ": sudo cave-home backup /media/stick</p>";
        assert!(html.contains(command), "{html}");
    }
}

/// A lamp comes first: how it gets in stays on the page of a home that has nothing
/// but a problem with its copies.
#[test]
fn a_home_without_a_device_still_says_how_the_first_one_gets_in() -> TestResult {
    for lang in Lang::ALL {
        let (home, states) = with_a_problem(Home::new(), States::new(), "no_place");
        let page = page_of(&home, &states, lang)?;
        let main = page.only("main")?;
        assert!(main.words().contains(Phrase::EmptyHome.text(lang)));
        assert_eq!(main.only("ol")?.all("li").len(), 3);
        assert!(about_the_copies(&page, lang).is_some());
    }
    let page = page_of(&Home::new(), &States::new(), Lang::En)?;
    assert!(about_the_copies(&page, Lang::En).is_none());
    Ok(())
}

/// That nothing is wrong is no news.
#[test]
fn the_home_says_something_only_when_there_is_something_to_say() {
    let unknown = EntityState::on_off("unknown");
    for (own, state, says) in [
        (Own::LastBackup, &unknown, false),
        (Own::LastBackup, &last_night(), true),
        (Own::BackupProblem, &unknown, false),
        (Own::BackupProblem, &EntityState::on_off("off"), false),
        (Own::BackupProblem, &EntityState::unavailable(), false),
        (Own::BackupProblem, &wrong("not_there"), true),
    ] {
        assert_eq!(own.says_something(state), says, "{own:?} {state:?}");
    }
}

/// A person may call it something else, and then that is its name for everybody.
#[test]
fn a_name_that_somebody_has_given_counts_in_every_language() -> TestResult {
    let mut last = own(LAST, Domain::Sensor, Own::LastBackup);
    for (given, lang, expected) in [
        ("", Lang::De, "Letzte Sicherung"),
        ("", Lang::Tr, "Son yedek"),
        ("Ding-1", Lang::Tr, "Ding-1"),
    ] {
        given.clone_into(&mut last.name);
        let theme = Theme::default_in(lang);
        let states = States::from([(last.id.clone(), last_night())]);
        let page = html::document(&pages(&theme, lang).device(&DeviceView {
            device: &last,
            changed: None,
            others: &[],
            states: &states,
            rooms: &[],
        }))?;
        assert_eq!(page.only("h1")?.words(), expected);
        assert!(page.only("title")?.words().starts_with(expected));
        // And it is in the field, for whoever wants only another room.
        let fields = page.all("input");
        let name = fields.iter().find(|field| field.get("id") == Some("name"));
        assert_eq!(name.and_then(|name| name.get("value")), Some(expected));
    }
    for name in ["Last backup", "Letzte Sicherung", "Son yedek"] {
        assert!(Own::LastBackup.is_called(name));
        assert!(!Own::BackupProblem.is_called(name));
    }
    Ok(())
}
