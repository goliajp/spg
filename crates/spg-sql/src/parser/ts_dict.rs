//! `CREATE`, `ALTER` and `DROP TEXT SEARCH DICTIONARY`.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{AlterObjectKind, Statement};
use crate::lexer::Token;

impl Parser {
    /// At `TEXT` of `TEXT SEARCH DICTIONARY`.
    pub(super) fn at_ts_dictionary(&self) -> bool {
        matches!(self.peek(), Token::Ident(k) if k == "text") && self.search_dictionary_at(1)
    }

    /// `SEARCH DICTIONARY` starts `ahead` tokens on.
    pub(super) fn search_dictionary_at(&self, ahead: usize) -> bool {
        let word = |i: usize, w: &str| matches!(self.tokens.get(self.pos + ahead + i), Some(Token::Ident(k)) if k == w);
        word(0, "search") && word(1, "dictionary")
    }

    /// `(key [= value], …)`: keys folded, a value a word, a qualified name
    /// or a string; `None` for a key written alone.
    fn ts_dict_options(&mut self) -> Result<Vec<(String, Option<String>)>, ParseError> {
        if !matches!(self.advance(), Token::LParen) {
            return Err(self.err(String::from("expected (")));
        }
        let mut options = Vec::new();
        loop {
            let key = self.expect_one_ident()?.to_ascii_lowercase();
            let value = if matches!(self.peek(), Token::Eq) {
                self.advance();
                let mut value = match self.peek().clone() {
                    Token::String(s) => {
                        self.advance();
                        s
                    }
                    Token::True | Token::False => {
                        let word = matches!(self.advance(), Token::True);
                        String::from(if word { "true" } else { "false" })
                    }
                    Token::Integer(n) => {
                        self.advance();
                        alloc::format!("{n}")
                    }
                    _ => self.expect_one_ident()?,
                };
                if matches!(self.peek(), Token::Dot) {
                    self.advance();
                    let bare = self.expect_one_ident()?;
                    value = alloc::format!("{value}{}{bare}", crate::namespace::SEP);
                }
                Some(value)
            } else {
                None
            };
            options.push((key, value));
            match self.advance() {
                Token::Comma => {}
                Token::RParen => break,
                other => return Err(self.err(alloc::format!("expected , or ), got {other:?}"))),
            }
        }
        Ok(options)
    }

    /// At `TEXT`, after `CREATE`.
    pub(super) fn parse_create_ts_dict(&mut self) -> Result<Statement, ParseError> {
        for _ in 0..3 {
            self.advance(); // TEXT SEARCH DICTIONARY
        }
        let name = self.object_name()?;
        let options = self.ts_dict_options()?;
        Ok(Statement::CreateTsDictionary { name, options })
    }

    /// After `ALTER TEXT`, at `SEARCH`.
    pub(super) fn parse_alter_ts_dict(&mut self) -> Result<Statement, ParseError> {
        self.advance(); // SEARCH
        self.advance(); // DICTIONARY
        let kind = AlterObjectKind::TsDict;
        let name = self.object_name()?;
        if self.peek_keyword_ident("rename") {
            let new_name = self.parse_rename_to_name()?;
            return Ok(Statement::AlterObjectRename {
                if_exists: false,
                kind,
                name,
                args: None,
                new_name,
            });
        }
        if self.peek_keyword_ident("set") {
            self.advance();
            self.expect_keyword_ident("schema")?;
            let schema = self.expect_ident_like()?;
            return Ok(Statement::AlterObjectSetSchema {
                if_exists: false,
                kind,
                name,
                args: None,
                schema,
            });
        }
        if self.peek_keyword_ident("owner") {
            let role = self.parse_owner_to_role()?;
            return Ok(Statement::AlterObjectOwner {
                if_exists: false,
                kind,
                name,
                args: None,
                role,
            });
        }
        let options = self.ts_dict_options()?;
        Ok(Statement::AlterTsDictionary { name, options })
    }

    /// At `TEXT`, after `DROP`.
    pub(super) fn parse_drop_ts_dict(&mut self) -> Result<Statement, ParseError> {
        for _ in 0..3 {
            self.advance(); // TEXT SEARCH DICTIONARY
        }
        let if_exists = self.consume_if_exists();
        let names = self.name_list(Self::object_name)?;
        let cascade = self.consume_cascade_or_restrict();
        Ok(Statement::DropObjects {
            kind: AlterObjectKind::TsDict,
            names,
            if_exists,
            cascade,
        })
    }
}
