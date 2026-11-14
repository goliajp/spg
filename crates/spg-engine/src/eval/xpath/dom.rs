//! A parsed XML document as XPath sees it: every node in one vector, in
//! document order (an element, then its attributes, then its content).

use alloc::string::String;
use alloc::vec::Vec;

pub(super) const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// A qualified name and the namespace its prefix resolved to.
#[derive(Clone, Debug)]
pub(super) struct Name {
    pub prefix: Option<String>,
    pub local: String,
    pub uri: Option<String>,
}

impl Name {
    pub fn qualified(&self) -> String {
        match &self.prefix {
            Some(p) => alloc::format!("{p}:{}", self.local),
            None => self.local.clone(),
        }
    }
}

/// `xmlns[:prefix]="uri"`; an empty uri undeclares the default namespace.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct NsDecl {
    pub prefix: Option<String>,
    pub uri: String,
}

/// A piece of an attribute value as written: text, or an entity reference
/// that serializes back as `&name;`.
#[derive(Clone, Debug)]
pub(super) enum Piece {
    Text(String),
    Entity(String),
}

#[derive(Debug)]
pub(super) enum Kind {
    /// the serialized `<!DOCTYPE …>` when the document has one
    Document(Option<String>),
    Element(Name, Vec<NsDecl>),
    /// the value, and its pieces where an entity reference was written
    Attribute(Name, String, Option<Vec<Piece>>),
    Text(String),
    CData(String),
    Comment(String),
    Pi(String, String),
    /// a reference to a declared entity: its name and replacement text
    EntityRef(String, String),
}

#[derive(Debug)]
pub(super) struct Node {
    pub kind: Kind,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub attrs: Vec<usize>,
}

#[derive(Debug)]
pub(super) struct Doc {
    pub nodes: Vec<Node>,
    /// ID-typed attribute values (xml:id, or declared ID) and their element
    pub ids: Vec<(String, usize)>,
}

impl Doc {
    pub fn kind(&self, id: usize) -> &Kind {
        &self.nodes[id].kind
    }

    pub fn push(&mut self, kind: Kind, parent: Option<usize>) -> usize {
        let id = self.nodes.len();
        self.nodes.push(Node {
            kind,
            parent,
            children: Vec::new(),
            attrs: Vec::new(),
        });
        id
    }

    /// The children XPath sees: an entity reference is not one of them.
    pub fn xchildren(&self, id: usize) -> impl Iterator<Item = usize> + '_ {
        (self.nodes[id].children.iter().copied())
            .filter(|&c| !matches!(self.kind(c), Kind::EntityRef(..)))
    }

    pub fn is_element(&self, id: usize) -> bool {
        matches!(self.kind(id), Kind::Element(..))
    }

    /// The XPath string-value of a node.
    pub fn string_value(&self, id: usize) -> String {
        match self.kind(id) {
            Kind::Document(_) | Kind::Element(..) => {
                let mut out = String::new();
                self.text_under(id, &mut out);
                out
            }
            Kind::Attribute(_, v, _) => v.clone(),
            Kind::Text(t) | Kind::CData(t) | Kind::Comment(t) | Kind::EntityRef(_, t) => t.clone(),
            Kind::Pi(_, data) => data.clone(),
        }
    }

    fn text_under(&self, id: usize, out: &mut String) {
        for &c in &self.nodes[id].children {
            match self.kind(c) {
                Kind::Text(t) | Kind::CData(t) | Kind::EntityRef(_, t) => out.push_str(t),
                Kind::Element(..) => self.text_under(c, out),
                _ => {}
            }
        }
    }

    /// The namespaces in scope on an element, nearest declaration first by
    /// prefix, each element's own in the order written.
    pub fn in_scope(&self, id: usize) -> Vec<NsDecl> {
        let mut seen: Vec<NsDecl> = Vec::new();
        let mut at = Some(id);
        while let Some(n) = at {
            if let Kind::Element(_, decls) = self.kind(n) {
                for d in decls {
                    if !seen.iter().any(|s| s.prefix == d.prefix) {
                        seen.push(d.clone());
                    }
                }
            }
            at = self.nodes[n].parent;
        }
        seen.retain(|d| !d.uri.is_empty());
        seen
    }

    /// An element's namespace nodes as libxml walks them: the xml namespace,
    /// then the in-scope declarations from the last found to the first.
    pub fn ns_nodes(&self, id: usize) -> Vec<NsDecl> {
        let mut out = alloc::vec![NsDecl {
            prefix: Some(String::from("xml")),
            uri: String::from(XML_NS),
        }];
        out.extend(self.in_scope(id).into_iter().rev());
        out
    }

    /// `xml:lang` of the node or its nearest ancestor that has one.
    pub fn lang(&self, id: usize) -> Option<&str> {
        let mut at = Some(id);
        while let Some(n) = at {
            for &a in &self.nodes[n].attrs {
                if let Kind::Attribute(name, v, _) = self.kind(a)
                    && name.local == "lang"
                    && name.uri.as_deref() == Some(XML_NS)
                {
                    return Some(v);
                }
            }
            at = self.nodes[n].parent;
        }
        None
    }
}
