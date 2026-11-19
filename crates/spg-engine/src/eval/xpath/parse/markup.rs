//! The markup that sits between elements, and XML content: any run of
//! text and markup with no single root.

use alloc::string::String;

use super::super::dom::Kind;
use super::{P, R, push_normalized};

impl P<'_> {
    pub(super) fn content(&mut self) -> R<()> {
        if self.at("<?xml") && self.rest()[5..].starts_with([' ', '\t', '\n', '\r']) {
            match self.rest().find("?>") {
                Some(end) => self.pos += end + 2,
                None => return self.fatal("parsing XML declaration: '?>' expected"),
            }
        }
        loop {
            self.char_data(0)?;
            if self.eof() {
                return Ok(());
            }
            if self.at("</") {
                return self.fatal("chunk is not well balanced");
            }
            if self.at("<!--") {
                self.comment(0)?;
            } else if self.at("<![CDATA[") {
                self.cdata(0)?;
            } else if self.at("<?") {
                self.pi(0)?;
            } else {
                self.element()?;
            }
        }
    }

    pub(super) fn comment(&mut self, parent: usize) -> R<()> {
        self.pos += 4;
        let Some(dash) = self.rest().find("--") else {
            return self.unfinished("Comment not terminated");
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

    pub(super) fn cdata(&mut self, parent: usize) -> R<()> {
        self.pos += 9;
        let Some(end) = self.rest().find("]]>") else {
            // libxml has read all but the last two characters into the section; fewer than two
            // it reports without a message of its own
            let read: String = self.rest().chars().collect();
            let n = read.chars().count();
            let msg = match n {
                0 | 1 => String::from("Unregistered error message"),
                2 => String::from("CData section not finished"),
                _ => {
                    let kept: String = read.chars().take((n - 2).min(50)).collect();
                    alloc::format!("CData section not finished\n{kept}")
                }
            };
            return self.unfinished(&msg);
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
                return self.unfinished(&alloc::format!("ParsePI: PI {target} never end ..."));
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

    /// Markup the input ends inside: reported at the end, where libxml stops reading, which then
    /// goes on as at the end of input (an open element's own complaint follows).
    fn unfinished(&mut self, msg: &str) -> R<()> {
        self.pos = self.s.len();
        self.note(self.pos, msg);
        Ok(())
    }
}
