// SPDX-License-Identifier: Apache-2.0
//! `notifications.yaml`: who is at home, who may read and write what, and by
//! which other ways messages go out.

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: &str = "\
address: http://hub.example.org:2586/
people:
  - name: Anna
  - name: Zoë Çelik
    also:
      - zoe_mail
      - way: cabin
        from_priority: high
topics:
  - name: doorbell
    read: family
    write: [gate]
  - name: weather
    read: everybody
programs: [gate]
other_ways:
  - name: zoe_mail
    type: email
    server: mail.example.org
    user: hub@example.org
    from: Our home <hub@example.org>
    to: zoe@example.org
  - name: cabin
    type: ntfy
    address: https://ntfy.example.net/cabin
  - name: board
    type: webhook
    address: https://example.net/hook?home=1
upstream-base-url: https://ntfy.example.com
no_repeats_within: 1m
";

    fn text(problems: &[Problem]) -> String {
        lines("x", problems)
    }

    #[test]
    fn a_whole_file_is_read() -> Result<(), String> {
        let mut settings = Settings::from_text(WHOLE).map_err(|it| text(&it))?;
        assert_eq!(settings.address, "http://hub.example.org:2586");
        assert_eq!(settings.people[1].id, "zoe_celik");
        assert_eq!(
            settings.people[1].also,
            [
                ("zoe_mail".to_owned(), Priority::Min),
                ("cabin".to_owned(), Priority::High)
            ]
        );
        assert_eq!(settings.no_repeats_within, 60);
        assert_eq!(
            settings.upstream.as_deref(),
            Some("https://ntfy.example.com")
        );
        assert!(matches!(
            settings.ways[0].kind,
            Kind::Email {
                port: 465,
                starttls: false,
                ..
            }
        ));
        let access = &settings.access;
        assert!(access.may_read("anna", Some("anna")));
        assert!(!access.may_read("anna", Some("zoe_celik")));
        assert!(access.may_read("doorbell", Some("zoe_celik")));
        assert!(access.may_write("doorbell", Some("gate")));
        assert!(!access.may_write("doorbell", Some("anna")));
        assert!(access.may_read("weather", None));
        assert!(!access.may_write("weather", Some("anna")));
        settings
            .take_secrets("zoe_mail: \"a word\"\n")
            .map_err(|it| text(&it))?;
        assert_eq!(settings.ways[0].secret.as_deref(), Some("a word"));
        Ok(())
    }

    /// Each with the line and a word of what is said about it.
    #[test]
    fn a_mistake_has_its_line() {
        let wrong = [
            ("", 1, "nothing in this file"),
            ("- a", 1, "here stand fields"),
            ("people: [{name: Anna}]", 1, "`address` is missing"),
            ("address: http://h", 1, "`people` is missing"),
            ("address: hub\npeople: [{name: A}]", 1, "no address"),
            (
                "address: http://h/x\npeople: [{name: A}]",
                1,
                "nothing more",
            ),
            ("address: http://a:b@h\npeople: [{name: A}]", 1, "password"),
            ("address: http://h\nadress: x", 2, "`adress` means nothing"),
            ("address: http://h\npeople:\n  - nam: A", 3, "`nam` means"),
            ("address: http://h\npeople:\n  - name:", 3, "nothing behind"),
            ("address: http://h\npeople:\n  - name: [A]", 3, "one text"),
            ("address: http://h\npeople:\n  - name: 🙂", 3, "an `id`"),
            (
                "address: http://h\npeople:\n  - name: A\n    id: B",
                4,
                "cannot be an `id`",
            ),
            (
                "address: http://h\npeople:\n  - name: A\n  - name: a",
                4,
                "taken in line 3",
            ),
            (
                "address: http://h\npeople:\n  - name: Family",
                3,
                "something else",
            ),
            (
                "address: http://h\npeople:\n  - name: A\n    also: b",
                4,
                "no `b` among",
            ),
            (
                "address: http://h\npeople: [{name: A}]\ntopics:\n  - name: t\n    read: b",
                5,
                "nobody `b`",
            ),
            (
                "address: http://h\npeople: [{name: A}]\nprograms:\n  - a b",
                4,
                "cannot be a name",
            ),
            (
                "address: http://h\nother_ways:\n  - type: fax",
                3,
                "`type` is",
            ),
            (
                "address: http://h\nother_ways:\n  - name: m\n    type: email\n    password: x",
                5,
                "does not belong",
            ),
            (
                "address: http://h\nother_ways:\n  - name: m\n    type: ntfy\n    address: http://h",
                5,
                "without a topic",
            ),
            ("address: http://h\nno_repeats_within: long", 2, "no length"),
            ("address: http://h\nupstream-base-url: x", 2, "no address"),
        ];
        for (file, line, expected) in wrong {
            let problems = Settings::from_text(file).err().unwrap_or_default();
            let is_told = problems
                .iter()
                .any(|problem| problem.line == line && problem.text.contains(expected));
            assert!(is_told, "{file}\n{}", text(&problems));
        }
    }

    #[test]
    fn an_email_has_encryption_and_addresses() {
        let file = |more: &str| {
            format!(
                "address: http://h\npeople: [{{name: A}}]\nother_ways:\n  - name: m\n    type: \
                 email\n    server: s\n    from: a@example.org\n{more}"
            )
        };
        let wrong = [
            ("    to: nobody", 8, "no e-mail address"),
            (
                "    to: b@example.org\n    encryption: none",
                9,
                "not `tls`",
            ),
            ("    to: b@example.org\n    port: 70000", 9, "no port"),
            ("", 4, "`to` is missing"),
        ];
        for (more, line, expected) in wrong {
            let problems = Settings::from_text(&file(more)).err().unwrap_or_default();
            assert_eq!(problems.len(), 1, "{}", text(&problems));
            assert_eq!(problems[0].line, line, "{}", text(&problems));
            assert!(problems[0].text.contains(expected), "{}", text(&problems));
        }
        let settings =
            Settings::from_text(&file("    to: b@example.org\n    encryption: starttls"));
        let port = settings.map(|settings| match settings.ways[0].kind {
            Kind::Email { port, .. } => port,
            _ => 0,
        });
        assert_eq!(port, Ok(587));
    }

    #[test]
    fn a_password_belongs_to_a_way() -> Result<(), String> {
        let mut settings = Settings::from_text(WHOLE).map_err(|it| text(&it))?;
        for (secrets, line, expected) in [
            ("", 1, "`zoe_mail` is missing"),
            ("zoe_mail: x\nbart: y", 2, "no `bart`"),
            ("zoe_mail:", 1, "nothing behind"),
            ("- x", 1, "the name of a way"),
        ] {
            let mut settings = settings.clone();
            let problems = settings.take_secrets(secrets).err().unwrap_or_default();
            assert_eq!(problems[0].line, line, "{secrets}");
            assert!(problems[0].text.contains(expected), "{}", problems[0]);
        }
        assert!(settings.take_secrets("zoe_mail: x\ncabin: tk_y").is_ok());
        Ok(())
    }
}
