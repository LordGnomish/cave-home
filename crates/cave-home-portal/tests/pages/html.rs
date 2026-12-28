// SPDX-License-Identifier: Apache-2.0
//! A small reader of HTML for the tests.
//!
//! It takes what a careful author writes and refuses the rest, also what a
//! browser would repair silently: an element that is not closed or closed in
//! the wrong place, an attribute without quotes or twice, a `<` or `&` in a
//! text that is not escaped, an `id` twice, a character HTML does not allow, a
//! block inside a line of text, a control inside a control.

use std::collections::HashSet;

/// Elements without content.
const VOID: [&str; 3] = ["input", "link", "meta"];

/// Elements that hold words, and what may stand between the words.
const HOLDS_WORDS: [&str; 16] = [
    "a", "bdi", "button", "code", "dt", "h1", "h2", "h3", "label", "option", "p", "span", "strong",
    "summary", "td", "th",
];
const BETWEEN_WORDS: [&str; 8] = [
    "a", "bdi", "button", "code", "label", "span", "strong", "svg",
];

/// Elements a person can operate.
const CONTROLS: [&str; 6] = ["a", "button", "input", "label", "select", "summary"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Element(Element),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element {
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub children: Vec<Node>,
}

/// A whole document: `<!doctype html>`, `<html>` and nothing around them.
pub fn document(html: &str) -> Result<Element, String> {
    let rest = html
        .strip_prefix("<!doctype html>")
        .ok_or("the document does not begin with its doctype")?;
    let root = fragment(rest)?;
    if root.name == "html" {
        Ok(root)
    } else {
        Err(format!("the document is a <{}>", root.name))
    }
}

/// A piece of a page: one element and nothing around it.
pub fn fragment(html: &str) -> Result<Element, String> {
    if let Some(unfit) = html.chars().find(|c| c.is_control() && *c != '\n') {
        return Err(format!("{unfit:?} may not be in a page"));
    }
    let mut reader = Reader { rest: html };
    let element = reader.element()?;
    if !reader.rest.is_empty() {
        return Err(format!("something follows: {}", reader.next_words()));
    }
    element.check(&mut HashSet::new(), &mut Vec::new())?;
    Ok(element)
}

struct Reader<'a> {
    rest: &'a str,
}

impl Reader<'_> {
    /// The next characters, for a message.
    fn next_words(&self) -> String {
        self.rest.chars().take(60).collect()
    }

    fn take(&mut self, expected: &str) -> Result<(), String> {
        self.rest = self
            .rest
            .strip_prefix(expected)
            .ok_or_else(|| format!("{expected:?} is missing before {:?}", self.next_words()))?;
        Ok(())
    }

    /// The name of an element or of an attribute.
    fn name(&mut self) -> Result<String, String> {
        let end = self
            .rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .unwrap_or(self.rest.len());
        let (name, rest) = self.rest.split_at(end);
        if name.is_empty() {
            return Err(format!("no name before {:?}", self.next_words()));
        }
        self.rest = rest;
        Ok(name.to_owned())
    }

    fn element(&mut self) -> Result<Element, String> {
        self.take("<")?;
        let name = self.name()?;
        let mut attributes: Vec<(String, String)> = Vec::new();
        while self.rest.starts_with(' ') {
            self.take(" ")?;
            let attribute = self.name()?;
            self.take("=\"")?;
            let end = self.rest.find('"').ok_or("a value without its end")?;
            let (value, rest) = self.rest.split_at(end);
            self.rest = rest;
            self.take("\"")?;
            if attributes.iter().any(|(other, _)| *other == attribute) {
                return Err(format!("{attribute} is twice in one <{name}>"));
            }
            attributes.push((attribute, unescaped(value)?));
        }
        let mut element = Element {
            name,
            attributes,
            children: Vec::new(),
        };
        // The shapes of a drawing close themselves.
        if self.rest.starts_with("/>") && ["circle", "path", "rect"].contains(&&*element.name) {
            self.take("/>")?;
            return Ok(element);
        }
        self.take(">")?;
        if VOID.contains(&&*element.name) {
            return Ok(element);
        }
        while !self.rest.starts_with("</") {
            let child = if self.rest.starts_with('<') {
                Node::Element(self.element()?)
            } else {
                Node::Text(self.text()?)
            };
            element.children.push(child);
        }
        self.take("</")?;
        self.take(&element.name)?;
        self.take(">")?;
        Ok(element)
    }

    fn text(&mut self) -> Result<String, String> {
        let end = self.rest.find('<').ok_or("the page ends in a text")?;
        let (text, rest) = self.rest.split_at(end);
        self.rest = rest;
        if text.contains('>') {
            return Err(format!("a bare > in {text:?}"));
        }
        unescaped(text)
    }
}

fn unescaped(text: &str) -> Result<String, String> {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        result.push_str(&rest[..at]);
        rest = &rest[at..];
        let known = [
            ("&amp;", '&'),
            ("&lt;", '<'),
            ("&gt;", '>'),
            ("&quot;", '"'),
            ("&#39;", '\''),
        ];
        let (reference, character) = known
            .into_iter()
            .find(|(reference, _)| rest.starts_with(reference))
            .ok_or_else(|| format!("a bare & in {text:?}"))?;
        result.push(character);
        rest = &rest[reference.len()..];
    }
    if rest.contains('"') || rest.contains('\'') {
        return Err(format!("a quote that is not escaped in {text:?}"));
    }
    result.push_str(rest);
    Ok(result)
}

impl Element {
    /// The value of an attribute.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(attribute, _)| attribute == name)
            .map(|(_, value)| value.as_str())
    }

    pub fn has_class(&self, class: &str) -> bool {
        self.get("class")
            .is_some_and(|classes| classes.split(' ').any(|one| one == class))
    }

    pub fn elements(&self) -> impl Iterator<Item = &Self> {
        self.children.iter().filter_map(|node| match node {
            Node::Element(element) => Some(element),
            Node::Text(_) => None,
        })
    }

    /// This element and everything in it, in the order of the page.
    pub fn everything(&self) -> Vec<&Self> {
        let mut found = vec![self];
        for child in self.elements() {
            found.extend(child.everything());
        }
        found
    }

    /// Every element of a kind.
    pub fn all(&self, name: &str) -> Vec<&Self> {
        let mut found = self.everything();
        found.retain(|element| element.name == name);
        found
    }

    pub fn all_with_class(&self, class: &str) -> Vec<&Self> {
        let mut found = self.everything();
        found.retain(|element| element.has_class(class));
        found
    }

    /// The only element of a kind.
    pub fn only(&self, name: &str) -> Result<&Self, String> {
        match self.all(name).as_slice() {
            [one] => Ok(one),
            found => Err(format!("{} <{name}> in a <{}>", found.len(), self.name)),
        }
    }

    pub fn by_id(&self, id: &str) -> Option<&Self> {
        self.everything()
            .into_iter()
            .find(|element| element.get("id") == Some(id))
    }

    /// Every text in it, each on its own.
    pub fn texts(&self) -> Vec<&str> {
        let mut found = Vec::new();
        for child in &self.children {
            match child {
                Node::Text(text) => found.push(text.as_str()),
                Node::Element(element) => found.extend(element.texts()),
            }
        }
        found
    }

    /// Its texts as one.
    pub fn words(&self) -> String {
        self.texts().concat()
    }

    fn check<'a>(
        &'a self,
        ids: &mut HashSet<&'a str>,
        around: &mut Vec<&'a str>,
    ) -> Result<(), String> {
        if let Some(id) = self.get("id") {
            if id.is_empty() || id.contains(char::is_whitespace) || !ids.insert(id) {
                return Err(format!(
                    "the id {id:?} is empty, has a blank or is there twice"
                ));
            }
        }
        let parent = around.last().copied().unwrap_or_default();
        let name = self.name.as_str();
        let fits = match parent {
            "ul" | "ol" => name == "li",
            "dl" => name == "dt" || name == "dd",
            "select" => name == "option",
            "head" => ["link", "meta", "script", "title"].contains(&name),
            "title" => false,
            "table" => ["thead", "tbody"].contains(&name),
            "thead" | "tbody" => name == "tr",
            "tr" => ["td", "th"].contains(&name),
            _ if HOLDS_WORDS.contains(&parent) => BETWEEN_WORDS.contains(&name),
            "details" => !["dd", "dt", "li", "option"].contains(&name),
            _ => {
                let parts = ["dd", "dt", "li", "option", "summary", "tbody", "td", "th"];
                !parts.contains(&name) && !["thead", "tr"].contains(&name)
            }
        };
        if !fits {
            return Err(format!("a <{name}> in a <{parent}>"));
        }
        let in_a_control = around.iter().any(|name| CONTROLS.contains(name));
        if CONTROLS.contains(&name) && in_a_control {
            return Err(format!("a control in a control: <{name}>"));
        }
        if name == "form" && around.contains(&"form") {
            return Err("a form in a form".to_owned());
        }
        if name == "details" {
            // Without a summary a browser makes one up, in its own language.
            let parts: Vec<bool> = self.elements().map(|one| one.name == "summary").collect();
            if parts.first() != Some(&true) || parts[1..].contains(&true) {
                return Err("a <details> has one summary, and it is the first".to_owned());
            }
        }
        let only_elements = [
            "body", "details", "dl", "form", "head", "html", "main", "ol", "select", "table",
            "tbody", "thead", "tr", "ul",
        ];
        let has_text = self
            .children
            .iter()
            .any(|node| matches!(node, Node::Text(_)));
        if has_text && only_elements.contains(&name) {
            return Err(format!("a text directly in a <{name}>"));
        }
        around.push(name);
        for child in self.elements() {
            child.check(ids, around)?;
        }
        around.pop();
        Ok(())
    }
}

/// The reader is only worth something if it refuses what is wrong.
#[test]
fn the_reader_refuses_what_a_browser_would_repair() -> Result<(), String> {
    let good = "<div id=\"a\" class=\"b c\"><p>1 &lt; 2 &amp; 3 &#39;<bdi>x</bdi></p>\
                <input name=\"n\"><svg><path d=\"M0 0\"/></svg></div>";
    let read = fragment(good)?;
    assert_eq!(read.words(), "1 < 2 & 3 'x");
    assert!(read.has_class("c"));
    let wrong = [
        "<div><p></div></p>",
        "<div>",
        "<div></div><div></div>",
        "<div></div> ",
        "<div class=a></div>",
        "<div class=\"a\" class=\"b\"></div>",
        "<div>a & b</div>",
        "<div>a &nbsp; b</div>",
        "<div>a > b</div>",
        "<div>it's</div>",
        "<div title=\"it's\"></div>",
        "<div><p id=\"x\"></p><p id=\"x\"></p></div>",
        "<div id=\"a b\"></div>",
        "<div>\u{0}</div>",
        "<div>\u{85}</div>",
        "<p><div></div></p>",
        "<div><li></li></div>",
        "<ul><p></p></ul>",
        "<ul>text</ul>",
        "<button><a href=\"/\"></a></button>",
        "<label><select></select></label>",
        "<select>text</select>",
        "<select><p></p></select>",
        "<div><option></option></div>",
        "<option><b></b></option>",
        "<details></details>",
        "<details>text</details>",
        "<details><p></p><summary></summary></details>",
        "<details><summary></summary><summary></summary></details>",
        "<summary><button></button></summary>",
        "<div><summary></summary></div>",
        "<form><div><form></form></div></form>",
        "<table><tr></tr></table>",
        "<table><tbody><tr>text</tr></tbody></table>",
        "<table><tbody><tr><td><p></p></td></tr></tbody></table>",
        "<div><td></td></div>",
        "<div/>",
        "text",
        "",
    ];
    for html in wrong {
        assert!(fragment(html).is_err(), "{html:?} was taken");
    }
    assert!(document("<html></html>").is_err());
    assert!(document("<!doctype html><div></div>").is_err());
    Ok(())
}
