//! A small HTML5 DOM with tag, attribute and class lookup, without selectors.
//!
//! Child and parent links are arena indices. Walking and dropping a deeply
//! nested untrusted page therefore do not recurse through the Rust stack.

mod charset;
mod sink;

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use html5ever::{Attribute, QualName, tendril::StrTendril};

use super::ParseFailure;

#[derive(Debug)]
enum Kind {
    Document,
    Element {
        name: QualName,
        attrs: RefCell<Vec<Attribute>>,
        template: Option<usize>,
        mathml_integration: bool,
    },
    Text(RefCell<StrTendril>),
    Ignored,
}

#[derive(Debug)]
struct Node {
    id: usize,
    kind: Kind,
    parent: Cell<Option<usize>>,
    children: RefCell<Vec<usize>>,
}

/// A strictly decoded response parsed by html5ever's HTML5 tree builder.
#[derive(Debug)]
pub struct Document {
    nodes: Vec<Rc<Node>>,
    // HUSC's PDF viewer URL can occur in scripts, attributes or comments.
    // Remember the raw-source marker without retaining a second page body.
    pub(crate) has_pdfdata_reference: bool,
}

impl Document {
    /// Decode strictly as UTF-8, retaining the existing failure precedence.
    pub fn parse(body: &[u8], content_type: Option<&str>) -> Result<Self, ParseFailure> {
        Self::parse_legacy(body, content_type, &[])
    }

    /// Decode according to sites §7 with explicit per-adapter legacy opt-in.
    /// HTML5 recovers syntax errors; no scripts or external resources run.
    pub fn parse_legacy(
        body: &[u8],
        content_type: Option<&str>,
        extra: &[&'static encoding_rs::Encoding],
    ) -> Result<Self, ParseFailure> {
        if let Some(rest) = body.strip_prefix(b"\xef\xbb\xbf") {
            let source = std::str::from_utf8(rest).map_err(|_| ParseFailure::Utf8)?;
            return Ok(sink::parse(source));
        }
        // Existing adapters validate the whole body before declarations. Keep
        // their error precedence even for a malformed body with a legacy label.
        if extra.is_empty() {
            std::str::from_utf8(body).map_err(|_| ParseFailure::Utf8)?;
        }
        let encoding = charset::resolve(body, content_type, extra)?;
        if encoding == encoding_rs::UTF_8 {
            let source = std::str::from_utf8(body).map_err(|_| ParseFailure::Utf8)?;
            Ok(sink::parse(source))
        } else {
            let source = encoding
                .decode_without_bom_handling_and_without_replacement(body)
                .ok_or(ParseFailure::Encoding)?;
            Ok(sink::parse(&source))
        }
    }

    /// All elements in DOM order. Template contents are separate fragments and
    /// are not descendants of the page, just as in the HTML DOM.
    pub fn elements(&self) -> impl Iterator<Item = Element<'_>> {
        self.walk(0).filter_map(move |id| self.element(id))
    }

    fn element(&self, id: usize) -> Option<Element<'_>> {
        matches!(self.nodes[id].kind, Kind::Element { .. })
            .then_some(Element { document: self, id })
    }

    fn walk(&self, root: usize) -> Walk<'_> {
        Walk {
            document: self,
            pending: self.nodes[root]
                .children
                .borrow()
                .iter()
                .rev()
                .copied()
                .collect(),
        }
    }
}

/// A borrowed element in a parsed document. Names passed to lookup methods
/// use the lowercase HTML spelling; attribute values and class tokens are exact.
#[derive(Clone, Copy, Debug)]
pub struct Element<'a> {
    document: &'a Document,
    id: usize,
}

impl<'a> Element<'a> {
    /// Match a tag in the HTML namespace (foreign SVG/MathML tags do not match).
    pub fn is_tag(self, tag: &str) -> bool {
        matches!(&self.document.nodes[self.id].kind, Kind::Element { name, .. }
            if name.ns == html5ever::ns!(html) && name.local.as_ref() == tag)
    }

    /// Match an element in the MathML namespace, distinct from HTML tags.
    pub(crate) fn is_mathml_tag(self, tag: &str) -> bool {
        matches!(&self.document.nodes[self.id].kind, Kind::Element { name, .. }
            if name.ns == html5ever::ns!(mathml) && name.local.as_ref() == tag)
    }

    /// Read an unnamespaced attribute after HTML entity decoding.
    pub fn attr(self, attribute: &str) -> Option<String> {
        let Kind::Element { attrs, .. } = &self.document.nodes[self.id].kind else {
            return None;
        };
        attrs
            .borrow()
            .iter()
            .find(|attr| attr.name.ns == html5ever::ns!() && attr.name.local.as_ref() == attribute)
            .map(|attr| attr.value.to_string())
    }

    /// Match one class token, split on HTML's five ASCII whitespace characters.
    pub fn has_class(self, class: &str) -> bool {
        self.attr("class").is_some_and(|value| {
            value
                .split(is_html_space)
                .any(|token| !token.is_empty() && token == class)
        })
    }

    /// Element descendants, excluding this element, in DOM order.
    pub fn descendants(self) -> impl Iterator<Item = Self> + 'a {
        self.document
            .walk(self.id)
            .filter_map(move |id| self.document.element(id))
    }

    /// Direct element children, ignoring text and comments.
    pub fn children(self) -> impl Iterator<Item = Self> + 'a {
        let ids = self.document.nodes[self.id].children.borrow().clone();
        ids.into_iter()
            .filter_map(move |id| self.document.element(id))
    }

    /// The enclosing element, if there is one.
    pub fn parent(self) -> Option<Self> {
        self.document.nodes[self.id]
            .parent
            .get()
            .and_then(|id| self.document.element(id))
    }

    /// The next element sibling, ignoring text and comments (CSES pairing).
    pub fn next_element_sibling(self) -> Option<Self> {
        let parent = self.document.nodes[self.id].parent.get()?;
        let children = self.document.nodes[parent].children.borrow();
        let position = children.iter().position(|&id| id == self.id)?;
        children[position + 1..]
            .iter()
            .find_map(|&id| self.document.element(id))
    }

    /// Whether two elements identify the same node in the same document.
    pub fn same_node(self, other: Self) -> bool {
        std::ptr::eq(self.document, other.document) && self.id == other.id
    }

    /// Descendant text in DOM order, without `<br>` insertion or whitespace
    /// changes. Suitable for headings and marker text, not sample storage.
    pub fn text(self) -> String {
        let mut text = String::new();
        self.visit_text(|part| text.push_str(part), false);
        text
    }

    /// Wiki table cells: only br elements break lines; source CR/LF is ignored.
    pub(super) fn text_br_lines(self) -> String {
        let mut text = String::new();
        for id in self.document.walk(self.id) {
            match &self.document.nodes[id].kind {
                Kind::Text(part) => {
                    text.extend(part.borrow().chars().filter(|&c| c != '\r' && c != '\n'))
                }
                Kind::Element { .. }
                    if self.document.element(id).is_some_and(|e| e.is_tag("br")) =>
                {
                    text.push('\n')
                }
                _ => {}
            }
        }
        text
    }

    /// Descendant text, omitting matching elements and their entire subtrees.
    pub fn text_excluding(self, mut exclude: impl FnMut(Self) -> bool) -> String {
        self.text_replacing(|e| exclude(e).then(String::new))
    }

    /// Descendant text, replacing selected element subtrees in DOM order.
    pub(crate) fn text_replacing(self, mut replace: impl FnMut(Self) -> Option<String>) -> String {
        let mut text = String::new();
        let mut pending = vec![self.id];
        while let Some(id) = pending.pop() {
            if id != self.id {
                if let Some(replacement) = self.document.element(id).and_then(&mut replace) {
                    text.push_str(&replacement);
                    continue;
                }
            }
            let node = &self.document.nodes[id];
            if let Kind::Text(part) = &node.kind {
                text.push_str(&part.borrow());
            }
            pending.extend(node.children.borrow().iter().rev().copied());
        }
        text
    }

    /// Text node immediately following this element (property values).
    pub(crate) fn next_text_sibling(self) -> Option<String> {
        let parent = self.document.nodes[self.id].parent.get()?;
        let children = self.document.nodes[parent].children.borrow();
        let position = children.iter().position(|&id| id == self.id)?;
        let next = *children.get(position + 1)?;
        match &self.document.nodes[next].kind {
            Kind::Text(text) => Some(text.borrow().to_string()),
            _ => None,
        }
    }

    /// Codeforces line wrappers add LF after each direct div child of pre.
    pub(super) fn visit_sample_text(self, mut visit: impl FnMut(&str), div_lines: bool) {
        if !div_lines {
            self.visit_text(visit, true);
            return;
        }
        let mut pending = vec![(self.id, false)];
        while let Some((id, closing)) = pending.pop() {
            if closing {
                visit("\n");
                continue;
            }
            let element = self.document.element(id);
            if id != self.id
                && element.is_some_and(|e| {
                    e.is_tag("div") && e.parent().is_some_and(|p| p.same_node(self))
                })
            {
                pending.push((id, true));
            }
            match &self.document.nodes[id].kind {
                Kind::Text(text) => visit(&text.borrow()),
                Kind::Element { .. } if element.is_some_and(|e| e.is_tag("br")) => visit("\n"),
                _ => {}
            }
            pending.extend(
                self.document.nodes[id]
                    .children
                    .borrow()
                    .iter()
                    .rev()
                    .map(|&child| (child, false)),
            );
        }
    }

    pub(super) fn visit_text(self, mut visit: impl FnMut(&str), breaks: bool) {
        for id in self.document.walk(self.id) {
            match &self.document.nodes[id].kind {
                Kind::Text(text) => visit(&text.borrow()),
                Kind::Element { .. }
                    if breaks && self.document.element(id).is_some_and(|e| e.is_tag("br")) =>
                {
                    visit("\n")
                }
                _ => {}
            }
        }
    }
}

fn is_html_space(ch: char) -> bool {
    matches!(ch, '\t' | '\n' | '\u{000c}' | '\r' | ' ')
}

struct Walk<'a> {
    document: &'a Document,
    pending: Vec<usize>,
}

impl Iterator for Walk<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<Self::Item> {
        let id = self.pending.pop()?;
        self.pending.extend(
            self.document.nodes[id]
                .children
                .borrow()
                .iter()
                .rev()
                .copied(),
        );
        Some(id)
    }
}
