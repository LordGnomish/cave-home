// SPDX-License-Identifier: Apache-2.0
//! Markup that is well-formed and escaped by the way it is written.
//!
//! [`Markup`] closes every element it opens, and everything it is given as a
//! text or as the value of an attribute is escaped. The only markup it takes
//! as it is are the drawings of [`crate::icon`], which are part of this
//! program. So no name of a device can become a part of a page.

use crate::palette::Colour;

/// An attribute of an element: its name and value.
pub type Attribute<'a> = (&'static str, &'a str);

/// The attributes of an element.
type Attributes<'a> = &'a [Attribute<'a>];

/// A page, or a part of one, that is being written.
#[derive(Debug, Default)]
pub struct Markup(String);

impl Markup {
    /// An element with what `content` puts into it.
    pub fn element(
        &mut self,
        name: &'static str,
        attributes: Attributes<'_>,
        content: impl FnOnce(&mut Self),
    ) {
        self.open(name, attributes);
        content(self);
        self.0.push_str("</");
        self.0.push_str(name);
        self.0.push('>');
    }

    /// An element that holds one text.
    pub fn text_in(&mut self, name: &'static str, attributes: Attributes<'_>, text: &str) {
        self.element(name, attributes, |inside| inside.text(text));
    }

    /// An element that never holds anything and has no end: `input`, `link`,
    /// `meta`.
    pub fn void(&mut self, name: &'static str, attributes: Attributes<'_>) {
        self.open(name, attributes);
    }

    /// A text.
    pub fn text(&mut self, text: &str) {
        self.escaped(text);
    }

    /// A drawing: the shapes of [`crate::icon::drawing`], out of sight for a
    /// screen reader.
    pub fn drawing(&mut self, shapes: &'static str) {
        let attributes = [
            ("viewBox", "0 0 24 24"),
            ("width", "24"),
            ("height", "24"),
            ("aria-hidden", "true"),
        ];
        self.element("svg", &attributes, |inside| inside.0.push_str(shapes));
    }

    /// A round spot in `colour`, out of sight for a screen reader. It is a
    /// drawing, because the pages have no styles in themselves.
    pub fn spot(&mut self, colour: Colour) {
        let attributes = [
            ("class", "spot"),
            ("viewBox", "0 0 24 24"),
            ("aria-hidden", "true"),
        ];
        let fill = colour.to_string();
        self.element("svg", &attributes, |inside| {
            let circle = [("cx", "12"), ("cy", "12"), ("r", "11"), ("fill", &*fill)];
            inside.element("circle", &circle, |_| {});
        });
    }

    /// The finished markup.
    pub fn finish(self) -> String {
        self.0
    }

    fn open(&mut self, name: &'static str, attributes: Attributes<'_>) {
        self.0.push('<');
        self.0.push_str(name);
        for (attribute, value) in attributes {
            self.0.push(' ');
            self.0.push_str(attribute);
            self.0.push_str("=\"");
            self.escaped(value);
            self.0.push('"');
        }
        self.0.push('>');
    }

    /// `text` with a reference for each character that means something in
    /// markup. The same five do for a text and for a value in quotes. A
    /// control character is left out: HTML allows none but the blanks
    /// (WHATWG HTML, "Preprocessing the input stream").
    fn escaped(&mut self, text: &str) {
        for character in text.chars() {
            match character {
                '&' => self.0.push_str("&amp;"),
                '<' => self.0.push_str("&lt;"),
                '>' => self.0.push_str("&gt;"),
                '"' => self.0.push_str("&quot;"),
                '\'' => self.0.push_str("&#39;"),
                '\t' | '\n' => self.0.push(character),
                control if control.is_control() => {}
                other => self.0.push(other),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Markup;

    #[test]
    fn a_text_and_a_value_are_escaped() {
        let mut markup = Markup::default();
        markup.text_in("p", &[("title", "\"a\" & 'b'")], "1 < 2 > 0");
        assert_eq!(
            markup.finish(),
            "<p title=\"&quot;a&quot; &amp; &#39;b&#39;\">1 &lt; 2 &gt; 0</p>"
        );
    }

    #[test]
    fn an_element_ends_after_its_content() {
        let mut markup = Markup::default();
        markup.element("p", &[], |p| {
            p.text("a");
            p.text_in("b", &[], "b");
            p.void("input", &[("name", "n")]);
        });
        assert_eq!(markup.finish(), "<p>a<b>b</b><input name=\"n\"></p>");
    }

    #[test]
    fn no_control_character_gets_in() {
        let mut markup = Markup::default();
        markup.text("a\u{0}\u{1b}\u{7f}\u{9f}\r\n\tb\u{200f}");
        assert_eq!(markup.finish(), "a\n\tb\u{200f}");
    }
}
