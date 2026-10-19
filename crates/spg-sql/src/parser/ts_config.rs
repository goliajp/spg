//! `CREATE`, `ALTER` and `DROP TEXT SEARCH CONFIGURATION`.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{AlterObjectKind, Statement, TsMapping};
use crate::lexer::Token;

impl Parser {
    /// At `TEXT` of `TEXT SEARCH CONFIGURATION`.
    pub(super) fn at_ts_configuration(&self) -> bool {
        matches!(self.peek(), Token::Ident(k) if k == "text") && self.search_configuration_at(1)
    }

    /// `SEARCH CONFIGURATION` starts `ahead` tokens on.
    pub(super) fn search_configuration_at(&self, ahead: usize) -> bool {
        let word = |i: usize, w: &str| matches!(self.tokens.get(self.pos + ahead + i), Some(Token::Ident(k)) if k == w);
        word(0, "search") && word(1, "configuration")
    }

    fn skip_ts_configuration(&mut self) {
        self.advance();
        self.skip_search_configuration();
    }

    fn skip_search_configuration(&mut self) {
        self.advance();
        self.advance();
    }

    /// At `TEXT`, after `CREATE`.
    pub(super) fn parse_create_ts_config(&mut self) -> Result<Statement, ParseError> {
        self.skip_ts_configuration();
        let name = self.object_name()?;
        if !matches!(self.advance(), Token::LParen) {
            return Err(self.err(String::from("expected (")));
        }
        let mut options = Vec::new();
        loop {
            let key = self.expect_one_ident()?;
            if !matches!(self.advance(), Token::Eq) {
                return Err(self.err(String::from("expected =")));
            }
            let mut value = self.option_word()?;
            if matches!(self.peek(), Token::Dot) {
                self.advance();
                value = alloc::format!("{value}{}{}", crate::namespace::SEP, self.option_word()?);
            }
            options.push((key, value));
            match self.advance() {
                Token::Comma => {}
                Token::RParen => break,
                other => return Err(self.err(alloc::format!("expected , or ), got {other:?}"))),
            }
        }
        Ok(Statement::CreateTsConfig { name, options })
    }

    /// An option value's word; the parser is named `default`, a keyword.
    fn option_word(&mut self) -> Result<String, ParseError> {
        if matches!(self.peek(), Token::Default) {
            self.advance();
            return Ok(String::from("default"));
        }
        self.expect_one_ident()
    }

    /// After `ALTER TEXT`, at `SEARCH`.
    pub(super) fn parse_alter_ts_config(&mut self) -> Result<Statement, ParseError> {
        self.skip_search_configuration();
        let kind = AlterObjectKind::TsConfig;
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
        let action = self.parse_ts_mapping()?;
        Ok(Statement::AlterTsMapping { name, action })
    }

    fn parse_ts_mapping(&mut self) -> Result<TsMapping, ParseError> {
        let verb = match self.advance() {
            Token::Ident(s) => s.to_ascii_lowercase(),
            Token::Drop => String::from("drop"),
            other => {
                return Err(self.err(alloc::format!("expected ADD, ALTER or DROP, got {other:?}")));
            }
        };
        self.expect_keyword_ident("mapping")?;
        match verb.as_str() {
            "drop" => {
                let if_exists = self.consume_if_exists();
                self.expect_for()?;
                let types = self.name_list(Self::expect_one_ident)?;
                Ok(TsMapping::Drop { if_exists, types })
            }
            "add" | "alter" => {
                let types = if matches!(self.peek(), Token::For) {
                    self.advance();
                    Some(self.name_list(Self::expect_one_ident)?)
                } else if verb == "add" {
                    return Err(self.err(String::from("expected FOR")));
                } else {
                    None
                };
                if verb == "alter" && self.peek_keyword_ident("replace") {
                    self.advance();
                    let old = self.object_name()?;
                    self.expect_with()?;
                    let new = self.object_name()?;
                    return Ok(TsMapping::Replace { types, old, new });
                }
                let Some(types) = types else {
                    return Err(self.err(String::from("expected FOR or REPLACE")));
                };
                self.expect_with()?;
                let dicts = self.name_list(Self::object_name)?;
                Ok(TsMapping::Set {
                    add: verb == "add",
                    types,
                    dicts,
                })
            }
            _ => Err(self.err(alloc::format!("expected ADD, ALTER or DROP, got {verb}"))),
        }
    }

    fn expect_for(&mut self) -> Result<(), ParseError> {
        match self.advance() {
            Token::For => Ok(()),
            other => Err(self.err(alloc::format!("expected FOR, got {other:?}"))),
        }
    }

    fn expect_with(&mut self) -> Result<(), ParseError> {
        self.expect_keyword_ident("with")
    }

    pub(super) fn name_list(
        &mut self,
        one: fn(&mut Self) -> Result<String, ParseError>,
    ) -> Result<Vec<String>, ParseError> {
        let mut names = alloc::vec![one(self)?];
        while matches!(self.peek(), Token::Comma) {
            self.advance();
            names.push(one(self)?);
        }
        Ok(names)
    }

    /// At `TEXT`, after `DROP`.
    pub(super) fn parse_drop_ts_config(&mut self) -> Result<Statement, ParseError> {
        self.skip_ts_configuration();
        let if_exists = self.consume_if_exists();
        let names = self.name_list(Self::object_name)?;
        let cascade = self.consume_cascade_or_restrict();
        Ok(Statement::DropObjects {
            kind: AlterObjectKind::TsConfig,
            names,
            if_exists,
            cascade,
        })
    }
}
