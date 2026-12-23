// SPDX-License-Identifier: Apache-2.0
//! A YAML text as a tree that knows the line of everything in it.

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Problem>;

    fn text(line: usize, text: &str) -> Node {
        Node {
            line,
            value: Value::Text(text.to_owned()),
        }
    }

    #[test]
    fn everything_has_a_line() -> TestResult {
        let read = read("# a home\na: 1\nb:\n  - 'x'\n  - c: ~\n")?;
        let c = Node {
            line: 5,
            value: Value::Fields(vec![(
                "c".to_owned(),
                5,
                Node {
                    line: 5,
                    value: Value::Nothing,
                },
            )]),
        };
        let list = Node {
            line: 4,
            value: Value::List(vec![text(4, "x"), c]),
        };
        let fields = vec![("a".to_owned(), 2, text(2, "1")), ("b".to_owned(), 3, list)];
        assert_eq!(read.map(|node| node.value), Some(Value::Fields(fields)));
        Ok(())
    }

    #[test]
    fn an_empty_text_is_nothing() -> TestResult {
        for text in ["", "# only a remark\n", "~", "---\n"] {
            assert_eq!(read(text)?, None, "{text}");
        }
        Ok(())
    }

    #[test]
    fn what_cannot_be_read_has_a_line() {
        let wrong = [
            ("a: 1\nb: [1, 2\nc: 3\n", 2..=4),
            ("a: 1\na: 2\n", 2..=2),
            ("a: 1\n? [1]\n: 2\n", 2..=2),
            ("a: &x 1\nb: *x\n", 2..=2),
            ("a: 1\n---\nb: 1\n", 2..=2),
        ];
        for (text, lines) in wrong {
            let line = read(text).err().map_or(0, |problem| problem.line);
            assert!(lines.contains(&line), "{text}: {line}");
        }
        let deep = "[".repeat(100_000);
        assert!(read(&deep).is_err());
    }
}
