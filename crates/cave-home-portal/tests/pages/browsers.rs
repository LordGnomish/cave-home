// SPDX-License-Identifier: Apache-2.0
//! The browsers of a household. The tablet on the wall is often one that gets
//! no new browser any more.
//!
//! The script of the home's page is for Chrome 66, Firefox 58, Safari 12.1
//! (iOS 12.2) and later. What only newer ones have is easily used by mistake,
//! because the browser on the desk has it. So everything the script uses is
//! in a list here.
//!
//! A style sheet is easier: a browser leaves out what it does not know. It
//! only needs something it does know in the same place.

use crate::TestResult;
use crate::serving::{script, style_sheet};
use std::collections::BTreeSet;

/// What the script asks of a browser: signs, words, and names of others.
///
/// Those three browsers know all of it (MDN, browser-compat-data 8.1.14).
/// Whoever uses something new looks up since when browsers have it, and
/// enters it here.
const KNOWN: [&str; 3] = [
    "( ) [ ] { } ; , : . ... ? = => === !== ! && || + - * / < <= > >=",
    "async await catch const continue delete else false for if in let new \
     of return true try undefined",
    "abort AbortController abs activeElement add addEventListener \
     appendChild assign body Boolean bottom ceil checked childNodes clear \
     clearTimeout clientX clientY cloneNode close closest contains content \
     createElement credentials data dataset Date document documentElement \
     DOMParser entries EventSource every fetch filter firstElementChild \
     floor focus forEach form FormData get getAttribute getAttributeNames \
     getBoundingClientRect getElementById has hasAttribute id \
     includes indexOf innerHeight innerHTML join JSON key lang length location Map map Math max method min \
     nodeName nodeValue now Number ok once onerror onmessage onopen OPEN \
     open parse parseFromString pathname performance persisted \
     preventDefault prototype querySelector querySelectorAll readyState \
     redirected reload remove removeAttribute repeat replace replaceWith \
     Request reset round scrollBy scrollTo scrollX scrollY search Set set setAttribute \
     setInterval setTimeout signal size slice status tabIndex target text \
     textContent title toLocaleString top touches URL url URLSearchParams value \
     values visibilityState WeakMap window",
];

/// Names in the script that no browser has to know.
const NOT_NEEDED: [&str; 5] = [
    // What a message has in it (src/live.rs).
    "entity",
    "html",
    // What the script remembers of a finger.
    "field",
    "isScrolling",
    // Where it is not known, the script puts the page back.
    "preventScroll",
];

/// A script without its remarks and its texts. The code in a template stays.
fn code(script: &str) -> Result<String, String> {
    let mut code = String::new();
    // How many `{` are open in each `${` around the place we are at.
    let mut templates: Vec<usize> = Vec::new();
    let mut rest = script;
    while let Some(next) = rest.chars().next() {
        let after = &rest[next.len_utf8()..];
        if rest.starts_with("//") {
            rest = rest.find('\n').map_or("", |end| &rest[end..]);
        } else if next == '"' {
            let (text, following) = after.split_once('"').ok_or("a text without an end")?;
            if text.contains(['\\', '\n']) {
                return Err(format!("this reader is too simple for {text:?}"));
            }
            rest = following;
        } else if next == '`' || (next == '}' && templates.last() == Some(&0)) {
            // The words of a template, up to its end or to the code in it.
            if next == '}' {
                templates.pop();
            }
            let end = after.find('`').ok_or("a template without an end")?;
            let inside = after.find("${").filter(|begin| *begin < end);
            if inside.is_some() {
                templates.push(0);
            }
            code.push(' ');
            rest = inside.map_or(&after[end + 1..], |begin| &after[begin + 2..]);
        } else {
            match (next, templates.last_mut()) {
                ('{', Some(open)) => *open += 1,
                ('}', Some(open)) => *open -= 1,
                _ => {}
            }
            code.push(next);
            rest = after;
        }
    }
    Ok(code)
}

const fn is_word(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '_' | '$')
}

/// The words and the signs of `code`. Signs that follow each other are one, as
/// they are for a browser: `?.`, `??=`.
fn parts(code: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut rest = code.trim_start();
    while let Some(first) = rest.chars().next() {
        let belongs = |next: char| {
            if is_word(first) {
                is_word(next)
            } else {
                [first, next]
                    .iter()
                    .all(|sign| "!%&*+-./<=>?^|~".contains(*sign))
            }
        };
        let after = &rest[first.len_utf8()..];
        let end = after.find(|next| !belongs(next)).unwrap_or(after.len());
        let (part, following) = rest.split_at(first.len_utf8() + end);
        parts.push(part);
        rest = following.trim_start();
    }
    parts
}

/// The names a script gives itself: after `const` and `let`, and in front of
/// `=>`. What a function takes out of its argument, `({ body }) =>`, is not
/// among them.
fn names_of_its_own<'a>(parts: &[&'a str]) -> BTreeSet<&'a str> {
    let mut names: BTreeSet<&str> = BTreeSet::new();
    for (at, part) in parts.iter().enumerate() {
        match *part {
            "const" | "let" => {
                let ends = |part: &&&str| !["=", "of", ";"].contains(*part);
                names.extend(parts[at + 1..].iter().take_while(ends));
            }
            "=>" => {
                let before = parts[..at].iter().rev();
                if parts[..at].ends_with(&[")"]) {
                    let ends = |part: &&&str| !["(", "}"].contains(*part);
                    names.extend(before.skip(1).take_while(ends));
                } else {
                    names.extend(before.take(1));
                }
            }
            _ => {}
        }
    }
    names.retain(|name| name.starts_with(is_word));
    names
}

/// What a browser has to know to run a script.
fn asks_for(script: &str) -> Result<BTreeSet<String>, String> {
    let code = code(script)?;
    let parts = parts(&code);
    let own = names_of_its_own(&parts);
    let mut asked = BTreeSet::new();
    for (at, part) in parts.iter().enumerate() {
        let before = &parts[..at];
        // `const { body } = document` is `document.body`.
        let brace = before.iter().rposition(|one| ["{", "}"].contains(one));
        let is_taken_out = brace.is_some_and(|brace| {
            let begins = |word| before[..=brace].ends_with(&[word, "{"]);
            (begins("const") || begins("let")) && part.starts_with(is_word)
        });
        let is_a_member = is_taken_out || before.ends_with(&["."]);
        // An attribute of the page. Another test looks for these.
        let is_on_the_page = before.ends_with(&["dataset", "."]);
        let is_a_number = part.bytes().all(|digit| digit.is_ascii_digit());
        let is_its_own = !is_a_member && own.contains(part);
        if !(is_on_the_page || is_a_number || is_its_own) {
            asked.insert((*part).to_owned());
        }
    }
    Ok(asked)
}

fn known() -> BTreeSet<String> {
    let known = KNOWN.iter().flat_map(|list| list.split_whitespace());
    known.chain(NOT_NEEDED).map(str::to_owned).collect()
}

#[test]
fn the_script_uses_only_what_its_oldest_browsers_know() -> TestResult {
    let (asked, known) = (asks_for(&script()?)?, known());
    let unknown: Vec<&String> = asked.difference(&known).collect();
    assert!(unknown.is_empty(), "since when are there {unknown:?}?");
    let unused: Vec<&String> = known.difference(&asked).collect();
    assert!(unused.is_empty(), "the script does without {unused:?}");
    Ok(())
}

#[test]
fn what_only_newer_browsers_know_is_noticed() -> TestResult {
    for (script, newer) in [
        ("place?.remove();", "?."),
        ("const a = b ?? c;", "??"),
        ("a ??= 1;", "??="),
        ("say(`a ${b?.c} d`);", "?."),
        ("say(`a ${ { b: `${c ?? d}` } } e`);", "??"),
        ("place.replaceChildren(tile);", "replaceChildren"),
        ("fetch(a, { signal: AbortSignal.timeout(b) });", "timeout"),
        // A name of the script does not hide that of another one.
        ("const at = 1; list.at(at);", "at"),
        ("const { userActivation } = navigator;", "userActivation"),
        ("let { userActivation } = navigator;", "userActivation"),
        ("list.map(({ isLoading }) => isLoading);", "isLoading"),
        ("structuredClone(page);", "structuredClone"),
        ("const many = 10_000;", "10_000"),
        ("list.map(#one);", "#"),
        ("import(\"/more.js\");", "import"),
    ] {
        assert!(asks_for(script)?.contains(newer), "{script}");
        assert!(!known().contains(newer), "{newer}");
    }
    // Remarks and texts are for people.
    let words = asks_for("// a?.b\nsay(\"a ?? b\", `c ??= d`);")?;
    assert_eq!(
        words,
        BTreeSet::from(["(", ")", ",", ";", "say"].map(str::to_owned))
    );
    Ok(())
}

/// A browser that is too old, or lacks something after all, sends the forms as
/// if there were no script. The script must not take a form and then fail to
/// send it.
#[test]
fn a_browser_that_cannot_run_the_script_keeps_the_forms() -> TestResult {
    let script = script()?;
    let mut lines = script
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("//"));
    assert_eq!(lines.next(), Some("\"use strict\";"));
    assert_eq!(lines.next(), Some("(() => {"));
    let first = lines.next().ok_or("the script does nothing")?;
    for needed in [
        "!window.EventSource ||",
        "!(\"signal\" in Request.prototype)",
    ] {
        assert!(first.contains(needed), "{first}");
    }
    assert!(first.ends_with(" return;"), "{first}");

    let (_, press) = script
        .split_once("addEventListener(\"submit\"")
        .ok_or("no form is sent")?;
    let request = press.find("= send(form);").ok_or("no request")?;
    let taken = press.rfind("event.preventDefault()").ok_or("not taken")?;
    assert!(
        request < taken,
        "the form is taken before there is a request"
    );
    Ok(())
}

/// The hub sends a page for 30 seconds, which is enough for a home with 200
/// devices on a phone at the edge of its network
/// (cave-home-portal-server, src/limits.rs). A page that gives up earlier would
/// never be loaded there.
#[test]
fn a_page_is_waited_for_as_long_as_the_hub_sends_it() -> TestResult {
    let script = script()?;
    let (_, load) = script
        .split_once("ask(location.pathname + location.search, ")
        .ok_or("the page is never loaded again")?;
    let (time, _) = load.split_once(')').ok_or("no end")?;
    assert_eq!(time.parse::<u32>()?, 30_000);
    Ok(())
}

/// A press is done when the home says so. The page behind that answer may take
/// longer than anybody waits for a button, and it is not needed: what the
/// device does comes as an event.
#[test]
fn a_press_does_not_wait_for_the_page_behind_its_answer() -> TestResult {
    let script = script()?;
    let (_, press) = script
        .split_once("const outcome = ")
        .ok_or("nobody hears what has come of it")?;
    let (press, _) = press.split_once("\n  };").ok_or("no end")?;
    let (before, _) = press
        .split_once("answer.text()")
        .ok_or("nobody reads what went wrong")?;
    let (_, done) = before
        .split_once("if (answer.ok) {")
        .ok_or("nobody asks whether it went well")?;
    let (done, _) = done.split_once('}').ok_or("no end")?;
    assert!(done.contains("return;"), "{done}");
    Ok(())
}

/// The number behind `before` in a text.
fn number_after(text: &str, before: &str) -> Result<u32, Box<dyn std::error::Error>> {
    let (_, rest) = text.split_once(before).ok_or("not there")?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    Ok(digits.parse()?)
}

/// A lamp follows a finger, but it is asked three times a second at most. What
/// a finger has moved waits for the device twice as long as that takes, and
/// then says again what the device says.
#[test]
fn a_finger_that_moves_sends_three_calls_a_second_at_most() -> TestResult {
    let script = script()?;
    let pause = number_after(&script, "Math.max(sent + ")?;
    assert!((334..=500).contains(&pause), "{pause}");
    // A key that is held down begins to repeat after half a second.
    let key = number_after(&script, "typed + ")?;
    assert!((501..=1000).contains(&key), "{key}");
    let (_, wait) = script
        .split_once("held.set(control, setTimeout(wait, ")
        .ok_or("nothing waits")?;
    let wait: u32 = wait.split_once(')').ok_or("no end")?.0.parse()?;
    assert!(wait >= pause * 2, "{wait}");
    Ok(())
}

/// The question before a door opens is behind a button, so that no press by
/// mistake opens it. On a wall one that stays open would be such a button.
#[test]
fn a_question_that_nobody_answers_closes() -> TestResult {
    let after = number_after(&script()?, "setTimeout(closeQuestions, ")?;
    assert!((30_000..=120_000).contains(&after), "{after}");
    Ok(())
}

/// Chrome before 72 and Firefox before 61 leave the cookie of the sign-in out
/// if nobody tells them. The answer to every press would be the page for
/// signing in.
#[test]
fn every_request_brings_the_sign_in_along_and_has_an_end() -> TestResult {
    let script = script()?;
    let requests: Vec<&str> = script.split("fetch(").skip(1).collect();
    assert_ne!(requests, [] as [&str; 0]);
    for request in requests {
        let (options, _) = request.split_once(';').ok_or("no end")?;
        assert!(
            options.contains("credentials: \"same-origin\""),
            "{options}"
        );
        assert!(options.contains("signal: "), "{options}");
    }
    Ok(())
}

/// A rule of a style sheet: for what, and its properties with their values.
type Rule<'a> = (&'a str, Vec<(&'a str, &'a str)>);

fn rules(sheet: &str) -> Vec<Rule<'_>> {
    sheet
        .split('}')
        .filter_map(|rule| {
            let (before, declarations) = rule.rsplit_once('{')?;
            let selector = before.rsplit(['{', ';']).next()?.trim();
            let declarations = declarations.split(';').filter_map(|one| {
                let (property, value) = one.split_once(':')?;
                Some((property.trim(), value.trim()))
            });
            Some((selector, declarations.collect()))
        })
        .collect()
}

/// `min()` is in Chrome 79 and Firefox 75, `dvh` and `anywhere` in Safari
/// 15.4, and `sticky` has another name in Safari before 13.
#[test]
fn a_newer_value_has_an_older_one_in_front_of_it() -> TestResult {
    let sheet = style_sheet()?;
    let newer = ["min(", "dvh", "anywhere", "sticky"];
    let is_new = |value: &str| {
        let is_of_webkit = value.starts_with("-webkit-");
        !is_of_webkit && newer.iter().any(|newer| value.contains(newer))
    };
    let mut found: BTreeSet<&str> = BTreeSet::new();
    for (selector, declarations) in rules(&sheet) {
        for (at, (property, value)) in declarations.iter().enumerate() {
            if !is_new(value) {
                continue;
            }
            found.extend(newer.into_iter().filter(|newer| value.contains(newer)));
            let before = at.checked_sub(1).map(|at| declarations[at]);
            let has_an_older_one =
                before.is_some_and(|(name, value)| name == *property && !is_new(value));
            assert!(has_an_older_one, "{selector}: {property}: {value}");
        }
    }
    assert_eq!(found.len(), newer.len(), "{found:?}");
    Ok(())
}

/// Safari before 14.1 and Chrome before 84 know `gap` in a grid and not in a
/// row. The things in a row have margins there.
#[test]
fn a_row_does_without_gap() -> TestResult {
    let sheet = style_sheet()?;
    let (usual, older) = sheet
        .split_once("@supports not (inset: 0) {")
        .ok_or("nothing for older browsers")?;
    let mut rows = BTreeSet::from([".scenes ul"]);
    for (selector, declarations) in rules(usual) {
        let has = |name: &str| declarations.iter().any(|(property, _)| *property == name);
        if has("gap") && !declarations.contains(&("display", "grid")) {
            rows.insert(selector);
        }
    }
    assert!(rows.len() > 4, "{rows:?}");
    let older = rules(older);
    let (without, declarations) = older.first().ok_or("an empty block")?;
    assert_eq!(*declarations, [("gap", "0")]);
    let without: BTreeSet<&str> = without.split(',').map(str::trim).collect();
    assert_eq!(without, rows);
    Ok(())
}

/// A device that was asked and does nothing has its button as before. The page
/// says so when the time for it is over, and not when the device has said
/// anything. What cannot tell is not blamed.
#[test]
fn a_device_that_does_not_do_it_is_spoken_of() -> TestResult {
    let script = script()?;
    let (_, expect) = script
        .split_once("const expect = ")
        .ok_or("nobody waits for the device")?;
    let (expect, _) = expect.split_once("\n  };").ok_or("no end")?;
    assert!(expect.contains("body.dataset.unheard"), "{expect}");
    // A motor has its time.
    let time = "form.dataset.moves ? onTheWay : inTime)";
    assert!(expect.contains(time), "{expect}");
    assert!(
        expect.contains("dataset.connection !== \"open\""),
        "{expect}"
    );
    // A phone that has slept has heard nothing.
    assert!(expect.contains("check();"), "{expect}");
    // A speed that a fan has already changes nothing, and what does not say how loud
    // it is does not say it then either.
    let (_, told) = script.split_once("const untold = ").ok_or("all is told")?;
    let (told, _) = told.split_once("const expect = ").ok_or("no end")?;
    for one in [
        "\"run\"",
        "\"stop\"",
        "\"louder\"",
        "\"quieter\"",
        "[aria-pressed=true]",
        "[data-guess]",
    ] {
        assert!(told.contains(one), "{one}: {told}");
    }
    // What stands on a page that was loaded since is one as well.
    let (_, take) = script.split_once("const take = ").ok_or("no page")?;
    let (take, _) = take.split_once("\n  };").ok_or("no end")?;
    assert!(take.contains("unheard.clear()"), "{take}");
    // Whatever the home says of a device is an answer.
    let (_, change) = script.split_once("const change = ").ok_or("no change")?;
    let (first, _) = change.split_once("if (loading)").ok_or("no loading")?;
    assert!(first.contains("unheard.delete(entity)"), "{first}");
    // A slider does not go back before that is said.
    let (_, hold) = script.split_once("const hold = ").ok_or("no hold")?;
    let (hold, _) = hold.split_once("held.delete(control)").ok_or("no end")?;
    assert!(hold.contains("unheard.has(entity)"), "{hold}");
    Ok(())
}

/// An alarm above the page moves every button. Whoever was about to press one
/// presses nothing then, and not the one that is there now.
#[test]
fn a_press_does_not_count_while_an_alarm_moves_the_page() -> TestResult {
    let script = script()?;
    let (_, put) = script.split_once("const put = ").ok_or("no tile")?;
    let (put, _) = put.split_once("\n  };").ok_or("no end")?;
    let moves = "if (place.id === \"alarm\") moved = performance.now();";
    assert!(put.contains(moves), "{put}");
    let (_, click) = script
        .split_once("\"click\", (event) => {")
        .ok_or("no press")?;
    let (first, _) = click.split_once("return;").ok_or("no end")?;
    assert!(first.contains("performance.now() - moved < "), "{first}");
    assert!(first.contains("event.preventDefault()"), "{first}");
    Ok(())
}

/// A browser that reads a name twice in one block runs nothing of the script, and
/// the page is the one without it. Nothing else here would notice.
#[test]
fn no_block_of_the_script_has_a_name_twice() -> TestResult {
    let twice = |script: &str| -> Result<Vec<String>, String> {
        let code = code(script)?;
        let mut blocks = vec![BTreeSet::new()];
        let mut twice = Vec::new();
        let mut words = code
            .split_inclusive(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
            .peekable();
        while let Some(part) = words.next() {
            let word = part.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
            if ["const", "let"].contains(&word) {
                let name = words.peek().copied().unwrap_or_default();
                let name = name.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
                let block = blocks.last_mut().ok_or("a block too many has ended")?;
                if !name.is_empty() && !block.insert(name.to_owned()) {
                    twice.push(name.to_owned());
                }
            }
            for sign in part.chars() {
                match sign {
                    // What a loop goes through is a name of the loop alone.
                    '{' | '(' => blocks.push(BTreeSet::new()),
                    '}' | ')' => drop(blocks.pop()),
                    _ => {}
                }
            }
        }
        Ok(twice)
    };
    let example = "const a = 1; if (a) { const a = 2; let b; } for (const c of a) for (const c of a) f(c); const f = () => { let b; let b; };";
    assert_eq!(twice(example)?, ["b"]);
    assert_eq!(twice(&script()?)?, [""; 0]);
    Ok(())
}
