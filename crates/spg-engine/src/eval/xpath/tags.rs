//! A start tag: its attributes read, its namespace declarations taken out
//! and every prefix resolved, refused in libxml's words.

use alloc::string::String;
use alloc::vec::Vec;

use super::dom::{Kind, Name, NsDecl, Piece, XML_NS};
use super::parse::{P, R};

type Attr = (String, String, Option<Vec<Piece>>);

impl P<'_> {
    pub(super) fn start_tag(&mut self, parent: usize, open: &mut Vec<(usize, usize)>) -> R<()> {
        let line = self.line(self.pos);
        self.pos += 1;
        let Some(qname) = self.name() else {
            return self.fatal("StartTag: invalid element name");
        };
        let mut attrs: Vec<Attr> = Vec::new();
        loop {
            let spaced = self.skip_ws();
            if self.at("/>") || self.at(">") {
                break;
            }
            let end_msg = alloc::format!("Couldn't find end of Start Tag {qname} line {line}");
            if self.eof() {
                return self.fatal(&end_msg);
            }
            let Some(an) = self.name().filter(|_| spaced) else {
                self.note(self.pos, "attributes construct error");
                return self.fatal(&end_msg);
            };
            self.skip_ws();
            if !self.at("=") {
                return self.fatal(&alloc::format!(
                    "Specification mandates value for attribute {an}"
                ));
            }
            self.pos += 1;
            self.skip_ws();
            let Ok((value, pieces)) = self.att_value() else {
                self.note(self.pos, "attributes construct error");
                return self.fatal(&end_msg);
            };
            if attrs.iter().any(|(n, ..)| *n == an) {
                return self.fatal(&alloc::format!("Attribute {an} redefined"));
            }
            attrs.push((an, value, pieces));
        }
        let id = self.declare(parent, &qname, attrs);
        if self.at("/>") {
            self.pos += 2;
        } else {
            self.pos += 1;
            open.push((id, line));
        }
        Ok(())
    }

    /// The element and its attributes, namespaces resolved.
    fn declare(&mut self, parent: usize, qname: &str, attrs: Vec<Attr>) -> usize {
        let mut decls = Vec::new();
        let mut plain = Vec::new();
        for (n, v, pieces) in attrs {
            match n.strip_prefix("xmlns") {
                Some("") => decls.push(NsDecl {
                    prefix: None,
                    uri: v,
                }),
                Some(p) if p.starts_with(':') => {
                    if v.is_empty() {
                        let msg = alloc::format!("xmlns{p}: Empty XML namespace is not allowed");
                        self.note(self.pos, &msg);
                    }
                    decls.push(NsDecl {
                        prefix: Some(String::from(&p[1..])),
                        uri: v,
                    });
                }
                _ => plain.push((n, v, pieces)),
            }
        }
        let mut name = split(qname);
        let id = self.child(parent, Kind::Element(name.clone(), decls));
        name.uri = self.resolve(id, name.prefix.as_deref());
        if let Some(p) = &name.prefix
            && name.uri.is_none()
        {
            let msg = alloc::format!("Namespace prefix {p} on {} is not defined", name.local);
            self.note(self.pos, &msg);
        }
        if let Kind::Element(n, _) = &mut self.doc.nodes[id].kind {
            *n = name.clone();
        }
        for (n, v, pieces) in plain {
            let mut an = split(&n);
            if let Some(p) = &an.prefix {
                an.uri = self.resolve(id, Some(p));
                if an.uri.is_none() {
                    let msg = alloc::format!(
                        "Namespace prefix {p} for {} on {} is not defined",
                        an.local,
                        name.local
                    );
                    self.note(self.pos, &msg);
                }
            }
            self.attribute(id, &name, an, v, pieces);
        }
        id
    }

    fn attribute(
        &mut self,
        elem: usize,
        owner: &Name,
        an: Name,
        v: String,
        pieces: Option<Vec<Piece>>,
    ) {
        let clash = self.doc.nodes[elem].attrs.iter().any(|&a| {
            matches!(self.doc.kind(a), Kind::Attribute(o, ..)
                if o.uri.is_some() && o.uri == an.uri && o.local == an.local)
        });
        if clash {
            let msg = alloc::format!(
                "Namespaced Attribute {} in '{}' redefined",
                an.local,
                an.uri.as_deref().unwrap_or_default()
            );
            self.note(self.pos, &msg);
        }
        let is_id = (an.local == "id" && an.uri.as_deref() == Some(XML_NS))
            || (self.id_attrs.iter()).any(|(e, a)| *e == owner.qualified() && *a == an.qualified());
        if is_id && !self.doc.ids.iter().any(|(k, _)| *k == v) {
            self.doc.ids.push((v.clone(), elem));
        }
        let a = self.doc.push(Kind::Attribute(an, v, pieces), Some(elem));
        self.doc.nodes[elem].attrs.push(a);
    }

    /// The namespace `prefix` names on element `id` (the default one for
    /// `None`), looking through the element's own declarations outward.
    fn resolve(&self, id: usize, prefix: Option<&str>) -> Option<String> {
        if prefix == Some("xml") {
            return Some(String::from(XML_NS));
        }
        let mut at = Some(id);
        while let Some(n) = at {
            if let Kind::Element(_, decls) = self.doc.kind(n)
                && let Some(d) = decls.iter().find(|d| d.prefix.as_deref() == prefix)
            {
                return (!d.uri.is_empty()).then(|| d.uri.clone());
            }
            at = self.doc.nodes[n].parent;
        }
        None
    }

    fn att_value(&mut self) -> R<(String, Option<Vec<Piece>>)> {
        let quote = match self.rest().chars().next() {
            Some(q @ ('"' | '\'')) => q,
            _ => return self.fatal("AttValue: \" or ' expected"),
        };
        self.pos += 1;
        let mut value = String::new();
        let mut pieces: Vec<Piece> = Vec::new();
        let mut text = String::new();
        let mut entity = false;
        loop {
            let Some(c) = self.rest().chars().next() else {
                return self.fatal("AttValue: ' expected");
            };
            match c {
                _ if c == quote => break,
                '<' => return self.fatal("Unescaped '<' not allowed in attributes values"),
                '&' => match self.reference()? {
                    Piece::Text(t) => text.push_str(&t),
                    Piece::Entity(name) => {
                        entity = true;
                        value.push_str(&text);
                        pieces.push(Piece::Text(core::mem::take(&mut text)));
                        value.push_str(&self.entity_text(&name));
                        pieces.push(Piece::Entity(name));
                    }
                },
                '\r' | '\n' | '\t' => {
                    self.pos += 1;
                    if c == '\r' && self.at("\n") {
                        self.pos += 1;
                    }
                    text.push(' ');
                }
                _ => {
                    text.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
        self.pos += 1;
        value.push_str(&text);
        pieces.push(Piece::Text(text));
        Ok((value, entity.then_some(pieces)))
    }
}

fn split(qname: &str) -> Name {
    match qname.split_once(':') {
        Some((p, l)) if !p.is_empty() && !l.is_empty() => Name {
            prefix: Some(String::from(p)),
            local: String::from(l),
            uri: None,
        },
        _ => Name {
            prefix: None,
            local: String::from(qname),
            uri: None,
        },
    }
}
