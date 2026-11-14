//! A node written out as libxml writes a copy of it: an element declares
//! every namespace its subtree uses that was declared above it, after its
//! own declarations; a document writes each top-level node on a line.

use alloc::string::String;
use alloc::vec::Vec;

use super::dom::{Doc, Kind, NsDecl, Piece};

pub(super) fn dump(doc: &Doc, id: usize) -> String {
    let mut out = String::new();
    match doc.kind(id) {
        Kind::Document(doctype) => {
            if let Some(d) = doctype {
                out.push_str(d);
                out.push('\n');
            }
            for &c in &doc.nodes[id].children {
                write(doc, c, &[], &mut out);
                out.push('\n');
            }
        }
        Kind::Element(..) => {
            let mut extra = Vec::new();
            borrowed(doc, id, id, &mut extra);
            write(doc, id, &extra, &mut out);
        }
        _ => write(doc, id, &[], &mut out),
    }
    out
}

/// The namespaces the subtree at `n` uses that nothing between `n` and
/// `root` declares, in the order a copy meets them.
fn borrowed(doc: &Doc, root: usize, n: usize, extra: &mut Vec<NsDecl>) {
    let Kind::Element(name, _) = doc.kind(n) else {
        return;
    };
    need(
        doc,
        root,
        n,
        name.prefix.as_deref(),
        name.uri.as_deref(),
        extra,
    );
    for &a in &doc.nodes[n].attrs {
        if let Kind::Attribute(an, ..) = doc.kind(a)
            && an.prefix.is_some()
        {
            need(doc, root, n, an.prefix.as_deref(), an.uri.as_deref(), extra);
        }
    }
    for &c in &doc.nodes[n].children {
        borrowed(doc, root, c, extra);
    }
}

fn need(
    doc: &Doc,
    root: usize,
    n: usize,
    prefix: Option<&str>,
    uri: Option<&str>,
    extra: &mut Vec<NsDecl>,
) {
    let Some(uri) = uri else {
        return;
    };
    if prefix == Some("xml") || extra.iter().any(|d| d.prefix.as_deref() == prefix) {
        return;
    }
    let mut at = n;
    loop {
        if let Kind::Element(_, decls) = doc.kind(at)
            && decls.iter().any(|d| d.prefix.as_deref() == prefix)
        {
            return;
        }
        match doc.nodes[at].parent {
            Some(p) if at != root => at = p,
            _ => break,
        }
    }
    extra.push(NsDecl {
        prefix: prefix.map(String::from),
        uri: String::from(uri),
    });
}

fn write(doc: &Doc, id: usize, extra: &[NsDecl], out: &mut String) {
    match doc.kind(id) {
        Kind::Element(name, decls) => {
            let q = name.qualified();
            out.push('<');
            out.push_str(&q);
            for d in decls.iter().chain(extra) {
                out.push_str(" xmlns");
                if let Some(p) = &d.prefix {
                    out.push(':');
                    out.push_str(p);
                }
                out.push_str("=\"");
                attr_escape(&d.uri, out);
                out.push('"');
            }
            for &a in &doc.nodes[id].attrs {
                attribute(doc, a, out);
            }
            let children = &doc.nodes[id].children;
            if children.is_empty() {
                out.push_str("/>");
                return;
            }
            out.push('>');
            for &c in children {
                write(doc, c, &[], out);
            }
            out.push_str("</");
            out.push_str(&q);
            out.push('>');
        }
        Kind::Text(t) => text_escape(t, out),
        Kind::CData(t) => out.push_str(&alloc::format!("<![CDATA[{t}]]>")),
        Kind::Comment(t) => out.push_str(&alloc::format!("<!--{t}-->")),
        Kind::Pi(target, data) if data.is_empty() => out.push_str(&alloc::format!("<?{target}?>")),
        Kind::Pi(target, data) => out.push_str(&alloc::format!("<?{target} {data}?>")),
        Kind::EntityRef(name, _) => out.push_str(&alloc::format!("&{name};")),
        Kind::Document(_) | Kind::Attribute(..) => {}
    }
}

fn attribute(doc: &Doc, a: usize, out: &mut String) {
    let Kind::Attribute(name, value, pieces) = doc.kind(a) else {
        return;
    };
    out.push(' ');
    out.push_str(&name.qualified());
    out.push_str("=\"");
    match pieces {
        Some(pieces) => {
            for p in pieces {
                match p {
                    Piece::Text(t) => attr_escape(t, out),
                    Piece::Entity(n) => out.push_str(&alloc::format!("&{n};")),
                }
            }
        }
        None => attr_escape(value, out),
    }
    out.push('"');
}

fn text_escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#13;"),
            _ => out.push(c),
        }
    }
}

/// An attribute value: markup and quote escaped, white space other than a
/// space and anything past ASCII written as character references.
fn attr_escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            c if !c.is_ascii() => out.push_str(&alloc::format!("&#x{:X};", u32::from(c))),
            _ => out.push(c),
        }
    }
}
