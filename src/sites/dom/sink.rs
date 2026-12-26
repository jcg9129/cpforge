//! html5ever 0.35 TreeSink. Only text and element data are retained; comments,
//! doctypes and processing instructions occupy inert nodes in sibling order.

use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    rc::Rc,
};

use html5ever::{
    Attribute, ExpandedName, QualName,
    tendril::{StrTendril, TendrilSink},
    tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeSink},
};

use super::{Document, Kind, Node};

pub(super) fn parse(source: &str) -> Document {
    let sink = Sink {
        nodes: RefCell::new(Vec::new()),
    };
    sink.create(Kind::Document);
    let mut document = html5ever::parse_document(sink, Default::default()).one(source);
    document.has_pdfdata_reference = source.contains("/pdfdata/");
    document
}

struct Sink {
    nodes: RefCell<Vec<Rc<Node>>>,
}

impl Sink {
    fn create(&self, kind: Kind) -> Rc<Node> {
        let mut nodes = self.nodes.borrow_mut();
        let node = Rc::new(Node {
            id: nodes.len(),
            kind,
            parent: Cell::new(None),
            children: RefCell::new(Vec::new()),
        });
        nodes.push(node.clone());
        node
    }

    fn node(&self, id: usize) -> Rc<Node> {
        self.nodes.borrow()[id].clone()
    }

    fn detach(&self, node: &Node) {
        if let Some(parent) = node.parent.take() {
            self.node(parent)
                .children
                .borrow_mut()
                .retain(|&id| id != node.id);
        }
    }

    fn insert(&self, parent: &Node, index: usize, child: NodeOrText<Rc<Node>>) {
        let child = match child {
            NodeOrText::AppendText(text) => {
                if index > 0 {
                    let previous = self.node(parent.children.borrow()[index - 1]);
                    if let Kind::Text(contents) = &previous.kind {
                        contents.borrow_mut().push_tendril(&text);
                        return;
                    }
                }
                self.create(Kind::Text(RefCell::new(text)))
            }
            NodeOrText::AppendNode(node) => node,
        };
        child.parent.set(Some(parent.id));
        parent.children.borrow_mut().insert(index, child.id);
    }
}

impl TreeSink for Sink {
    type Handle = Rc<Node>;
    type Output = Document;
    type ElemName<'a> = ExpandedName<'a>;

    fn finish(self) -> Document {
        Document {
            nodes: self.nodes.into_inner(),
            has_pdfdata_reference: false,
        }
    }

    fn parse_error(&self, _message: Cow<'static, str>) {
        // HTML5 recovery is intentional. Only decoding and adapter content
        // inconsistencies are classified failures, not ordinary HTML errors.
    }

    fn get_document(&self) -> Rc<Node> {
        self.node(0)
    }

    fn elem_name<'a>(&self, target: &'a Rc<Node>) -> ExpandedName<'a> {
        match &target.kind {
            Kind::Element { name, .. } => name.expanded(),
            _ => unreachable!("HTML5 tree builder requested a non-element name"),
        }
    }

    fn create_element(
        &self,
        name: QualName,
        attrs: Vec<Attribute>,
        flags: ElementFlags,
    ) -> Rc<Node> {
        let template = flags.template.then(|| self.create(Kind::Document).id);
        self.create(Kind::Element {
            name,
            attrs: RefCell::new(attrs),
            template,
            mathml_integration: flags.mathml_annotation_xml_integration_point,
        })
    }

    fn create_comment(&self, _text: StrTendril) -> Rc<Node> {
        self.create(Kind::Ignored)
    }

    fn create_pi(&self, _target: StrTendril, _data: StrTendril) -> Rc<Node> {
        self.create(Kind::Ignored)
    }

    fn append(&self, parent: &Rc<Node>, child: NodeOrText<Rc<Node>>) {
        let index = parent.children.borrow().len();
        self.insert(parent, index, child);
    }

    fn append_before_sibling(&self, sibling: &Rc<Node>, child: NodeOrText<Rc<Node>>) {
        if let NodeOrText::AppendNode(node) = &child {
            self.detach(node);
        }
        let parent = self.node(
            sibling
                .parent
                .get()
                .expect("HTML5 insertion sibling has a parent"),
        );
        let index = parent
            .children
            .borrow()
            .iter()
            .position(|&id| id == sibling.id)
            .expect("HTML5 insertion sibling belongs to its parent");
        self.insert(&parent, index, child);
    }

    fn append_based_on_parent_node(
        &self,
        element: &Rc<Node>,
        previous: &Rc<Node>,
        child: NodeOrText<Rc<Node>>,
    ) {
        if element.parent.get().is_some() {
            self.append_before_sibling(element, child);
        } else {
            self.append(previous, child);
        }
    }

    fn append_doctype_to_document(
        &self,
        _name: StrTendril,
        _public_id: StrTendril,
        _system_id: StrTendril,
    ) {
        self.append(
            &self.node(0),
            NodeOrText::AppendNode(self.create(Kind::Ignored)),
        );
    }

    fn get_template_contents(&self, target: &Rc<Node>) -> Rc<Node> {
        match &target.kind {
            Kind::Element {
                template: Some(id), ..
            } => self.node(*id),
            _ => unreachable!("HTML5 tree builder requested a non-template fragment"),
        }
    }

    fn same_node(&self, left: &Rc<Node>, right: &Rc<Node>) -> bool {
        Rc::ptr_eq(left, right)
    }

    fn set_quirks_mode(&self, _mode: QuirksMode) {}

    fn add_attrs_if_missing(&self, target: &Rc<Node>, attributes: Vec<Attribute>) {
        let Kind::Element { attrs, .. } = &target.kind else {
            unreachable!("HTML5 tree builder requested non-element attributes");
        };
        let mut attrs = attrs.borrow_mut();
        for attr in attributes {
            if !attrs.iter().any(|existing| existing.name == attr.name) {
                attrs.push(attr);
            }
        }
    }

    fn remove_from_parent(&self, target: &Rc<Node>) {
        self.detach(target);
    }

    fn reparent_children(&self, node: &Rc<Node>, new_parent: &Rc<Node>) {
        let children = std::mem::take(&mut *node.children.borrow_mut());
        for &id in &children {
            self.node(id).parent.set(Some(new_parent.id));
        }
        new_parent.children.borrow_mut().extend(children);
    }

    fn is_mathml_annotation_xml_integration_point(&self, target: &Rc<Node>) -> bool {
        matches!(
            target.kind,
            Kind::Element {
                mathml_integration: true,
                ..
            }
        )
    }
}
