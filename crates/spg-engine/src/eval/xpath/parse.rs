//! An XML document read into a [`Doc`], refused the way libxml refuses it:
//! each message carries the line, the text around the place it stopped and
//! a caret under that place.

use alloc::string::String;
use alloc::vec::Vec;

use super::dom::{Doc, Kind, Piece};

/// A refusal already recorded in the parser's messages.
pub(super) struct Stop;
pub(super) type R<T> = Result<T, Stop>;

pub(super) struct P<'a> {
    pub s: &'a str,
    pub pos: usize,
    pub doc: Doc,
    pub msgs: Vec<String>,
    /// declared general entities: name and replacement text
    pub entities: Vec<(String, String)>,
    /// attributes declared ID: element and attribute name
    pub id_attrs: Vec<(String, String)>,
    text: String,
}

/// `src` as a document, or the DETAIL PostgreSQL shows for it.
pub(super) fn parse(src: &str) -> Result<Doc, String> {
    let mut p = P {
        s: src,
        pos: 0,
        doc: Doc {
            nodes: Vec::new(),
            ids: Vec::new(),
        },
        msgs: Vec::new(),
        entities: Vec::new(),
        id_attrs: Vec::new(),
        text: String::new(),
    };
    p.doc.push(Kind::Document(None), None);
    let _ = p.document();
    if p.msgs.is_empty() {
        Ok(p.doc)
    } else {
        Err(p.msgs.join("\n"))
    }
}

pub(super) fn is_name_start(c: char) -> bool {
    matches!(c, 'A'..='Z' | 'a'..='z' | '_' | ':'
        | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
        | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}'
        | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}'
        | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
}

pub(super) fn is_name_char(c: char) -> bool {
    is_name_start(c)
        || matches!(c, '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
}

fn is_xml_char(c: u32) -> bool {
    matches!(c, 0x9 | 0xA | 0xD | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF)
}

impl P<'_> {
    pub fn rest(&self) -> &str {
        &self.s[self.pos..]
    }

    pub fn at(&self, lit: &str) -> bool {
        self.rest().starts_with(lit)
    }

    pub fn eof(&self) -> bool {
        self.pos >= self.s.len()
    }

    pub fn line(&self, pos: usize) -> usize {
        self.s[..pos].matches('\n').count() + 1
    }

    /// Record `msg` at `pos` as libxml prints it: up to 80 bytes of the
    /// line ending at most 80 bytes before the place, then the caret line.
    pub fn note(&mut self, pos: usize, msg: &str) {
        let b = self.s.as_bytes();
        let pos = pos.min(b.len());
        let line_start = b[..pos]
            .iter()
            .rposition(|&c| c == b'\n')
            .map_or(0, |i| i + 1);
        let start = line_start.max(pos.saturating_sub(80));
        let end = (start..b.len().min(start + 80))
            .find(|&i| b[i] == b'\n')
            .unwrap_or(b.len().min(start + 80));
        let content = &b[start..end];
        let col = (pos - start).min(79);
        let caret: String = (0..col)
            .map(|i| {
                if content.get(i) == Some(&b'\t') {
                    '\t'
                } else {
                    ' '
                }
            })
            .collect();
        self.msgs.push(alloc::format!(
            "line {}: {msg}\n{}\n{caret}^",
            self.line(pos),
            String::from_utf8_lossy(content)
        ));
    }

    pub fn fatal<T>(&mut self, msg: &str) -> R<T> {
        self.note(self.pos, msg);
        Err(Stop)
    }

    pub fn skip_ws(&mut self) -> bool {
        let n = self.rest().len()
            - self
                .rest()
                .trim_start_matches([' ', '\t', '\n', '\r'])
                .len();
        self.pos += n;
        n > 0
    }

    pub fn name(&mut self) -> Option<String> {
        let mut chars = self.rest().char_indices();
        match chars.next() {
            Some((_, c)) if is_name_start(c) => {}
            _ => return None,
        }
        let len = chars
            .find(|&(_, c)| !is_name_char(c))
            .map_or(self.rest().len(), |(i, _)| i);
        let n = String::from(&self.rest()[..len]);
        self.pos += len;
        Some(n)
    }

    fn document(&mut self) -> R<()> {
        if self.s.is_empty() {
            return self.fatal("Document is empty");
        }
        if self.at("<?xml") && self.rest()[5..].starts_with([' ', '\t', '\n', '\r']) {
            match self.rest().find("?>") {
                Some(end) => self.pos += end + 2,
                None => return self.fatal("parsing XML declaration: '?>' expected"),
            }
        }
        self.misc(0, true)?;
        if self.eof() || !self.at("<") {
            return self.fatal("Start tag expected, '<' not found");
        }
        self.element()?;
        self.misc(0, false)?;
        if !self.eof() {
            return self.fatal("Extra content at the end of the document");
        }
        Ok(())
    }

    /// Comments, processing instructions and white space around the root.
    fn misc(&mut self, doc: usize, before_root: bool) -> R<()> {
        loop {
            self.skip_ws();
            if self.at("<!--") {
                self.comment(doc)?;
            } else if self.at("<?") {
                self.pi(doc)?;
            } else if before_root && self.at("<!DOCTYPE") {
                let text = self.doctype()?;
                self.doc.nodes[0].kind = Kind::Document(Some(text));
            } else {
                return Ok(());
            }
        }
    }

    fn element(&mut self) -> R<()> {
        let mut open: Vec<(usize, usize)> = Vec::new();
        self.start_tag(0, &mut open)?;
        while let Some(&(node, line)) = open.last() {
            self.char_data(node)?;
            if self.eof() {
                let name = self.element_name(node);
                return self.fatal(&alloc::format!(
                    "Premature end of data in tag {name} line {line}"
                ));
            }
            if self.at("</") {
                self.end_tag(node, line)?;
                open.pop();
            } else if self.at("<!--") {
                self.comment(node)?;
            } else if self.at("<![CDATA[") {
                self.cdata(node)?;
            } else if self.at("<?") {
                self.pi(node)?;
            } else {
                if open.len() == 256 {
                    return self
                        .fatal("Excessive depth in document: 256 use XML_PARSE_HUGE option");
                }
                self.start_tag(node, &mut open)?;
            }
        }
        Ok(())
    }

    fn element_name(&self, node: usize) -> String {
        match self.doc.kind(node) {
            Kind::Element(n, _) => n.qualified(),
            _ => String::new(),
        }
    }

    fn end_tag(&mut self, node: usize, line: usize) -> R<()> {
        self.flush(node);
        self.pos += 2;
        let name = self.name().unwrap_or_default();
        self.skip_ws();
        if !self.at(">") {
            return self.fatal("expected '>'");
        }
        self.pos += 1;
        let open = self.element_name(node);
        if open != name {
            let msg =
                alloc::format!("Opening and ending tag mismatch: {open} line {line} and {name}");
            self.note(self.pos, &msg);
        }
        Ok(())
    }

    pub fn child(&mut self, parent: usize, kind: Kind) -> usize {
        self.flush(parent);
        let id = self.doc.push(kind, Some(parent));
        self.doc.nodes[parent].children.push(id);
        id
    }

    fn flush(&mut self, parent: usize) {
        if !self.text.is_empty() {
            let t = core::mem::take(&mut self.text);
            let id = self.doc.push(Kind::Text(t), Some(parent));
            self.doc.nodes[parent].children.push(id);
        }
    }

    /// Character data and references up to the next markup.
    fn char_data(&mut self, parent: usize) -> R<()> {
        loop {
            let src = self.s;
            let rest = &src[self.pos..];
            let stop = rest.find(['<', '&']).unwrap_or(rest.len());
            let chunk = &rest[..stop];
            if let Some(at) = chunk.find("]]>") {
                self.pos += at;
                return self.fatal("Sequence ']]>' not allowed in content");
            }
            push_normalized(&mut self.text, chunk);
            self.pos += stop;
            if !self.at("&") {
                return Ok(());
            }
            match self.reference()? {
                Piece::Text(t) => self.text.push_str(&t),
                Piece::Entity(name) => {
                    let value = self.entity_text(&name);
                    self.child(parent, Kind::EntityRef(name, value));
                }
            }
        }
    }

    pub(super) fn entity_text(&self, name: &str) -> String {
        (self.entities.iter())
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    }

    /// `&…;` at the cursor: a character, or a declared entity by name.
    pub fn reference(&mut self) -> R<Piece> {
        self.pos += 1;
        if self.at("#") {
            self.pos += 1;
            let hex = self.at("x");
            self.pos += usize::from(hex);
            let digits = self
                .rest()
                .find(|c: char| !c.is_ascii_hexdigit())
                .unwrap_or(self.rest().len());
            let text = &self.rest()[..digits];
            let ok = !text.is_empty() && (hex || text.bytes().all(|b| b.is_ascii_digit()));
            let value = if ok {
                u32::from_str_radix(text, if hex { 16 } else { 10 }).ok()
            } else {
                None
            };
            self.pos += digits;
            if !ok || !self.at(";") {
                let msg = if hex {
                    "CharRef: invalid hexadecimal value"
                } else {
                    "CharRef: invalid decimal value"
                };
                self.note(self.pos, msg);
                return self.fatal("xmlParseCharRef: invalid xmlChar value 0");
            }
            self.pos += 1;
            let v = value.unwrap_or(u32::MAX);
            return match char::from_u32(v).filter(|_| is_xml_char(v)) {
                Some(c) => Ok(Piece::Text(String::from(c))),
                None => self.fatal(&alloc::format!(
                    "xmlParseCharRef: invalid xmlChar value {v}"
                )),
            };
        }
        let Some(name) = self.name() else {
            return self.fatal("xmlParseEntityRef: no name");
        };
        if !self.at(";") {
            return self.fatal("EntityRef: expecting ';'");
        }
        self.pos += 1;
        let c = match name.as_str() {
            "amp" => "&",
            "lt" => "<",
            "gt" => ">",
            "quot" => "\"",
            "apos" => "'",
            _ if self.entities.iter().any(|(n, _)| *n == name) => return Ok(Piece::Entity(name)),
            _ => return self.fatal(&alloc::format!("Entity '{name}' not defined")),
        };
        Ok(Piece::Text(String::from(c)))
    }

    fn comment(&mut self, parent: usize) -> R<()> {
        self.pos += 4;
        let Some(dash) = self.rest().find("--") else {
            return self.fatal("Comment not terminated");
        };
        let body = String::from(&self.rest()[..dash]);
        self.pos += dash;
        if !self.at("-->") {
            return self.fatal(&alloc::format!("Double hyphen within comment: <!--{body}"));
        }
        self.pos += 3;
        let mut text = String::new();
        push_normalized(&mut text, &body);
        self.child(parent, Kind::Comment(text));
        Ok(())
    }

    fn cdata(&mut self, parent: usize) -> R<()> {
        self.pos += 9;
        let Some(end) = self.rest().find("]]>") else {
            self.pos = self.s.len();
            return self.fatal("CData section not finished");
        };
        let mut text = String::new();
        push_normalized(&mut text, &self.rest()[..end]);
        self.pos += end + 3;
        // consecutive sections read as one
        let last = self.doc.nodes[parent].children.last().copied();
        match last.map(|l| &mut self.doc.nodes[l].kind) {
            Some(Kind::CData(prev)) if self.text.is_empty() => prev.push_str(&text),
            _ => {
                self.child(parent, Kind::CData(text));
            }
        }
        Ok(())
    }

    pub fn pi(&mut self, parent: usize) -> R<()> {
        self.pos += 2;
        let Some(target) = self.name() else {
            return self.fatal("xmlParsePI : no target name");
        };
        if target.eq_ignore_ascii_case("xml") {
            return self.fatal("XML declaration allowed only at the start of the document");
        }
        let data = if self.at("?>") {
            String::new()
        } else {
            if !self.skip_ws() {
                return self.fatal(&alloc::format!("ParsePI: PI {target} space expected"));
            }
            let Some(end) = self.rest().find("?>") else {
                return self.fatal(&alloc::format!("ParsePI: PI {target} never end ..."));
            };
            let mut d = String::new();
            push_normalized(&mut d, &self.rest()[..end]);
            self.pos += end;
            d
        };
        self.pos += 2;
        if parent != usize::MAX {
            self.child(parent, Kind::Pi(target, data));
        }
        Ok(())
    }
}

/// `s` with each CR LF or lone CR read as one LF.
fn push_normalized(out: &mut String, s: &str) {
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            chars.next_if_eq(&'\n');
            out.push('\n');
        } else {
            out.push(c);
        }
    }
}
