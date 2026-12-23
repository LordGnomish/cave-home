// SPDX-License-Identifier: Apache-2.0
//! The buttons of a message, from the text of a header
//! (<https://docs.ntfy.sh/publish/#defining-actions>): a JSON list, or the
//! short form with commas between the parts of a button and semicolons between
//! the buttons.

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
        assert_eq!(actions[0].action, "view");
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
        assert_eq!(actions[0].action, "copy");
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
