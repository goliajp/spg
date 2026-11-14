//! `<!DOCTYPE …>`: read for its general entities and ID attributes, and
//! written back the way libxml writes a document type out.

use alloc::string::String;
use alloc::vec::Vec;

use super::parse::{P, R};

fn quoted(v: &str) -> String {
    if v.contains('"') {
        alloc::format!("'{v}'")
    } else {
        alloc::format!("\"{v}\"")
    }
}

impl P<'_> {
    /// The doctype at the cursor, as it serializes.
    pub(super) fn doctype(&mut self) -> R<String> {
        self.pos += 9;
        self.skip_ws();
        let Some(name) = self.name() else {
            return self.fatal("xmlParseDocTypeDecl : no DOCTYPE name !");
        };
        let mut out = alloc::format!("<!DOCTYPE {name}");
        self.skip_ws();
        if self.at("SYSTEM") || self.at("PUBLIC") {
            let public = self.at("PUBLIC");
            self.pos += 6;
            out.push_str(if public { " PUBLIC" } else { " SYSTEM" });
            for _ in 0..1 + usize::from(public) {
                self.skip_ws();
                let lit = self.literal()?;
                out.push(' ');
                out.push_str(&quoted(&lit));
            }
            self.skip_ws();
        }
        if self.at("[") {
            self.pos += 1;
            out.push_str(" [\n");
            self.subset(&mut out)?;
            out.push(']');
            self.skip_ws();
        }
        if !self.at(">") {
            return self.fatal("DOCTYPE improperly terminated");
        }
        self.pos += 1;
        out.push('>');
        Ok(out)
    }

    fn literal(&mut self) -> R<String> {
        let q = match self.rest().chars().next() {
            Some(q @ ('"' | '\'')) => q,
            _ => return self.fatal("SystemLiteral \" or ' expected"),
        };
        let Some(end) = self.rest()[1..].find(q) else {
            return self.fatal("Unfinished SystemLiteral");
        };
        let lit = String::from(&self.rest()[1..1 + end]);
        self.pos += end + 2;
        Ok(lit)
    }

    fn subset(&mut self, out: &mut String) -> R<()> {
        loop {
            self.skip_ws();
            if self.at("]") {
                self.pos += 1;
                return Ok(());
            }
            if self.at("<!--") {
                let Some(end) = self.rest().find("-->") else {
                    return self.fatal("Comment not terminated");
                };
                out.push_str(&self.rest()[..end + 3]);
                self.pos += end + 3;
            } else if self.at("<?") {
                self.pi(usize::MAX)?;
            } else if self.at("<!ENTITY") {
                self.entity(out)?;
            } else if self.at("<!") {
                let decl = self.declaration()?;
                if decl.starts_with("<!ATTLIST") {
                    self.id_attributes(&decl);
                }
                out.push_str(&decl);
                out.push('\n');
            } else {
                return self.fatal("internal error: internal subset");
            }
        }
    }

    /// A markup declaration up to its `>`, quotes respected.
    fn declaration(&mut self) -> R<String> {
        let mut quote = None;
        for (i, c) in self.rest().char_indices() {
            match (quote, c) {
                (None, '"' | '\'') => quote = Some(c),
                (Some(q), _) if q == c => quote = None,
                (None, '>') => {
                    let d = String::from(&self.rest()[..=i]);
                    self.pos += i + 1;
                    return Ok(d);
                }
                _ => {}
            }
        }
        self.fatal("expected '>'")
    }

    fn entity(&mut self, out: &mut String) -> R<()> {
        let start = self.pos;
        self.pos += 8;
        self.skip_ws();
        let parameter = self.at("%");
        if parameter {
            self.pos += 1;
            self.skip_ws();
        }
        let name = self.name();
        self.skip_ws();
        let internal = self.at("\"") || self.at("'");
        match name {
            Some(name) if internal && !parameter => {
                let raw = self.literal()?;
                let value = self.entity_value(&raw)?;
                self.skip_ws();
                if !self.at(">") {
                    return self.fatal("xmlParseEntityDecl: entity not terminated");
                }
                self.pos += 1;
                out.push_str(&alloc::format!("<!ENTITY {name} {}>\n", quoted(&raw)));
                if !self.entities.iter().any(|(n, _)| *n == name) {
                    self.entities.push((name, value));
                }
            }
            _ => {
                self.pos = start;
                let decl = self.declaration()?;
                out.push_str(&decl);
                out.push('\n');
            }
        }
        Ok(())
    }

    /// An entity's replacement text: character references read, entity
    /// references kept for their use.
    fn entity_value(&mut self, raw: &str) -> R<String> {
        let mut out = String::new();
        let mut rest = raw;
        while let Some(at) = rest.find("&#") {
            out.push_str(&rest[..at]);
            let end = rest[at..].find(';').map_or(rest.len(), |e| at + e);
            let body = &rest[at + 2..end];
            let code = match body.strip_prefix('x') {
                Some(h) => u32::from_str_radix(h, 16).ok(),
                None => body.parse().ok(),
            };
            match code.and_then(char::from_u32) {
                Some(c) => out.push(c),
                None => return self.fatal("CharRef: invalid decimal value"),
            }
            rest = &rest[(end + 1).min(rest.len())..];
        }
        out.push_str(rest);
        Ok(out)
    }

    /// `<!ATTLIST e a ID …>`: the attributes declared ID.
    fn id_attributes(&mut self, decl: &str) {
        let body = decl.trim_start_matches("<!ATTLIST").trim_end_matches('>');
        let mut words: Vec<&str> = Vec::new();
        let mut quote = None;
        let mut start = None;
        for (i, c) in body.char_indices() {
            let blank = quote.is_none() && c.is_ascii_whitespace();
            match (start, blank) {
                (None, false) => start = Some(i),
                (Some(s), true) => {
                    words.push(&body[s..i]);
                    start = None;
                }
                _ => {}
            }
            match (quote, c) {
                (None, '"' | '\'') => quote = Some(c),
                (Some(q), _) if q == c => quote = None,
                _ => {}
            }
        }
        if let Some(s) = start {
            words.push(&body[s..]);
        }
        let Some((elem, mut rest)) = words.split_first() else {
            return;
        };
        while let [attr, ty, default, tail @ ..] = rest {
            if *ty == "ID" {
                self.id_attrs
                    .push((String::from(*elem), String::from(*attr)));
            }
            rest = if *default == "#FIXED" {
                tail.get(1..).unwrap_or_default()
            } else {
                tail
            };
        }
    }
}
