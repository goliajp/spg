//! What MySQL writes after a column's type: the size of a TEXT or BLOB,
//! UNSIGNED and ZEROFILL, the character set and COLLATE, and the clauses
//! only MySQL has (COMMENT, INVISIBLE, STORAGE …).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{CallSyntax, Collation, ColumnDef, ColumnTypeName, Expr};
use crate::lexer::Token;
use crate::mysql_column::MysqlLobSize;

impl Parser {
    /// `TEXT`, `BLOB` and their sizes; a PostgreSQL session has only `text`,
    /// and takes the rest.
    pub(super) fn lob_type(&mut self, name: &str) -> Result<ColumnTypeName, ParseError> {
        let ty = if name.ends_with("text") {
            ColumnTypeName::Text
        } else {
            ColumnTypeName::Bytes
        };
        let sized = self.mysql_dialect && matches!(self.peek(), Token::LParen);
        let size = match name.as_bytes()[0] {
            b't' if name != "text" => MysqlLobSize::Tiny,
            b'm' => MysqlLobSize::Medium,
            b'l' => MysqlLobSize::Long,
            _ => {
                if sized {
                    self.mysql_column.lob_len = Some(self.parse_paren_size(name)?);
                }
                MysqlLobSize::Plain
            }
        };
        self.mysql_column.size = self.mysql_dialect.then_some(size);
        Ok(ty)
    }

    /// `UNSIGNED`, `SIGNED` and `ZEROFILL` in any order; ZEROFILL makes the
    /// column UNSIGNED, and shows the `(N)` that was before it.
    pub(super) fn number_attributes(&mut self) -> bool {
        let width = self.skipped_size.and_then(|n| u8::try_from(n).ok());
        self.mysql_column.says_width = self.skipped_size.is_some();
        let mut unsigned = false;
        loop {
            let Token::Ident(s) = self.peek() else {
                return unsigned;
            };
            if s.eq_ignore_ascii_case("unsigned") {
                unsigned = true;
                self.mysql_column.says_unsigned = true;
            } else if self.mysql_dialect && s.eq_ignore_ascii_case("zerofill") {
                unsigned = true;
                self.mysql_column.zerofill = Some(width.unwrap_or(0));
            } else if !(self.mysql_dialect && s.eq_ignore_ascii_case("signed")) {
                return unsigned;
            }
            self.advance();
        }
    }

    /// `CHARACTER SET name`, `CHARSET name`, `BINARY`, `ASCII`, `UNICODE`.
    fn type_charset(&mut self) -> bool {
        let Token::Ident(s) = self.peek() else {
            return false;
        };
        let word = s.to_ascii_lowercase();
        let set = matches!(self.tokens.get(self.pos + 1), Some(Token::Ident(s)) if s.eq_ignore_ascii_case("set"));
        let taken = match word.as_str() {
            "character" | "char" if set => 2,
            "charset" => 1,
            "binary" | "ascii" | "unicode" if self.mysql_dialect => 0,
            _ => return false,
        };
        self.advance();
        match word.as_str() {
            "binary" => self.mysql_column.bin = true,
            "ascii" => self.mysql_column.charset = Some("latin1".into()),
            "unicode" => self.mysql_column.charset = Some("ucs2".into()),
            _ => {
                if taken == 2 {
                    self.advance();
                }
                if let Some(name) = self.any_word() {
                    self.mysql_column.charset = Some(name);
                }
            }
        }
        true
    }

    /// The next word or string, when there is one.
    pub(super) fn any_word(&mut self) -> Option<String> {
        let word = match self.peek() {
            Token::Ident(s) | Token::QuotedIdent(s) | Token::String(s) => s.clone(),
            Token::Default => "default".into(),
            _ => return None,
        };
        self.advance();
        Some(word)
    }

    /// The character set and the COLLATE after a type: how it compares,
    /// whether a COLLATE said so, and its name, which tells `C`, `POSIX` and
    /// `en_US` apart where [`Collation`] does not.
    pub(super) fn type_collation(&mut self) -> (Collation, bool, Option<String>) {
        let mut found = (Collation::Binary, false, None);
        loop {
            if self.type_charset() {
                continue;
            }
            if !matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("collate")) {
                return found;
            }
            self.advance();
            let Some(head) = self.any_word() else {
                continue;
            };
            // `pg_catalog.default`, or a collation of a schema
            let raw = if matches!(self.peek(), Token::Dot) {
                self.advance();
                let tail = self.any_word().unwrap_or_default();
                if head.eq_ignore_ascii_case("pg_catalog") {
                    tail
                } else {
                    format!("{head}{}{tail}", crate::namespace::SEP)
                }
            } else {
                head
            };
            if raw.is_empty() {
                continue;
            }
            // only a `pg_catalog.` goes: `"en_US.utf8"` keeps its encoding
            let bare = raw.trim_matches(|c: char| c == '"' || c == '\'');
            let bare = bare.strip_prefix("pg_catalog.").unwrap_or(bare);
            let how = Collation::from_collation_name(&raw);
            if how != Collation::Binary {
                found.0 = how;
            }
            found.1 = true;
            found.2 = Some(String::from(bare));
        }
    }

    /// One of the clauses only MySQL has, if it is next.
    pub(super) fn mysql_column_clause(&mut self, col: &mut ColumnDef) -> Result<bool, ParseError> {
        let Token::Ident(s) = self.peek() else {
            return Ok(false);
        };
        let word = s.to_ascii_lowercase();
        // either dialect takes it
        if matches!(word.as_str(), "auto_increment" | "autoincrement") {
            if col.auto_increment {
                return Err(self.err("AUTO_INCREMENT specified twice".into()));
            }
            self.advance();
            col.auto_increment = true;
            return Ok(true);
        }
        if !self.mysql_dialect {
            return Ok(false);
        }
        match word.as_str() {
            "comment" => {
                self.advance();
                let Token::String(text) = self.advance() else {
                    return Err(self.err("expected the COMMENT's string".into()));
                };
                col.mysql.comment = (!text.is_empty()).then_some(text);
            }
            "invisible" | "visible" => {
                col.mysql.invisible = s.eq_ignore_ascii_case("invisible");
                self.advance();
            }
            "column_format" | "storage" | "engine_attribute" | "secondary_engine_attribute" => {
                self.advance();
                if matches!(self.peek(), Token::Eq) {
                    self.advance();
                }
                self.any_word();
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// MySQL's `ON UPDATE CURRENT_TIMESTAMP[(N)]`.
    pub(super) fn parse_on_update_now(&mut self, col: &mut ColumnDef) -> Result<(), ParseError> {
        self.advance(); // ON
        self.advance(); // update
        // Accept CURRENT_TIMESTAMP / CURRENT_TIMESTAMP(N).
        let next = self.peek().clone();
        match next {
            Token::Ident(s) | Token::QuotedIdent(s)
                if s.eq_ignore_ascii_case("current_timestamp") =>
            {
                self.advance();
                // Optional `(N)` precision.
                if matches!(self.peek(), Token::LParen) {
                    self.advance();
                    if !matches!(self.peek(), Token::Integer(_)) {
                        return Err(self.err(alloc::format!(
                            "expected integer precision inside CURRENT_TIMESTAMP(…), got {:?}",
                            self.peek()
                        )));
                    }
                    self.advance();
                    if !matches!(self.peek(), Token::RParen) {
                        return Err(self.err(alloc::format!(
                            "expected ')' after CURRENT_TIMESTAMP precision, got {:?}",
                            self.peek()
                        )));
                    }
                    self.advance();
                }
                col.on_update_runtime = Some(Expr::FunctionCall {
                    syntax: CallSyntax::Written,
                    name: "now".into(),
                    args: Vec::new(),
                });
                Ok(())
            }
            other => Err(self.err(alloc::format!(
                "v7.17 only supports ON UPDATE CURRENT_TIMESTAMP, got {other:?}"
            ))),
        }
    }
}
