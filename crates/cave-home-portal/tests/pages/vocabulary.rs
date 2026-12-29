// SPDX-License-Identifier: Apache-2.0
//! Every word a page shows is from the vocabulary of its language.

use crate::days::{page_of_days, some_days};
use crate::energy::pages_about_energy;
use crate::html::{self, Element};
use crate::list::{page_of_a_list, some_entries};
use crate::new_devices::{everything, page_of_new_devices};
use crate::{
    DEVICE_SIGN_IN, States, TestResult, devices_with_a_page, furnished, page_of, page_of_a_device,
    page_of_a_room, page_with_a_question, pages,
};
use cave_home_portal::alarm::{Alarm, Danger};
use cave_home_portal::area::Home;
use cave_home_portal::label::{Lang, Phrase};
use cave_home_portal::newcomer::Search;
use cave_home_portal::page::{DaysView, Entry, Pages, Problem};
use cave_home_portal::serving::SIGN_IN_FILE;
use cave_home_portal::theme::Theme;
use cave_home_portal::words;

/// The attributes a person gets to read or to hear.
const READ_BY_PEOPLE: [&str; 10] = [
    "alt",
    "aria-label",
    "aria-description",
    "aria-valuetext",
    "data-back",
    "data-failed",
    "data-lost",
    "data-unheard",
    "placeholder",
    "title",
];

const PHRASES: [Phrase; 17] = [
    Phrase::On,
    Phrase::Off,
    Phrase::Open,
    Phrase::Closed,
    Phrase::Locked,
    Phrase::Unlocked,
    Phrase::Unavailable,
    Phrase::ActionTurnOn,
    Phrase::ActionTurnOff,
    Phrase::ActionOpen,
    Phrase::ActionClose,
    Phrase::ActionLock,
    Phrase::ActionUnlock,
    Phrase::ActionRun,
    Phrase::EmptyHome,
    Phrase::Favorites,
    Phrase::Scenes,
];

/// Every page there is, in one language.
fn every_page(lang: Lang) -> Result<Vec<Element>, Box<dyn std::error::Error>> {
    let (home, states) = furnished();
    let theme = Theme::default_in(lang);
    let pages = pages(&theme, lang);
    let (days, silent) = (some_days(), ["Ding-1".to_owned()]);
    let few = DaysView {
        days: &days,
        silent: &silent,
        is_all: false,
    };
    let none = DaysView {
        days: &[],
        silent: &[],
        is_all: true,
    };
    let mut all = vec![
        page_of(&home, &states, lang)?,
        page_of(&Home::new(), &States::new(), lang)?,
        html::document(&pages.sign_in(Entry::First { name: "Ding" }))?,
        html::document(&pages.sign_in(Entry::Wrong { name: "Ding" }))?,
        html::document(&pages.sign_in(Entry::WrongAgain { name: "Ding" }))?,
        html::document(&pages.sign_in(Entry::Later { name: "Ding" }))?,
        html::document(&pages.sign_in(Entry::Failed { name: "Ding" }))?,
        html::document(&pages.sign_in(Entry::NoCookie { name: "Ding" }))?,
        html::document(&pages.sign_in(Entry::OutForNow { name: "Ding" }))?,
        html::document(&pages.sign_out())?,
        page_of_a_room(&home, &states, "living", lang)?,
        page_of_a_room(&home, &states, "spare", lang)?,
        page_with_a_question(lang)?,
        page_of_new_devices(&everything(), lang)?,
        page_of_new_devices(&Search::Found(Vec::new()), lang)?,
        page_of_new_devices(&Search::NotYet, lang)?,
        page_of_new_devices(&Search::Off, lang)?,
        page_of_days(&few, lang)?,
        page_of_days(&none, lang)?,
        page_of_a_list(Some(&some_entries()), lang)?,
        page_of_a_list(Some(&[]), lang)?,
        page_of_a_list(None, lang)?,
    ];
    all.extend(pages_about_energy(lang)?);
    for problem in Problem::ALL {
        all.push(html::document(&pages.problem(problem))?);
        let refused = Some(problem);
        all.push(html::document(&Pages { refused, ..pages }.sign_out())?);
    }
    let alarms = Danger::ALL.map(|danger| Alarm {
        danger,
        id: "binary_sensor.a".to_owned(),
        name: "Ding-1".to_owned(),
        room: Some("Zimmer-A".to_owned()),
    });
    let alarms = &alarms;
    all.push(html::fragment(&Pages { alarms, ..pages }.alarm())?);
    for (domain, state) in devices_with_a_page() {
        all.push(page_of_a_device(domain, state, lang)?);
    }
    Ok(all)
}

/// Every text a person gets to read or to hear.
fn read_by_people(page: &Element) -> Vec<&str> {
    let mut texts = page.texts();
    for element in page.everything() {
        texts.extend(READ_BY_PEOPLE.iter().filter_map(|name| element.get(name)));
    }
    texts
}

/// The words of one language, longest first: "Turn on" goes before "On".
fn vocabulary(lang: Lang) -> Vec<&'static str> {
    let mut known: Vec<&str> = PHRASES
        .iter()
        .map(|phrase| phrase.text(lang))
        .chain(
            words::ALL
                .iter()
                // A text with a place for a value is there in two halves.
                .flat_map(|words| words.text(lang).split("{}")),
        )
        // The view for what has no room (autogen.rs).
        .chain(match lang {
            Lang::En => ["Other"],
            Lang::De => ["Sonstiges"],
            Lang::Tr => ["Diğer"],
        })
        .filter(|text| !text.trim().is_empty())
        .collect();
    known.sort_by_key(|text| std::cmp::Reverse(text.len()));
    known
}

/// `text` without what the home itself is called and measures.
fn without_names(text: &str) -> String {
    let mut text = text.to_owned();
    for name in [
        "Ding-", "Zimmer-A", "Zimmer-B", "Zimmer-C", "21°", "kWh", "4.2 kW", "4,2 kW",
    ] {
        text = text.replace(name, "");
    }
    for fact in [
        DEVICE_SIGN_IN.address,
        DEVICE_SIGN_IN.name,
        DEVICE_SIGN_IN.password_file,
        SIGN_IN_FILE,
    ] {
        if text == fact {
            return String::new();
        }
    }
    text.replace("·", "")
        .replace(|c: char| c.is_ascii_digit(), "")
}

#[test]
fn no_page_has_a_word_from_elsewhere() -> TestResult {
    for lang in Lang::ALL {
        let known = vocabulary(lang);
        for page in every_page(lang)? {
            for text in read_by_people(&page) {
                let mut rest = without_names(text);
                for word in &known {
                    rest = rest.replace(word, "");
                }
                let letters: String = rest.chars().filter(|c| c.is_alphabetic()).collect();
                assert_eq!(letters, "", "{lang:?}: {text:?}");
            }
        }
    }
    Ok(())
}

/// Whoever hears the page instead of seeing it gets to know what each control
/// is for: a link and a button by their words, a field by its label.
#[test]
fn every_control_says_what_it_is_for() -> TestResult {
    for lang in Lang::ALL {
        for page in every_page(lang)? {
            let labels = page.all("label");
            for control in page.everything() {
                let named = match control.name.as_str() {
                    "a" | "button" | "summary" => !control.words().trim().is_empty(),
                    "input" | "select" if control.get("type") != Some("hidden") => labels
                        .iter()
                        .any(|label| label.get("for") == control.get("id")),
                    _ => continue,
                };
                assert!(named, "{lang:?}: {control:?}");
            }
        }
    }
    Ok(())
}

/// Charter 6.3, ADR-007 and docs/ui-language.md name what a household never
/// reads. Some more words of the trade are here as well.
#[test]
fn no_page_has_a_word_of_the_technology() -> TestResult {
    let never = [
        "api",
        "browser",
        "certificate",
        "cluster",
        "container",
        "cookie",
        "csrf",
        "deployment",
        "entity",
        "error",
        "etcd",
        "fehler",
        "helm",
        "http",
        "javascript",
        "json",
        "k3s",
        "kubelet",
        "kubernetes",
        "login",
        "manifest",
        "mqtt",
        "namespace",
        "node",
        "payload",
        "pod",
        "port",
        "qos",
        "rbac",
        "script",
        "server",
        "session",
        "sitzung",
        "sunucu",
        "tasmota",
        "timeout",
        "token",
        "topic",
        "url",
        "username",
        "yaml",
        "zigbee",
        "çerez",
    ];
    for lang in Lang::ALL {
        for page in every_page(lang)? {
            for text in read_by_people(&page) {
                let words = text.to_lowercase();
                let mut words = words.split(|c: char| !c.is_alphanumeric());
                if let Some(word) = words.find(|word| never.contains(word)) {
                    return Err(format!("{lang:?}: {word:?} in {text:?}").into());
                }
            }
        }
    }
    Ok(())
}
