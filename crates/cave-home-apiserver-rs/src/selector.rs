// SPDX-License-Identifier: Apache-2.0
//! Label and field selector parsing + matching.
//!
//! Behavioural reference: Kubernetes docs "Labels and Selectors"
//! (set-based + equality-based requirements) and the documented field-selector
//! syntax (`key=value`, `key!=value`, comma = AND). Clean-room reimplementation
//! of the documented selector grammar.

use std::collections::BTreeMap;

use crate::gvk::{self, GroupVersionResource};
use crate::json::Value;
use crate::status::Status;

/// One requirement within a label selector.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Requirement {
    /// `key=value` / `key==value`.
    Equals(String, String),
    /// `key!=value`.
    NotEquals(String, String),
    /// `key in (a, b, c)`.
    In(String, Vec<String>),
    /// `key notin (a, b, c)`.
    NotIn(String, Vec<String>),
    /// `key` — the key must exist.
    Exists(String),
    /// `!key` — the key must not exist.
    NotExists(String),
    /// `key>1` — the value is a number, and larger.
    GreaterThan(String, i64),
    /// `key<1` — the value is a number, and smaller.
    LessThan(String, i64),
}

impl Requirement {
    /// Test a single requirement against a label map.
    #[must_use]
    pub fn matches(&self, labels: &BTreeMap<String, String>) -> bool {
        match self {
            Self::Equals(k, v) => labels.get(k).is_some_and(|x| x == v),
            // k8s: `key!=value` is true when key is absent OR has a different value.
            Self::NotEquals(k, v) => labels.get(k).is_none_or(|x| x != v),
            Self::In(k, set) => labels.get(k).is_some_and(|x| set.contains(x)),
            Self::NotIn(k, set) => labels.get(k).is_none_or(|x| !set.contains(x)),
            Self::Exists(k) => labels.contains_key(k),
            Self::NotExists(k) => !labels.contains_key(k),
            Self::GreaterThan(k, n) => number(labels, k).is_some_and(|x| x > *n),
            Self::LessThan(k, n) => number(labels, k).is_some_and(|x| x < *n),
        }
    }
}

fn number(labels: &BTreeMap<String, String>, key: &str) -> Option<i64> {
    labels.get(key)?.parse().ok()
}

/// A conjunction (AND) of requirements. An empty selector matches everything.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LabelSelector {
    /// All requirements must hold (logical AND).
    pub requirements: Vec<Requirement>,
}

impl LabelSelector {
    /// The everything-selector.
    #[must_use]
    pub fn everything() -> Self {
        Self::default()
    }

    /// True if every requirement matches the given labels.
    #[must_use]
    pub fn matches(&self, labels: &BTreeMap<String, String>) -> bool {
        self.requirements.iter().all(|r| r.matches(labels))
    }

    /// Parse a label selector string (`key=val,key2 in (a,b),!key3,key4`).
    ///
    /// # Errors
    /// Returns a `BadRequest` [`Status`] on malformed syntax.
    pub fn parse(input: &str) -> Result<Self, Status> {
        let mut reader = Reader { rest: input };
        let mut requirements = Vec::new();
        while reader.peek().is_some() || !requirements.is_empty() {
            requirements.push(reader.requirement()?);
            if reader.peek().is_none() {
                break;
            }
            if !reader.is_at(",") {
                let found = shown(reader.peek());
                return Err(unreadable(&format!("`,` was expected, found {found}")));
            }
        }
        Ok(Self { requirements })
    }
}

/// What a label selector is made of.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Token<'a> {
    /// `!`, `=`, `==`, `!=`, `>`, `<`, `(`, `)` or `,`.
    Sign(&'a str),
    /// Everything else up to the next blank or sign: a key, a value, or `in`.
    Word(&'a str),
}

/// The signs, the longer ones first.
const SIGNS: [&str; 9] = ["==", "!=", "=", "!", ">", "<", "(", ")", ","];

/// Reads a label selector as Kubernetes does. What it cannot read selects
/// nothing and is told, because with `!=` it could mean everything.
struct Reader<'a> {
    rest: &'a str,
}

impl<'a> Reader<'a> {
    fn peek(&self) -> Option<Token<'a>> {
        let rest = self.rest.trim_start_matches([' ', '\t', '\r', '\n']);
        if let Some(sign) = SIGNS.iter().find(|sign| rest.starts_with(**sign)) {
            return Some(Token::Sign(sign));
        }
        let ends = |c| " \t\r\n=!(),><".contains(c);
        let word = &rest[..rest.find(ends).unwrap_or(rest.len())];
        (!word.is_empty()).then_some(Token::Word(word))
    }

    fn next(&mut self) -> Option<Token<'a>> {
        let token = self.peek()?;
        let (Token::Sign(text) | Token::Word(text)) = token;
        let rest = self.rest.trim_start_matches([' ', '\t', '\r', '\n']);
        self.rest = &rest[text.len()..];
        Some(token)
    }

    /// Whether the next one is `sign`. Then it is behind it.
    fn is_at(&mut self, sign: &str) -> bool {
        let is_there = self.peek() == Some(Token::Sign(sign));
        if is_there {
            self.next();
        }
        is_there
    }

    fn key(&mut self) -> Result<String, Status> {
        match self.next() {
            Some(Token::Word(key)) if is_qualified_name(key) => Ok(key.to_owned()),
            Some(Token::Word(key)) => Err(unreadable(&format!("{key:?} is no name of a label"))),
            other => Err(unreadable(&format!(
                "a name was expected, found {}",
                shown(other)
            ))),
        }
    }

    /// The value behind an operator, which can be empty.
    fn value(&mut self) -> Result<String, Status> {
        match self.peek() {
            None | Some(Token::Sign(",")) => Ok(String::new()),
            Some(Token::Word(value)) => {
                self.next();
                checked_value(value)
            }
            other => Err(unreadable(&format!(
                "a value was expected, found {}",
                shown(other)
            ))),
        }
    }

    /// `(a, b, c)`. Between two commas there can be nothing, which is an empty
    /// value.
    fn values(&mut self) -> Result<Vec<String>, Status> {
        if !self.is_at("(") {
            return Err(unreadable(&format!(
                "`(` was expected, found {}",
                shown(self.peek())
            )));
        }
        let mut values = Vec::new();
        loop {
            values.push(match self.peek() {
                Some(Token::Word(value)) => {
                    self.next();
                    checked_value(value)?
                }
                _ => String::new(),
            });
            if self.is_at(")") {
                return Ok(values);
            }
            if !self.is_at(",") {
                let found = shown(self.peek());
                return Err(unreadable(&format!(
                    "`,` or `)` was expected, found {found}"
                )));
            }
        }
    }

    fn number(&mut self) -> Result<i64, Status> {
        let value = self.value()?;
        let why = |_| unreadable(&format!("{value:?} is no number, and `>` and `<` need one"));
        value.parse().map_err(why)
    }

    fn requirement(&mut self) -> Result<Requirement, Status> {
        if self.is_at("!") {
            return Ok(Requirement::NotExists(self.key()?));
        }
        let key = self.key()?;
        if matches!(self.peek(), None | Some(Token::Sign(","))) {
            return Ok(Requirement::Exists(key));
        }
        let operator = self.next();
        Ok(match operator {
            Some(Token::Word("in")) => Requirement::In(key, self.values()?),
            Some(Token::Word("notin")) => Requirement::NotIn(key, self.values()?),
            Some(Token::Sign("=" | "==")) => Requirement::Equals(key, self.value()?),
            Some(Token::Sign("!=")) => Requirement::NotEquals(key, self.value()?),
            Some(Token::Sign(">")) => Requirement::GreaterThan(key, self.number()?),
            Some(Token::Sign("<")) => Requirement::LessThan(key, self.number()?),
            other => {
                let found = shown(other);
                return Err(unreadable(&format!(
                    "`=` or the like was expected, found {found}"
                )));
            }
        })
    }
}

fn shown(token: Option<Token<'_>>) -> String {
    match token {
        Some(Token::Sign(text) | Token::Word(text)) => format!("{text:?}"),
        None => "the end".to_owned(),
    }
}

fn unreadable(why: &str) -> Status {
    Status::bad_request(format!("your home cannot read this selector: {why}"))
}

fn checked_value(value: &str) -> Result<String, Status> {
    if is_label_value(value) {
        return Ok(value.to_owned());
    }
    Err(unreadable(&format!("{value:?} is no value of a label")))
}

/// Whether `value` can be the value of a label (Kubernetes, "Labels and
/// Selectors", "Syntax and character set").
#[must_use]
pub fn is_label_value(value: &str) -> bool {
    value.is_empty() || is_short_name(value)
}

/// Whether `name` can be the name of a label or an annotation: with a domain and
/// a `/` before it, or without.
#[must_use]
pub fn is_qualified_name(name: &str) -> bool {
    let Some((domain, name)) = name.split_once('/') else {
        return is_short_name(name);
    };
    let is_part = |part: &str| {
        let is_plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
        !part.is_empty()
            && part.bytes().all(is_plain)
            && !part.starts_with('-')
            && !part.ends_with('-')
    };
    is_short_name(name) && domain.len() <= 253 && domain.split('.').all(is_part)
}

fn is_short_name(name: &str) -> bool {
    let is_plain = |b: &u8| b.is_ascii_alphanumeric();
    let bytes = name.as_bytes();
    name.len() <= 63
        && bytes.iter().all(|b| is_plain(b) || b"-_.".contains(b))
        && bytes.first().is_some_and(is_plain)
        && bytes.last().is_some_and(is_plain)
}

/// The fields that a kind can be selected by, and what they are when an object
/// does not say. The first list is for every kind (Kubernetes, "Field
/// Selectors"; a kube-apiserver 1.38.0 for the rest).
const FIELDS: [(&str, &[(&str, &str)]); 7] = [
    ("", &[("metadata.name", "")]),
    (
        "pods",
        &[
            ("spec.nodeName", ""),
            ("spec.host", ""),
            ("spec.restartPolicy", "Always"),
            ("spec.schedulerName", "default-scheduler"),
            ("spec.serviceAccountName", ""),
            ("spec.hostNetwork", "false"),
            ("status.phase", "Pending"),
            ("status.podIP", ""),
            ("status.podIPs", ""),
            ("status.nominatedNodeName", ""),
        ],
    ),
    ("nodes", &[("spec.unschedulable", "false")]),
    ("namespaces", &[("status.phase", "Active")]),
    ("secrets", &[("type", "Opaque")]),
    (
        "services",
        &[("spec.clusterIP", ""), ("spec.type", "ClusterIP")],
    ),
    ("jobs", &[("status.successful", "0")]),
];

/// A field selector: a conjunction of `field=value` / `field!=value` over the
/// object's value tree (dotted paths against `metadata`/`spec`/`status`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct FieldSelector {
    /// `(field-path, value, negated)` triples, AND-combined.
    pub requirements: Vec<(String, String, bool)>,
    /// The kind it is about, by its name in paths.
    resource: String,
}

impl FieldSelector {
    /// The everything-selector.
    #[must_use]
    pub fn everything() -> Self {
        Self::default()
    }

    /// Parse a field selector (`metadata.namespace=default,status.phase!=Running`)
    /// for whatever has these fields.
    ///
    /// # Errors
    /// Returns a `BadRequest` [`Status`] on malformed syntax.
    pub fn parse(input: &str) -> Result<Self, Status> {
        let mut requirements = Vec::new();
        for part in split_unescaped(input) {
            // Kubernetes takes an empty part for nothing here.
            if part.is_empty() {
                continue;
            }
            let operator = part.find(['=', '!']).and_then(|at| {
                let operators = ["!=", "==", "="];
                let operator = operators.iter().find(|it| part[at..].starts_with(**it))?;
                Some((&part[..at], *operator, &part[at + operator.len()..]))
            });
            let Some((field, operator, value)) = operator else {
                return Err(Status::bad_request(format!(
                    "field selector requirement must be key=value or key!=value, got {part:?}"
                )));
            };
            let value = unescaped(value).ok_or_else(|| {
                Status::bad_request(format!(
                    "a `=`, `,` or `\\` in {value:?} needs a `\\` before it"
                ))
            })?;
            requirements.push((field.to_owned(), value, operator == "!="));
        }
        Ok(Self {
            requirements,
            resource: String::new(),
        })
    }

    /// [`Self::parse`] for one kind, which has to have the fields.
    ///
    /// # Errors
    /// As [`Self::parse`], and for a field it does not have: with `!=` that would
    /// select everything.
    pub fn parse_for(gvr: &GroupVersionResource, input: &str) -> Result<Self, Status> {
        let selector = Self::parse(input)?;
        let selector = Self {
            resource: gvr.resource.clone(),
            ..selector
        };
        // Those of the core group that have no namespaces do not have the field,
        // but for this one.
        let has_namespace =
            gvk::is_namespaced(gvr) == Some(true) || gvr.resource == "persistentvolumes";
        for (field, _, _) in &selector.requirements {
            let is_there = (field == "metadata.namespace" && has_namespace)
                || selector.default_of(field).is_some();
            if !is_there {
                return Err(Status::bad_request(format!(
                    "{} cannot be selected by the field {field:?}",
                    gvr.resource
                )));
            }
        }
        Ok(selector)
    }

    /// What `field` is if an object of the kind does not say, `None` if the kind
    /// has no such field.
    fn default_of(&self, field: &str) -> Option<&'static str> {
        let lists = FIELDS
            .iter()
            .filter(|(kind, _)| kind.is_empty() || *kind == self.resource);
        let mut fields = lists.flat_map(|(_, fields)| fields.iter());
        fields
            .find(|(name, _)| *name == field)
            .map(|(_, default)| *default)
    }

    /// Match against an object value tree. A field reads the dotted path. One that
    /// is not there is what the kind has for it, or the empty string.
    #[must_use]
    pub fn matches(&self, object: &Value) -> bool {
        self.requirements.iter().all(|(path, want, negated)| {
            let path_there = if path == "spec.host" {
                "spec.nodeName"
            } else {
                path
            };
            let actual = match object.pointer(path_there) {
                Some(Value::String(text)) if !text.is_empty() => text.clone(),
                Some(value @ (Value::Bool(_) | Value::Number(_))) => value.to_json_string(),
                _ => self.default_of(path).unwrap_or_default().to_owned(),
            };
            (actual == *want) != *negated
        })
    }
}

/// The parts of `input` between commas that have no `\` before them.
fn split_unescaped(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut begin, mut is_escaped) = (0, false);
    for (at, c) in input.char_indices() {
        if c == ',' && !is_escaped {
            parts.push(&input[begin..at]);
            begin = at + 1;
        }
        is_escaped = c == '\\' && !is_escaped;
    }
    parts.push(&input[begin..]);
    parts
}

/// `value` without the `\` before `\`, `,` and `=`, `None` if one of them has none
/// or something else has one.
fn unescaped(value: &str) -> Option<String> {
    let mut plain = String::new();
    let mut letters = value.chars();
    while let Some(c) = letters.next() {
        plain.push(match c {
            '\\' => letters.next().filter(|c| "\\,=".contains(*c))?,
            ',' | '=' => return None,
            c => c,
        });
    }
    Some(plain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::obj;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn labels(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    #[test]
    fn parse_equality_and_inequality() -> TestResult {
        let s = LabelSelector::parse("app=nginx,tier!=db")?;
        assert_eq!(
            s.requirements,
            vec![
                Requirement::Equals("app".into(), "nginx".into()),
                Requirement::NotEquals("tier".into(), "db".into()),
            ]
        );
        Ok(())
    }

    #[test]
    fn parse_set_based_in() -> TestResult {
        let s = LabelSelector::parse("env in (prod, staging)")?;
        assert_eq!(
            s.requirements,
            vec![Requirement::In(
                "env".into(),
                vec!["prod".into(), "staging".into()]
            )]
        );
        Ok(())
    }

    #[test]
    fn parse_exists_and_not_exists() -> TestResult {
        let s = LabelSelector::parse("ready,!broken")?;
        assert_eq!(
            s.requirements,
            vec![
                Requirement::Exists("ready".into()),
                Requirement::NotExists("broken".into())
            ]
        );
        Ok(())
    }

    #[test]
    fn equals_matches() -> TestResult {
        let s = LabelSelector::parse("app=nginx")?;
        assert!(s.matches(&labels(&[("app", "nginx")])));
        assert!(!s.matches(&labels(&[("app", "redis")])));
        assert!(!s.matches(&labels(&[])));
        Ok(())
    }

    #[test]
    fn not_equals_matches_when_absent() -> TestResult {
        let s = LabelSelector::parse("tier!=db")?;
        assert!(s.matches(&labels(&[])));
        assert!(s.matches(&labels(&[("tier", "web")])));
        assert!(!s.matches(&labels(&[("tier", "db")])));
        Ok(())
    }

    #[test]
    fn in_and_notin_match() -> TestResult {
        let in_sel = LabelSelector::parse("env in (prod,staging)")?;
        assert!(in_sel.matches(&labels(&[("env", "prod")])));
        assert!(!in_sel.matches(&labels(&[("env", "dev")])));
        let notin = LabelSelector::parse("env notin (prod,staging)")?;
        assert!(notin.matches(&labels(&[("env", "dev")])));
        assert!(notin.matches(&labels(&[])));
        assert!(!notin.matches(&labels(&[("env", "prod")])));
        Ok(())
    }

    #[test]
    fn exists_matches() -> TestResult {
        let s = LabelSelector::parse("ready,!broken")?;
        assert!(s.matches(&labels(&[("ready", "true")])));
        assert!(!s.matches(&labels(&[("ready", "true"), ("broken", "x")])));
        Ok(())
    }

    #[test]
    fn conjunction_requires_all() -> TestResult {
        let s = LabelSelector::parse("app=nginx,env in (prod),!debug")?;
        assert!(s.matches(&labels(&[("app", "nginx"), ("env", "prod")])));
        assert!(!s.matches(&labels(&[("app", "nginx"), ("env", "dev")])));
        Ok(())
    }

    #[test]
    fn empty_selector_matches_everything() {
        let s = LabelSelector::everything();
        assert!(s.matches(&labels(&[])));
        assert!(s.matches(&labels(&[("a", "b")])));
    }

    #[test]
    fn field_selector_matches_dotted_path() -> TestResult {
        let object = obj([(
            "metadata",
            obj([("namespace", crate::json::Value::from("default"))]),
        )]);
        let s = FieldSelector::parse("metadata.namespace=default")?;
        assert!(s.matches(&object));
        let s2 = FieldSelector::parse("metadata.namespace!=default")?;
        assert!(!s2.matches(&object));
        Ok(())
    }

    #[test]
    fn field_selector_rejects_bare_key() {
        assert!(FieldSelector::parse("metadata.name").is_err());
    }

    // --- pinned requirement truth table -------------------------------------

    #[test]
    fn every_requirement_kind_is_pinned_for_absent_matching_and_other_values() {
        let absent = labels(&[]);
        let matching = labels(&[("k", "v")]);
        let other = labels(&[("k", "x")]);
        let set = vec!["v".to_string(), "w".to_string()];
        // Expected results for a label map without the key, with `k=v`, and
        // with `k=x`.
        let cases: [(Requirement, [bool; 3]); 6] = [
            (
                Requirement::Equals("k".into(), "v".into()),
                [false, true, false],
            ),
            (
                Requirement::NotEquals("k".into(), "v".into()),
                [true, false, true],
            ),
            (
                Requirement::In("k".into(), set.clone()),
                [false, true, false],
            ),
            (Requirement::NotIn("k".into(), set), [true, false, true]),
            (Requirement::Exists("k".into()), [false, true, true]),
            (Requirement::NotExists("k".into()), [true, false, false]),
        ];
        for (requirement, expected) in cases {
            assert_eq!(
                [
                    requirement.matches(&absent),
                    requirement.matches(&matching),
                    requirement.matches(&other),
                ],
                expected,
                "{requirement:?}"
            );
        }
    }

    // --- what a kube-apiserver 1.38.0 answers ---------------------------------

    /// A selector, and the names of the pods it selects, `None` for 400.
    type Answers<'a> = &'a [(&'a str, Option<&'a [&'a str]>)];

    /// The answers there, for the pods of [`pods`].
    const BY_LABELS: Answers<'_> = &[
        ("app=web", Some(&["web"])),
        ("app==web", Some(&["web"])),
        ("app!=web", Some(&["bare", "db", "odd"])),
        ("app = web", Some(&["web"])),
        ("app != web", Some(&["bare", "db", "odd"])),
        (" app=web ", Some(&["web"])),
        ("app", Some(&["db", "web"])),
        ("!app", Some(&["bare", "odd"])),
        ("! app", Some(&["bare", "odd"])),
        ("app in (web,db)", Some(&["db", "web"])),
        ("app in(web)", Some(&["web"])),
        ("app in ( web , db )", Some(&["db", "web"])),
        ("app notin (web)", Some(&["bare", "db", "odd"])),
        ("app notin (web,db),x", Some(&["odd"])),
        ("app in ()", Some(&[])),
        ("app in (,web)", Some(&["web"])),
        ("app in (web", None),
        ("app in web", None),
        ("app=", Some(&[])),
        ("app!=", Some(&["bare", "db", "odd", "web"])),
        ("app in (web,)", Some(&["web"])),
        ("app>1", Some(&[])),
        ("x>1", Some(&["odd"])),
        ("x<9", Some(&["odd"])),
        ("x>a", None),
        ("x>1,x<4", Some(&[])),
        ("example.org/a", Some(&["odd"])),
        ("example.org/a=", Some(&["odd"])),
        ("!example.org/a", Some(&["bare", "db", "web"])),
        ("app,x", Some(&[])),
        ("app=web,tier=front", Some(&["web"])),
        ("app=web,", None),
        (",", None),
        (",app", None),
        ("app!=web tier=back", None),
        ("app notin (web db)", None),
        ("app!=\"web\"", None),
        ("'app!=web'", None),
        ("app!==web", None),
        ("app!=web;tier=x", None),
        ("!app tier", None),
        ("!=web", None),
        ("app!=we/b", None),
        ("=web", None),
        ("a b", None),
        ("app=-x", None),
        ("app=x-", None),
        ("app!=x-", None),
        ("app-", None),
        (
            "app=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            Some(&[]),
        ),
        (
            "app=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            None,
        ),
        (
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            None,
        ),
        ("/a", None),
        ("a/b/c", None),
        ("Ex.org/a", None),
        ("in", Some(&[])),
        ("notin", Some(&[])),
        ("in in (in)", Some(&[])),
        ("app in (in)", Some(&[])),
        ("app=in", Some(&[])),
        ("app notin", None),
        ("!", None),
        ("!!app", None),
        ("()", None),
        ("app=web=db", None),
        ("ä=b", None),
        ("app=ä", None),
        ("a.b_c-D=1", Some(&[])),
        ("app\t=\tweb", Some(&["web"])),
        ("app=web\n", Some(&["web"])),
        ("app===web", None),
        ("app><1", None),
        ("x>=1", None),
        ("x>-1", None),
        ("x>1.5", None),
    ];

    const BY_FIELDS: Answers<'_> = &[
        ("metadata.name=web", Some(&["web"])),
        ("metadata.name==web", Some(&["web"])),
        ("metadata.name!=web", Some(&["bare", "db", "odd"])),
        ("metadata.nam!=web", None),
        ("status.phase!=Running", Some(&["bare", "db", "odd", "web"])),
        ("status.phase=Pending", Some(&["bare", "db", "odd", "web"])),
        ("status.Phase!=x", None),
        ("spec.hostNetwork!=true", Some(&["bare", "odd", "web"])),
        ("spec.hostNetwork=true", Some(&["db"])),
        ("spec.hostNetwork=false", Some(&["bare", "odd", "web"])),
        ("spec.restartPolicy!=Always", Some(&["db"])),
        ("spec.restartPolicy=Always", Some(&["bare", "odd", "web"])),
        ("spec.nodeName=", Some(&["bare", "odd", "web"])),
        ("spec.nodeName!=", Some(&["db"])),
        ("spec.nodeName=n1", Some(&["db"])),
        (
            "spec.schedulerName=default-scheduler",
            Some(&["bare", "db", "odd", "web"]),
        ),
        (
            "spec.serviceAccountName=",
            Some(&["bare", "db", "odd", "web"]),
        ),
        ("status.podIP=", Some(&["bare", "db", "odd", "web"])),
        ("status.podIPs=", Some(&["bare", "db", "odd", "web"])),
        (
            "status.nominatedNodeName=",
            Some(&["bare", "db", "odd", "web"]),
        ),
        (
            "metadata.namespace=default",
            Some(&["bare", "db", "odd", "web"]),
        ),
        ("metadata.uid=x", None),
        ("metadata.name=web,", Some(&["web"])),
        (",", Some(&["bare", "db", "odd", "web"])),
        ("metadata.name", None),
        ("metadata.name=web,metadata.namespace=x", Some(&[])),
        ("metadata.name = web", None),
        (" metadata.name=web", None),
        ("metadata.name=web\\,b", Some(&[])),
        ("metadata.name=a\\x", None),
        ("metadata.name=a=b", None),
        ("metadata.name!=a=b", None),
        ("=x", None),
        ("spec.host=n1", Some(&["db"])),
        ("!metadata.name", None),
        ("metadata.name!web", None),
    ];

    fn pods() -> TestResult<Vec<Value>> {
        let pods = [
            r#"{"metadata":{"name":"bare","namespace":"default"},"spec":{}}"#,
            r#"{"metadata":{"name":"db","namespace":"default","labels":{"app":"db"}},"spec":{"hostNetwork":true,"nodeName":"n1","restartPolicy":"Never"}}"#,
            r#"{"metadata":{"name":"odd","namespace":"default","labels":{"example.org/a":"","x":"5"}},"spec":{}}"#,
            r#"{"metadata":{"name":"web","namespace":"default","labels":{"app":"web","tier":"front"}},"spec":{}}"#,
        ];
        Ok(pods
            .iter()
            .map(|pod| Value::parse(pod))
            .collect::<Result<_, _>>()?)
    }

    #[test]
    fn labels_select_what_they_select_in_kubernetes() -> TestResult {
        let pods = pods()?;
        for (selector, expected) in BY_LABELS {
            let selected = LabelSelector::parse(selector).map(|selector| {
                let pods = pods.iter().map(crate::meta::read_meta);
                let selected = pods.filter(|pod| selector.matches(&pod.labels));
                selected.map(|pod| pod.name).collect::<Vec<_>>()
            });
            let expected = expected.map(|names| names.iter().map(|it| (*it).to_owned()).collect());
            assert_eq!(
                selected.map_err(|s| s.code),
                expected.ok_or(400),
                "{selector:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn fields_select_what_they_select_in_kubernetes() -> TestResult {
        let kind = GroupVersionResource::new("", "v1", "pods");
        let pods = pods()?;
        for (selector, expected) in BY_FIELDS {
            let selected = FieldSelector::parse_for(&kind, selector).map(|selector| {
                let selected = pods.iter().filter(|pod| selector.matches(pod));
                let names = selected.map(|pod| crate::meta::read_meta(pod).name);
                names.collect::<Vec<_>>()
            });
            let expected = expected.map(|names| names.iter().map(|it| (*it).to_owned()).collect());
            assert_eq!(
                selected.map_err(|s| s.code),
                expected.ok_or(400),
                "{selector:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn every_kind_has_the_fields_it_has_in_kubernetes() {
        let (core, apps, batch) = ("", "apps", "batch");
        for (group, kind, field, is_there) in [
            (core, "nodes", "metadata.name", true),
            (core, "nodes", "metadata.namespace", false),
            (core, "nodes", "spec.unschedulable", true),
            (core, "nodes", "status.phase", false),
            (core, "namespaces", "status.phase", true),
            (core, "namespaces", "metadata.namespace", false),
            (core, "namespaces", "name", false),
            (core, "secrets", "type", true),
            (core, "services", "spec.clusterIP", true),
            (core, "services", "spec.type", true),
            (core, "persistentvolumes", "metadata.namespace", true),
            (core, "configmaps", "metadata.namespace", true),
            (core, "configmaps", "data.a", false),
            (batch, "jobs", "status.successful", true),
            (batch, "cronjobs", "status.successful", false),
            (apps, "replicasets", "status.replicas", false),
            (apps, "deployments", "metadata.name", true),
        ] {
            let gvr = GroupVersionResource::new(group, "v1", kind);
            let selector = FieldSelector::parse_for(&gvr, &format!("{field}=x"));
            assert_eq!(selector.is_ok(), is_there, "{kind} {field}");
        }
    }
}
