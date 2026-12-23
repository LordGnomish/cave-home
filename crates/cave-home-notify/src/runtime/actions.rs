// SPDX-License-Identifier: Apache-2.0
//! The buttons of a message, from the text of a header
//! (<https://docs.ntfy.sh/publish/#defining-actions>): a JSON list, or the
//! short form with commas between the parts of a button and semicolons between
//! the buttons.

use super::message::Action;

/// How many buttons a message has at most.
pub const MOST: usize = 3;

/// The buttons in `text`, without their ids.
///
/// # Errors
/// What is wrong with them.
pub fn from_text(text: &str) -> Result<Vec<Action>, String> {
    let text = text.trim();
    let actions = if text.starts_with('[') {
        serde_json::from_str(text).map_err(|error| format!("not a list of buttons: {error}"))?
    } else {
        short(text)?
    };
    checked(actions)
}

/// `actions`, if each of them is complete.
///
/// # Errors
/// What is wrong with them.
pub fn checked(mut actions: Vec<Action>) -> Result<Vec<Action>, String> {
    if actions.len() > MOST {
        return Err(format!("a message has at most {MOST} buttons"));
    }
    for action in &mut actions {
        action.kind = action.kind.to_lowercase();
        action.method = action.method.to_uppercase();
        let needed = match action.kind.as_str() {
            "view" | "http" => Some(("url", &action.url)),
            "copy" => Some(("value", &action.value)),
            "broadcast" => None,
            other => return Err(format!("`{other}` is not view, http, broadcast or copy")),
        };
        if action.label.is_empty() {
            return Err("a button needs a label".to_owned());
        }
        if let Some((name, "")) = needed.map(|(name, value)| (name, value.as_str())) {
            return Err(format!("a button `{}` needs `{name}`", action.kind));
        }
        if matches!(action.method.as_str(), "GET" | "HEAD") && !action.body.is_empty() {
            return Err(format!("a button with {} has no body", action.method));
        }
    }
    Ok(actions)
}

/// The short form.
fn short(text: &str) -> Result<Vec<Action>, String> {
    let mut actions = Vec::new();
    let mut rest = text;
    while !rest.trim_start().is_empty() {
        let mut action = Action::default();
        for place in 0.. {
            let (part, is_last, after) = part(rest)?;
            rest = after;
            put(&mut action, place, part)?;
            rest = rest.trim_start();
            if is_last {
                break;
            }
        }
        actions.push(action);
    }
    Ok(actions)
}

/// `name=value`, or a value alone.
struct Part<'t> {
    name: Option<&'t str>,
    value: String,
}

/// The first part of `text`, whether it is the last one of its button, and
/// what comes after it.
fn part(text: &str) -> Result<(Part<'_>, bool, &str), String> {
    let text = text.trim_start();
    let end = text
        .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.')))
        .unwrap_or(text.len());
    let named = text[end..].trim_start().strip_prefix('=');
    let (name, text) = match named {
        Some(value) if end > 0 => (Some(&text[..end]), value.trim_start()),
        _ => (None, text),
    };
    let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''));
    let (value, behind) = if let Some(quote) = quote {
        quoted(&text[1..], quote)?
    } else {
        let end = text.find([',', ';']).unwrap_or(text.len());
        (text[..end].trim_end().to_owned(), &text[end..])
    };
    let is_last = !behind.starts_with(',');
    let after = behind.get(1..).unwrap_or_default();
    Ok((Part { name, value }, is_last, after))
}

/// The text up to `quote`, before which a `\` keeps it in the text, and what
/// comes after it.
fn quoted(text: &str, quote: char) -> Result<(String, &str), String> {
    let mut before = None;
    for (at, c) in text.char_indices() {
        if c == quote && before != Some('\\') {
            let value = text[..at].replace(&format!("\\{quote}"), &quote.to_string());
            let behind = text[at + 1..].trim_start();
            return match behind.chars().next() {
                None | Some(',' | ';') => Ok((value, behind)),
                Some(other) => Err(format!("`{other}` behind a quote")),
            };
        }
        before = Some(c);
    }
    Err("a quote has no end".to_owned())
}

/// Put `part`, which is number `place`, into `action`.
fn put(action: &mut Action, place: usize, part: Part<'_>) -> Result<(), String> {
    let Part { name, value } = part;
    let name = match (name, place) {
        (Some(name), _) => name,
        (None, 0) => "action",
        (None, 1) => "label",
        (None, 2) if matches!(action.kind.to_lowercase().as_str(), "view" | "http") => "url",
        (None, 2) if action.kind.eq_ignore_ascii_case("copy") => "value",
        (None, _) => return Err(format!("`{value}` has no name")),
    };
    if let Some(header) = name.strip_prefix("headers.") {
        action.headers.insert(header.to_owned(), value);
        return Ok(());
    }
    if let Some(extra) = name.strip_prefix("extras.") {
        action.extras.insert(extra.to_owned(), value);
        return Ok(());
    }
    let field = match name.to_lowercase().as_str() {
        "action" => &mut action.kind,
        "label" => &mut action.label,
        "url" => &mut action.url,
        "method" => &mut action.method,
        "body" => &mut action.body,
        "value" => &mut action.value,
        "intent" => &mut action.intent,
        "clear" => {
            action.clear = yes_or_no(&value)
                .ok_or_else(|| format!("`clear` is true or false, not `{value}`"))?;
            return Ok(());
        }
        _ => return Err(format!("a button has no `{name}`")),
    };
    *field = value;
    Ok(())
}

/// The words for yes and no that ntfy takes.
pub fn yes_or_no(text: &str) -> Option<bool> {
    match text.to_lowercase().as_str() {
        "1" | "yes" | "true" => Some(true),
        "0" | "no" | "false" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), String>;

    #[test]
    fn the_short_form_has_a_place_for_each_part() -> TestResult {
        let text = "view, Open the plan, https://example.org/plan, clear=true; \
                    http, Water, https://example.org/water, method=put, \
                    headers.X-Room=garden, body='{\"minutes\": 5}'";
        let actions = from_text(text)?;
        assert_eq!(actions.len(), 2);
        assert_eq!(actions[0].kind, "view");
        assert_eq!(actions[0].label, "Open the plan");
        assert_eq!(actions[0].url, "https://example.org/plan");
        assert!(actions[0].clear);
        assert_eq!(actions[1].method, "PUT");
        assert_eq!(actions[1].headers["X-Room"], "garden");
        assert_eq!(actions[1].body, "{\"minutes\": 5}");
        assert!(!actions[1].clear);
        Ok(())
    }

    #[test]
    fn quotes_keep_commas_and_themselves() -> TestResult {
        let text = r#"COPY, "Yes, \"now\"; please", value='a;b' ; broadcast, Go, extras.cmd=x"#;
        let actions = from_text(text)?;
        assert_eq!(actions[0].kind, "copy");
        assert_eq!(actions[0].label, "Yes, \"now\"; please");
        assert_eq!(actions[0].value, "a;b");
        assert_eq!(actions[1].extras["cmd"], "x");
        Ok(())
    }

    #[test]
    fn a_list_in_json_is_the_same() -> TestResult {
        let text = r#"[{"action":"view","label":"Plan","url":"https://example.org"}]"#;
        let short = from_text("action=view, label=Plan, url=https://example.org")?;
        assert_eq!(from_text(text)?, short);
        Ok(())
    }

    #[test]
    fn what_is_wrong_is_said() {
        let wrong = [
            ("view, Plan", "needs `url`"),
            ("copy, Plan", "needs `value`"),
            ("view, , https://example.org", "label"),
            ("open, Plan, https://example.org", "no name"),
            ("open, Plan", "`open` is not"),
            ("view, Plan, https://example.org, x", "`x` has no name"),
            ("view, Plan, https://example.org, colour=red", "no `colour`"),
            ("view, Plan, https://example.org, clear=perhaps", "`clear`"),
            ("view, \"Plan, https://example.org", "no end"),
            ("view, \"Plan\" b, https://example.org", "behind a quote"),
            (
                "http, a, https://example.org, method=GET, body=b",
                "no body",
            ),
            ("copy,a,b;copy,a,b;copy,a,b;copy,a,b", "at most 3"),
            ("[{]", "not a list"),
        ];
        for (text, expected) in wrong {
            let error = from_text(text).err().unwrap_or_default();
            assert!(error.contains(expected), "{text}: {error}");
        }
    }

    /// Whatever somebody writes there gets an answer.
    #[test]
    fn every_beginning_of_a_text_is_read() {
        let text = "view, 'Pl\\'än, ö', https://example.org, headers.a = b ; copy , ß , \"c\"";
        for end in text.char_indices().map(|(at, _)| at) {
            let _ = from_text(&text[..end]);
            let _ = from_text(&text[end..]);
        }
    }
}
