//! The options after a MySQL table's columns: `ENGINE=InnoDB
//! AUTO_INCREMENT=42 DEFAULT CHARSET=utf8mb4 COLLATE=… COMMENT='…'`, with or
//! without `=` and commas between them.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::AlterTableTarget;
use crate::lexer::Token;
use crate::mysql_column::MysqlTableOptions;

impl Parser {
    /// Whether an option that says nothing to SPG's storage is next.
    fn storage_option(name: &str) -> bool {
        matches!(
            name,
            "row_format"
                | "pack_keys"
                | "stats_persistent"
                | "stats_auto_recalc"
                | "stats_sample_pages"
                | "key_block_size"
                | "tablespace"
                | "avg_row_length"
                | "min_rows"
                | "max_rows"
                | "checksum"
                | "delay_key_write"
                | "insert_method"
                | "data"
                | "index"
                | "encryption"
                | "compression"
                | "connection"
                | "password"
                | "autoextend_size"
                | "engine_attribute"
                | "secondary_engine_attribute"
        )
    }

    /// The word at `at`, in lower case.
    fn table_word(&self, at: usize) -> Option<String> {
        match self.tokens.get(at)? {
            Token::Ident(s) | Token::QuotedIdent(s) => Some(s.to_ascii_lowercase()),
            Token::Default => Some("default".into()),
            _ => None,
        }
    }

    pub(super) fn mysql_table_options(
        &mut self,
    ) -> Result<(Option<String>, Option<i64>, MysqlTableOptions), ParseError> {
        let mut engine = None;
        let mut auto_increment = None;
        let mut options = MysqlTableOptions::default();
        loop {
            let comma = usize::from(matches!(self.peek(), Token::Comma));
            let Some(mut name) = self.table_word(self.pos + comma) else {
                break;
            };
            let mut len = comma + 1;
            if name == "default" {
                name = self.table_word(self.pos + len).unwrap_or_default();
                len += 1;
            }
            let charset = match name.as_str() {
                "character" | "char" => {
                    len += 1;
                    self.table_word(self.pos + len - 1).as_deref() == Some("set")
                }
                "charset" => true,
                _ => false,
            };
            let known = charset
                || matches!(
                    name.as_str(),
                    "engine" | "collate" | "auto_increment" | "comment"
                )
                || Self::storage_option(&name);
            if !known {
                break;
            }
            for _ in 0..len {
                self.advance();
            }
            // `DATA DIRECTORY`, `INDEX DIRECTORY`
            if matches!(name.as_str(), "data" | "index") {
                self.advance();
            }
            if matches!(self.peek(), Token::Eq) {
                self.advance();
            }
            match name.as_str() {
                "auto_increment" => {
                    auto_increment = Some(self.expect_u64_literal()?)
                        .map(|n| i64::try_from(n).unwrap_or(i64::MAX));
                }
                // as written, which the error for an unknown engine says back
                "engine" => {
                    let at = self.pos;
                    let word = self.any_word();
                    let written = (self.source_span(at, at))
                        .map(|raw| raw.trim().trim_matches('`').trim_matches('\''))
                        .filter(|raw| word.as_ref().is_some_and(|w| raw.eq_ignore_ascii_case(w)))
                        .map(String::from);
                    engine = written.or(word);
                }
                "collate" => options.collation = self.any_word(),
                "comment" => options.comment = self.any_word(),
                _ if charset => {
                    let word = self.any_word();
                    self.one_charset(options.charset.as_ref(), word.as_ref())?;
                    options.charset = word;
                }
                _ => {
                    if self.any_word().is_none() {
                        self.advance();
                    }
                }
            }
        }
        Ok((engine, auto_increment, options))
    }

    /// ALTER TABLE's table options, when one is next.
    pub(super) fn alter_table_options(
        &mut self,
    ) -> Result<Option<Vec<AlterTableTarget>>, ParseError> {
        let word = self.table_word(self.pos).unwrap_or_default();
        let next = self.table_word(self.pos + 1).unwrap_or_default();
        let option = match word.as_str() {
            "engine" | "auto_increment" => true,
            "charset" | "collate" | "comment" => self.mysql_dialect,
            "character" => self.mysql_dialect && next == "set",
            "default" => {
                self.mysql_dialect && matches!(next.as_str(), "charset" | "collate" | "character")
            }
            _ => false,
        };
        if !option {
            return Ok(None);
        }
        let (engine, auto_increment, options) = self.mysql_table_options()?;
        let mut out = Vec::new();
        out.extend(engine.map(AlterTableTarget::SetEngine));
        out.extend(auto_increment.map(AlterTableTarget::SetTableAutoIncrement));
        if options != MysqlTableOptions::default() {
            out.push(AlterTableTarget::SetMysqlOptions(options));
        }
        Ok(Some(out))
    }
}
