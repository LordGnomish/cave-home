// SPDX-License-Identifier: Apache-2.0
//! What the server needs to send the pages: files, addresses, headers. And
//! whether page, style sheet and script fit together.

use crate::days::{page_of_days, some_days};
use crate::energy::pages_about_energy;
use crate::html::{self, Element};
use crate::list::{page_of_a_list, some_entries};
use crate::new_devices::{bridge, page_of_new_devices};
use crate::{
    States, TestResult, devices_with_a_page, furnished, page_of, page_of_a_device, page_of_a_room,
    page_with_a_question, pages,
};
use cave_home_portal::alarm::{Alarm, Danger};
use cave_home_portal::area::{Domain, Entity, Home};
use cave_home_portal::label::Lang;
use cave_home_portal::live;
use cave_home_portal::page::{self, DaysView, Entry, Problem};
use cave_home_portal::serving::{self, File, Header};
use cave_home_portal::theme::{Breakpoint, Mode, Theme};
use cave_home_portal::viewmodel::{ActionKind, EntityState};
use std::collections::BTreeSet;
use std::time::Duration;

type Pages = Vec<(&'static str, Element)>;

/// The pages with devices on them.
const LIVE: [&str; 4] = ["home", "start", "device", "room"];

fn every_page() -> Result<Pages, Box<dyn std::error::Error>> {
    let (home, states) = furnished();
    let theme = Theme::cave_home_default();
    let pages = pages(&theme, Lang::En);
    let first = Entry::First { name: "x" };
    let wrong = Entry::Wrong { name: "x" };
    let later = Entry::Later { name: "x" };
    let no_cookie = Entry::NoCookie { name: "x" };
    let (days, silent) = (some_days(), ["Ding-1".to_owned()]);
    let the_days = DaysView {
        days: &days,
        silent: &silent,
        is_all: false,
    };
    let mut pages = vec![
        ("home", page_of(&home, &states, Lang::En)?),
        ("start", page_of(&Home::new(), &States::new(), Lang::En)?),
        ("sign-in", html::document(&pages.sign_in(first))?),
        ("wrong entry", html::document(&pages.sign_in(wrong))?),
        ("later entry", html::document(&pages.sign_in(later))?),
        ("no cookie", html::document(&pages.sign_in(no_cookie))?),
        ("problem", html::document(&pages.problem(Problem::Hub))?),
        ("sign-out", html::document(&pages.sign_out())?),
        ("room", page_of_a_room(&home, &states, "living", Lang::En)?),
        ("room", page_of_a_room(&home, &states, "spare", Lang::En)?),
        ("room", page_with_a_question(Lang::En)?),
        ("new devices", page_of_new_devices(&bridge(), Lang::En)?),
        ("days", page_of_days(&the_days, Lang::En)?),
        ("list", page_of_a_list(Some(&some_entries()), Lang::En)?),
        ("list", page_of_a_list(None, Lang::En)?),
    ];
    for (domain, state) in devices_with_a_page() {
        pages.push(("device", page_of_a_device(domain, state, Lang::En)?));
    }
    let energy = pages_about_energy(Lang::En)?.into_iter();
    pages.extend(energy.map(|page| ("energy", page)));
    Ok(pages)
}

/// The part of a page about a danger.
fn alarm() -> Result<Element, String> {
    let theme = Theme::cave_home_default();
    let pages = pages(&theme, Lang::En);
    let alarms = [Alarm {
        danger: Danger::Smoke,
        id: "binary_sensor.a".to_owned(),
        name: "Ding-1".to_owned(),
        room: None,
    }];
    let alarms = &alarms;
    html::fragment(&page::Pages { alarms, ..pages }.alarm())
}

/// The files a page asks for: where, and as what.
fn files_of(page: &Element) -> Vec<(&str, &str)> {
    page.everything()
        .into_iter()
        .filter_map(|element| {
            let address = element.get("href").or_else(|| element.get("src"))?;
            let kind = element.get("rel").unwrap_or(&element.name);
            (["link", "script"].contains(&&*element.name)).then_some((address, kind))
        })
        .collect()
}

fn file(end: &str) -> Result<File, Box<dyn std::error::Error>> {
    let (home, states) = furnished();
    let page = page_of(&home, &states, Lang::En)?;
    let address = files_of(&page)
        .into_iter()
        .map(|(address, _)| address)
        .find(|address| address.contains(end))
        .ok_or("the page does not ask for it")?;
    Ok(serving::file(address).ok_or("there is no such file")?)
}

pub fn style_sheet() -> Result<String, Box<dyn std::error::Error>> {
    let text = file("/portal-")?.body.into_owned();
    // Without its remarks.
    let mut rest = text.as_str();
    let mut rules = String::new();
    while let Some((before, after)) = rest.split_once("/*") {
        rules.push_str(before);
        rest = after.split_once("*/").ok_or("a remark without an end")?.1;
    }
    rules.push_str(rest);
    Ok(rules)
}

pub fn script() -> Result<String, Box<dyn std::error::Error>> {
    let (home, states) = furnished();
    let page = page_of(&home, &states, Lang::En)?;
    let address = page.only("script")?.get("src").ok_or("no address")?;
    let file = serving::file(address).ok_or("there is no such file")?;
    Ok(file.body.into_owned())
}

fn header<'a>(headers: &'a [Header], name: &str) -> Result<&'a str, String> {
    let mut found = headers
        .iter()
        .filter(|(one, _)| one.eq_ignore_ascii_case(name));
    match (found.next(), found.next()) {
        (Some((_, value)), None) => Ok(value),
        _ => Err(format!("{name} is not there once")),
    }
}

// ---- files -----------------------------------------------------------------

#[test]
fn every_file_a_page_asks_for_is_there() -> TestResult {
    for (name, page) in every_page()? {
        let files = files_of(&page);
        let kinds: Vec<&str> = files.iter().map(|(_, kind)| *kind).collect();
        if LIVE.contains(&name) {
            assert_eq!(kinds, ["icon", "stylesheet", "stylesheet", "script"]);
        } else {
            // Nothing changes on these pages.
            assert_eq!(kinds, ["icon", "stylesheet", "stylesheet"], "{name}");
        }
        for (address, kind) in files {
            let file = serving::file(address).ok_or_else(|| format!("no {address}"))?;
            let expected = match kind {
                "icon" => "image/svg+xml",
                "stylesheet" => "text/css; charset=utf-8",
                _ => "text/javascript; charset=utf-8",
            };
            assert_eq!(header(&file.headers(), "Content-Type")?, expected);
            assert!(!file.body.is_empty());
        }
    }
    Ok(())
}

/// The number in the address is made from the content. A browser may keep a
/// file for ever, because another content has another address.
#[test]
fn the_address_of_a_file_changes_with_its_content() -> TestResult {
    for (_, page) in every_page()? {
        for (address, _) in files_of(&page) {
            let file = serving::file(address).ok_or("no file")?;
            // FNV-1a, 64 bits.
            let number = file.body.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
            });
            assert!(address.contains(&format!("-{number:016x}.")), "{address}");
            let kept = header(&file.headers(), "Cache-Control")?.to_owned();
            assert_eq!(kept, "public, max-age=31536000, immutable");
            assert_eq!(
                header(&file.headers(), "X-Content-Type-Options")?,
                "nosniff"
            );
        }
    }
    Ok(())
}

#[test]
fn nothing_else_is_served() -> TestResult {
    let (home, states) = furnished();
    let page = page_of(&home, &states, Lang::En)?;
    let colours = files_of(&page)
        .into_iter()
        .map(|(address, _)| address)
        .find(|address| address.contains("colours"))
        .ok_or("no colours")?;
    assert!(serving::file(colours).is_some());
    let others = [
        String::new(),
        "/".to_owned(),
        "/assets/".to_owned(),
        "/assets/portal.css".to_owned(),
        "/assets/portal-0000000000000000.css".to_owned(),
        "/assets/../src/lib.rs".to_owned(),
        colours.replace("ffb000", "ffb001"),
        colours.replace("ffb000", "FFB000"),
        colours.replace("ffb000", "éé"),
        format!("{colours}?x"),
        colours.trim_start_matches('/').to_owned(),
    ];
    for address in others {
        assert!(serving::file(&address).is_none(), "{address:?}");
    }
    Ok(())
}

/// Every home has its own colours. They are in a file, because the pages have
/// no styles in themselves.
#[test]
fn the_colours_of_a_home_are_a_file_of_their_own() -> TestResult {
    let mut addresses = BTreeSet::new();
    for accent in ["#FFB000", "#ffb000", "#336699"] {
        let theme = Theme::new("Home", Mode::Light, accent).map_err(|e| format!("{e:?}"))?;
        let first = Entry::First { name: "x" };
        let page = html::document(&pages(&theme, Lang::En).sign_in(first))?;
        let address = files_of(&page)
            .into_iter()
            .map(|(address, _)| address)
            .find(|address| address.contains("colours"))
            .ok_or("no colours")?
            .to_owned();
        let sheet = serving::file(&address).ok_or("no file")?.body;
        for mode in [Mode::Light, Mode::Dark] {
            let look = theme.palette(mode);
            for colour in [look.page, look.tile, look.tile_on, look.ink, look.accent] {
                assert!(sheet.contains(&colour.to_string()), "{colour}");
            }
            // The bar of the browser has the colour of the page.
            assert!(page.all("meta").iter().any(|meta| {
                meta.get("name") == Some("theme-color")
                    && meta.get("content") == Some(&*look.page.to_string())
            }));
        }
        assert!(sheet.contains("prefers-color-scheme: dark"));
        addresses.insert(address);
    }
    assert_eq!(addresses.len(), 2, "{addresses:?}");
    Ok(())
}

// ---- headers ---------------------------------------------------------------

#[test]
fn a_page_may_use_its_own_files_and_nothing_else() -> TestResult {
    let policy = header(serving::PAGE_HEADERS, "Content-Security-Policy")?;
    let mut rules: Vec<(&str, &str)> = policy
        .split("; ")
        .map(|rule| rule.split_once(' ').ok_or("a rule without a value"))
        .collect::<Result<_, _>>()?;
    rules.sort_unstable();
    assert_eq!(
        rules,
        [
            ("base-uri", "'none'"),
            ("connect-src", "'self'"),
            ("default-src", "'none'"),
            ("form-action", "'self'"),
            ("frame-ancestors", "'none'"),
            ("img-src", "'self'"),
            ("script-src", "'self'"),
            ("style-src", "'self'"),
        ]
    );
    Ok(())
}

#[test]
fn a_page_is_not_kept_and_tells_nobody_where_it_was() -> TestResult {
    let headers = serving::PAGE_HEADERS;
    assert_eq!(header(headers, "Content-Type")?, "text/html; charset=utf-8");
    assert_eq!(header(headers, "Cache-Control")?, "no-store");
    assert_eq!(header(headers, "X-Content-Type-Options")?, "nosniff");
    // Not `no-referrer`: a browser would send `Origin: null` with a form
    // then (Fetch, "append a request `Origin` header"), and the server could
    // not tell its own page from another one by it.
    assert_eq!(header(headers, "Referrer-Policy")?, "same-origin");
    let events = serving::EVENT_HEADERS;
    assert_eq!(header(events, "Content-Type")?, "text/event-stream");
    assert_eq!(header(events, "Cache-Control")?, "no-store");
    Ok(())
}

/// Somebody may have nginx in front of the home. With its usual settings it
/// keeps back what is less than a page of memory, and an open page would never
/// hear anything. It lets the stream through at once when an answer asks for
/// that (`ngx_http_proxy_module`, `proxy_buffering`).
#[test]
fn a_proxy_does_not_keep_the_events_back() -> TestResult {
    let events = serving::EVENT_HEADERS;
    assert_eq!(header(events, "X-Accel-Buffering")?, "no");
    Ok(())
}

/// What the policy forbids is not on a page: a browser would only leave it
/// out, and nobody would notice.
#[test]
fn a_page_has_nothing_in_it_that_its_policy_forbids() -> TestResult {
    for (name, page) in every_page()? {
        for element in page.everything() {
            assert_ne!(element.name, "style", "{name}");
            if element.name == "script" {
                assert_eq!(element.children, []);
                assert!(element.get("src").is_some(), "{name}");
            }
            for (attribute, value) in &element.attributes {
                assert_ne!(attribute, "style", "{name}");
                assert!(!attribute.starts_with("on"), "{name}: {attribute}");
                let leads = ["action", "data-events", "data-forms", "href", "src"];
                if leads.contains(&attribute.as_str()) {
                    let own = value.starts_with('/') && !value.starts_with("//");
                    assert!(own || value.starts_with('#'), "{name}: {value}");
                }
            }
        }
    }
    for text in [style_sheet()?, file("colours")?.body.into_owned()] {
        assert!(!text.contains("url("));
        assert!(!text.contains("@import"));
    }
    let script = script()?;
    for forbidden in ["eval(", "Function(", "import(", "http:", "https:", ".style"] {
        assert!(!script.contains(forbidden), "{forbidden}");
    }
    Ok(())
}

/// A form sends an action as a word, and the server gets the action back.
#[test]
fn an_action_comes_back_from_its_word() {
    for kind in ActionKind::ALL {
        assert_eq!(ActionKind::from_word(kind.word()), Some(kind));
    }
    for other in [
        "", "TurnOn", "turn on", "turn_on ", "Turn_on", "toggle", "unlock\n",
    ] {
        assert_eq!(ActionKind::from_word(other), None, "{other:?}");
    }
}

// ---- page, style sheet and script fit together -----------------------------

/// The names after `before` in a text, up to the first other character.
fn names_after<'a>(text: &'a str, before: &str) -> BTreeSet<&'a str> {
    text.split(before)
        .skip(1)
        .map(|rest| {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                .unwrap_or(rest.len());
            &rest[..end]
        })
        .filter(|name| name.starts_with(|c: char| c.is_ascii_lowercase()))
        .collect()
}

#[test]
fn the_style_sheet_knows_every_class_and_no_other() -> TestResult {
    let sheet = style_sheet()?;
    let in_the_sheet = names_after(&sheet, ".");
    let mut pages = every_page()?;
    pages.push(("alarm", alarm()?));
    let on_a_page: BTreeSet<&str> = pages
        .iter()
        .flat_map(|(_, page)| page.everything())
        .filter_map(|element| element.get("class"))
        .flat_map(|classes| classes.split(' '))
        .collect();
    assert_eq!(in_the_sheet, on_a_page);
    Ok(())
}

/// Every colour comes from the palette, which is checked for contrast.
#[test]
fn the_style_sheet_has_no_colour_of_its_own() -> TestResult {
    let sheet = style_sheet()?;
    let colours = file("colours")?.body.into_owned();
    let mut used = names_after(&sheet, "var(--");
    assert!(used.remove("columns"), "the only one that is no colour");
    assert_eq!(used, names_after(&colours, "--"));
    for foreign in ["#", "rgb", "hsl", "color-mix"] {
        assert!(!sheet.contains(foreign), "{foreign}");
    }
    Ok(())
}

/// The widths are in `em`: whoever has set a larger text in the browser has
/// fewer tiles side by side, and the words still fit on their buttons.
#[test]
fn the_columns_are_those_of_the_theme() -> TestResult {
    let sheet = style_sheet()?;
    let rules: Vec<&str> = sheet.split("@media (min-width: ").skip(1).collect();
    let widths = [600, 1024];
    assert_eq!(rules.len(), widths.len());
    for (rule, width) in rules.into_iter().zip(widths) {
        let here = Breakpoint::from_width(width);
        assert_ne!(here, Breakpoint::from_width(width - 1), "{width}");
        let columns = rule
            .strip_prefix(&format!("{}em) {{", f64::from(width) / 16.0))
            .and_then(|rest| rest.split_once("--columns: "))
            .and_then(|(_, rest)| rest.split_once(';'))
            .ok_or_else(|| format!("no columns from {width} px"))?
            .0;
        assert_eq!(columns.parse::<u8>()?, here.columns());
    }
    assert_eq!(Breakpoint::Mobile.columns(), 1);
    Ok(())
}

/// With a large text there is no room for a slider between its buttons, none
/// for a button next to another, and none for a field next to its words.
#[test]
fn a_large_text_has_one_thing_in_a_row() -> TestResult {
    let sheet = style_sheet()?;
    let (_, narrow) = sheet
        .split_once("@media (max-width: 19em) {")
        .ok_or("nothing for a large text")?;
    let (narrow, _) = narrow.split_once("\n}").ok_or("no end")?;
    for rule in [
        "\n  .slide {\n    grid-row: 1;\n    grid-column: 1 / -1;\n  }",
        "\n  .code,\n  .moves,\n  .colours,\n  .other {\n    grid-template-columns: minmax(0, 1fr);\n  }",
    ] {
        assert!(narrow.contains(rule), "no {rule}");
    }
    Ok(())
}

/// 44 px in each direction are enough for a thumb. The width is that of the
/// words and the room around them; the height is the smallest there is.
#[test]
fn a_control_is_large_enough_for_a_thumb() -> TestResult {
    let sheet = style_sheet()?;
    for (control, height) in [
        ("\nnav a {", "min-height: "),
        ("\nbutton,\n.main,\nsummary {", "min-height: "),
        ("\n.card input,\ninput[type=\"text\"] {", "min-height: "),
        ("\ninput[type=\"range\"] {", " height: "),
        ("\nselect,\ninput[type=\"color\"] {", " height: "),
    ] {
        let height: f64 = sheet
            .split_once(control)
            .and_then(|(_, rest)| rest.split_once('}'))
            .and_then(|(rule, _)| rule.split_once(height))
            .and_then(|(_, value)| value.split_once("rem;"))
            .ok_or_else(|| format!("no smallest height for {control:?}"))?
            .0
            .parse()?;
        // A rem is 16 px, or more for somebody who wants larger text.
        assert!(height * 16.0 >= 44.0, "{control:?}: {height}rem");
    }
    Ok(())
}

/// Safari counts all of the name a list shows, also what is behind the edge of
/// the list. A page that is wider than the phone moves to the side under the
/// finger, so a card keeps what is in it.
#[test]
fn a_long_name_in_a_list_does_not_widen_the_page() -> TestResult {
    let sheet = style_sheet()?;
    let (_, rule) = sheet.split_once("\n.control {").ok_or("no rule")?;
    let (rule, _) = rule.split_once('}').ok_or("no end")?;
    assert!(rule.contains("\n  overflow: hidden;"), "{rule}");
    Ok(())
}

#[test]
fn the_style_sheet_minds_motion_and_focus() -> TestResult {
    let sheet = style_sheet()?;
    assert!(sheet.contains(":focus-visible"));
    assert!(!sheet.contains("outline: none"));
    assert!(!sheet.contains("outline: 0"));
    // Everything that moves is behind the question whether it may.
    let (still, moving) = sheet
        .split_once("@media (prefers-reduced-motion: no-preference)")
        .ok_or("nobody is asked")?;
    for word in ["transition", "animation", "@keyframes", "smooth"] {
        assert!(!still.contains(word), "{word}");
    }
    assert!(moving.contains("transition"));
    Ok(())
}

#[test]
fn the_script_finds_on_the_page_what_it_looks_for() -> TestResult {
    let script = script()?;
    let (home, states) = furnished();
    for (home, states) in [(&home, &states), (&Home::new(), &States::new())] {
        let page = page_of(home, states, Lang::En)?;
        let ids = names_after(&script, "getElementById(\"");
        assert!(!ids.is_empty());
        for id in ids {
            let element = page.by_id(id).ok_or_else(|| format!("no #{id}"))?;
            // Where a text will be put is there from the start, empty: a
            // screen reader says what changes in it.
            assert_eq!(element.words(), "", "{id}");
        }
        let body = page.only("body")?;
        let values = names_after(&script, "body.dataset.");
        assert!(values.len() >= 4, "{values:?}");
        for value in values {
            let mut attribute = String::from("data-");
            for letter in value.chars() {
                if letter.is_ascii_uppercase() {
                    attribute.push('-');
                }
                attribute.push(letter.to_ascii_lowercase());
            }
            let found = body.get(&attribute);
            assert!(found.is_some_and(|text| !text.is_empty()), "{attribute}");
        }
    }
    Ok(())
}

/// Whether one of the simple selectors the script uses fits: `h3`, `.next`,
/// `[data-entity]`, `[type=range]`, `link[href], script[src]`, `*`.
pub fn fits(element: &Element, selector: &str) -> bool {
    selector.split(", ").any(|one| {
        let (rest, attribute) = one
            .strip_suffix(']')
            .and_then(|one| one.split_once('['))
            .map_or((one, None), |(rest, attribute)| (rest, Some(attribute)));
        let (name, class) = rest.split_once('.').unwrap_or((rest, ""));
        let has = |attribute: &str| match attribute.split_once('=') {
            Some((attribute, value)) => element.get(attribute) == Some(value),
            None => element.get(attribute).is_some(),
        };
        (["", "*"].contains(&name) || element.name == name)
            && (class.is_empty() || element.has_class(class))
            && attribute.is_none_or(has)
    })
}

#[test]
fn what_the_script_selects_is_on_a_page() -> TestResult {
    let script = script()?;
    let pages = every_page()?;
    let mut selectors = BTreeSet::new();
    for call in ["querySelector(\"", "querySelectorAll(\"", "closest(\""] {
        for rest in script.split(call).skip(1) {
            selectors.insert(rest.split_once('"').ok_or("no end")?.0);
        }
    }
    assert!(selectors.contains("[data-entity]"), "{selectors:?}");
    for selector in selectors {
        let found = pages
            .iter()
            .flat_map(|(_, page)| page.everything())
            .any(|element| fits(element, selector));
        assert!(found, "nothing is {selector:?}");
    }
    Ok(())
}

/// The mark of a button on its way is on the place of the tile, or on a form or
/// a question that stays. The tile may be replaced meanwhile, and a mark on it
/// would go with it.
#[test]
fn a_button_on_its_way_looks_like_it() -> TestResult {
    let script = script()?;
    let marks = names_after(&script, "spot.setAttribute(\"");
    assert_eq!(marks, BTreeSet::from(["aria-busy"]));
    assert!(style_sheet()?.contains("\n[aria-busy=\"true\"] button {"));
    // It is no difference between two pages, and neither is what somebody has
    // opened. Otherwise all of the page would be replaced while somebody
    // presses a button or reads a question.
    let (_, compared) = script
        .split_once("const frame = ")
        .ok_or("no page is compared with another")?;
    let (without, _) = compared.split_once("return copy").ok_or("no end")?;
    let left_out = "[\"aria-busy\", \"open\", \"tabindex\"]) one.removeAttribute(name);";
    assert!(without.contains(left_out));
    Ok(())
}

/// A screen reader hears of every change but those of a measurement.
#[test]
fn only_a_measurement_changes_in_silence() -> TestResult {
    let theme = Theme::cave_home_default();
    for domain in Domain::ALL {
        let device = Entity::new("x", "Ding", domain, None::<String>);
        let state = EntityState::on_off("on")
            .with_number("value", 7.0)
            .with_number("current_temperature", 20.0);
        let tile = html::fragment(&pages(&theme, Lang::En).tile(&device, Some(&state)))?;
        let measures = tile
            .everything()
            .iter()
            .any(|element| fits(element, "[data-measures]"));
        let expected = matches!(domain, Domain::Sensor | Domain::Climate);
        assert_eq!(measures, expected, "{domain:?}");
    }
    Ok(())
}

/// The server says at least every `LONGEST_SILENCE` that it is there. The
/// page waits for two of these before it says that the connection is lost.
#[test]
fn the_page_waits_longer_than_the_server_is_silent() -> TestResult {
    let page = page_of(&Home::new(), &States::new(), Lang::En)?;
    let seconds = page
        .only("body")?
        .get("data-patience")
        .ok_or("the page does not say how long")?
        .parse()?;
    assert!(Duration::from_secs(seconds) > live::LONGEST_SILENCE * 2);
    Ok(())
}
